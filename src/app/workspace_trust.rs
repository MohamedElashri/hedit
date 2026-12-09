//! In-memory workspace grants. A worker snapshot can retain proof of its
//! original grant, but removing or replacing it revokes that copy too.
use hedit_broker::workspace::LocalDirectory;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};

pub(super) struct Grant<T> {
    root: LocalDirectory,
    proof: T,
    revoked: AtomicBool,
}

impl<T> Grant<T> {
    pub(super) fn new(root: LocalDirectory, proof: T) -> Self {
        Self {
            root,
            proof,
            revoked: AtomicBool::new(false),
        }
    }

    pub(super) fn active(&self) -> bool {
        !self.revoked.load(Ordering::Acquire)
    }

    pub(super) fn check(&self, verify: impl FnOnce(&LocalDirectory, &T) -> bool) -> bool {
        if self.active() && (!self.root.is_current() || !verify(&self.root, &self.proof)) {
            self.revoke();
        }
        self.active()
    }

    fn revoke(&self) {
        self.revoked.store(true, Ordering::Release);
    }
}

pub(super) struct Grants<T>(Arc<BTreeMap<PathBuf, Arc<Grant<T>>>>);

impl<T> Clone for Grants<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<T> Default for Grants<T> {
    fn default() -> Self {
        Self(Arc::default())
    }
}

impl<T> Grants<T> {
    pub(super) fn insert(&mut self, root: PathBuf, grant: Grant<T>) {
        if let Some(previous) = Arc::make_mut(&mut self.0).insert(root, Arc::new(grant)) {
            previous.revoke();
        }
    }

    pub(super) fn get(&self, root: &Path) -> Option<Arc<Grant<T>>> {
        self.0.get(root).filter(|grant| grant.active()).cloned()
    }

    pub(super) fn retain(&mut self, mut retain: impl FnMut(&Path) -> bool) {
        Arc::make_mut(&mut self.0).retain(|root, grant| {
            if retain(root) {
                return true;
            }
            grant.revoke();
            false
        });
    }
}
