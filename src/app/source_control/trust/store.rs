use super::{Git, Grant, Repository};
use cap_fs_ext::{FollowSymlinks, OpenOptionsFollowExt, OpenOptionsSyncExt};
use cap_std::fs::OpenOptions;
use hedit::{projects, session};
use hedit_broker::workspace;
use hedit_core::{file_io, private_io};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    io,
    path::{Path, PathBuf},
};

const RECORD_LIMIT: u64 = 1024;

#[derive(PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    repository: [u8; 32],
    approval: [u8; 16],
}

#[derive(Clone)]
pub(in crate::app::source_control) struct Store(PathBuf);

impl Store {
    pub(in crate::app::source_control) fn new(data: &Path) -> Self {
        Self(data.join("git-trust-v1"))
    }

    pub(in crate::app::source_control) fn directory(&self) -> &Path {
        &self.0
    }

    fn name(root: &Path) -> String {
        hex::encode(Sha256::digest(root.as_os_str().as_encoded_bytes())) + ".json"
    }

    fn read(&self, name: &str) -> io::Result<Option<Record>> {
        let read = || {
            let directory = session::open_private_directory(&self.0, false)?;
            let mut options = OpenOptions::new();
            options.read(true).follow(FollowSymlinks::No).nonblock(true);
            directory
                .open_with(name, &options)
                .map(|file| file.into_std())
        };
        let file = match read() {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        workspace::local_file_identity(&file)?;
        private_io::verify_state_file(&file)?;
        let bytes = file_io::read_bounded(file, RECORD_LIMIT)?;
        Ok(Some(serde_json::from_slice(&bytes)?))
    }

    pub(in crate::app::source_control) fn approve(
        &self,
        root: &Path,
    ) -> Result<Grant<Repository>, String> {
        let (worktree, mut proof) = Repository::pin(&Git::default(), root)?;
        let repository = proof.fingerprint(&worktree)?;
        let mut approval = [0; 16];
        getrandom::fill(&mut approval).map_err(|error| error.to_string())?;
        session::open_private_directory(&self.0, true).map_err(|error| error.to_string())?;
        let name = Self::name(root);
        let record = Record {
            repository,
            approval,
        };
        projects::atomic_json(&self.0.join(&name), &record)?;
        sync_directory(&self.0).map_err(|error| error.to_string())?;
        if self
            .read(&name)
            .map_err(|error| error.to_string())?
            .as_ref()
            != Some(&record)
        {
            return Err("The saved approval changed while recording Git trust.".into());
        }
        proof.approval = Some(SavedApproval {
            store: self.clone(),
            name,
            record,
        });
        Ok(Grant::new(worktree, proof))
    }

    pub(in crate::app::source_control) fn restore(
        &self,
        root: &Path,
    ) -> Result<Option<Grant<Repository>>, String> {
        let name = Self::name(root);
        let Some(record) = self.read(&name).map_err(|error| error.to_string())? else {
            return Ok(None);
        };
        let (worktree, mut proof) = Repository::pin(&Git::default(), root)?;
        if proof.fingerprint(&worktree)? != record.repository {
            return Ok(None);
        }
        proof.approval = Some(SavedApproval {
            store: self.clone(),
            name,
            record,
        });
        Ok(Some(Grant::new(worktree, proof)))
    }

    pub(in crate::app::source_control) fn revoke(&self, root: &Path) -> io::Result<()> {
        let result = session::open_private_directory(&self.0, false)
            .and_then(|directory| directory.remove_file(Self::name(root)));
        match result {
            Ok(()) => sync_directory(&self.0),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    }
}

fn sync_directory(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    std::fs::File::open(path)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

pub(super) struct SavedApproval {
    store: Store,
    name: String,
    record: Record,
}

impl SavedApproval {
    pub(super) fn is_current(&self) -> bool {
        self.store
            .read(&self.name)
            .is_ok_and(|record| record.as_ref() == Some(&self.record))
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::PermissionsExt};

    #[test]
    fn saved_git_trust_rejects_writable_or_linked_records() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repo");
        fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        Git::default().command(&root, &["init"]).unwrap();
        let store = Store::new(directory.path());
        store.approve(&root).unwrap();
        let path = store.0.join(Store::name(&root));

        fs::set_permissions(&path, fs::Permissions::from_mode(0o660)).unwrap();
        assert!(store.restore(&root).is_err());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        let target = directory.path().join("approval");
        fs::rename(&path, &target).unwrap();
        std::os::unix::fs::symlink(&target, &path).unwrap();
        assert!(store.restore(&root).is_err());
    }
}
