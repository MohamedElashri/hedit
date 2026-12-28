use super::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RemoteBranch {
    pub remote: String,
    pub name: String,
    pub tracking_ref: String,
    pub oid: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Worktree {
    #[serde(with = "crate::wire_path")]
    pub path: PathBuf,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::wire_path::option"
    )]
    canonical_path: Option<PathBuf>,
    pub head: String,
    pub branch: Option<String>,
    pub main: bool,
    pub bare: bool,
    pub locked: bool,
    pub prunable: bool,
}

impl Worktree {
    /// Path in the same form as repository discovery, for workspace lookup.
    pub fn checkout_path(&self) -> &Path {
        self.canonical_path.as_deref().unwrap_or(&self.path)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum StashMode {
    Tracked,
    IncludeUntracked,
    Staged,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum RepositoryOperation {
    Fetch {
        remote: Option<String>,
        prune: bool,
    },
    Pull {
        remote: String,
        branch: String,
        rebase: bool,
        expected_head: String,
        expected_branch: String,
    },
    CreateBranchFrom {
        name: String,
        source: String,
    },
    DeleteRemoteBranch {
        remote: String,
        branch: String,
        expected: String,
    },
    Stash {
        mode: StashMode,
        message: String,
    },
    PopStash {
        name: String,
        oid: String,
        subject: String,
    },
    AddWorktree {
        #[serde(with = "crate::wire_path")]
        path: PathBuf,
        branch: String,
        create: bool,
    },
    RemoveWorktree(Worktree),
}

impl RepositoryOperation {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Fetch { prune: true, .. } => "Fetch (Prune)",
            Self::Fetch { .. } => "Fetch",
            Self::Pull { rebase: true, .. } => "Pull (Rebase)",
            Self::Pull { .. } => "Pull from",
            Self::CreateBranchFrom { .. } => "Create Branch from",
            Self::DeleteRemoteBranch { .. } => "Delete Remote Branch",
            Self::Stash {
                mode: StashMode::Tracked,
                ..
            } => "Stash",
            Self::Stash {
                mode: StashMode::IncludeUntracked,
                ..
            } => "Stash (Include Untracked)",
            Self::Stash {
                mode: StashMode::Staged,
                ..
            } => "Stash Staged",
            Self::PopStash { .. } => "Pop Stash",
            Self::AddWorktree { .. } => "Create Worktree",
            Self::RemoveWorktree(_) => "Remove Worktree",
        }
    }

    pub(super) fn changes_worktree(&self) -> bool {
        matches!(
            self,
            Self::Pull { .. }
                | Self::CreateBranchFrom { .. }
                | Self::Stash { .. }
                | Self::PopStash { .. }
                | Self::RemoveWorktree(_)
        )
    }
}

impl Git {
    pub(super) fn remote_branches(
        &self,
        root: &Path,
        snapshot: &Snapshot,
    ) -> Result<Vec<RemoteBranch>> {
        if snapshot.remotes.is_empty() {
            return Ok(vec![]);
        }
        let output = self.run(
            root,
            &args(&["config", "--null", "--get-regexp", "^remote\\..*\\.fetch$"]),
            None,
            false,
        )?;
        if !output.success && output.stdout.is_empty() && output.stderr.is_empty() {
            return Ok(vec![]);
        }
        let config = String::from_utf8_lossy(&output.checked()?).into_owned();
        let mut mappings: std::collections::BTreeMap<&str, Vec<&str>> =
            std::collections::BTreeMap::new();
        for field in config.split('\0') {
            if let Some((key, value)) = field.split_once('\n') {
                if let Some(remote) = key
                    .strip_prefix("remote.")
                    .and_then(|key| key.strip_suffix(".fetch"))
                {
                    mappings.entry(remote).or_default().push(value);
                }
            }
        }
        let branches = snapshot
            .branches
            .iter()
            .filter(|branch| branch.remote)
            .collect::<Vec<_>>();
        let mut result = Vec::new();
        for remote in &snapshot.remotes {
            let Some(refspecs) = mappings.get(remote.as_str()) else {
                continue;
            };
            let config = refspecs.join("\n");
            for branch in &branches {
                for source in refspecs
                    .iter()
                    .filter_map(|spec| remote_source(spec, &branch.reference))
                {
                    let Some(name) = source.strip_prefix("refs/heads/") else {
                        continue;
                    };
                    if configured_tracking_ref(&config, &source).as_ref() == Some(&branch.reference)
                    {
                        result.push(RemoteBranch {
                            remote: remote.clone(),
                            name: name.into(),
                            tracking_ref: branch.reference.clone(),
                            oid: branch.oid.clone(),
                        });
                    }
                }
            }
        }
        result.sort_by(|a, b| (&a.remote, &a.name).cmp(&(&b.remote, &b.name)));
        result.dedup_by(|a, b| a.remote == b.remote && a.name == b.name);
        Ok(result)
    }

    pub(super) fn worktrees(&self, root: &Path) -> Result<Vec<Worktree>> {
        let output = self.run(
            root,
            &args(&["worktree", "list", "--porcelain", "-z"]),
            None,
            false,
        )?;
        if !output.success
            && self
                .run(
                    root,
                    &args(&["worktree", "list", "--porcelain"]),
                    None,
                    false,
                )?
                .success
        {
            // Git before 2.36 has only the ambiguous newline-delimited listing.
            return Ok(vec![]);
        }
        let mut worktrees = parse_worktrees(&output.checked()?)?;
        for tree in worktrees
            .iter_mut()
            .filter(|tree| !tree.bare && !tree.prunable)
        {
            // Git can report a path differently from the workspace. Keep its
            // original spelling for the removal check, which checks for links.
            tree.canonical_path = tree
                .path
                .canonicalize()
                .ok()
                .filter(|path| path != &tree.path);
        }
        Ok(worktrees)
    }

    pub(super) fn require_stash(
        &self,
        root: &Path,
        name: &str,
        oid: &str,
        subject: &str,
    ) -> Result<()> {
        check_oid(oid)?;
        if self
            .stashes(root)?
            .iter()
            .any(|entry| entry.name == name && entry.oid == oid && entry.subject == subject)
        {
            Ok(())
        } else {
            Err("The stash list changed. Refresh and try again.".into())
        }
    }

    fn require_named_remote(&self, root: &Path, remote: &str) -> Result<()> {
        valid_ref(remote)?;
        if self
            .command(root, &["remote"])?
            .lines()
            .any(|name| name == remote)
        {
            Ok(())
        } else {
            Err("The selected remote is no longer configured. Refresh and try again.".into())
        }
    }

    fn branch_ref(&self, root: &Path, branch: &str) -> Result<String> {
        valid_ref(branch)?;
        let reference = format!("refs/heads/{branch}");
        self.command(root, &["check-ref-format", &reference])
            .map_err(|_| "Invalid Git branch name.".to_string())?;
        Ok(reference)
    }

    pub(super) fn execute_repository(
        &self,
        root: &Path,
        operation: &RepositoryOperation,
    ) -> Result<String> {
        use RepositoryOperation::*;
        let (arguments, network) = match operation {
            Fetch { remote, prune } => {
                let mut arguments = args(&["fetch", if *prune { "--prune" } else { "--no-prune" }]);
                if let Some(remote) = remote {
                    self.require_named_remote(root, remote)?;
                    arguments.extend(args(&["--", remote]));
                } else {
                    arguments.push("--all".into());
                }
                (arguments, true)
            }
            Pull {
                remote,
                branch,
                rebase,
                expected_head,
                expected_branch,
            } => {
                self.require_named_remote(root, remote)?;
                let reference = self.branch_ref(root, branch)?;
                let current = self.branch_ref(root, expected_branch)?;
                check_oid(expected_head)?;
                if self.symbolic_head(root)?.as_ref() != Some(&current)
                    || self.head_oid(root)?.as_ref() != Some(expected_head)
                    || self.operation_in_progress(root)?.is_some()
                {
                    return Err(
                        "The current branch or Git operation changed. Refresh and review it again."
                            .into(),
                    );
                }
                let mut arguments = if *rebase {
                    args(&["pull", "--rebase", "--ff", "--no-autostash"])
                } else {
                    args(&["pull", "--no-rebase", "--ff", "--no-autostash"])
                };
                arguments.extend(args(&["--", remote, &reference]));
                (arguments, true)
            }
            CreateBranchFrom { name, source } => {
                self.branch_ref(root, name)?;
                let oid = self.resolve_commit(root, source)?;
                (
                    args(&["switch", "--no-track", "-c", name, "--", &oid]),
                    false,
                )
            }
            DeleteRemoteBranch {
                remote,
                branch,
                expected,
            } => {
                self.require_named_remote(root, remote)?;
                let reference = self.branch_ref(root, branch)?;
                check_oid(expected)?;
                // A lease makes this deletion conditional on the exact reviewed
                // object ID, including changes made between confirmation and push.
                let lease = format!("--force-with-lease={reference}:{expected}");
                let deletion = format!(":{reference}");
                (args(&["push", &lease, "--", remote, &deletion]), true)
            }
            Stash { mode, message } => {
                let mut arguments = args(&["stash", "push"]);
                match mode {
                    StashMode::Tracked => (),
                    StashMode::IncludeUntracked => arguments.push("--include-untracked".into()),
                    StashMode::Staged => arguments.push("--staged".into()),
                }
                if !message.is_empty() {
                    arguments.extend(args(&["--message", message]));
                }
                (arguments, false)
            }
            PopStash { name, oid, subject } => {
                self.require_stash(root, name, oid, subject)?;
                let result = self.operation_output(
                    root,
                    &args(&["stash", "apply", "--index", oid]),
                    None,
                    false,
                )?;
                let drop = self
                    .execute(
                        root,
                        &Operation::DropStash {
                            name: name.clone(),
                            oid: oid.clone(),
                            subject: subject.clone(),
                        },
                    )
                    .map_err(|error| format!("Stash applied. Could not drop it.\n{error}"))?;
                return Ok(format!("{result}\n{drop}"));
            }
            AddWorktree {
                path,
                branch,
                create,
            } => (self.worktree_add_args(root, path, branch, *create)?, false),
            RemoveWorktree(worktree) => (self.worktree_remove_args(root, worktree)?, false),
        };
        self.operation_output(root, &arguments, None, network)
    }

    fn worktree_add_args(
        &self,
        root: &Path,
        path: &Path,
        branch: &str,
        create: bool,
    ) -> Result<Vec<OsString>> {
        let reference = self.branch_ref(root, branch)?;
        if !path.is_absolute() || path.components().any(|part| part == Component::ParentDir) {
            return Err("Choose an absolute path to a new worktree folder.".into());
        }
        let name = path
            .file_name()
            .ok_or("Enter a new worktree folder name.")?;
        #[cfg(windows)]
        if name
            .as_encoded_bytes()
            .iter()
            .any(|byte| matches!(*byte, b'/' | b':'))
            || matches!(name.as_encoded_bytes().last().copied(), Some(b'.' | b' '))
        {
            return Err("Choose a worktree folder name that Windows Git can address.".into());
        }
        let parent = path
            .parent()
            .ok_or("Enter a new worktree folder path.")?
            .canonicalize()
            .map_err(|e| format!("Cannot access the worktree folder's parent: {e}"))?;
        let path = parent.join(name);
        if !matches!(std::fs::symlink_metadata(&path), Err(error) if error.kind() == io::ErrorKind::NotFound)
        {
            return Err("Choose a worktree path that does not exist.".into());
        }
        if self
            .metadata_directories(root)?
            .iter()
            .any(|directory| path.starts_with(directory))
        {
            return Err("Choose a worktree path outside the Git metadata directories.".into());
        }
        let path = git_existing_path(&parent)?.join(name);
        let mut arguments = args(&["worktree", "add", "--no-guess-remote"]);
        if create {
            arguments.extend(args(&["--no-track", "-b", branch]));
            arguments.push("--".into());
            arguments.push(path.into_os_string());
            arguments.push(self.resolve_commit(root, "HEAD")?.into());
        } else {
            self.command(root, &["show-ref", "--verify", "--", &reference])?;
            arguments.push("--".into());
            arguments.push(path.into_os_string());
            arguments.push(branch.into());
        }
        Ok(arguments)
    }

    fn worktree_remove_args(&self, root: &Path, worktree: &Worktree) -> Result<Vec<OsString>> {
        let current = self
            .worktrees(root)?
            .into_iter()
            .find(|tree| tree == worktree)
            .ok_or("The worktree changed. Refresh and review it again.")?;
        if current.path == root
            || current.main
            || current.bare
            || current.locked
            || current.prunable
        {
            return Err(
                "Select an available, unlocked linked worktree other than the current one.".into(),
            );
        }
        let target = current.path.canonicalize().map_err(|e| e.to_string())?;
        self.require_root(&target)?;
        if target == root.canonicalize().map_err(|e| e.to_string())?
            || current
                .path
                .symlink_metadata()
                .map_err(|e| e.to_string())?
                .is_symlink()
            || self.metadata_directories(&target)?[1] != self.metadata_directories(root)?[1]
        {
            return Err("The worktree folder changed. Refresh and review it again.".into());
        }
        // Git's removal check can ignore files matched by ignore rules. Check
        // all files first, using the target worktree's own authority and index.
        let status = self.checked(
            &target,
            &args(&[
                "status",
                "--porcelain=v1",
                "--ignored=matching",
                "--untracked-files=all",
                "-z",
            ]),
            None,
            false,
        )?;
        if !status.is_empty() {
            return Err("The worktree contains changed, untracked or ignored files. Move or save them before removing it.".into());
        }
        let mut arguments = args(&["worktree", "remove", "--"]);
        arguments.push(git_existing_path(&current.path)?.into_os_string());
        Ok(arguments)
    }
}

fn remote_source(refspec: &str, tracking: &str) -> Option<String> {
    let (source, destination) = refspec.trim_start_matches('+').split_once(':')?;
    match destination.split_once('*') {
        Some((prefix, suffix)) => {
            let matched = tracking.strip_prefix(prefix)?.strip_suffix(suffix)?;
            Some(source.replacen('*', matched, 1))
        }
        None => (tracking == destination).then(|| source.to_owned()),
    }
}

fn parse_worktrees(raw: &[u8]) -> Result<Vec<Worktree>> {
    let mut worktrees = Vec::new();
    let mut entry: Option<Worktree> = None;
    for field in raw.split(|byte| *byte == 0) {
        if let Some(path) = field.strip_prefix(b"worktree ") {
            let path = PathBuf::from(os_path(path)?);
            if entry.is_some() || !path.is_absolute() {
                return Err("Invalid Git worktree record.".into());
            }
            entry = Some(Worktree {
                path,
                main: worktrees.is_empty(),
                ..Worktree::default()
            });
            continue;
        }
        if field.is_empty() {
            if let Some(entry) = entry.take() {
                worktrees.push(entry);
            }
            continue;
        }
        let entry = entry.as_mut().ok_or("Incomplete Git worktree record.")?;
        if let Some(head) = field.strip_prefix(b"HEAD ") {
            let head = std::str::from_utf8(head).map_err(|error| error.to_string())?;
            check_oid(head)?;
            entry.head = head.into();
        } else if let Some(branch) = field.strip_prefix(b"branch refs/heads/") {
            entry.branch = Some(String::from_utf8_lossy(branch).into_owned());
        } else if field == b"bare" {
            entry.bare = true;
        } else if field == b"locked" || field.starts_with(b"locked ") {
            entry.locked = true;
        } else if field == b"prunable" || field.starts_with(b"prunable ") {
            entry.prunable = true;
        }
    }
    Ok(worktrees)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo() -> (tempfile::TempDir, PathBuf, Git) {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repo");
        std::fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let git = Git::default();
        for command in [
            &["init", "--initial-branch=main"][..],
            &["config", "user.name", "Hedit Test"],
            &["config", "user.email", "hedit@example.invalid"],
            &["config", "commit.gpgsign", "false"],
            &["config", "core.autocrlf", "false"],
            &["config", "core.hooksPath", "unused-test-hooks"],
        ] {
            git.command(&root, command).unwrap();
        }
        std::fs::write(root.join("tracked.txt"), "base\n").unwrap();
        git.command(&root, &["add", "tracked.txt"]).unwrap();
        git.command(&root, &["commit", "-m", "Initial"]).unwrap();
        (directory, root, git)
    }

    fn execute(git: &Git, root: &Path, operation: RepositoryOperation) -> Result<String> {
        git.execute(root, &Operation::Repository(operation))
    }

    #[test]
    fn stash_modes_and_pop_preserve_untracked_and_check_identity() {
        let (_directory, root, git) = repo();
        std::fs::write(root.join("tracked.txt"), "staged\n").unwrap();
        git.command(&root, &["add", "tracked.txt"]).unwrap();
        std::fs::write(root.join("new.txt"), "untracked\n").unwrap();
        execute(
            &git,
            &root,
            RepositoryOperation::Stash {
                mode: StashMode::Staged,
                message: "Selected".into(),
            },
        )
        .unwrap();
        assert_eq!(
            std::fs::read_to_string(root.join("tracked.txt")).unwrap(),
            "base\n"
        );
        assert!(root.join("new.txt").exists());
        let stash = git.stashes(&root).unwrap().remove(0);
        let pop = |subject| RepositoryOperation::PopStash {
            name: stash.name.clone(),
            oid: stash.oid.clone(),
            subject,
        };
        assert!(execute(&git, &root, pop("Stale".into())).is_err());
        assert_eq!(git.stashes(&root).unwrap().len(), 1);
        execute(&git, &root, pop(stash.subject.clone())).unwrap();
        assert!(git.stashes(&root).unwrap().is_empty());
        assert!(git
            .status_files(&root)
            .unwrap()
            .iter()
            .any(|file| file.staged()));
        execute(
            &git,
            &root,
            RepositoryOperation::Stash {
                mode: StashMode::Tracked,
                message: String::new(),
            },
        )
        .unwrap();
        assert!(root.join("new.txt").exists());
        execute(
            &git,
            &root,
            RepositoryOperation::Stash {
                mode: StashMode::IncludeUntracked,
                message: String::new(),
            },
        )
        .unwrap();
        assert!(!root.join("new.txt").exists());
    }

    #[test]
    fn linked_worktree_removal_preserves_ignored_files_and_checks_identity() {
        let (directory, root, git) = repo();
        std::fs::write(root.join(".gitignore"), "private.tmp\n").unwrap();
        git.command(&root, &["add", ".gitignore"]).unwrap();
        git.command(&root, &["commit", "-m", "Ignore a local file"])
            .unwrap();
        let linked = directory
            .path()
            .canonicalize()
            .unwrap()
            .join("linked checkout");
        execute(
            &git,
            &root,
            RepositoryOperation::AddWorktree {
                path: linked.clone(),
                branch: "review".into(),
                create: true,
            },
        )
        .unwrap();
        let worktrees = git.snapshot(&root, 10).unwrap().worktrees;
        assert!(worktrees[0].main);
        assert_eq!(worktrees[0].checkout_path(), root);
        let worktree = worktrees
            .into_iter()
            .find(|tree| tree.branch.as_deref() == Some("review"))
            .unwrap();
        assert_eq!(git.discover(&worktree.path).unwrap(), linked);
        assert_eq!(worktree.checkout_path(), linked);
        let mut stale = worktree.clone();
        stale.head = "0".repeat(40);
        assert!(execute(&git, &root, RepositoryOperation::RemoveWorktree(stale)).is_err());
        std::fs::write(linked.join("private.tmp"), "keep\n").unwrap();
        let remove = RepositoryOperation::RemoveWorktree(worktree);
        assert!(execute(&git, &root, remove.clone())
            .unwrap_err()
            .contains("ignored files"));
        assert!(linked.join("private.tmp").exists());
        std::fs::remove_file(linked.join("private.tmp")).unwrap();
        execute(&git, &root, remove).unwrap();
        assert!(!linked.exists());
        assert!(git
            .command(&root, &["show-ref", "--verify", "refs/heads/review"])
            .is_ok());
    }

    #[test]
    fn remote_delete_requires_reviewed_oid_and_uses_configured_tracking_mapping() {
        let (directory, root, git) = repo();
        let mirror = directory.path().join("remote");
        std::fs::create_dir(&mirror).unwrap();
        git.command(&mirror, &["init", "--bare", "--initial-branch=main"])
            .unwrap();
        git.command(
            &root,
            &["remote", "add", "mirror", mirror.to_str().unwrap()],
        )
        .unwrap();
        git.command(
            &root,
            &[
                "config",
                "remote.mirror.fetch",
                "+refs/heads/*:refs/remotes/custom/*",
            ],
        )
        .unwrap();
        git.command(&root, &["push", "mirror", "HEAD:refs/heads/topic/nested"])
            .unwrap();
        execute(
            &git,
            &root,
            RepositoryOperation::Fetch {
                remote: Some("mirror".into()),
                prune: true,
            },
        )
        .unwrap();
        let snapshot = git.snapshot(&root, 10).unwrap();
        let target = snapshot
            .remote_branches
            .iter()
            .find(|branch| branch.remote == "mirror" && branch.name == "topic/nested")
            .unwrap();
        assert_eq!(target.tracking_ref, "refs/remotes/custom/topic/nested");
        let deletion = |expected| RepositoryOperation::DeleteRemoteBranch {
            remote: target.remote.clone(),
            branch: target.name.clone(),
            expected,
        };
        git.command(&root, &["commit", "--allow-empty", "-m", "Remote moved"])
            .unwrap();
        git.command(&root, &["push", "mirror", "HEAD:refs/heads/topic/nested"])
            .unwrap();
        assert!(execute(&git, &root, deletion(target.oid.clone())).is_err());
        let actual = git
            .resolve_commit(&mirror, "refs/heads/topic/nested")
            .unwrap();
        assert_ne!(actual, target.oid);
        execute(&git, &root, deletion(actual)).unwrap();
        assert!(git
            .resolve_commit(&mirror, "refs/heads/topic/nested")
            .is_err());
    }
}
