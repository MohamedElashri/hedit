//! Hot exit snapshots. The index is replaced only after every buffer is synced.
use crate::{
    document::{Document, Info, SavedDocument, SnapshotSources},
    Editor, SharedDocument,
};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::Mutex,
};
use tempfile::{Builder, NamedTempFile};

const MANIFEST_LIMIT: u64 = 16 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MarkdownView {
    #[default]
    Source,
    Split,
    Preview,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TabView {
    #[serde(default)]
    pub pinned: bool,
    pub id: u64,
    pub name: String,
    pub page_start: u64,
    pub anchor: usize,
    pub head: usize,
    #[serde(default)]
    pub selections: Vec<crate::advanced::Selection>,
    #[serde(default)]
    pub folds: Vec<crate::advanced::Fold>,
    pub scroll_top: f64,
    pub scroll_left: f64,
    pub language_override: Option<String>,
    #[serde(default)]
    pub indent: Option<String>,
    #[serde(default)]
    pub tab_size: Option<u8>,
    #[serde(default)]
    pub custom_name: Option<String>,
    #[serde(default)]
    pub bookmarks: Vec<Bookmark>,
    #[serde(default)]
    pub markdown_view: MarkdownView,
    #[serde(default)]
    pub notebook_source: bool,
    #[serde(default)]
    pub notebook_cell: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notebook_cell_id: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Bookmark {
    pub offset: u64,
    pub label: String,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionView {
    pub open: Vec<TabView>,
    pub closed: Vec<TabView>,
    pub active: Option<u64>,
    #[serde(default)]
    pub secondary: Option<u64>,
    #[serde(default)]
    pub folder: Option<FolderView>,
    #[serde(default)]
    pub folders: Vec<FolderView>,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct FolderView {
    pub path: String,
    pub visible: bool,
    #[serde(default)]
    pub expanded: Vec<String>,
    #[serde(default)]
    pub collapsed: bool,
}
#[derive(Serialize)]
pub struct RestoredTab {
    pub info: Info,
    pub view: TabView,
}
#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RestoredSession {
    pub open: Vec<RestoredTab>,
    pub closed: Vec<RestoredTab>,
    pub active_index: usize,
    pub secondary_index: Option<usize>,
    pub folder: Option<FolderView>,
    pub folders: Vec<FolderView>,
    pub errors: Vec<String>,
}
#[derive(Clone, Serialize, Deserialize)]
struct SavedTab {
    document: SavedDocument,
    view: TabView,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SavedSession {
    version: u32,
    open: Vec<SavedTab>,
    closed: Vec<SavedTab>,
    active_index: usize,
    #[serde(default)]
    secondary_index: Option<usize>,
    #[serde(default)]
    folder: Option<FolderView>,
    #[serde(default)]
    folders: Vec<FolderView>,
}
#[derive(Default)]
enum LoadState {
    #[default]
    Pending,
    Ready,
    Unavailable(String),
}
#[derive(Default)]
struct StoreState {
    lock: Option<File>,
    loaded: LoadState,
    unrestored_open: Vec<SavedTab>,
    unrestored_closed: Vec<SavedTab>,
    sources: SnapshotSources,
    snapshots: std::collections::HashMap<u64, ((u64, bool), SavedDocument)>,
}
pub struct SessionStore {
    directory: PathBuf,
    state: Mutex<StoreState>,
}
/// Pin the documents referenced by a view before starting a background save.
/// Closing or evicting a tab cannot invalidate an in-flight checkpoint.
pub struct SessionSnapshot {
    view: SessionView,
    documents: std::collections::HashMap<u64, SharedDocument>,
}
impl SessionSnapshot {
    pub fn capture(editor: &Editor, view: SessionView) -> Result<Self, String> {
        let documents: std::collections::HashMap<u64, SharedDocument> = view
            .open
            .iter()
            .chain(&view.closed)
            .map(|tab| Ok((tab.id, editor.get(tab.id)?)))
            .collect::<Result<_, String>>()?;
        if view
            .open
            .iter()
            .chain(&view.closed)
            .any(|tab| editor.is_ephemeral(tab.id))
        {
            return Err("Remote workspace content cannot be saved to local recovery.".into());
        }
        Ok(Self { view, documents })
    }
}
impl Drop for SessionStore {
    fn drop(&mut self) {
        let state = self.state.get_mut().unwrap_or_else(|e| e.into_inner());
        if let Some(lock) = state.lock.take() {
            let _ = lock.unlock();
        }
    }
}
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

// Syncing the files alone does not make directory entries durable on Unix.
pub(crate) fn sync_directory(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    File::open(path).map_err(err)?.sync_all().map_err(err)?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

fn read_manifest(path: &Path) -> Result<SavedSession, String> {
    let file = crate::file_io::open_regular(path).map_err(err)?;
    if file.metadata().map_err(err)?.len() > MANIFEST_LIMIT {
        return Err("The session manifest exceeds 16 MiB.".into());
    }
    let saved: SavedSession =
        serde_json::from_reader(file.take(MANIFEST_LIMIT + 1)).map_err(err)?;
    if ![1, 2].contains(&saved.version) {
        return Err("Unrecognized session format.".into());
    }
    Ok(saved)
}
impl SessionStore {
    pub fn directory(&self) -> &Path {
        &self.directory
    }
    pub fn new(directory: PathBuf) -> Self {
        Self {
            directory,
            state: Mutex::new(StoreState::default()),
        }
    }
    fn acquire(&self, state: &mut StoreState) -> Result<(), String> {
        if state.lock.is_none() {
            let mut builder = fs::DirBuilder::new();
            builder.recursive(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            builder.create(&self.directory).map_err(err)?;
            let lock = OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(self.directory.join("session.lock"))
                .map_err(err)?;
            lock.try_lock()
                .map_err(|e| format!("Session storage is in use by another hedit process: {e}"))?;
            state.lock = Some(lock);
        }
        Ok(())
    }
    // Keep each failed session in its own directory, retaining relative paths.
    // The marker lets startup finish an archive interrupted between renames.
    fn finish_preservation(&self, archive: &Path) -> Result<(), String> {
        let manifest = self.directory.join("session.json");
        if manifest.try_exists().map_err(err)? {
            fs::rename(&manifest, archive.join("session.json")).map_err(err)?;
        }
        let backup = self.directory.join("session.previous.json");
        if backup.try_exists().map_err(err)? {
            fs::rename(&backup, archive.join("session.previous.json")).map_err(err)?;
        }
        for entry in fs::read_dir(&self.directory).map_err(err)? {
            let entry = entry.map_err(err)?;
            if entry.file_name().to_string_lossy().starts_with("buffers-") {
                fs::rename(entry.path(), archive.join(entry.file_name())).map_err(err)?;
            }
        }
        fs::remove_file(archive.join("preserving")).map_err(err)
    }
    fn finish_pending_preservations(&self) -> Result<(), String> {
        for entry in fs::read_dir(&self.directory).map_err(err)? {
            let entry = entry.map_err(err)?;
            if entry
                .file_name()
                .to_string_lossy()
                .starts_with("preserved-")
                && entry.file_type().map_err(err)?.is_dir()
                && entry.path().join("preserving").try_exists().map_err(err)?
            {
                self.finish_preservation(&entry.path())?;
            }
        }
        Ok(())
    }
    fn preserve_previous(&self, reason: String) -> Result<RestoredSession, String> {
        let archive = Builder::new()
            .prefix("preserved-")
            .tempdir_in(&self.directory)
            .map_err(err)?;
        File::create(archive.path().join("preserving"))
            .map_err(err)?
            .sync_all()
            .map_err(err)?;
        let archive = archive.keep();
        self.finish_preservation(&archive).map_err(|error| {
            format!(
                "Could not archive the previous session: {error}. Its data remains in {} and {}.",
                self.directory.display(),
                archive.display()
            )
        })?;
        Ok(RestoredSession {
            errors: vec![format!("{reason} The previous manifest and buffers were preserved in {}. A fresh session has started.", archive.display())],
            ..RestoredSession::default()
        })
    }
    pub fn restore(&self, editor: &Editor) -> Result<RestoredSession, String> {
        let mut state = self.state.lock().map_err(err)?;
        if matches!(state.loaded, LoadState::Ready) {
            return Err("The session has already been restored.".into());
        }
        let result = self.restore_locked(editor, &mut state);
        state.loaded = match &result {
            Ok(_) => LoadState::Ready,
            Err(error) => LoadState::Unavailable(error.clone()),
        };
        result
    }
    fn restore_locked(
        &self,
        editor: &Editor,
        state: &mut StoreState,
    ) -> Result<RestoredSession, String> {
        self.acquire(state)?;
        self.finish_pending_preservations()?;
        let primary = self.directory.join("session.json");
        let backup = self.directory.join("session.previous.json");
        let mut warnings = Vec::new();
        let saved = match read_manifest(&primary) {
            Ok(saved) => saved,
            Err(error) => match read_manifest(&backup) {
                Ok(saved) => {
                    // Keep all generations after a fallback: a newer buffer may
                    // still be recoverable even though its manifest is damaged.
                    let archive = self.directory.join("preserved-manifests");
                    fs::create_dir_all(&archive).map_err(err)?;
                    if primary.try_exists().map_err(err)? {
                        let unique = NamedTempFile::new_in(&archive).map_err(err)?;
                        fs::rename(&primary, unique.path()).map_err(err)?;
                        let _ = unique.keep().map_err(err)?;
                        sync_directory(&archive)?;
                    }
                    sync_directory(&self.directory)?;
                    warnings.push(format!("Latest session unavailable ({error}). Restored the previous checkpoint. All buffer generations were retained for manual recovery in {}.", self.directory.display()));
                    saved
                }
                Err(_)
                    if !primary.try_exists().map_err(err)?
                        && !backup.try_exists().map_err(err)? =>
                {
                    SavedSession {
                        version: 2,
                        open: vec![],
                        closed: vec![],
                        active_index: 0,
                        secondary_index: None,
                        folder: None,
                        folders: vec![],
                    }
                }
                Err(_) => {
                    return self
                        .preserve_previous(format!("Could not restore the session: {error}."))
                }
            },
        };
        let mut restored = RestoredSession {
            folder: saved.folder,
            folders: saved.folders,
            errors: warnings,
            ..RestoredSession::default()
        };
        for (closed, entries) in [(false, saved.open), (true, saved.closed)] {
            for (index, mut entry) in entries.into_iter().enumerate() {
                let id = editor.id();
                let recovered =
                    Document::recover(id, &entry.document, &self.directory).or_else(|error| {
                        // Undo data is optional: a damaged history file must
                        // not hide a note whose current text is still intact.
                        let Some(content) = entry.document.without_history() else {
                            return Err(error);
                        };
                        let doc = Document::recover(id, &content, &self.directory)?;
                        restored.errors.push(format!(
                            "Recovered {} without undo history: {error}",
                            entry.view.name
                        ));
                        entry.document = content;
                        Ok(doc)
                    });
                match recovered {
                    Ok(doc) => {
                        let info = doc.info();
                        if entry.document.buffer.is_some() || entry.document.pieces.is_some() {
                            state.sources.register_recovery(&doc, &entry.document);
                            state.snapshots.insert(
                                info.id,
                                ((info.revision, info.dirty), entry.document.clone()),
                            );
                        }
                        entry.view.id = info.id;
                        editor.insert(doc)?;
                        if closed {
                            restored.closed.push(RestoredTab {
                                info,
                                view: entry.view,
                            });
                        } else {
                            if index == saved.active_index {
                                restored.active_index = restored.open.len();
                            }
                            if Some(index) == saved.secondary_index {
                                restored.secondary_index = Some(restored.open.len());
                            }
                            restored.open.push(RestoredTab {
                                info,
                                view: entry.view,
                            });
                        }
                    }
                    // Clean files may have been moved or deleted between sessions.
                    // Drop stale entries, but preserve failures involving recovery data.
                    Err(_) if entry.document.missing_source_file() => {}
                    Err(error) => {
                        restored
                            .errors
                            .push(format!("Could not restore {}: {error}", entry.view.name));
                        if closed {
                            state.unrestored_closed.push(entry);
                        } else {
                            state.unrestored_open.push(entry);
                        }
                    }
                }
            }
        }
        Ok(restored)
    }
    pub fn save(&self, editor: &Editor, view: SessionView) -> Result<(), String> {
        self.save_snapshot(SessionSnapshot::capture(editor, view)?)
    }
    pub fn save_snapshot(&self, snapshot: SessionSnapshot) -> Result<(), String> {
        let SessionSnapshot {
            view,
            documents: pinned,
        } = snapshot;
        let mut ids = std::collections::HashSet::new();
        if !view
            .open
            .iter()
            .chain(&view.closed)
            .all(|tab| ids.insert(tab.id))
        {
            return Err(
                "The session contains duplicate tabs. Its previous snapshot has been preserved."
                    .into(),
            );
        }
        let mut state = self.state.lock().map_err(err)?;
        self.acquire(&mut state)?;
        match &state.loaded {
            LoadState::Ready => (),
            LoadState::Unavailable(error) => {
                return Err(format!("Session storage is unavailable: {error}"))
            }
            LoadState::Pending => return Err("The previous session has not been restored.".into()),
        }
        let stage = Builder::new()
            .prefix("buffers-")
            .tempdir_in(&self.directory)
            .map_err(err)?;
        let relative = Path::new(
            stage
                .path()
                .file_name()
                .ok_or("Invalid buffer directory.")?,
        );
        let active_index = view
            .open
            .iter()
            .position(|tab| Some(tab.id) == view.active)
            .unwrap_or(0);
        let secondary_index = view
            .open
            .iter()
            .position(|tab| Some(tab.id) == view.secondary);
        let mut saved = SavedSession {
            version: 2,
            open: vec![],
            closed: vec![],
            active_index,
            secondary_index,
            folder: view.folder,
            folders: view.folders,
        };
        let mut sources = state.sources.clone();
        let mut snapshots = std::collections::HashMap::new();
        let mut failures = Vec::new();
        let mut documents = Vec::new();
        for (closed, entries) in [(false, view.open), (true, view.closed)] {
            for tab in entries {
                let shared = pinned
                    .get(&tab.id)
                    .cloned()
                    .ok_or("The checkpoint is missing a document.")?;
                // Capture immutable pieces briefly; disk streaming must not block editing.
                let doc = shared.lock().map_err(err)?.clone();
                let result = (|| {
                    let key = doc.checkpoint_key()?;
                    let document = match state.snapshots.get(&tab.id) {
                        Some((prior_key, saved)) if *prior_key == key => saved.clone(),
                        _ => doc.snapshot(stage.path(), relative, &mut sources)?,
                    };
                    Ok::<_, String>((key, document))
                })();
                let (key, document) = match result {
                    Ok(snapshot) => snapshot,
                    Err(error) => {
                        let Some(previous) = state.snapshots.get(&tab.id) else {
                            return Err(format!("Could not preserve {}: {error}", tab.name));
                        };
                        failures.push(format!("{}: {error} Its last successful checkpoint was retained; newer edits are not saved.", tab.name));
                        previous.clone()
                    }
                };
                documents.push(shared);
                snapshots.insert(tab.id, (key, document.clone()));
                let entry = SavedTab {
                    document,
                    view: tab,
                };
                if closed {
                    saved.closed.push(entry);
                } else {
                    saved.open.push(entry);
                }
            }
        }
        // Failed restores retain their original references rather than losing data
        // when a later session is saved successfully.
        saved.open.extend(state.unrestored_open.iter().cloned());
        saved.closed.extend(state.unrestored_closed.iter().cloned());
        let mut index = NamedTempFile::new_in(&self.directory).map_err(err)?;
        serde_json::to_writer(&mut index, &saved).map_err(err)?;
        index.flush().map_err(err)?;
        if index.as_file().metadata().map_err(err)?.len() > MANIFEST_LIMIT {
            return Err("The session manifest exceeds 16 MiB. The previous checkpoint was retained; save buffers to files and reduce open/closed history.".into());
        }
        index.as_file().sync_all().map_err(err)?;
        sync_directory(stage.path())?;
        let _kept = stage.keep();
        // Preserve a complete previous manifest before replacing the current one.
        // Its buffer generations participate in reclamation below.
        let previous = read_manifest(&self.directory.join("session.json")).ok();
        if let Some(previous) = &previous {
            let mut backup = NamedTempFile::new_in(&self.directory).map_err(err)?;
            serde_json::to_writer(&mut backup, previous).map_err(err)?;
            backup.flush().map_err(err)?;
            backup.as_file().sync_all().map_err(err)?;
            backup
                .persist(self.directory.join("session.previous.json"))
                .map_err(err)?;
        }
        sync_directory(&self.directory)?;
        index
            .persist(self.directory.join("session.json"))
            .map_err(err)?;
        sync_directory(&self.directory)?;
        state.snapshots = snapshots;
        let paths = saved
            .open
            .iter()
            .chain(&saved.closed)
            .flat_map(|tab| tab.document.buffers().cloned())
            .collect();
        sources.retain(&paths);
        for shared in documents {
            match shared.lock() {
                Ok(mut doc) => {
                    if let Err(error) = sources.protect(&mut doc, &self.directory) {
                        failures.push(format!(
                            "Could not attach the completed recovery copy: {error}"
                        ));
                    }
                }
                Err(error) => failures.push(err(error)),
            }
        }
        state.sources = sources;
        let result = if failures.is_empty() {
            Ok(())
        } else {
            Err(format!(
                "Available recovery data was preserved, but some buffers need attention: {}",
                failures.join("\n")
            ))
        };
        // Only reclaim generations absent from the newly committed manifest.
        let keep: std::collections::HashSet<_> = saved
            .open
            .iter()
            .chain(&saved.closed)
            .chain(previous.iter().flat_map(|p| p.open.iter().chain(&p.closed)))
            .chain(
                read_manifest(&self.directory.join("session.previous.json"))
                    .ok()
                    .iter()
                    .flat_map(|p| p.open.iter().chain(&p.closed)),
            )
            .flat_map(|tab| tab.document.buffers())
            .filter_map(|path| path.components().next())
            .map(|c| c.as_os_str().to_os_string())
            .collect();
        if !state.unrestored_open.is_empty()
            || !state.unrestored_closed.is_empty()
            || self.directory.join("preserved-manifests").exists()
        {
            return result;
        }
        if let Ok(entries) = fs::read_dir(&self.directory) {
            for entry in entries.flatten() {
                if entry.file_name().to_string_lossy().starts_with("buffers-")
                    && !keep.contains(&entry.file_name())
                    && entry.file_type().is_ok_and(|kind| kind.is_dir())
                {
                    let _ = fs::remove_dir_all(entry.path());
                }
            }
        }
        result
    }
}
