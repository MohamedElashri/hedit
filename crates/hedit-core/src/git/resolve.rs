use super::*;

const CHANGED: &str =
    "The working file or conflict index changed. Review the conflict again before staging.";

impl Git {
    pub fn prepare_conflict_resolution(
        &self,
        root: &Path,
        selection: &Selection,
        expected: &str,
    ) -> Result<Vec<u8>> {
        if crate::backend::is_remote(root) || selection.kind != DiffKind::Conflict {
            return Err("Choose an unresolved local file to complete the merge.".into());
        }
        self.require_root(root)?;
        let index = self.unmerged_entries(root, &selection.path)?;
        if index.is_empty()
            || self
                .diff(root, selection)?
                .conflict
                .is_none_or(|conflict| conflict.expected != expected)
            || self.unmerged_entries(root, &selection.path)? != index
        {
            return Err(CHANGED.into());
        }
        resolved_mode(self, root, &safe_path(root, &selection.path)?, &index)?;
        Ok(index)
    }

    fn unmerged_entries(&self, root: &Path, path: &Path) -> Result<Vec<u8>> {
        self.checked(
            root,
            &path_args(&["ls-files", "--unmerged", "-z"], &[path.to_owned()])?,
            None,
            false,
        )
    }

    pub(super) fn stage_resolved(
        &self,
        root: &Path,
        selection: &Selection,
        expected_index: &[u8],
        bytes: &[u8],
    ) -> Result<String> {
        if selection.kind != DiffKind::Conflict
            || expected_index.is_empty()
            || bytes.len() as u64 > PREVIEW_LIMIT
        {
            return Err("Choose an unresolved text file to complete the merge.".into());
        }
        let path = safe_path(root, &selection.path)?;
        if !read_worktree_preview(&path).is_ok_and(|working| working == bytes)
            || self.unmerged_entries(root, &selection.path)? != expected_index
        {
            return Err(CHANGED.into());
        }

        // Run ordinary Git clean filters on the exact bytes handed back by the
        // editor, then stage the resulting object without rereading the file.
        let mut path_flag = OsString::from("--path=");
        path_flag.push(selection.path.as_os_str());
        let oid = self.checked(
            root,
            &[
                "hash-object".into(),
                "-w".into(),
                path_flag,
                "--stdin".into(),
            ],
            Some(bytes),
            false,
        )?;
        let oid = std::str::from_utf8(&oid)
            .map_err(|error| error.to_string())?
            .trim();
        check_oid(oid)?;

        let [metadata, _] = self.metadata_directories(root)?;
        let index = metadata.join("index");
        let mode = resolved_mode(self, root, &path, expected_index)?;
        if let Some(authorize) = &self.authorize {
            authorize(root)?;
        }
        let mut lock = IndexLock::acquire(metadata.join("index.lock"))?;
        if !read_worktree_preview(&path).is_ok_and(|working| working == bytes)
            || self.unmerged_entries(root, &selection.path)? != expected_index
        {
            return Err(CHANGED.into());
        }

        // Keep the live index locked while Git edits a private copy. Publish
        // it only after Git successfully replaced the reviewed path's stages.
        let temp = tempfile::tempdir_in(&metadata).map_err(|error| error.to_string())?;
        let candidate = temp.path().join("index");
        let mut source =
            crate::file_io::open_regular_nofollow(&index).map_err(|error| error.to_string())?;
        let mut copy = std::fs::File::create(&candidate).map_err(|error| error.to_string())?;
        io::copy(&mut source, &mut copy).map_err(|error| error.to_string())?;
        drop(copy);
        let relative = selection.path.as_os_str().as_encoded_bytes();
        let mut records = format!("0 {}\t", "0".repeat(oid.len())).into_bytes();
        records.extend_from_slice(relative);
        records.push(0);
        records.extend_from_slice(format!("{mode} {oid}\t").as_bytes());
        records.extend_from_slice(relative);
        records.push(0);
        self.run_git(
            root,
            &args(&["update-index", "--no-split-index", "-z", "--index-info"]),
            Some(&records),
            false,
            Invocation::Repository {
                index: Some(&candidate),
            },
        )?
        .checked()?;
        if let Some(authorize) = &self.authorize {
            authorize(root)?;
        }
        lock.publish(
            candidate,
            &index,
            source
                .metadata()
                .map_err(|error| error.to_string())?
                .permissions(),
        )?;
        Ok("Conflict resolution staged.".into())
    }
}

fn resolved_mode(git: &Git, root: &Path, path: &Path, entries: &[u8]) -> Result<&'static str> {
    let executable = {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::symlink_metadata(path)
                .map_err(|error| error.to_string())?
                .permissions()
                .mode();
            let setting = git.run(
                root,
                &args(&["config", "--type=bool", "--get", "core.fileMode"]),
                None,
                false,
            )?;
            (setting.stdout != b"false\n").then_some(mode & 0o100 != 0)
        }
        #[cfg(not(unix))]
        {
            let _ = (git, root, path);
            None
        }
    };
    let stages = entries
        .split(|&byte| byte == 0)
        .filter(|entry| !entry.is_empty());
    let mut regular = false;
    let mut current = None;
    for entry in stages {
        let mode = if entry.starts_with(b"100755 ") {
            true
        } else if entry.starts_with(b"100644 ") {
            false
        } else {
            return Err("Complete Merge supports conflicts between regular files.".into());
        };
        regular = mode;
        if entry
            .split(|&byte| byte == b'\t')
            .next()
            .is_some_and(|header| header.ends_with(b" 2"))
        {
            current = Some(mode);
        }
    }
    Ok(if executable.or(current).unwrap_or(regular) {
        "100755"
    } else {
        "100644"
    })
}

struct IndexLock {
    path: PathBuf,
    file: Option<std::fs::File>,
    published: bool,
}

impl IndexLock {
    fn acquire(path: PathBuf) -> Result<Self> {
        let file = std::fs::File::options()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|error| format!("Could not lock the Git index: {error}"))?;
        Ok(Self {
            path,
            file: Some(file),
            published: false,
        })
    }

    fn publish(
        &mut self,
        candidate: PathBuf,
        index: &Path,
        permissions: std::fs::Permissions,
    ) -> Result<()> {
        let file = self.file.as_mut().unwrap();
        file.set_permissions(permissions)
            .map_err(|error| error.to_string())?;
        let mut candidate =
            crate::file_io::open_regular_nofollow(&candidate).map_err(|error| error.to_string())?;
        io::copy(&mut candidate, file).map_err(|error| error.to_string())?;
        file.sync_all().map_err(|error| error.to_string())?;
        self.file = None;
        std::fs::rename(&self.path, index).map_err(|error| error.to_string())?;
        self.published = true;
        Ok(())
    }
}

impl Drop for IndexLock {
    fn drop(&mut self) {
        self.file = None;
        if !self.published {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

#[cfg(test)]
#[test]
fn stages_only_the_verified_resolution() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let git = Git::default();
    let command = |arguments: &[&str]| git.command(&root, arguments).unwrap();
    let write = |path, text: &str| std::fs::write(root.join(path), text).unwrap();

    command(&["init", "-b", "main"]);
    command(&["config", "user.name", "Hedit Test"]);
    command(&["config", "user.email", "test@example.invalid"]);
    command(&["config", "commit.gpgSign", "false"]);
    command(&["config", "core.autocrlf", "false"]);
    command(&["config", "core.hooksPath", "hooks-disabled"]);
    write("conflict.txt", "base\n");
    write("unrelated.txt", "unchanged\n");
    command(&["add", "--all"]);
    command(&["commit", "-m", "base"]);
    command(&["switch", "-c", "topic"]);
    write("conflict.txt", "topic\n");
    command(&["commit", "-am", "topic"]);
    command(&["switch", "main"]);
    write("conflict.txt", "main\n");
    command(&["commit", "-am", "main"]);
    assert!(
        !git.run(&root, &args(&["merge", "topic"]), None, false)
            .unwrap()
            .success
    );

    let selection = Selection {
        path: "conflict.txt".into(),
        original: None,
        kind: DiffKind::Conflict,
    };
    let reviewed = git.diff(&root, &selection).unwrap().conflict.unwrap();
    let expected_index = git
        .prepare_conflict_resolution(&root, &selection, &reviewed.expected)
        .unwrap();
    let resolution = "main and topic\n";
    let operation = Operation::StageResolved {
        selection: selection.clone(),
        expected_index: expected_index.clone(),
        bytes: resolution.as_bytes().to_vec(),
    };
    write("unrelated.txt", "staged elsewhere\n");
    command(&["add", "--", "unrelated.txt"]);
    command(&["update-index", "--split-index"]);
    write("conflict.txt", "an external edit\n");
    assert!(git.execute(&root, &operation).is_err());
    assert_eq!(
        git.unmerged_entries(&root, &selection.path).unwrap(),
        expected_index
    );

    write("conflict.txt", resolution);
    git.execute(&root, &operation).unwrap();
    assert!(git
        .unmerged_entries(&root, &selection.path)
        .unwrap()
        .is_empty());
    assert_eq!(command(&["show", ":conflict.txt"]), resolution);
    assert_eq!(command(&["show", ":unrelated.txt"]), "staged elsewhere\n");
    assert!(git.execute(&root, &operation).is_err());
}
