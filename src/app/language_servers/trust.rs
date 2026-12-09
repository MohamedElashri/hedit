use crate::app::workspace_trust::{Grant, GrantRequest, Grants};
use eframe::egui;
use hedit::language_server::{ExecutionLease, WorkspaceLease};
use hedit_broker::workspace::LocalDirectory;
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Scope {
    Attached,
    Loose,
}

#[derive(Clone, Default)]
pub(super) struct LocalTrust(Arc<Mutex<Grants<Scope>>>);

impl LocalTrust {
    pub(super) fn permits(&self, root: &Path) -> bool {
        self.0.lock().is_ok_and(|grants| grants.get(root).is_some())
    }

    pub(super) fn insert(&self, root: PathBuf, grant: Grant<Scope>) {
        if let Ok(mut grants) = self.0.lock() {
            grants.insert(root, grant);
        }
    }

    pub(super) fn retain(&self, keep: impl FnMut(&Path, &Scope) -> bool) {
        if let Ok(mut grants) = self.0.lock() {
            grants.retain(keep);
        }
    }

    pub(super) fn lease(&self, root: &Path) -> Option<WorkspaceLease> {
        let grant = self.0.lock().ok()?.get(root)?;
        Some(Arc::new(move |project| {
            let project = LocalDirectory::open(project).ok()?;
            if !project.canonical().starts_with(grant.canonical()) || !grant.check(|_, _| true) {
                return None;
            }
            let grant = grant.clone();
            Some(
                Arc::new(move || grant.check(|_, _| true) && project.is_current())
                    as ExecutionLease,
            )
        }))
    }

    pub(super) fn request(root: PathBuf, scope: Scope, ctx: &egui::Context) -> GrantRequest<Scope> {
        GrantRequest::start(root, ctx, move |root| {
            LocalDirectory::open(root)
                .map(|directory| Grant::new(directory, scope))
                .map_err(|error| error.to_string())
        })
    }

    #[cfg(test)]
    pub(super) fn grant(&self, root: &Path, scope: Scope) {
        self.insert(
            root.to_owned(),
            Grant::new(LocalDirectory::open(root).unwrap(), scope),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_queued_scope_cannot_inherit_a_later_grant() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        let trust = LocalTrust::default();
        trust.grant(&root, Scope::Loose);
        let pending = trust.lease(&root).unwrap();
        let running = pending(&root).unwrap();
        assert!(running());

        trust.retain(|_, _| false);
        trust.grant(&root, Scope::Loose);
        assert!(!running());
        assert!(pending(&root).is_none());
        assert!(trust.lease(&root).unwrap()(&root).is_some());
    }
}
