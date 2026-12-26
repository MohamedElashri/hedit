//! Bounded, cancellable file reads. Workers own document snapshots; applying a
//! result belongs to the UI thread and never releases another operation's lock.
use super::*;
use std::collections::HashMap;
const WORKERS: usize = 2;
const LIMIT: usize = 16;

/// The request coordinates and the cursor computed for the returned page.
pub(super) struct Position {
    pub line: u64,
    pub column: u64,
    pub cursor: usize,
}

pub(super) fn read_reopened(
    editor: &hedit::Editor,
    id: u64,
    start: u64,
    location: Option<(u64, u64)>,
) -> Result<Action, String> {
    let shared = editor.get(id)?;
    let (mut doc, unloaded) = {
        let doc = shared.lock().map_err(|error| error.to_string())?;
        if let Some(page) = doc.unloaded_page() {
            if location.is_none()
                && page.info.size > 1024 * 1024
                && super::notebooks::is_notebook(&page.info)
            {
                return Ok(Action::ReopenRead(id, page, None));
            }
            (doc.clone(), true)
        } else {
            (doc.clone(), false)
        }
    };
    if unloaded {
        doc.load_remote_content()?;
    }
    let (page, position) = if let Some((line, column)) = location {
        let (page, cursor) = doc.page_at_location(line, column)?;
        (
            page,
            Some(Position {
                line,
                column,
                cursor,
            }),
        )
    } else {
        (doc.page(start)?, None)
    };
    if unloaded {
        shared
            .lock()
            .map_err(|error| error.to_string())?
            .finish_hydration(doc)?;
    }
    Ok(Action::ReopenRead(id, page, position))
}

/// Navigation adds literal suffixes to an encoded remote URI. Colons in host
/// filenames are percent-encoded, so parsing never consults the local filesystem.
pub(super) fn remote_location(path: &std::path::Path) -> (PathBuf, Option<(u64, u64)>) {
    let Some(text) = path.to_str() else {
        return (path.to_owned(), None);
    };
    let Some((prefix, last)) = text.rsplit_once(':') else {
        return (path.to_owned(), None);
    };
    let Some(last) = last.parse::<u64>().ok().filter(|n| *n > 0) else {
        return (path.to_owned(), None);
    };
    if let Some((file, line)) = prefix.rsplit_once(':') {
        if let Some(line) = line.parse::<u64>().ok().filter(|n| *n > 0) {
            return (file.into(), Some((line, last)));
        }
    }
    (prefix.into(), Some((last, 1)))
}
type Work = Box<dyn FnOnce() -> Result<Action, String> + Send>;
#[derive(Clone, PartialEq)]
struct Origin {
    group: u64,
    target: super::pdf_viewer::TabTarget,
    view: u64,
    revision: u64,
    anchor: usize,
    head: usize,
    scroll: (f64, f64),
}
impl Origin {
    fn capture(app: &HeditApp) -> Self {
        let b = app.active();
        Self {
            group: app.panes.focused_id(),
            target: app.tab_target(),
            view: b.view.id,
            revision: b.page.info.revision,
            anchor: b.view.anchor,
            head: b.view.head,
            scroll: (b.view.scroll_top, b.view.scroll_left),
        }
    }
}
pub(super) struct PathRequest {
    pub path: PathBuf,
    pub forwarded: bool,
}

impl From<PathBuf> for PathRequest {
    fn from(path: PathBuf) -> Self {
        Self {
            path,
            forwarded: false,
        }
    }
}

pub(super) struct Request {
    pub id: u64,
    origin: Origin,
    epoch: u64,
    pub label: String,
    pub preview: bool,
    pub forwarded: bool,
    cancel: Arc<AtomicBool>,
}
impl Request {
    pub(super) fn group(&self) -> u64 {
        self.origin.group
    }
}

struct Task {
    request: Request,
    work: Work,
}
struct Completed {
    request: Request,
    result: Result<Action, String>,
}
struct VisibleOpen {
    label: String,
    started: Instant,
    forwarded: bool,
}

pub(super) struct Opens {
    next: u64,
    latest: u64,
    epoch: u64,
    running: HashMap<u64, Arc<AtomicBool>>,
    queued: VecDeque<Task>,
    ready: VecDeque<Completed>,
    tx: Sender<Completed>,
    rx: Receiver<Completed>,
    visible: HashMap<u64, VisibleOpen>,
    reopening: HashMap<u64, u64>,
    reopening_paths: HashMap<u64, PathBuf>,
}
impl Default for Opens {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            next: 0,
            latest: 0,
            epoch: 0,
            running: HashMap::new(),
            queued: VecDeque::new(),
            ready: VecDeque::new(),
            tx,
            rx,
            visible: HashMap::new(),
            reopening: HashMap::new(),
            reopening_paths: HashMap::new(),
        }
    }
}
impl Drop for Opens {
    fn drop(&mut self) {
        self.cancel();
    }
}
impl Opens {
    pub fn pending(&self) -> bool {
        !self.visible.is_empty()
    }
    pub fn reopening(&self, document: u64) -> bool {
        self.reopening.values().any(|id| *id == document)
    }
    pub fn room(&self) -> bool {
        self.visible.len() < LIMIT
    }
    pub fn interrupt_focus(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
    }
    pub fn cancel(&mut self) {
        self.interrupt_focus();
        for cancel in self.running.values() {
            cancel.store(true, Ordering::Relaxed);
        }
        self.queued.clear();
        self.ready.clear();
        self.visible.clear();
        self.reopening.clear();
        self.reopening_paths.clear();
    }
    pub(super) fn pump(&mut self, ctx: &egui::Context) {
        while let Ok(completed) = self.rx.try_recv() {
            self.running.remove(&completed.request.id);
            if !completed.request.cancel.load(Ordering::Relaxed) {
                self.ready.push_back(completed);
            }
        }
        while self.running.len() < WORKERS {
            let Some(Task { request, work }) = self.queued.pop_front() else {
                break;
            };
            self.running.insert(request.id, request.cancel.clone());
            let (tx, ctx) = (self.tx.clone(), ctx.clone());
            thread::spawn(move || {
                let result = if request.cancel.load(Ordering::Relaxed) {
                    Ok(Action::Nothing)
                } else {
                    jobs::run(work)
                };
                let _ = tx.send(Completed { request, result });
                ctx.request_repaint();
            });
        }
    }
    pub fn take(&mut self) -> Option<(Request, Result<Action, String>)> {
        let completed = self.ready.pop_front()?;
        Some((completed.request, completed.result))
    }

    pub(super) fn tracks(&self, request: &Request) -> bool {
        self.visible.contains_key(&request.id)
    }

    pub(super) fn finish(&mut self, request: &Request) {
        // A read can be deferred while a workspace commit installs new content.
        // It still occupies a pending slot until it is ready to apply.
        self.visible.remove(&request.id);
        self.reopening.remove(&request.id);
        self.reopening_paths.remove(&request.id);
    }

    fn wants_focus(&self, request: &Request, app: &HeditApp) -> bool {
        request.id == self.latest
            && request.epoch == self.epoch
            && request.origin == Origin::capture(app)
    }
}
impl HeditApp {
    pub(super) fn read_open(
        &mut self,
        ctx: &egui::Context,
        label: String,
        work: impl FnOnce() -> Result<Action, String> + Send + 'static,
    ) {
        self.queue_open(ctx, label, false, work);
    }
    pub(super) fn queue_open(
        &mut self,
        ctx: &egui::Context,
        label: String,
        forwarded: bool,
        work: impl FnOnce() -> Result<Action, String> + Send + 'static,
    ) {
        if self.closing {
            return;
        }
        if !self.opens.room() {
            self.notice = "Too many files are opening. Wait or cancel pending opens.".into();
            return;
        }
        self.opens.next = self.opens.next.wrapping_add(1);
        let id = self.opens.next;
        self.opens.latest = id;
        let started = Instant::now();
        let request = Request {
            id,
            origin: Origin::capture(self),
            epoch: self.opens.epoch,
            label: label.clone(),
            preview: std::mem::take(&mut self.quality.preview_request),
            forwarded,
            cancel: Arc::new(AtomicBool::new(false)),
        };
        self.opens.visible.insert(
            id,
            VisibleOpen {
                label,
                started,
                forwarded,
            },
        );
        self.opens.queued.push_back(Task {
            request,
            work: Box::new(work),
        });
        self.opens.pump(ctx);
        ctx.request_repaint_after(Duration::from_millis(150));
    }
    pub(super) fn last_closed(&self) -> Option<usize> {
        self.workspace
            .recently_closed
            .iter()
            .rposition(|path| !self.opens.reopening_paths.values().any(|p| p == path))
            .map(|i| self.workspace.closed.len() + i)
            .or_else(|| {
                self.workspace
                    .closed
                    .iter()
                    .rposition(|v| !self.opens.reopening(v.id))
            })
    }
    pub(super) fn reopen_closed(&mut self, ctx: &egui::Context, index: usize) -> bool {
        let Some(recent) = index.checked_sub(self.workspace.closed.len()) else {
            return self.queue_reopen(ctx, index, false);
        };
        let Some(path) = self.workspace.recently_closed.get(recent).cloned() else {
            return false;
        };
        if self.closing
            || !self.opens.room()
            || self.opens.reopening_paths.values().any(|p| *p == path)
        {
            return false;
        }
        let before = self.opens.latest;
        self.open_existing(ctx, path.clone());
        if self.opens.latest == before {
            return false;
        }
        self.opens.reopening_paths.insert(self.opens.latest, path);
        true
    }
    pub(super) fn queue_reopen(
        &mut self,
        ctx: &egui::Context,
        index: usize,
        forwarded: bool,
    ) -> bool {
        let Some(view) = self.workspace.closed.get(index) else {
            return false;
        };
        let (id, start, label) = (view.id, view.page_start, view.name.clone());
        if self.closing || !self.opens.room() || self.opens.reopening(id) {
            return false;
        }
        let editor = self.workspace.editor.clone();
        self.queue_open(ctx, label, forwarded, move || {
            read_reopened(&editor, id, start, None)
        });
        self.opens.reopening.insert(self.opens.latest, id);
        true
    }
    pub(super) fn cancel_opens(&mut self) {
        self.cancel_open_reads();
        if self.pending_paths.iter().any(|request| request.forwarded) {
            self.incoming_failed("File opening cancelled.");
        }
        self.pending_paths.clear();
    }
    pub(super) fn cancel_open_reads(&mut self) {
        if self.opens.visible.values().any(|open| open.forwarded) {
            self.incoming_failed("File opening cancelled.");
        }
        self.opens.cancel();
        self.broker_deferred
            .retain(|deferred| deferred.request.is_none());
    }
    pub(super) fn opening_bar(&mut self, root: &mut egui::Ui) {
        let context = root.ctx().clone();
        let ctx = &context;
        let Some((label, started)) = self
            .opens
            .visible
            .iter()
            .min_by_key(|(id, _)| *id)
            .map(|(_, open)| (open.label.clone(), open.started))
        else {
            return;
        };
        if started.elapsed() < Duration::from_millis(150) {
            ctx.request_repaint_after(Duration::from_millis(150).saturating_sub(started.elapsed()));
            return;
        }
        let mut cancel = false;
        egui::Panel::top("opening-files")
            .frame(
                egui::Frame::new()
                    .fill(self.theme.panel.color())
                    .inner_margin(egui::Margin::symmetric(10, 2)),
            )
            .show(root, |ui| {
                ui.horizontal(|ui| {
                    ui.spinner();
                    let text = format!(
                        "Opening {}{}",
                        label,
                        if self.opens.visible.len() > 1 {
                            format!(" ({} files)", self.opens.visible.len())
                        } else {
                            String::new()
                        }
                    );
                    let reserve =
                        controls::action_width(ui, "Cancel opening") + ui.spacing().item_spacing.x;
                    ui.add_sized(
                        [
                            (ui.available_width() - reserve).max(0.0),
                            ui.spacing().interact_size.y,
                        ],
                        egui::Label::new(text).truncate(),
                    )
                    .on_hover_text(&label);
                    cancel = controls::secondary_button(ui, "Cancel opening", true)
                        .on_hover_text("Esc after dismissing menus or dialogs")
                        .clicked();
                });
            });
        if cancel {
            self.cancel_opens();
        }
    }
    /// Record intent before applying worker results, so a read completing in
    /// the same frame as a keystroke cannot redirect that keystroke.
    pub(super) fn note_open_input(&mut self, ctx: &egui::Context) {
        self.note_find_input(ctx);
        if self.opens.pending()
            && ctx.input(|input| {
                input.events.iter().any(|event| {
                    matches!(
                        event,
                        egui::Event::Text(_)
                            | egui::Event::Paste(_)
                            | egui::Event::Cut
                            | egui::Event::Copy
                            | egui::Event::Ime(
                                egui::ImeEvent::Preedit { .. } | egui::ImeEvent::Commit(_)
                            )
                            | egui::Event::Key { pressed: true, .. }
                            | egui::Event::PointerButton { pressed: true, .. }
                            | egui::Event::MouseWheel { .. }
                            | egui::Event::Touch { .. }
                    )
                })
            })
        {
            self.opens.interrupt_focus();
        }
    }
    pub(super) fn open_focus(&self, request: &Request) -> bool {
        self.opens.wants_focus(request, self)
    }
    pub(super) fn apply_reopen_read(
        &mut self,
        _ctx: &egui::Context,
        id: u64,
        page: Page,
        cursor: Option<usize>,
        focus: bool,
    ) {
        let current = self
            .workspace
            .editor
            .get(id)
            .ok()
            .and_then(|doc| doc.lock().ok().map(|doc| doc.info()));
        if current
            .as_ref()
            .is_none_or(|info| info.revision != page.info.revision || info.path != page.info.path)
        {
            self.notice = "The file changed while reopening. Open it again.".into();
            return;
        }
        if let Some(index) = self.workspace.closed.iter().position(|view| view.id == id) {
            if let Err(error) = self.workspace.editor.open_document_lifetime(id) {
                self.error = Some(error);
                return;
            }
            let view = self.workspace.closed.remove(index);
            self.workspace.open.push(Buffer::new(page, Some(view)));
            self.workspace.active = self.workspace.open.len() - 1;
            if let Some(cursor) = cursor {
                let b = &mut self.workspace.open[self.workspace.active];
                b.view.anchor = cursor;
                b.view.head = cursor;
                b.reveal_cursor = true;
                b.view.notebook_source = notebooks::is_notebook(&b.page.info);
            }
            self.changed();
            if focus {
                self.leave_review();
                self.focus_editor = true;
                self.finish_preview();
                self.navigation_mark();
            }
        } else if focus {
            if let Some(index) = self.workspace.open.iter().position(|b| b.view.id == id) {
                self.select_tab(index);
            }
        }
    }
    /// A concurrent read may find a file which another request already opened.
    /// Keep the existing document and its unsaved text, not the duplicate disk snapshot.
    pub(super) fn reconcile_open(&self, action: Action) -> Action {
        if let Action::Add(doc, page, position) = action {
            if let Some(path) = page.info.path.as_deref() {
                if let Some(buffer) = self
                    .workspace
                    .open
                    .iter()
                    .find(|b| b.page.info.path.as_deref() == Some(path))
                {
                    return Action::Activate(buffer.view.id, position);
                }
                let path = std::path::Path::new(path);
                if let Some(id) = self.pdf_tabs.id_for_path(path) {
                    return Action::OpenPdf {
                        path: path.to_owned(),
                        existing: Some(super::pdf_viewer::ExistingPdf { id, group: None }),
                    };
                }
            }
            if let Some(path) = page.info.path.as_deref() {
                if self.workspace.closed.iter().any(|view| {
                    self.workspace
                        .editor
                        .get(view.id)
                        .ok()
                        .and_then(|doc| {
                            doc.lock()
                                .ok()
                                .map(|doc| doc.info().path.as_deref() == Some(path))
                        })
                        .unwrap_or(false)
                }) {
                    return Action::Nothing;
                }
            }
            Action::Add(doc, page, position)
        } else {
            match action {
                Action::OpenPdf { path, existing } => {
                    if existing.is_some_and(|tab| {
                        let document_closed = self.pdf_tabs.id_for_path(&path) != Some(tab.id);
                        let view_closed = tab.group.is_some_and(|group| {
                            !self
                                .pdf_tabs
                                .group_targets(group)
                                .any(|target| target == super::pdf_viewer::TabTarget::Pdf(tab.id))
                        });
                        document_closed || view_closed
                    }) {
                        return Action::Nothing;
                    }
                    let name = path.to_string_lossy();
                    if let Some(buffer) = self
                        .workspace
                        .open
                        .iter()
                        .find(|b| b.page.info.path.as_deref() == Some(name.as_ref()))
                    {
                        Action::Activate(buffer.view.id, None)
                    } else {
                        Action::OpenPdf { path, existing }
                    }
                }
                Action::ReopenRead(id, _, position)
                    if self
                        .workspace
                        .open
                        .iter()
                        .any(|buffer| buffer.view.id == id) =>
                {
                    Action::Activate(id, position)
                }
                action => action,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tests::{finish_app_job, frame};

    #[test]
    #[ignore = "requires the disposable SSH fixture from make test-remote-live"]
    fn ssh_reopens_shelved_edits_at_an_explicit_location() {
        let session = tempfile::tempdir().unwrap();
        let mut workspace = remote::live_test_workspace(session.path());
        let connection = workspace.remote.clone().unwrap();
        let path = connection.path("file").unwrap();
        let mut doc = connection.open(workspace.editor.id(), &path).unwrap();
        let revision = doc.info().revision;
        doc.replace(0, 8, "unsaved".into(), revision).unwrap();
        let page = doc.page(0).unwrap();
        workspace.add(doc, page).unwrap();
        workspace.close(workspace.active).unwrap();
        workspace.checkpoint().unwrap();
        connection.disconnect().unwrap();
        drop(workspace);
        drop(connection);

        let workspace = remote::live_test_workspace(session.path());
        let connection = workspace.remote.clone().unwrap();
        let id = workspace.closed.last().unwrap().id;
        let shared = workspace.editor.get(id).unwrap();
        assert!(shared.lock().unwrap().unloaded_page().is_some());
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        app.open_existing_location(&ctx, path, 2, 2);
        finish_app_job(&mut app, &ctx);

        assert_eq!(app.active().view.id, id);
        assert_eq!(app.active().page.text, "unsaved\nsecond\n");
        assert_eq!(app.active().view.head, "unsaved\ns".chars().count());
        assert!(app.active().page.info.dirty);
        assert!(shared.lock().unwrap().unloaded_page().is_none());
        connection.disconnect().unwrap();
    }

    fn app() -> (tempfile::TempDir, egui::Context, HeditApp) {
        let dir = tempfile::tempdir().unwrap();
        let (workspace, _) = Workspace::restore(dir.path().join("session")).unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        app.focus_editor = true;
        frame(&ctx, &mut app, vec![]);
        (dir, ctx, app)
    }
    fn added(id: u64) -> Action {
        let mut doc = Document::empty(id);
        let page = doc.page(0).unwrap();
        Action::Add(Box::new(doc), page, None)
    }

    #[test]
    fn long_open_label_leaves_cancel_reachable_on_a_narrow_window() {
        use crate::app::tests::{click_at, frame_size, text_rect};
        let (_directory, ctx, mut app) = app();
        app.settings.ui_font_size = 20.0;
        app.settings.ui_density = hedit::ui_style::Density::Comfortable;
        let size = egui::vec2(440.0, 360.0);
        app.opens.visible.insert(
            1,
            VisibleOpen {
                label: "long-path/".repeat(40),
                started: Instant::now() - Duration::from_secs(1),
                forwarded: false,
            },
        );
        for _ in 0..3 {
            frame_size(&ctx, &mut app, vec![], size);
        }
        let output = frame_size(&ctx, &mut app, vec![], size);
        let cancel = output
            .shapes
            .iter()
            .find_map(|s| {
                text_rect(&s.shape, "Cancel opening")
                    .filter(|r| s.clip_rect.contains_rect(*r) && r.right() <= size.x)
            })
            .expect("cancel must stay fully visible");
        click_at(&ctx, &mut app, cancel.center(), size);
        assert!(app.opens.visible.is_empty());
    }

    #[test]
    fn a_concurrent_open_still_jumps_to_the_requested_location_in_the_existing_tab() {
        let (directory, ctx, mut app) = app();
        let path = directory.path().canonicalize().unwrap().join("notes.txt");
        std::fs::write(&path, "first\noriginal\n").unwrap();
        app.open(&ctx, Some(path.clone()));
        let until = Instant::now() + Duration::from_secs(5);
        while app.opens.ready.is_empty() {
            app.opens.pump(&ctx);
            assert!(Instant::now() < until);
            thread::yield_now();
        }
        std::fs::write(&path, "replacement length\nchanged\n").unwrap();
        app.open_existing_location(&ctx, path.clone(), 2, 2);
        finish_app_job(&mut app, &ctx);

        assert_eq!(app.active().page.text, "first\noriginal\n");
        assert_eq!(app.active().view.head, 7);
        assert_eq!(
            app.workspace
                .open
                .iter()
                .filter(|buffer| { buffer.page.info.path.as_deref() == path.to_str() })
                .count(),
            1
        );
    }
    #[test]
    fn typing_during_a_stalled_open_keeps_focus_and_applies_the_file_in_background() {
        let (_dir, ctx, mut app) = app();
        let original = app.active().view.id;
        let id = app.workspace.editor.id();
        let (tx, rx) = mpsc::channel();
        app.read_open(&ctx, "slow.txt".into(), move || {
            rx.recv().unwrap();
            Ok(added(id))
        });
        assert!(!app.jobs.is_running());
        frame(
            &ctx,
            &mut app,
            vec![egui::Event::Text("kept typing 🦀".into())],
        );
        tx.send(()).unwrap();
        finish_app_job(&mut app, &ctx);
        assert_eq!(app.active().view.id, original);
        assert_eq!(app.active().page.text, "kept typing 🦀");
        assert!(app.workspace.open.iter().any(|b| b.view.id == id));
    }
    #[test]
    fn late_large_file_open_preserves_the_other_groups_draft_across_restart() {
        let (dir, ctx, mut app) = app();
        let path = dir.path().join("large.log");
        std::fs::write(&path, "large file line\n".repeat(200_000)).unwrap();
        app.split(1);
        let draft = app.active().view.id;
        let id = app.workspace.editor.id();
        let (tx, rx) = mpsc::channel();
        app.read_open(&ctx, "large.log".into(), move || {
            rx.recv().unwrap();
            let mut doc = Document::open(id, &path)?;
            let (page, _) = doc.page_at_location(1, 1)?;
            Ok(Action::Add(Box::new(doc), page, None))
        });
        app.focus_group(1, false);
        frame(&ctx, &mut app, vec![]);
        frame(&ctx, &mut app, vec![egui::Event::Text("keep me".into())]);
        tx.send(()).unwrap();
        finish_app_job(&mut app, &ctx);
        assert_eq!(app.active().view.id, draft);
        assert_eq!(app.active().view.head, 7);
        assert!(app.group_tab_ids(0).contains(&id));
        assert!(!app.group_tab_ids(1).contains(&id));
        app.request_quit();
        crate::app::close_tests::finish_quit(&mut app, &ctx);
        drop(app);
        let (workspace, errors) = Workspace::restore(dir.path().join("session")).unwrap();
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(workspace.open[workspace.active].page.text, "keep me");
        assert_eq!(workspace.open[workspace.active].view.head, 7);
        let large = workspace.open.iter().find(|b| b.page.info.paged).unwrap();
        assert!(large.page.text.starts_with("large file line\n"));
        assert!(large.page.text.len() as u64 <= PAGE_SIZE);
    }

    #[test]
    fn changing_groups_with_identical_document_cursors_does_not_steal_focus() {
        let (_dir, ctx, mut app) = app();
        app.split(1);
        let original = app.active().view.id;
        let id = app.workspace.editor.id();
        let (tx, rx) = mpsc::channel();
        app.read_open(&ctx, "slow.txt".into(), move || {
            rx.recv().unwrap();
            Ok(added(id))
        });
        app.focus_group(1, false);
        tx.send(()).unwrap();
        finish_app_job(&mut app, &ctx);
        assert_eq!(app.panes.focused, 1);
        assert_eq!(app.active().view.id, original);
        assert!(app.group_tab_ids(0).contains(&id));
        assert!(!app.group_tab_ids(1).contains(&id));
    }
    #[test]
    fn a_read_finishing_in_the_same_frame_as_typing_cannot_redirect_the_keystroke() {
        let (_dir, ctx, mut app) = app();
        let original = app.active().view.id;
        let id = app.workspace.editor.id();
        app.read_open(&ctx, "done.txt".into(), move || Ok(added(id)));
        let until = Instant::now() + Duration::from_secs(5);
        while app.opens.ready.is_empty() {
            app.opens.pump(&ctx);
            assert!(Instant::now() < until);
            thread::yield_now();
        }
        let _ = crate::app::tests::run_pass(
            &ctx,
            egui::RawInput {
                focused: true,
                events: vec![egui::Event::Text("original".into())],
                ..Default::default()
            },
            |ctx| {
                app.note_open_input(ctx);
                app.receive(ctx);
                app.shortcuts(ctx);
                ctx.root_ui(|root| app.chrome(root));
                ctx.root_ui(|root| app.editor(root));
            },
        );
        assert_eq!(app.active().view.id, original);
        assert_eq!(app.active().page.text, "original");
        assert!(app
            .workspace
            .open
            .iter()
            .any(|b| b.view.id == id && b.page.text.is_empty()));
    }

    #[test]
    fn read_results_wait_for_mutations_and_never_release_their_lock() {
        let (_dir, ctx, mut app) = app();
        let id = app.workspace.editor.id();
        app.read_open(&ctx, "read.txt".into(), move || Ok(added(id)));
        app.start_test_job(None);
        let until = Instant::now() + Duration::from_secs(5);
        while app.opens.ready.is_empty() {
            app.receive(&ctx);
            assert!(Instant::now() < until);
            thread::yield_now();
        }
        assert!(app.jobs.is_running());
        assert!(!app.workspace.open.iter().any(|b| b.view.id == id));
        app.send_test_job_result(Ok(Action::Nothing));
        finish_app_job(&mut app, &ctx);
        assert!(app.workspace.open.iter().any(|b| b.view.id == id));
    }
    #[test]
    fn cancellation_discards_late_results_and_never_starts_queued_reads() {
        let (_dir, ctx, mut app) = app();
        let (ready, started) = mpsc::channel();
        let mut releases = vec![];
        for _ in 0..3 {
            let id = app.workspace.editor.id();
            let (tx, rx) = mpsc::channel();
            releases.push(tx);
            let ready = ready.clone();
            app.read_open(&ctx, "blocked.txt".into(), move || {
                ready.send(()).unwrap();
                rx.recv().unwrap();
                Ok(added(id))
            });
        }
        started.recv_timeout(Duration::from_secs(5)).unwrap();
        started.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(app.opens.running.len(), 2);
        assert_eq!(app.opens.queued.len(), 1);
        app.cancel_opens();
        releases[0].send(()).unwrap();
        releases[1].send(()).unwrap();
        let until = Instant::now() + Duration::from_secs(5);
        while !app.opens.running.is_empty() {
            app.receive(&ctx);
            assert!(Instant::now() < until);
            thread::yield_now();
        }
        assert!(started.try_recv().is_err());
        assert_eq!(app.workspace.open.len(), 1);
        assert!(!app.opens.pending());
    }
    #[test]
    fn concurrent_alias_opens_share_the_existing_document_and_keep_unsaved_text() {
        let (dir, ctx, mut app) = app();
        let path = dir.path().join("file.txt");
        std::fs::write(&path, "disk").unwrap();
        app.open(&ctx, Some(path.clone()));
        finish_app_job(&mut app, &ctx);
        let id = app.active().view.id;
        let old = app.active().page.text.clone();
        let index = app.workspace.active;
        app.workspace.open[index].page.text = "new unsaved text".into();
        app.workspace.edit(index, &old).unwrap();
        let mut duplicate = Document::open(app.workspace.editor.id(), &path).unwrap();
        let page = duplicate.page(0).unwrap();
        app.read_open(&ctx, "alias".into(), move || {
            Ok(Action::Add(Box::new(duplicate), page, None))
        });
        finish_app_job(&mut app, &ctx);
        assert_eq!(app.active().view.id, id);
        assert_eq!(app.active().page.text, "new unsaved text");
        assert_eq!(app.workspace.open.len(), 2);
    }
    #[test]
    fn stale_location_pages_cannot_replace_newer_edits() {
        let (_dir, ctx, mut app) = app();
        let page = app.active().page.clone();
        let id = page.info.id;
        let (tx, rx) = mpsc::channel();
        app.read_open(&ctx, "location".into(), move || {
            rx.recv().unwrap();
            Ok(Action::Page(id, page, Some((0, 0))))
        });
        frame(
            &ctx,
            &mut app,
            vec![egui::Event::Text("new content".into())],
        );
        tx.send(()).unwrap();
        finish_app_job(&mut app, &ctx);
        assert_eq!(app.active().page.text, "new content");
        assert!(app.notice.contains("changed while opening"));
    }
}

#[cfg(test)]
mod ordering_tests {
    use super::*;
    use crate::app::tests::finish_app_job;
    #[test]
    fn older_reads_cannot_steal_the_latest_requested_tab() {
        let dir = tempfile::tempdir().unwrap();
        let (workspace, _) = Workspace::restore(dir.path().join("session")).unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        let mut releases = vec![];
        let mut ids = vec![];
        for _ in 0..2 {
            let id = app.workspace.editor.id();
            ids.push(id);
            let (tx, rx) = mpsc::channel();
            releases.push(tx);
            app.read_open(&ctx, "file".into(), move || {
                rx.recv().unwrap();
                let mut doc = Document::empty(id);
                let page = doc.page(0)?;
                Ok(Action::Add(Box::new(doc), page, None))
            });
        }
        releases[1].send(()).unwrap();
        let until = Instant::now() + Duration::from_secs(5);
        while app.active().view.id != ids[1] {
            app.receive(&ctx);
            assert!(Instant::now() < until);
            thread::yield_now();
        }
        releases[0].send(()).unwrap();
        finish_app_job(&mut app, &ctx);
        assert_eq!(app.active().view.id, ids[1]);
        assert!(app.workspace.open.iter().any(|b| b.view.id == ids[0]));
    }
}

#[cfg(test)]
mod remote_location_tests {
    use super::*;
    #[test]
    fn remote_navigation_suffixes_preserve_encoded_colons_in_filenames() {
        let uri = PathBuf::from("hedit-ssh://session/source%3A12.rs");
        assert_eq!(remote_location(&uri), (uri.clone(), None));
        assert_eq!(
            remote_location(&PathBuf::from(format!("{}:42:7", uri.display()))),
            (uri.clone(), Some((42, 7)))
        );
        assert_eq!(
            remote_location(&PathBuf::from(format!("{}:42", uri.display()))),
            (uri, Some((42, 1)))
        );
    }
}
