//! Resolve the same Git sides as the text review, without generating a JSON patch.
use super::*;
use crate::{file_io, notebook};
use serde::{Deserialize, Serialize};
use std::fs::File;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NotebookSelection {
    pub selection: Selection,
    pub offset: usize,
    pub identity: Option<[u8; 32]>,
}

pub struct NotebookInputs {
    before: Option<String>,
    after: Option<String>,
    mode_changed: bool,
}

pub struct WorktreeNotebook {
    text: String,
    executable: Option<bool>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NotebookReview {
    pub page: notebook::Review,
    pub mode_changed: bool,
}

#[derive(PartialEq, Eq)]
struct Blob {
    oid: String,
    mode: String,
}

impl NotebookInputs {
    pub fn review(
        self,
        request: &NotebookSelection,
        cancel: &AtomicBool,
    ) -> Result<NotebookReview> {
        let mut page = notebook::review(
            self.before.as_deref(),
            self.after.as_deref(),
            request.offset,
            cancel,
        )?;
        if self.mode_changed {
            let mut identity = Sha256::new();
            identity.update(page.identity);
            identity.update([1]);
            page.identity = identity.finalize().into();
        }
        if request
            .identity
            .is_some_and(|identity| page.identity != identity)
        {
            return Err("The notebook comparison changed. Refresh to see the new changes.".into());
        }
        Ok(NotebookReview {
            page,
            mode_changed: self.mode_changed,
        })
    }
}

impl Git {
    pub fn notebook_review(
        &self,
        root: &Path,
        request: NotebookSelection,
    ) -> Result<NotebookReview> {
        if let Some(result) = self.remote(crate::backend::task::git::notebook_review(
            root,
            request.clone(),
        )) {
            return result;
        }
        let inputs = self.notebook_inputs(root, &request.selection, |path| {
            open_worktree(root, path)?
                .map(read_worktree_notebook)
                .transpose()
        })?;
        inputs.review(&request, &self.cancel)
    }

    pub fn notebook_inputs(
        &self,
        root: &Path,
        selection: &Selection,
        read_worktree: impl FnOnce(&Path) -> Result<Option<WorktreeNotebook>>,
    ) -> Result<NotebookInputs> {
        self.require_root(root)?;
        if let Some(authorize) = &self.authorize {
            authorize(root)?;
        }
        validate_relative(&selection.path)?;
        let old_path = selection.original.as_deref().unwrap_or(&selection.path);
        validate_relative(old_path)?;
        if !notebook::is_notebook(old_path) || !notebook::is_notebook(&selection.path) {
            return Err("Notebook review requires notebook files on both sides.".into());
        }
        let (old, new, working) = match &selection.kind {
            DiffKind::Working => (self.notebook_index(root, old_path)?, None, true),
            DiffKind::Untracked => (None, None, true),
            DiffKind::Staged => (
                self.notebook_head(root, old_path)?,
                self.notebook_index(root, &selection.path)?,
                false,
            ),
            DiffKind::Compare { base, head } => (
                self.notebook_tree(root, base, old_path)?,
                self.notebook_tree(root, head, &selection.path)?,
                false,
            ),
            DiffKind::Commit(head) => {
                check_oid(head)?;
                let parents =
                    self.notebook_git(root, &args(&["rev-list", "--parents", "-n", "1", head]))?;
                let parents = std::str::from_utf8(&parents).map_err(|error| error.to_string())?;
                let old = parents
                    .split_whitespace()
                    .nth(1)
                    .map(|parent| self.notebook_tree(root, parent, old_path))
                    .transpose()?
                    .flatten();
                (old, self.notebook_tree(root, head, &selection.path)?, false)
            }
            DiffKind::Conflict => {
                return Err("Use the conflict view to review an unmerged notebook.".into())
            }
        };
        let before = old
            .as_ref()
            .map(|blob| self.notebook_blob(root, blob))
            .transpose()?;
        let mut mode_changed = old
            .as_ref()
            .zip(new.as_ref())
            .is_some_and(|(a, b)| a.mode != b.mode);
        let after = if working {
            self.notebook_attributes(root, &selection.path)?;
            let after = read_worktree(&selection.path)?;
            if matches!(selection.kind, DiffKind::Working)
                && self.notebook_index(root, old_path)? != old
            {
                return Err("The Git index changed. Refresh the notebook review.".into());
            }
            if matches!(selection.kind, DiffKind::Untracked) && after.is_none() {
                return Err("The untracked notebook is no longer available.".into());
            }
            if old
                .as_ref()
                .zip(after.as_ref())
                .is_some_and(|(blob, file)| {
                    file.executable
                        .is_some_and(|executable| executable != (blob.mode == "100755"))
                })
            {
                let config = self.run_git(
                    root,
                    &args(&["config", "--type=bool", "--get", "core.fileMode"]),
                    None,
                    false,
                    Invocation::Passive,
                )?;
                mode_changed = !config.success || config.stdout.starts_with(b"true");
            }
            after.map(|file| file.text)
        } else {
            let after = new
                .as_ref()
                .map(|blob| self.notebook_blob(root, blob))
                .transpose()?;
            if matches!(selection.kind, DiffKind::Staged)
                && (self.notebook_index(root, &selection.path)? != new
                    || self.notebook_head(root, old_path)? != old)
            {
                return Err("HEAD or the Git index changed. Refresh the notebook review.".into());
            }
            after
        };
        if before.is_none() && after.is_none() {
            return Err("The selected notebook is no longer available.".into());
        }
        Ok(NotebookInputs {
            before,
            after,
            mode_changed,
        })
    }

    fn notebook_git(&self, root: &Path, arguments: &[OsString]) -> Result<Vec<u8>> {
        self.run_git(root, arguments, None, false, Invocation::Passive)?
            .checked()
    }

    fn notebook_attributes(&self, root: &Path, path: &Path) -> Result<()> {
        let arguments = path_args(
            &[
                "check-attr",
                "-z",
                "filter",
                "working-tree-encoding",
                "ident",
                "diff",
            ],
            &[path.to_owned()],
        )?;
        let output = self.notebook_git(root, &arguments)?;
        let mut fields = output.split(|byte| *byte == 0);
        for attribute in [
            b"filter".as_slice(),
            b"working-tree-encoding",
            b"ident",
            b"diff",
        ] {
            let [Some(_), Some(actual), Some(value)] =
                [fields.next(), fields.next(), fields.next()]
            else {
                return Err("Git could not resolve notebook attributes.".into());
            };
            if actual != attribute
                || (value != b"unspecified" && value != b"unset")
                || (actual == b"diff" && value == b"unset")
            {
                return Err("Use Raw diff for this notebook's Git attributes.".into());
            }
        }
        Ok(())
    }

    fn notebook_index(&self, root: &Path, path: &Path) -> Result<Option<Blob>> {
        let arguments = path_args(&["ls-files", "--stage", "-z"], &[path.to_owned()])?;
        self.notebook_entry(self.notebook_git(root, &arguments)?, path, true)
    }

    fn notebook_head(&self, root: &Path, path: &Path) -> Result<Option<Blob>> {
        let head = self.run_git(
            root,
            &args(&["rev-parse", "--verify", "HEAD"]),
            None,
            false,
            Invocation::Passive,
        )?;
        if !head.success {
            // An unborn branch has a symbolic HEAD, but no matching ref or tree.
            let reference = self.notebook_git(root, &args(&["symbolic-ref", "-q", "HEAD"]))?;
            let reference = std::str::from_utf8(&reference)
                .map_err(|error| error.to_string())?
                .trim();
            let refs = self.notebook_git(
                root,
                &args(&["for-each-ref", "--format=%(refname)", "--", reference]),
            )?;
            return if refs
                .split(|&byte| byte == b'\n')
                .any(|name| name == reference.as_bytes())
            {
                Err(head.error())
            } else {
                Ok(None)
            };
        }
        let oid = std::str::from_utf8(&head.stdout)
            .map_err(|error| error.to_string())?
            .trim();
        self.notebook_tree(root, oid, path)
    }

    fn notebook_tree(&self, root: &Path, oid: &str, path: &Path) -> Result<Option<Blob>> {
        check_oid(oid)?;
        let arguments = path_args(&["ls-tree", "-z", oid], &[path.to_owned()])?;
        self.notebook_entry(self.notebook_git(root, &arguments)?, path, false)
    }

    fn notebook_entry(&self, bytes: Vec<u8>, path: &Path, index: bool) -> Result<Option<Blob>> {
        let mut result = None;
        for line in bytes.split(|byte| *byte == 0).filter(|row| !row.is_empty()) {
            let separator = line
                .iter()
                .position(|&byte| byte == b'\t')
                .ok_or("Invalid Git notebook entry.")?;
            let (entry, name) = (&line[..separator], &line[separator + 1..]);
            if os_path(name)? != path.as_os_str() {
                continue;
            }
            let entry = std::str::from_utf8(entry).map_err(|error| error.to_string())?;
            let fields: Vec<_> = entry.split_ascii_whitespace().collect();
            let (mode, oid) = match fields.as_slice() {
                [mode, oid, "0"] if index => (*mode, *oid),
                [mode, "blob", oid] if !index => (*mode, *oid),
                _ => return Err("Use Raw diff for this unmerged or non-file notebook path.".into()),
            };
            if !matches!(mode, "100644" | "100755") || result.is_some() {
                return Err("Use Raw diff for this notebook path.".into());
            }
            check_oid(oid)?;
            result = Some(Blob {
                oid: oid.into(),
                mode: mode.into(),
            });
        }
        Ok(result)
    }

    fn notebook_blob(&self, root: &Path, blob: &Blob) -> Result<String> {
        let size = self.notebook_git(root, &args(&["cat-file", "-s", &blob.oid]))?;
        let size = std::str::from_utf8(&size)
            .ok()
            .and_then(|size| size.trim().parse::<usize>().ok())
            .ok_or("Git did not report a notebook size.")?;
        if size > notebook::MAX_BYTES {
            return Err("The Git notebook exceeds the cell view limit.".into());
        }
        let text = self.notebook_git(root, &args(&["cat-file", "blob", &blob.oid]))?;
        if text.len() != size {
            return Err("Git returned an incomplete notebook blob.".into());
        }
        String::from_utf8(text).map_err(|error| error.to_string())
    }
}

#[cfg(unix)]
fn open_worktree(root: &Path, path: &Path) -> Result<Option<File>> {
    use rustix::fs::{open, openat, Mode, OFlags};
    use rustix::io::Errno;
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let mut directory =
        open(root, flags | OFlags::DIRECTORY, Mode::empty()).map_err(|error| error.to_string())?;
    let mut parts = path.components().peekable();
    while let Some(Component::Normal(name)) = parts.next() {
        let last = parts.peek().is_none();
        let flags = flags
            | if last {
                OFlags::NONBLOCK
            } else {
                OFlags::DIRECTORY
            };
        match openat(&directory, name, flags, Mode::empty()) {
            Ok(file) if last => return Ok(Some(File::from(file))),
            Ok(next) => directory = next,
            Err(Errno::NOENT) => return Ok(None),
            Err(error) => return Err(error.to_string()),
        }
    }
    Err("Invalid notebook path.".into())
}

#[cfg(not(unix))]
fn open_worktree(root: &Path, path: &Path) -> Result<Option<File>> {
    #[cfg(windows)]
    use file_io::open_local_regular as open;
    #[cfg(not(windows))]
    use file_io::open_regular as open;
    let path = safe_path(root, path)?;
    match path.symlink_metadata() {
        Ok(meta) if !meta.is_file() => Err("Choose a regular notebook file.".into()),
        Ok(_) => open(&path).map(Some).map_err(|error| error.to_string()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

pub fn read_worktree_notebook(file: File) -> Result<WorktreeNotebook> {
    let read = || -> Result<Vec<u8>> {
        let mut handle = file.try_clone().map_err(|error| error.to_string())?;
        use std::io::Seek;
        handle.rewind().map_err(|error| error.to_string())?;
        file_io::read_bounded(handle, notebook::MAX_BYTES as u64).map_err(|error| error.to_string())
    };
    let before = file.metadata().map_err(|error| error.to_string())?;
    if !before.is_file() {
        return Err("Choose a regular notebook file.".into());
    }
    let bytes = read()?;
    let after = file.metadata().map_err(|error| error.to_string())?;
    if before.len() != after.len() || before.modified().ok() != after.modified().ok() {
        return Err("The worktree notebook changed while it was being read.".into());
    }
    #[cfg(unix)]
    let executable = {
        use std::os::unix::fs::PermissionsExt;
        if before.permissions().mode() != after.permissions().mode() {
            return Err("The worktree notebook changed while it was being read.".into());
        }
        Some(before.permissions().mode() & 0o100 != 0)
    };
    #[cfg(not(unix))]
    let executable = None;
    Ok(WorktreeNotebook {
        text: String::from_utf8(bytes).map_err(|error| error.to_string())?,
        executable,
    })
}
