//! UI-independent buffer ownership and session views.
use crate::{
    document::{Document, Page},
    session::{Bookmark, FolderView, SessionStore, SessionView, TabView},
    syntax::Language,
    Editor,
};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::Arc,
};

pub struct Change {
    pub revision: u64,
    pub start: usize,
    pub end: usize,
    pub added: usize,
}
pub struct Buffer {
    pub page: Page,
    pub view: TabView,
    // Zero means this buffer is the only one using the fallback title.
    untitled_number: Option<usize>,
    pub external: bool,
    pub follow: bool,
    pub restore_cursor: bool,
    pub reveal_cursor: bool,
    pub changes: std::collections::VecDeque<Change>,
    pub cursor_undo: Vec<Vec<crate::advanced::Selection>>,
    pub cursor_redo: Vec<Vec<crate::advanced::Selection>>,
    pub pending_selection: Option<Vec<crate::advanced::Selection>>,
    pub format_indent: Option<&'static str>,
    pub format_tab_size: Option<u8>,
}

fn tab_view(id: u64, page_start: u64, name: String) -> TabView {
    TabView {
        pinned: false,
        id,
        name,
        page_start,
        anchor: 0,
        head: 0,
        selections: vec![],
        folds: vec![],
        scroll_top: 0.0,
        scroll_left: 0.0,
        language_override: None,
        indent: None,
        tab_size: Some(4),
        indent_overridden: false,
        tab_size_overridden: false,
        custom_name: None,
        bookmarks: vec![],
        markdown_view: Default::default(),
        notebook_source: false,
        notebook_cell: 0,
        notebook_cell_id: None,
    }
}

impl Buffer {
    pub fn language_override(&self) -> Option<Language> {
        self.view
            .language_override
            .as_deref()
            .and_then(Language::from_id)
    }
    pub fn language(&self) -> Language {
        self.language_override()
            .unwrap_or_else(|| Language::detect(&self.page.info.name))
    }
    /// Syntax is view metadata: it never edits text or creates an undo step.
    pub fn set_language(&mut self, language: Option<Language>) -> bool {
        self.set_language_id(language.map(Language::id))
    }

    pub fn set_language_id(&mut self, id: Option<&str>) -> bool {
        if self.view.language_override.as_deref() == id {
            return false;
        }
        self.view.language_override = id.map(str::to_owned);
        true
    }
    pub fn new(page: Page, view: Option<TabView>) -> Self {
        let detect = view.is_none() && page.info.path.is_some();
        let mut view = view.unwrap_or_else(|| tab_view(page.info.id, page.start, String::new()));
        view.tab_size = Some(view.tab_size.unwrap_or(4).clamp(1, 8));
        if detect {
            let (tabs, width) = crate::advanced::detect_indentation(&page.text);
            view.tab_size = Some(width);
            view.indent = Some(if tabs { "tabs" } else { "spaces" }.into());
        }
        let mut buffer = Self {
            changes: std::collections::VecDeque::new(),
            cursor_undo: vec![],
            cursor_redo: vec![],
            pending_selection: None,
            format_indent: None,
            format_tab_size: None,
            page,
            view,
            untitled_number: None,
            external: false,
            follow: false,
            restore_cursor: true,
            reveal_cursor: false,
        };
        if !buffer.source_pending() {
            Self::clamp_selections(&mut buffer.view, &buffer.page);
        }
        buffer.refresh_name();
        buffer
    }

    pub fn source_pending(&self) -> bool {
        self.page.end == 0 && self.page.info.size > 0
    }

    fn clamp_selections(view: &mut TabView, page: &Page) {
        view.selections = crate::advanced::normalize(&view.selections, page.text.chars().count());
        view.selections
            .truncate(crate::advanced::MAX_SELECTIONS - 1);
    }

    /// Install text for a restored view. Saving or renaming can change the
    /// tab's metadata while its content revision stays the same.
    pub fn install_loaded_source(&mut self, mut page: Page) {
        page.info.path.clone_from(&self.page.info.path);
        page.info.name.clone_from(&self.page.info.name);
        page.info.dirty = self.page.info.dirty;
        if page.start != self.view.page_start {
            self.set_page(page);
            return;
        }
        let length = page
            .text
            .chars()
            .take(self.view.anchor.max(self.view.head))
            .count();
        self.view.anchor = self.view.anchor.min(length);
        self.view.head = self.view.head.min(length);
        Self::clamp_selections(&mut self.view, &page);
        self.page = page;
        self.refresh_name();
        self.restore_cursor = true;
    }

    pub fn set_page(&mut self, page: Page) {
        if !page.info.paged
            && !self.page.info.paged
            && page.start == self.page.start
            && page.text != self.page.text
        {
            let (start, end, inserted) = splice(&self.page.text, &page.text);
            self.changes.push_back(Change {
                revision: self.page.info.revision,
                start: self.page.text[..start].chars().count(),
                end: self.page.text[..end].chars().count(),
                added: inserted.chars().count(),
            });
            if self.changes.len() > 256 {
                self.changes.pop_front();
            }
        } else if page.start != self.page.start {
            self.changes.clear();
        }
        self.view.selections.clear();
        self.view.folds.clear();
        self.view.page_start = page.start;
        self.page = page;
        self.refresh_name();
        self.restore_cursor = true;
    }
    pub fn refresh_name(&mut self) {
        let name = if self.page.info.path.is_none() {
            self.view
                .custom_name
                .clone()
                .or_else(|| draft_name(&self.page.text))
        } else {
            Some(self.page.info.name.clone())
        };
        if let Some(name) = name {
            self.view.name = name;
            self.untitled_number = None;
        } else if self.untitled_number.is_none() {
            self.set_untitled_number(0);
        }
    }
    fn set_untitled_number(&mut self, number: usize) {
        if self.untitled_number != Some(number) {
            self.untitled_number = Some(number);
            self.view.name = if number == 0 {
                "Untitled".into()
            } else {
                format!("Untitled {number}")
            };
        }
    }
    pub fn remap_bookmarks(&mut self, edit: crate::document::HistorySplice) {
        let end = edit.start.saturating_add(edit.removed);
        for bookmark in &mut self.view.bookmarks {
            if bookmark.offset >= end {
                bookmark.offset = bookmark
                    .offset
                    .saturating_sub(edit.removed)
                    .saturating_add(edit.inserted);
            } else if bookmark.offset > edit.start {
                bookmark.offset = edit.start;
            }
        }
        self.view.bookmarks.sort_by_key(|b| b.offset);
        self.view.bookmarks.dedup_by_key(|b| b.offset);
    }

    pub fn bookmark_on_page(&self, offset: u64) -> Option<usize> {
        let end = self.page.start + self.page.text.len() as u64;
        let visible = offset < end || (offset == end && end == self.page.info.size);
        visible.then_some(())?;
        usize::try_from(offset.checked_sub(self.page.start)?).ok()
    }

    pub fn cursor_offset(&self) -> u64 {
        self.page.start
            + self
                .page
                .text
                .chars()
                .take(self.view.head)
                .map(char::len_utf8)
                .sum::<usize>() as u64
    }
}
pub struct Workspace {
    pub remote: Option<Arc<crate::remote::Connection>>,
    pub editor: Arc<Editor>,
    pub store: Arc<SessionStore>,
    pub open: Vec<Buffer>,
    /// Host-owned SSH tabs and exceptional unreadable local pages only.
    pub closed: Vec<TabView>,
    pub recently_closed: Vec<PathBuf>,
    pub restored_layout: crate::session::RestoredLayout,
    pub active: usize,
    pub folders: Vec<FolderView>,
}
impl Workspace {
    /// Find the most specific attached folder that contains a path.
    pub fn containing_root(&self, path: &Path) -> Option<&Path> {
        self.folders
            .iter()
            .map(|folder| Path::new(&folder.path))
            .filter(|root| path.starts_with(root))
            .max_by_key(|root| root.components().count())
    }

    pub fn connect_remote(
        directory: PathBuf,
        config: crate::remote::Config,
    ) -> Result<(Self, Vec<String>), String> {
        let remote = crate::remote::Connection::connect(config)?;
        let editor = Arc::new(Editor::default());
        let store = Arc::new(SessionStore::new(directory));
        let mut workspace = Self {
            remote: Some(remote.clone()),
            editor,
            store,
            open: vec![],
            closed: vec![],
            recently_closed: vec![],
            restored_layout: Default::default(),
            active: 0,
            folders: vec![FolderView {
                path: remote.root().to_string_lossy().into_owned(),
                visible: true,
                expanded: vec![],
                collapsed: false,
            }],
        };
        let (items, value) = remote.manifest()?;
        let saved_folders = value.get("folders").is_some() || value.get("folder").is_some();
        let mut errors = Vec::new();
        let saved = if value.is_null() {
            None
        } else {
            match serde_json::from_value::<SessionView>(value) {
                Ok(view) => Some(view),
                Err(_) => {
                    errors.push("The SSH workspace layout could not be restored. Host files and drafts are still available.".into());
                    None
                }
            }
        };
        let mut remaining: std::collections::BTreeMap<_, _> = items
            .into_iter()
            .map(|info| (info.document, info))
            .collect();
        let mut open = Vec::new();
        let mut shelved = Vec::new();
        let had_layout = saved.is_some();
        let active = saved.as_ref().and_then(|view| view.active);

        if let Some(saved) = saved {
            if saved_folders {
                if let Some(folders) = restore_remote_folders(&remote, saved.folder, saved.folders)
                {
                    workspace.folders = folders;
                }
            }
            for mut view in saved.open {
                if let Some(info) = remaining.remove(&view.id) {
                    view.markdown_view = Default::default();
                    open.push((info, Some(view)));
                }
            }
            for mut view in saved.closed {
                if let Some(info) = remaining.remove(&view.id) {
                    view.markdown_view = Default::default();
                    shelved.push((info, Some(view)));
                }
            }
        }
        // Unlisted drafts must remain visible after a crash. A cancelled
        // open may leave a clean host baseline that belongs on the shelf.
        for (_, info) in remaining {
            if had_layout && !info.dirty && info.path.first() != Some(&0) {
                shelved.push((info, None));
            } else {
                open.push((info, None));
            }
        }
        let preferred = open
            .iter()
            .position(|(info, _)| Some(info.document) == active)
            .unwrap_or(0);
        let mut work: Vec<_> = open.into_iter().enumerate().collect();
        if !work.is_empty() {
            work.swap(0, preferred);
        }
        let mut restored = Vec::new();
        for (index, (info, mut view)) in work {
            let id = workspace.editor.id();
            let offset = view.as_ref().map_or(0, |view| view.page_start);
            match remote.recover(id, info.clone()).and_then(|mut document| {
                let page = match document.unloaded_page() {
                    Some(page) => page,
                    _ => document.page(offset)?,
                };
                Ok((document, page))
            }) {
                Ok((document, page)) => {
                    workspace.editor.insert(document)?;
                    if let Some(view) = &mut view {
                        view.id = id;
                    }
                    restored.push((index, Buffer::new(page, view)));
                }
                Err(error) => {
                    let path = remote.uri(&info.path);
                    errors.push(format!(
                        "{}: {error} Retained on the SSH shelf.",
                        path.display()
                    ));
                    shelved.push((info, view));
                }
            }
        }
        restored.sort_unstable_by_key(|(index, _)| *index);
        workspace.active = restored
            .iter()
            .position(|(index, _)| *index == preferred)
            .unwrap_or(0);
        workspace.open = restored.into_iter().map(|(_, buffer)| buffer).collect();
        for (info, view) in shelved {
            let id = workspace.editor.id();
            let document = remote.shelved(id, info)?;
            let info = document.info();
            let mut view = view.unwrap_or_else(|| {
                tab_view(
                    id,
                    0,
                    info.path.map_or_else(|| "Untitled".into(), |_| info.name),
                )
            });
            view.id = id;
            workspace.editor.insert(document)?;
            workspace.editor.close_document_lifetime(id)?;
            workspace.closed.push(view);
        }
        workspace.refresh_untitled_names();
        if workspace.open.is_empty() {
            let mut document = remote.scratch(workspace.editor.id())?;
            let page = document.page(0)?;
            workspace.add(document, page)?;
        }
        Ok((workspace, errors))
    }
    pub fn restore(directory: PathBuf) -> Result<(Self, Vec<String>), String> {
        let editor = Arc::new(Editor::default());
        let store = Arc::new(SessionStore::new(directory));
        let restored = store.restore(&editor)?;
        let mut errors = restored.errors;
        let mut open = Vec::new();
        let mut failed = Vec::new();
        let mut active = 0;
        for (index, tab) in restored.open.into_iter().enumerate() {
            match editor
                .get(tab.info.id)?
                .lock()
                .map_err(|e| e.to_string())?
                .page(tab.view.page_start)
            {
                Ok(page) => {
                    if index == restored.active_index {
                        active = open.len();
                    }
                    open.push(Buffer::new(page, Some(tab.view)));
                }
                Err(e) => {
                    errors.push(format!("{}: {e}. Retained in closed files.", tab.view.name));
                    failed.push(tab.view);
                }
            }
        }
        let mut layout = restored.layout;
        // A fallback or incomplete restore must never replace a potentially
        // newer private project snapshot with just the surviving tabs.
        if !errors.is_empty() && layout.project_path.take().is_some() {
            errors.push("Restored tabs opened outside the project. Reopen the project to recover its private drafts.".into());
        }
        let closed = failed;
        for view in &closed {
            editor.close_document_lifetime(view.id)?;
        }
        let mut workspace = Self {
            remote: None,
            editor,
            store,
            open,
            closed,
            recently_closed: restored.recently_closed,
            restored_layout: layout,
            active,
            folders: if restored.folders.is_empty() {
                restored.folder.into_iter().collect()
            } else {
                restored.folders
            },
        };
        if workspace.open.is_empty() {
            workspace.new_buffer()?;
        } else {
            workspace.refresh_untitled_names();
        }
        Ok((workspace, errors))
    }
    pub fn add(&mut self, document: Document, page: Page) -> Result<(), String> {
        self.editor.insert(document)?;
        if let Some(path) = &page.info.path {
            self.recently_closed.retain(|p| p != Path::new(path));
        }
        self.open.push(Buffer::new(page, None));
        self.active = self.open.len() - 1;
        if self.open[self.active].untitled_number.is_some() {
            self.refresh_untitled_names();
        }
        Ok(())
    }
    pub fn new_buffer(&mut self) -> Result<(), String> {
        if self.remote.is_some() {
            return Err(
                "Use New remote file in the SSH bar to create a host-backed scratchpad.".into(),
            );
        }
        let mut document = Document::empty(self.editor.id());
        let page = document.page(0)?;
        self.add(document, page)
    }
    /// Derive fallback titles from the current open tabs in workspace order.
    pub fn refresh_untitled_names(&mut self) {
        let mut tabs = self
            .open
            .iter_mut()
            .filter(|b| b.untitled_number.is_some())
            .peekable();
        let Some(first) = tabs.next() else {
            return;
        };
        if tabs.peek().is_none() {
            first.set_untitled_number(0);
            return;
        }
        for (ordinal, buffer) in std::iter::once(first).chain(tabs).enumerate() {
            buffer.set_untitled_number(ordinal + 1);
        }
    }
    pub fn view(&self) -> SessionView {
        SessionView {
            open: self.open.iter().map(|b| b.view.clone()).collect(),
            closed: self.closed.clone(),
            recently_closed: self.recently_closed.clone(),
            pane_views: self.restored_layout.panes.clone(),
            project_path: self.restored_layout.project_path.clone(),
            active: self.open.get(self.active).map(|b| b.page.info.id),
            secondary: None,
            folder: self.folders.first().cloned(),
            folders: self.folders.clone(),
        }
    }
    pub fn remote_view(&self) -> Result<serde_json::Value, String> {
        let remote = self.remote.as_ref().ok_or("Not an SSH workspace.")?;
        let mut view = self.view();
        let mut ids = std::collections::HashMap::new();
        for tab in view.open.iter_mut().chain(&mut view.closed) {
            let shared = self.editor.get(tab.id)?;
            let doc = shared.lock().map_err(|e| e.to_string())?;
            let path = doc
                .remote_location()
                .ok_or("A local buffer cannot enter a remote workspace.")?;
            let host = remote.identity(path)?;
            ids.insert(tab.id, host);
            tab.id = host;
        }
        view.active = view.active.and_then(|id| ids.get(&id).copied());
        serde_json::to_value(view).map_err(|e| e.to_string())
    }
    pub fn checkpoint(&self) -> Result<(), String> {
        if let Some(remote) = &self.remote {
            return remote.metadata(Some(self.remote_view()?)).map(|_| ());
        }
        self.store.save(&self.editor, self.view())
    }
    /// Keep the last empty, unnamed scratchpad as the editor's blank state.
    pub fn can_close(&self, index: usize) -> bool {
        self.open.get(index).is_some_and(|buffer| {
            self.open.len() > 1
                || (self.remote.is_none()
                    && (buffer.page.info.path.is_some()
                        || buffer.view.custom_name.is_some()
                        || buffer.page.info.paged
                        || !buffer.page.text.is_empty()))
        })
    }
    /// Local close releases a clean document. Discard requires a separate,
    /// explicit decision by the caller. SSH owns its own recovery shelf.
    pub fn close(&mut self, index: usize) -> Result<(), String> {
        self.editor.check_membership_writable()?;
        let Some(buffer) = self.open.get(index) else {
            return Ok(());
        };
        if self.remote.is_some() && self.open.len() == 1 {
            return Err(
                "Keep one remote tab open. Create another remote file before closing this tab."
                    .into(),
            );
        }
        if !self.can_close(index) {
            return Ok(());
        }
        if buffer.page.info.path.is_none()
            && !buffer.page.info.paged
            && buffer.page.info.size == 0
            && buffer.page.text.is_empty()
        {
            return self.forget(index);
        }
        if self.remote.is_none() && !self.editor.is_ephemeral(buffer.view.id) {
            let Some(path) = buffer
                .page
                .info
                .path
                .as_deref()
                .filter(|_| !buffer.page.info.dirty)
            else {
                return Err("Save or discard this draft before closing it.".into());
            };
            let path = PathBuf::from(path);
            self.forget(index)?;
            crate::session::remember_closed(&mut self.recently_closed, path);
            return Ok(());
        }
        // Fifty entries is a soft history limit: evict only saved, unchanged
        // files. Unsaved notes must neither be lost nor prevent another tab closing.
        if self.closed.len() >= 50 {
            let clean = self.closed.iter().position(|view| {
                self.editor
                    .get(view.id)
                    .ok()
                    .and_then(|doc| {
                        doc.lock()
                            .ok()
                            .map(|d| !d.info().dirty && d.info().path.is_some())
                    })
                    .unwrap_or(false)
            });
            if let Some(clean) = clean {
                self.editor.remove(self.closed[clean].id)?;
                self.closed.remove(clean);
            } else {
                let buffer = &self.open[index];
                if !buffer.page.info.dirty && buffer.page.info.path.is_some() {
                    return self.forget(index);
                }
            }
        }
        self.editor
            .close_document_lifetime(self.open[index].view.id)?;
        let mut buffer = self.open.remove(index);
        if buffer.untitled_number.is_some() {
            // Whitespace-only drafts can be recovered from the shelf. Give
            // them stable labels even as the set of open tabs changes.
            buffer.view.name = format!("Untitled {}", buffer.view.id);
        }
        self.closed.push(buffer.view);
        self.after_close(index)
    }
    /// Explicitly discard a tab without adding it to recovery or the shelf.
    pub fn forget(&mut self, index: usize) -> Result<(), String> {
        let Some(buffer) = self.open.get(index) else {
            return Ok(());
        };
        if self.remote.is_some() && self.open.len() == 1 {
            return Err(
                "Keep one remote tab open. Create another remote file before discarding this tab."
                    .into(),
            );
        }
        self.editor.remove(buffer.view.id)?;
        self.open.remove(index);
        self.after_close(index)
    }
    fn after_close(&mut self, index: usize) -> Result<(), String> {
        if index < self.active {
            self.active -= 1;
        }
        self.active = self.active.min(self.open.len().saturating_sub(1));
        if self.open.is_empty() {
            self.new_buffer()?;
        } else {
            self.refresh_untitled_names();
        }
        Ok(())
    }
    pub fn reopen(&mut self) -> Result<(), String> {
        let Some(index) = (self.closed.len() + self.recently_closed.len()).checked_sub(1) else {
            return Ok(());
        };
        self.reopen_at(index)
    }
    pub fn reopen_at(&mut self, index: usize) -> Result<(), String> {
        self.editor.check_membership_writable()?;
        if let Some(recent) = index.checked_sub(self.closed.len()) {
            let path = self
                .recently_closed
                .get(recent)
                .ok_or("That path is no longer in recent files.")?
                .clone();
            let mut doc = Document::open(self.editor.id(), &path)?;
            let page = doc.page(0)?;
            return self.add(doc, page);
        }
        let view = self
            .closed
            .get(index)
            .cloned()
            .ok_or("That file is no longer on the shelf.")?;
        let page = self
            .editor
            .get(view.id)?
            .lock()
            .map_err(|e| e.to_string())?
            .page(view.page_start)?;
        self.editor.open_document_lifetime(view.id)?;
        self.closed.remove(index);
        self.open.push(Buffer::new(page, Some(view)));
        self.active = self.open.len() - 1;
        if self.open[self.active].untitled_number.is_some() {
            self.refresh_untitled_names();
        }
        Ok(())
    }
    pub fn name_scratchpad(&mut self, index: usize, name: &str) -> Result<(), String> {
        let buffer = self
            .open
            .get_mut(index)
            .ok_or("That file is no longer open.")?;
        if buffer.page.info.path.is_some() {
            return Err(
                "Only unsaved files can be named. Use Save As to save a copy of a saved file."
                    .into(),
            );
        }
        let name = name.trim();
        if name.chars().count() > 80 || name.chars().any(char::is_control) {
            return Err("Use a name of at most 80 characters on one line.".into());
        }
        buffer.view.custom_name = if name.is_empty() {
            None
        } else {
            Some(name.into())
        };
        buffer.refresh_name();
        self.refresh_untitled_names();
        Ok(())
    }
    pub fn toggle_bookmark(&mut self, index: usize) -> Result<bool, String> {
        let buffer = self
            .open
            .get_mut(index)
            .ok_or("That file is no longer open.")?;
        let offset = buffer.cursor_offset();
        if let Some(index) = buffer
            .view
            .bookmarks
            .iter()
            .position(|b| b.offset == offset)
        {
            buffer.view.bookmarks.remove(index);
            return Ok(false);
        }
        if buffer.view.bookmarks.len() >= 1000 {
            return Err("This file already has 1,000 bookmarks.".into());
        }
        let local = (offset - buffer.page.start) as usize;
        let before = &buffer.page.text[..local];
        let start = before.rfind('\n').map_or(0, |n| n + 1);
        let text = buffer.page.text[start..]
            .lines()
            .next()
            .unwrap_or("")
            .trim();
        let label: String = text.chars().take(60).collect();
        buffer.view.bookmarks.push(Bookmark {
            offset,
            label: if label.is_empty() {
                format!("Byte {offset}")
            } else {
                label
            },
        });
        buffer.view.bookmarks.sort_by_key(|b| b.offset);
        Ok(true)
    }
    pub fn adjacent_bookmark(&self, index: usize, forward: bool) -> Option<u64> {
        let buffer = self.open.get(index)?;
        let offset = buffer.cursor_offset();
        let bookmarks = &buffer.view.bookmarks;
        if forward {
            bookmarks
                .iter()
                .find(|b| b.offset > offset)
                .or_else(|| bookmarks.first())
                .map(|b| b.offset)
        } else {
            bookmarks
                .iter()
                .rev()
                .find(|b| b.offset < offset)
                .or_else(|| bookmarks.last())
                .map(|b| b.offset)
        }
    }
    /// Commit a UTF-8-safe minimal splice so history shares unchanged bytes.
    pub fn edit(&mut self, index: usize, old: &str) -> Result<(), String> {
        self.edit_with_line_ending(index, old, None)
    }
    pub fn edit_with_line_ending(
        &mut self,
        index: usize,
        old: &str,
        crlf: Option<bool>,
    ) -> Result<(), String> {
        self.edit_with_splice(index, old, crlf, None)
    }

    /// Commit the visible page or restore it. If a local source changed under
    /// the editor, keep the user's attempted edit in a separate unsaved buffer.
    /// The returned warning describes that recovery. Never copy SSH text here.
    pub fn commit_page_edit(
        &mut self,
        index: usize,
        old: String,
        changed: Option<(usize, usize, usize)>,
    ) -> Result<Option<String>, String> {
        let Err(error) = self.edit_with_splice(index, &old, None, changed) else {
            return Ok(None);
        };
        let Some(buffer) = self.open.get_mut(index) else {
            return Err(error);
        };
        buffer.pending_selection = None;
        let edited = std::mem::replace(&mut buffer.page.text, old);
        if self.remote.is_some() || edited == buffer.page.text {
            return Err(error);
        }
        let mut doc = Document::empty(self.editor.id());
        doc.replace(0, 0, edited, 0)?;
        let page = doc.page(0)?;
        self.add(doc, page)?;
        Ok(Some(format!(
            "{error}\nThe edited page has been kept in a new unsaved file."
        )))
    }

    /// Apply a widget edit whose changed span is expressed in old and new bytes.
    pub fn edit_with_splice(
        &mut self,
        index: usize,
        old: &str,
        crlf: Option<bool>,
        changed: Option<(usize, usize, usize)>,
    ) -> Result<(), String> {
        let buffer = self
            .open
            .get_mut(index)
            .ok_or("That file is no longer open.")?;
        let changed = changed.filter(|&(start, old_end, new_end)| {
            old.get(start..old_end).is_some()
                && buffer.page.text.get(start..new_end).is_some()
                && old[..start] == buffer.page.text[..start]
                && old[old_end..] == buffer.page.text[new_end..]
        });
        let (start, end, replacement) = match changed {
            Some((start, old_end, new_end)) => {
                let (local_start, local_end, replacement) =
                    splice(&old[start..old_end], &buffer.page.text[start..new_end]);
                (start + local_start, start + local_end, replacement)
            }
            None => splice(old, &buffer.page.text),
        };
        if start == end && replacement.is_empty() && crlf.is_none() {
            buffer.pending_selection = None;
            return Ok(());
        }
        let editor = self.editor.get(buffer.page.info.id)?;
        let mut document = editor.lock().map_err(|e| e.to_string())?;
        if document.workspace_frozen() {
            buffer.page.text = old.to_owned();
            return Err("This buffer is awaiting a workspace commit.".into());
        }
        let info = if let Some(crlf) = crlf {
            document.replace_with_line_ending(
                buffer.page.start + start as u64,
                buffer.page.start + end as u64,
                replacement.to_owned(),
                buffer.page.info.revision,
                crlf,
            )?
        } else {
            document.replace_from_page(
                buffer.page.start,
                buffer.page.start + start as u64..buffer.page.start + end as u64,
                replacement.to_owned(),
                buffer.page.info.revision,
            )?
        };
        let selection = buffer.pending_selection.take().unwrap_or_else(|| {
            let mut ranges = buffer.view.selections.clone();
            ranges.push(crate::advanced::Selection {
                anchor: buffer.view.anchor,
                head: buffer.view.head,
            });
            ranges
        });
        buffer.cursor_undo.push(selection);
        buffer.cursor_redo.clear();
        if buffer.cursor_undo.len() > 256 {
            buffer.cursor_undo.remove(0);
        }
        buffer.changes.push_back(Change {
            revision: buffer.page.info.revision,
            start: old[..start].chars().count(),
            end: old[..end].chars().count(),
            added: replacement.chars().count(),
        });
        if buffer.changes.len() > 256 {
            buffer.changes.pop_front();
        }
        buffer.page.end = buffer.page.start + buffer.page.text.len() as u64;
        buffer.page.info = info;
        buffer.remap_bookmarks(crate::document::HistorySplice {
            start: buffer.page.start + start as u64,
            removed: (end - start) as u64,
            inserted: replacement.len() as u64,
        });
        let was_untitled = buffer.untitled_number.is_some();
        buffer.refresh_name();
        if buffer.untitled_number.is_some() != was_untitled {
            self.refresh_untitled_names();
        }
        Ok(())
    }
}

fn restore_remote_folders(
    remote: &crate::remote::Connection,
    legacy: Option<FolderView>,
    mut folders: Vec<FolderView>,
) -> Option<Vec<FolderView>> {
    if folders.is_empty() {
        folders.extend(legacy);
    }
    if folders.is_empty() {
        return Some(folders);
    }

    // Match the helper's path-byte limit, including up to three URI bytes per
    // encoded byte. The host separately bounds the whole view to 256 KiB.
    const MAX_PATH_BYTES: usize = 4096;
    let max_uri_len = remote.root().as_os_str().len() + 3 * MAX_PATH_BYTES;
    let normalize = |path: &str| -> Option<String> {
        if path.len() > max_uri_len {
            return None;
        }
        let relative = remote.relative(Path::new(path)).ok()?;
        if relative.len() > MAX_PATH_BYTES
            || relative.contains(&0)
            || std::str::from_utf8(&relative).is_err()
            || (!relative.is_empty() && relative.split(|&byte| byte == b'/').any(<[u8]>::is_empty))
        {
            return None;
        }
        Some(remote.uri(&relative).to_string_lossy().into_owned())
    };
    let mut roots = HashSet::new();
    folders.retain_mut(|folder| {
        let Some(path) = normalize(&folder.path) else {
            return false;
        };
        if !roots.insert(path.clone()) {
            return false;
        }
        let prefix = format!("{}/", path.trim_end_matches('/'));
        let mut expanded_paths = HashSet::new();
        folder.expanded.retain_mut(|entry| {
            let Some(expanded) = normalize(entry) else {
                return false;
            };
            if (expanded != path && !expanded.starts_with(&prefix))
                || !expanded_paths.insert(expanded.clone())
            {
                return false;
            }
            *entry = expanded;
            true
        });
        folder.path = path;
        true
    });
    (!folders.is_empty()).then_some(folders)
}

pub use hedit_core::document::splice;

fn draft_name(text: &str) -> Option<String> {
    let line = text.lines().map(str::trim).find(|line| !line.is_empty())?;
    let mut chars = line.chars();
    let mut label: String = chars.by_ref().take(40).collect();
    if chars.next().is_some() {
        label.push('…');
    }
    Some(label)
}

#[cfg(test)]
mod remote_folder_restore_tests {
    use super::*;

    fn folder(path: impl Into<String>) -> FolderView {
        FolderView {
            path: path.into(),
            visible: false,
            expanded: vec![],
            collapsed: true,
        }
    }

    #[test]
    fn folder_restore_preserves_remote_views_and_drops_unscoped_paths() {
        let remote = crate::remote::tests::disconnected();
        let mut nested = folder("hedit-ssh://test/src");
        nested.expanded = vec![
            "hedit-ssh://test/src/subfolder".into(),
            "hedit-ssh://test/src/%73ubfolder".into(),
            "hedit-ssh://test/src-other/sibling".into(),
            "hedit-ssh://test/src/%2e%2e".into(),
            "hedit-ssh://test/src/%FF".into(),
            "hedit-ssh://other/src/subfolder".into(),
            "/local/src/subfolder".into(),
        ];
        let mut root = folder("hedit-ssh://test");
        root.visible = true;
        root.expanded = vec!["hedit-ssh://test/src".into()];
        let folders = restore_remote_folders(
            &remote,
            None,
            vec![
                nested,
                root,
                folder("hedit-ssh://test/%73rc"),
                folder("hedit-ssh://test/~scratch/test"),
                folder("hedit-ssh://other/foreign"),
                folder("/local"),
                folder(format!("hedit-ssh://test/{}", "a".repeat(4097))),
            ],
        )
        .unwrap();
        assert_eq!(folders.len(), 2);
        assert_eq!(folders[0].path, "hedit-ssh://test/src");
        assert_eq!(folders[0].expanded, ["hedit-ssh://test/src/subfolder"]);
        assert!(!folders[0].visible && folders[0].collapsed);
        assert_eq!(folders[1].path, "hedit-ssh://test/");
        assert_eq!(folders[1].expanded, ["hedit-ssh://test/src"]);
        assert!(folders[1].visible);
    }

    #[test]
    fn folder_restore_accepts_legacy_and_intentionally_empty_views() {
        let remote = crate::remote::tests::disconnected();
        let legacy = folder("hedit-ssh://test/legacy");
        let folders = restore_remote_folders(&remote, Some(legacy), vec![]).unwrap();
        assert_eq!(folders[0].path, "hedit-ssh://test/legacy");
        assert!(restore_remote_folders(&remote, None, vec![])
            .unwrap()
            .is_empty());
        assert!(restore_remote_folders(&remote, Some(folder("/local")), vec![]).is_none());
    }
}
