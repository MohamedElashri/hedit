pub mod activation;
pub mod bidi;
pub mod brand;
#[cfg(test)]
mod checkpoint_test;
pub mod cli;
pub mod completion;
pub mod counterpart;
pub mod debugger;
pub mod editing;
pub mod file_reference;
pub mod fonts;
pub mod icons;
pub mod intelligence;
pub mod ipc;
pub mod markup;
pub mod plugin_options;
mod process_output;
pub mod projects;
pub mod session;
pub mod settings;
pub mod spelling;
pub mod syntax;
#[cfg(feature = "terminal")]
pub mod terminal;
pub mod text_commands;
pub mod theme;
pub mod ui_style;
pub mod update;
pub mod windows;
pub mod workspace;

use hedit_core::file_io;
pub use hedit_core::{
    build, document, folder, git, language_server, lifetime, notebook, search, text_encoding,
};

use document::Document;
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
};

pub type SharedDocument = Arc<Mutex<Document>>;

#[derive(Default)]
pub struct Editor {
    documents: Mutex<HashMap<u64, DocumentEntry>>,
    next_id: AtomicU64,
    membership: Mutex<Membership>,
    document_lifetimes: Mutex<HashMap<u64, hedit_core::lifetime::Lifetime>>,
}

struct DocumentEntry {
    shared: SharedDocument,
    ephemeral: bool,
}

#[derive(Default)]
struct Membership {
    generation: u64,
    commit: Option<(u128, Vec<u64>)>,
    followed: std::collections::BTreeSet<u64>,
}
impl Editor {
    pub fn id(&self) -> u64 {
        self.next_id.fetch_add(1, Ordering::Relaxed) + 1
    }
    pub fn get(&self, id: u64) -> Result<SharedDocument, String> {
        self.documents
            .lock()
            .map_err(|e| e.to_string())?
            .get(&id)
            .map(|entry| entry.shared.clone())
            .ok_or_else(|| "The document is no longer open.".into())
    }
    pub fn is_ephemeral(&self, id: u64) -> bool {
        self.documents
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&id)
            .is_some_and(|entry| entry.ephemeral)
    }
    pub(crate) fn get_local_checkpoint_document(&self, id: u64) -> Result<SharedDocument, String> {
        let documents = self.documents.lock().map_err(|e| e.to_string())?;
        let entry = documents
            .get(&id)
            .ok_or("The document is no longer open.")?;
        if entry.ephemeral {
            return Err("Remote workspace content cannot be saved to local recovery.".into());
        }
        Ok(entry.shared.clone())
    }
    pub fn insert(&self, doc: Document) -> Result<(), String> {
        let mut membership = self.membership.lock().map_err(|e| e.to_string())?;
        Self::membership_writable(&membership)?;
        self.document_lifetimes
            .lock()
            .map_err(|e| e.to_string())?
            .insert(doc.id, Default::default());
        let id = doc.id;
        let entry = DocumentEntry {
            ephemeral: doc.is_ephemeral(),
            shared: Arc::new(Mutex::new(doc)),
        };
        self.documents
            .lock()
            .map_err(|e| e.to_string())?
            .insert(id, entry);
        membership.followed.remove(&id);
        membership.generation = membership.generation.wrapping_add(1);
        Ok(())
    }
    pub fn remove(&self, id: u64) -> Result<(), String> {
        let mut membership = self.membership.lock().map_err(|e| e.to_string())?;
        Self::membership_writable(&membership)?;
        self.document_lifetimes
            .lock()
            .map_err(|e| e.to_string())?
            .remove(&id);
        self.documents
            .lock()
            .map_err(|e| e.to_string())?
            .remove(&id);
        membership.followed.remove(&id);
        membership.generation = membership.generation.wrapping_add(1);
        Ok(())
    }
    pub fn document_lifetime(&self, id: u64) -> Result<hedit_core::lifetime::Lease, String> {
        self.document_lifetimes
            .lock()
            .map_err(|e| e.to_string())?
            .get(&id)
            .map(|lifetime| lifetime.lease())
            .filter(|lease| lease.current())
            .ok_or_else(|| "The document scope is no longer open.".into())
    }
    pub fn close_document_lifetime(&self, id: u64) -> Result<(), String> {
        if let Some(lifetime) = self
            .document_lifetimes
            .lock()
            .map_err(|e| e.to_string())?
            .get(&id)
        {
            lifetime.close();
        }
        Ok(())
    }
    pub fn open_document_lifetime(&self, id: u64) -> Result<(), String> {
        let mut lifetimes = self.document_lifetimes.lock().map_err(|e| e.to_string())?;
        let lifetime = lifetimes
            .get_mut(&id)
            .ok_or("The document is no longer open.")?;
        if !lifetime.lease().current() {
            *lifetime = Default::default();
        }
        Ok(())
    }
    fn membership_writable(membership: &Membership) -> Result<(), String> {
        if membership.commit.is_some() {
            Err("Buffer membership is awaiting a workspace commit.".into())
        } else {
            Ok(())
        }
    }
    pub fn set_followed(&self, id: u64, followed: bool) -> Result<(), String> {
        let mut membership = self
            .membership
            .try_lock()
            .map_err(|_| "Buffer membership is busy.")?;
        if membership
            .commit
            .as_ref()
            .is_some_and(|(_, ids)| ids.contains(&id))
        {
            return Err("This buffer is awaiting a workspace commit.".into());
        }
        if followed {
            membership.followed.insert(id);
        } else {
            membership.followed.remove(&id);
        }
        Ok(())
    }
    pub fn check_membership_writable(&self) -> Result<(), String> {
        Self::membership_writable(
            &*self
                .membership
                .try_lock()
                .map_err(|_| "Buffer membership is busy.")?,
        )
    }
    /// Use from a background worker that holds no document locks.
    pub fn check_membership_writable_blocking(&self) -> Result<(), String> {
        let membership = self.membership.lock().map_err(|e| e.to_string())?;
        Self::membership_writable(&membership)
    }
    /// Rendering never blocks on document I/O or commit setup. A briefly busy
    /// membership lock disables editing for that frame.
    pub fn workspace_document_frozen(&self, id: u64) -> bool {
        self.membership.try_lock().map_or(true, |membership| {
            membership
                .commit
                .as_ref()
                .is_some_and(|(_, ids)| ids.contains(&id))
        })
    }
    pub fn workspace_commit_pending(&self) -> bool {
        self.membership
            .try_lock()
            .map_or(true, |membership| membership.commit.is_some())
    }
    pub fn document_set(&self) -> Result<(u64, Vec<SharedDocument>), String> {
        let membership = self.membership.lock().map_err(|e| e.to_string())?;
        Self::membership_writable(&membership)?;
        let documents = self
            .documents
            .lock()
            .map_err(|e| e.to_string())?
            .values()
            .map(|entry| entry.shared.clone())
            .collect();
        Ok((membership.generation, documents))
    }
    /// Call only on the commit I/O thread. Structural changes cannot introduce
    /// a new alias after the host inspects every open or shelved document.
    pub fn freeze_workspace(
        self: &Arc<Self>,
        generation: u64,
        lease: u128,
        expected: &[(u64, u64)],
    ) -> Result<WorkspaceFreeze, String> {
        let mut membership = self.membership.lock().map_err(|e| e.to_string())?;
        Self::membership_writable(&membership)?;
        if membership.generation != generation {
            return Err("The open buffer set changed. Review the workspace edit again.".into());
        }
        if expected
            .iter()
            .any(|(id, _)| membership.followed.contains(id))
        {
            return Err("Stop following affected files before workspace editing.".into());
        }
        let documents = expected
            .iter()
            .map(|(id, revision)| Ok((self.get(*id)?, *revision)))
            .collect::<Result<Vec<_>, String>>()?;
        let mut frozen: Vec<SharedDocument> = Vec::new();
        for (document, revision) in documents {
            let result = document
                .lock()
                .map_err(|e| e.to_string())
                .and_then(|mut document| document.freeze_workspace(revision, lease));
            if let Err(error) = result {
                for document in &frozen {
                    document
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .thaw_workspace(lease);
                }
                return Err(error);
            }
            frozen.push(document);
        }
        membership.commit = Some((lease, expected.iter().map(|(id, _)| *id).collect()));
        Ok(WorkspaceFreeze {
            editor: self.clone(),
            lease,
            documents: frozen,
        })
    }
}
/// Owned and dropped on the commit I/O thread, including errors and cancellation.
pub struct WorkspaceFreeze {
    editor: Arc<Editor>,
    lease: u128,
    documents: Vec<SharedDocument>,
}
impl Drop for WorkspaceFreeze {
    fn drop(&mut self) {
        let mut membership = self
            .editor
            .membership
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        for document in &self.documents {
            document
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .thaw_workspace(self.lease);
        }
        if membership
            .commit
            .as_ref()
            .is_some_and(|(lease, _)| *lease == self.lease)
        {
            membership.commit = None;
        }
    }
}
pub mod advanced;

pub mod remote;

#[cfg(test)]
mod document_membership_tests {
    use super::*;

    #[test]
    fn background_membership_check_waits_for_the_lock_and_respects_commit_freeze() {
        use std::{sync::mpsc, thread, time::Duration};

        let editor = Editor::default();
        thread::scope(|scope| {
            let mut membership = editor.membership.lock().unwrap();
            let (started_tx, started) = mpsc::sync_channel(0);
            let (result_tx, result) = mpsc::channel();
            let editor = &editor;
            scope.spawn(move || {
                started_tx.send(()).unwrap();
                result_tx
                    .send(editor.check_membership_writable_blocking())
                    .unwrap();
            });
            started.recv().unwrap();
            assert_eq!(
                result.recv_timeout(Duration::from_millis(50)),
                Err(mpsc::RecvTimeoutError::Timeout)
            );
            membership.commit = Some((1, Vec::new()));
            drop(membership);
            assert_eq!(
                result.recv_timeout(Duration::from_secs(2)).unwrap(),
                Err("Buffer membership is awaiting a workspace commit.".into())
            );
        });
        editor.membership.lock().unwrap().commit = None;
        editor.check_membership_writable_blocking().unwrap();
    }

    #[test]
    fn replacing_a_closed_document_drops_its_remote_and_follow_state() {
        let editor = Arc::new(Editor::default());
        let id = editor.id();
        let remote = Document::remote_memory(
            id,
            "hedit-ssh:project/file.txt".into(),
            String::new(),
            0,
            false,
            "utf-8".into(),
            false,
        )
        .unwrap();
        editor.insert(remote).unwrap();
        editor.set_followed(id, true).unwrap();
        assert!(editor.is_ephemeral(id));
        assert!(editor.get_local_checkpoint_document(id).is_err());
        editor.remove(id).unwrap();
        assert!(!editor.is_ephemeral(id));

        editor.insert(Document::empty(id)).unwrap();
        let document = editor.get_local_checkpoint_document(id).unwrap();
        let revision = document.lock().unwrap().info().revision;
        let (generation, _) = editor.document_set().unwrap();
        let _freeze = editor
            .freeze_workspace(generation, 1, &[(id, revision)])
            .unwrap();
    }
}
