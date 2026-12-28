use crate::app::workspace_trust::{Grant, Grants};
use hedit::git::Git;
use hedit_broker::workspace::{self, Identity, LocalDirectory};
use hedit_core::{backend, file_io};
use std::{
    fs::File,
    io,
    path::{Path, PathBuf},
    sync::{atomic::AtomicBool, Arc},
};

struct Pointer {
    path: PathBuf,
    identity: Identity,
    bytes: Vec<u8>,
    // Keep the original file pinned while Git workers hold this proof.
    _file: File,
}

impl Pointer {
    fn open(path: PathBuf) -> io::Result<Self> {
        let file = file_io::open_regular(&path)?;
        Ok(Self {
            path,
            identity: workspace::local_file_identity(&file)?,
            bytes: file_io::read_bounded(file.try_clone()?, 8192)?,
            _file: file,
        })
    }

    fn is_current(&self) -> bool {
        file_io::open_regular(&self.path).is_ok_and(|file| {
            workspace::local_file_identity(&file).is_ok_and(|id| id == self.identity)
                && file_io::read_bounded(file, 8192).is_ok_and(|bytes| bytes == self.bytes)
        })
    }
}

pub(super) struct Repository {
    directory: LocalDirectory,
    common: Option<LocalDirectory>,
    git_pointer: Option<Pointer>,
    common_pointer: Option<Pointer>,
    common_path: PathBuf,
}

impl Repository {
    pub(super) fn capture(git: &Git, root: &Path) -> Result<Grant<Self>, String> {
        let (worktree, proof) = Self::pin(git, root)?;
        Ok(Grant::new(worktree, proof))
    }

    fn pin(git: &Git, root: &Path) -> Result<(LocalDirectory, Self), String> {
        let open = |path| LocalDirectory::open(path).map_err(|error| error.to_string());
        let worktree = open(root)?;
        if worktree.canonical() != root || git.discover(root)? != root {
            return Err("The Git repository moved. Open it again to review its location.".into());
        }
        let [directory, common] = git.metadata_directories(root)?;
        let dot_git = root.join(".git");
        let (directory_pin, git_pointer) = if let Ok(pin) = LocalDirectory::open(&dot_git) {
            if pin.canonical() != directory {
                return Err("The Git metadata directory changed.".into());
            }
            (pin, None)
        } else {
            (
                open(&directory)?,
                Some(Pointer::open(dot_git).map_err(|error| error.to_string())?),
            )
        };
        let common_pin = if common == directory {
            None
        } else {
            Some(open(&common)?)
        };
        let common_path = directory.join("commondir");
        let common_pointer = match Pointer::open(common_path.clone()) {
            Ok(pointer) => Some(pointer),
            Err(error) if error.kind() == io::ErrorKind::NotFound && common == directory => None,
            Err(error) => return Err(error.to_string()),
        };
        let proof = Self {
            directory: directory_pin,
            common: common_pin,
            git_pointer,
            common_pointer,
            common_path,
        };
        // A linked worktree's pointers and resolved directories are read
        // separately. Ensure Git still resolves the locations we just pinned.
        if !worktree.is_current()
            || !proof.is_current()
            || git.metadata_directories(root)? != [directory, common]
        {
            return Err("The Git metadata changed while opening the repository.".into());
        }
        Ok((worktree, proof))
    }

    fn is_current(&self) -> bool {
        self.directory.is_current()
            && self.common.as_ref().is_none_or(LocalDirectory::is_current)
            && self.git_pointer.as_ref().is_none_or(Pointer::is_current)
            && self.common_pointer.as_ref().map_or_else(
                || {
                    self.common_path
                        .symlink_metadata()
                        .is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
                },
                Pointer::is_current,
            )
    }
}

#[derive(Clone, Default)]
pub(in crate::app) struct GitTrust(Grants<Repository>);

impl GitTrust {
    pub(super) fn insert(&mut self, root: PathBuf, grant: Grant<Repository>) {
        self.0.insert(root, grant);
    }

    #[cfg(test)]
    pub(in crate::app) fn grant(&mut self, root: PathBuf) {
        let grant = Repository::capture(&Git::default(), &root).unwrap();
        self.insert(root, grant);
    }

    pub(super) fn retain(&mut self, mut keep: impl FnMut(&Path) -> bool) {
        self.0.retain(|root, _| keep(root));
    }

    pub(super) fn permits(&self, root: &Path) -> bool {
        backend::is_remote(root) || self.0.get(root).is_some()
    }

    pub(in crate::app) fn check(&self, root: &Path) -> Result<(), String> {
        if backend::is_remote(root) {
            return Ok(());
        }
        let grant = self
            .0
            .get(root)
            .ok_or("Local Git access is disabled or this repository is detached.")?;
        if !grant.check(|_, proof| proof.is_current()) {
            return Err("The Git repository changed or local Git access was disabled.".into());
        }
        Ok(())
    }

    pub(in crate::app) fn runner(&self, cancel: Arc<AtomicBool>) -> Git {
        let trust = self.clone();
        Git::new(cancel).with_authority(move |root| trust.check(root))
    }
}
