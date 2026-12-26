//! Transient read-only tabs and worker scheduling.
mod surface;
use super::{Command, HeditApp};
use eframe::egui;
use hedit_broker::viewer::{wire, Demand, Error, Event, Viewer};
use notify::Watcher;
use std::{
    collections::{BTreeMap, VecDeque},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    time::{Duration, Instant},
};

pub(super) const MAX_TABS: usize = 16;
const MAX_TEXTURES: usize = 64;
const TILE: u32 = 512;
const DEBOUNCE: Duration = Duration::from_millis(250);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum TabTarget {
    Text(u64),
    Pdf(u64),
}

#[derive(Clone, Copy)]
pub(super) struct ExistingPdf {
    pub(super) id: u64,
    pub(super) group: Option<u64>,
}

#[derive(Default)]
pub(super) struct Tabs {
    docs: BTreeMap<u64, Document>,
    groups: BTreeMap<u64, Group>,
    next_id: u64,
    running: Option<Running>,
    tiles: VecDeque<Texture>,
    pub(super) text_suspended: bool,
    focused_group: u64,
    #[cfg(test)]
    fixture_publisher: Option<String>,
}

#[derive(Default)]
struct Group {
    tabs: Vec<u64>,
    selected: Option<u64>,
    views: BTreeMap<u64, View>,
}

struct Document {
    path: PathBuf,
    generation: u64,
    displayed: u64,
    opened: bool,
    pages: u32,
    next_pages: u32,
    sizes: BTreeMap<u32, wire::PageSize>,
    prior_sizes: BTreeMap<u32, wire::PageSize>,
    page_errors: BTreeMap<u32, wire::WorkerError>,
    pending: Option<Pending>,
    error: Option<String>,
    changed: Option<Changed>,
    retry_on_change: bool,
    idle: bool,
}

#[derive(Clone, Default)]
struct View {
    page: u32,
    within_page: f64,
    layout_height: f64,
    zoom: Zoom,
    rotation: u16,
    jump: bool,
}

#[derive(Clone, Copy, Default)]
enum Zoom {
    #[default]
    Width,
    Page,
    Fixed(f32),
}

#[derive(PartialEq)]
enum Pending {
    Info(u32),
    Tile(wire::RenderTile),
}

impl Pending {
    fn page(&self) -> u32 {
        match self {
            Self::Info(page) => *page,
            Self::Tile(tile) => tile.page,
        }
    }
}

struct Texture {
    id: u64,
    generation: u64,
    tile: wire::RenderTile,
    image: egui::TextureHandle,
}

struct Changed {
    _lifetime: mpsc::Sender<()>,
    last: Arc<Mutex<Option<Instant>>>,
    policy: Arc<AtomicBool>,
    file_watched: bool,
    policy_watched: bool,
}

impl Changed {
    fn watch(
        path: &Path,
        config: &Path,
        ctx: egui::Context,
    ) -> Option<(Self, notify::RecommendedWatcher, mpsc::Receiver<()>)> {
        let parent = path.parent()?;
        let path = path.to_owned();
        let config = config.canonicalize().unwrap_or_else(|_| config.to_owned());
        let last = Arc::new(Mutex::new(None));
        let events = last.clone();
        let broker_directory = config.join("extensions-broker");
        let record = broker_directory.join("pdf-viewer.json");
        let config_entry = config.clone();
        let policy = Arc::new(AtomicBool::new(false));
        let authority = policy.clone();
        let mut watcher =
            notify::recommended_watcher(move |result: notify::Result<notify::Event>| {
                let Ok(event) = result else {
                    authority.store(true, Ordering::Release);
                    ctx.request_repaint();
                    return;
                };
                if event.need_rescan() {
                    authority.store(true, Ordering::Release);
                    ctx.request_repaint();
                    return;
                }
                if !(event.kind.is_create() || event.kind.is_modify() || event.kind.is_remove()) {
                    return;
                }
                if event.paths.iter().any(|entry| {
                    entry == &record
                        || entry == &config_entry
                        || record.parent() == Some(entry.as_path())
                }) {
                    authority.store(true, Ordering::Release);
                    ctx.request_repaint();
                }
                if event.paths.iter().any(|entry| entry == &path) {
                    if let Ok(mut last) = events.lock() {
                        *last = Some(Instant::now());
                    }
                    ctx.request_repaint_after(DEBOUNCE);
                }
            })
            .ok()?;
        let file_watched = watcher
            .watch(parent, notify::RecursiveMode::NonRecursive)
            .is_ok();
        let record_parent_watched = if broker_directory == parent {
            file_watched
        } else {
            watcher
                .watch(&broker_directory, notify::RecursiveMode::NonRecursive)
                .is_ok()
        };
        let broker_parent_watched = if config == parent {
            file_watched
        } else {
            watcher
                .watch(&config, notify::RecursiveMode::NonRecursive)
                .is_ok()
        };
        let config_parent_watched = config.parent().is_some_and(|ancestor| {
            if ancestor == parent {
                file_watched
            } else {
                watcher
                    .watch(ancestor, notify::RecursiveMode::NonRecursive)
                    .is_ok()
            }
        });
        let policy_watched =
            record_parent_watched && broker_parent_watched && config_parent_watched;
        if !file_watched && !policy_watched {
            return None;
        }
        let (lifetime, stopped) = mpsc::channel();
        Some((
            Self {
                _lifetime: lifetime,
                last,
                policy,
                file_watched,
                policy_watched,
            },
            watcher,
            stopped,
        ))
    }

    fn ready(&self, ctx: &egui::Context) -> bool {
        let Ok(mut last) = self.last.lock() else {
            return false;
        };
        let Some(at) = *last else { return false };
        if let Some(wait) = DEBOUNCE.checked_sub(at.elapsed()) {
            ctx.request_repaint_after(wait);
            return false;
        }
        *last = None;
        true
    }
}

pub(super) enum StartFailure {
    Approval(String),
    Worker(Error),
}

type Start = Result<(Viewer, Option<Changed>), StartFailure>;
struct Running {
    id: u64,
    generation: u64,
    worker: Worker,
    retiring: bool,
}
enum Worker {
    Starting(mpsc::Receiver<Start>),
    Live(Viewer),
}

impl Tabs {
    pub(super) fn group_targets(&self, group: u64) -> impl Iterator<Item = TabTarget> + '_ {
        self.groups
            .get(&group)
            .into_iter()
            .flat_map(|group| group.tabs.iter().copied().map(TabTarget::Pdf))
    }

    pub(super) fn open_paths(&self) -> impl Iterator<Item = (u64, &Path)> {
        self.docs.iter().map(|(&id, doc)| (id, doc.path.as_path()))
    }

    pub(super) fn id_for_path(&self, path: &Path) -> Option<u64> {
        self.docs
            .iter()
            .find_map(|(&id, doc)| (doc.path == path).then_some(id))
    }

    pub(super) fn refused_path(&self, path: &Path) -> bool {
        self.docs
            .values()
            .any(|doc| doc.path == path && !doc.opened && doc.error.is_some())
    }

    pub(super) fn starting(&self) -> bool {
        self.running
            .as_ref()
            .and_then(|running| self.docs.get(&running.id))
            .is_some_and(|doc| doc.displayed == 0 && doc.next_pages == 0 && doc.error.is_none())
    }

    pub(super) fn title(&self, group: u64) -> Option<String> {
        let id = self.active(group)?;
        Some(
            self.docs
                .get(&id)?
                .path
                .file_name()?
                .to_string_lossy()
                .into_owned(),
        )
    }

    pub(super) fn policy_changed(&mut self) {
        self.clear_approval(display_error(Error::Revoked));
    }

    pub(super) fn approval_restored(&mut self) {
        self.reset_approval(None);
    }

    fn clear_approval(&mut self, message: String) {
        self.reset_approval(Some(message));
    }

    fn reset_approval(&mut self, message: Option<String>) {
        self.tiles.clear();
        if let Some(Running {
            worker: Worker::Live(worker),
            ..
        }) = &self.running
        {
            worker.cancel();
        }
        for doc in self.docs.values_mut() {
            doc.generation += 1;
            doc.clear_preview();
            doc.changed = None;
            doc.idle = false;
            doc.retry_on_change = message.is_none();
            doc.error.clone_from(&message);
        }
    }
    pub(super) fn stop(&mut self) {
        if let Some(running) = &mut self.running {
            running.retiring = true;
            if let Worker::Live(worker) = &running.worker {
                worker.cancel();
            }
        }
        self.docs.clear();
        self.groups.clear();
        self.tiles.clear();
    }

    pub(super) fn active(&self, group: u64) -> Option<u64> {
        self.groups.get(&group)?.selected
    }

    fn open(&mut self, group: u64, path: PathBuf, focus: bool) -> Result<(), &'static str> {
        let id = if let Some(id) = self.id_for_path(&path) {
            id
        } else {
            if self.docs.len() == MAX_TABS {
                return Err("Close a PDF tab before opening another.");
            }
            self.next_id += 1;
            self.docs.insert(
                self.next_id,
                Document {
                    path,
                    generation: 1,
                    displayed: 0,
                    opened: false,
                    pages: 0,
                    next_pages: 0,
                    sizes: BTreeMap::new(),
                    prior_sizes: BTreeMap::new(),
                    page_errors: BTreeMap::new(),
                    pending: None,
                    error: None,
                    changed: None,
                    retry_on_change: true,
                    idle: false,
                },
            );
            self.next_id
        };
        let group = self.groups.entry(group).or_default();
        if !group.tabs.contains(&id) {
            group.tabs.push(id);
        }
        if focus {
            group.selected = Some(id);
        }
        Ok(())
    }

    pub(super) fn select_text(&mut self, group: u64) {
        if let Some(group) = self.groups.get_mut(&group) {
            group.selected = None;
        }
    }

    pub(super) fn select_pdf(&mut self, group: u64, id: u64) {
        if let Some(view) = self.groups.get_mut(&group) {
            if view.tabs.contains(&id) {
                view.selected = Some(id);
            }
        }
    }

    fn close(&mut self, group: u64, id: u64) {
        if let Some(group) = self.groups.get_mut(&group) {
            group.tabs.retain(|tab| *tab != id);
            group.views.remove(&id);
            if group.selected == Some(id) {
                group.selected = None;
            }
        }
        if !self.groups.values().any(|group| group.tabs.contains(&id)) {
            self.docs.remove(&id);
            self.tiles.retain(|tile| tile.id != id);
        }
    }

    pub(super) fn regroup(&mut self, groups: &[u64], new_groups: &[u64], from: u64, focus: u64) {
        let Some(&first) = groups.first() else {
            self.stop();
            return;
        };
        let keep_focus = !groups.contains(&from) && groups.contains(&focus);
        let source = self.groups.get(&from).and_then(|group| {
            let id = group.selected?;
            Some((id, group.views.get(&id).cloned().unwrap_or_default()))
        });
        let mut removed = Vec::new();
        self.groups.retain(|group, view| {
            if groups.contains(group) {
                return true;
            }
            removed.push(std::mem::take(view));
            false
        });
        {
            let group = self
                .groups
                .entry(if keep_focus { focus } else { first })
                .or_default();
            for previous in removed {
                for id in previous.tabs {
                    if !group.tabs.contains(&id) {
                        group.tabs.push(id);
                    }
                }
                for (id, view) in previous.views {
                    group.views.entry(id).or_insert(view);
                }
            }
        }
        if let Some((id, view)) = source {
            for &group in new_groups {
                self.groups.entry(group).or_insert_with(|| Group {
                    tabs: vec![id],
                    selected: Some(id),
                    views: BTreeMap::from([(id, view.clone())]),
                });
            }
            if keep_focus {
                let group = self.groups.entry(focus).or_default();
                group.selected = Some(id);
                group.views.insert(id, view);
            }
        }
    }

    pub(super) fn move_active(&mut self, from: u64, to: u64) -> bool {
        let Some(id) = self.active(from) else {
            return false;
        };
        if from == to {
            return true;
        }
        let view = self
            .groups
            .get(&from)
            .and_then(|group| group.views.get(&id))
            .cloned()
            .unwrap_or_default();
        let target = self.groups.entry(to).or_default();
        if !target.tabs.contains(&id) {
            target.tabs.push(id);
        }
        target.selected = Some(id);
        target.views.insert(id, view);
        self.close(from, id);
        true
    }

    fn refresh(&mut self, id: u64) {
        let Some(doc) = self.docs.get_mut(&id) else {
            return;
        };
        if doc.generation == doc.displayed {
            doc.prior_sizes = std::mem::take(&mut doc.sizes);
        }
        doc.reset_work();
        doc.generation += 1;
        doc.error = None;
        doc.retry_on_change = true;
        doc.idle = false;
    }

    fn tick(&mut self, ctx: &egui::Context, config: Option<PathBuf>, selected: Option<u64>) {
        let mut policy_changed = false;
        for doc in self.docs.values() {
            if let Some(changes) = &doc.changed {
                policy_changed |= changes.policy.swap(false, Ordering::AcqRel);
            }
        }
        if policy_changed {
            self.policy_changed();
        }
        if let Some(id) = selected {
            if self.docs.get(&id).is_some_and(|doc| {
                doc.retry_on_change
                    && doc
                        .changed
                        .as_ref()
                        .is_some_and(|changed| changed.ready(ctx))
            }) {
                self.refresh(id);
            }
        }
        if let Some(mut running) = self.running.take() {
            running.retiring |= selected != Some(running.id)
                || !self
                    .docs
                    .get(&running.id)
                    .is_some_and(|doc| doc.generation == running.generation);
            let current = !running.retiring;
            match &running.worker {
                Worker::Starting(rx) => match rx.try_recv() {
                    Ok(Ok((worker, watch))) => {
                        if current {
                            if let Some(watch) = watch {
                                self.docs.get_mut(&running.id).unwrap().changed = Some(watch);
                            }
                        } else {
                            worker.cancel();
                        }
                        running.worker = Worker::Live(worker);
                        self.running = Some(running);
                        // Opened or the terminal status may already be queued if
                        // the worker's wake was coalesced with the handoff wake.
                        ctx.request_repaint();
                    }
                    Ok(Err(StartFailure::Approval(message))) if current => {
                        self.clear_approval(message);
                    }
                    Ok(Err(StartFailure::Worker(error))) if current => {
                        self.worker_error(running.id, error);
                    }
                    Err(mpsc::TryRecvError::Empty) => self.running = Some(running),
                    Err(mpsc::TryRecvError::Disconnected) if current => {
                        self.docs
                            .get_mut(&running.id)
                            .unwrap()
                            .fail("The PDF Viewer could not start.".into());
                    }
                    _ => {}
                },
                Worker::Live(worker) => {
                    if !current {
                        worker.cancel();
                    }
                    let mut uploaded = false;
                    if current {
                        let doc = self.docs.get_mut(&running.id).unwrap();
                        while let Some(event) = worker.take() {
                            match event {
                                Event::Opened { pages } => {
                                    doc.opened = true;
                                    doc.next_pages = pages;
                                }
                                Event::PageInfo { rows, .. } => {
                                    for row in rows {
                                        doc.sizes.insert(row.page, row);
                                    }
                                    doc.pending = None;
                                }
                                Event::Rejected(error) => {
                                    doc.rejected(error);
                                }
                                Event::Tile { request, tile } => {
                                    let rect = request.rect;
                                    let image = egui::ColorImage::from_rgba_unmultiplied(
                                        [rect.width as usize, rect.height as usize],
                                        tile.rgba(),
                                    );
                                    if self.tiles.len() == MAX_TEXTURES {
                                        self.tiles.pop_front();
                                    }
                                    self.tiles.push_back(Texture {
                                        id: running.id,
                                        generation: running.generation,
                                        tile: request,
                                        image: ctx.load_texture(
                                            "PDF page tile",
                                            image,
                                            egui::TextureOptions::LINEAR,
                                        ),
                                    });
                                    doc.pending = None;
                                    if doc.displayed != running.generation {
                                        doc.displayed = running.generation;
                                        doc.pages = doc.next_pages;
                                        doc.prior_sizes.clear();
                                        self.tiles.retain(|tile| {
                                            tile.id != running.id
                                                || tile.generation == running.generation
                                        });
                                    }
                                    uploaded = true;
                                    break;
                                }
                            }
                        }
                    }
                    if let Some(result) = worker.finished() {
                        if let Some(doc) = self.docs.get_mut(&running.id) {
                            if !current && doc.displayed != doc.generation {
                                doc.reset_work();
                            } else {
                                doc.pending = None;
                            }
                            // A live worker rechecks approval. Once it exits,
                            // keep a preview only if changes to its approval
                            // record can still reach the UI.
                            if doc.displayed != 0
                                && !doc
                                    .changed
                                    .as_ref()
                                    .is_some_and(|watch| watch.policy_watched)
                            {
                                self.tiles.retain(|tile| tile.id != running.id);
                                doc.clear_preview();
                                if current && result.is_ok() {
                                    doc.error.get_or_insert_with(|| {
                                        "Reload to render this PDF. Approval monitoring is unavailable.".into()
                                    });
                                }
                            }
                            if current {
                                doc.idle = result.is_ok();
                            }
                        }
                        // A retired worker can report revocation after a new
                        // approval has already cleared its cached previews.
                        if result == Err(Error::Revoked)
                            && self.docs.contains_key(&running.id)
                            && (current || self.docs.values().any(|doc| doc.displayed != 0))
                        {
                            self.policy_changed();
                        } else if current {
                            if let Err(error) = result {
                                self.worker_error(running.id, error);
                            }
                        }
                    } else {
                        if uploaded {
                            ctx.request_repaint();
                        }
                        self.running = Some(running);
                    }
                }
            }
        }
        let Some(id) = selected else { return };
        if self.running.is_some() {
            return;
        }
        let Some(doc) = self.docs.get_mut(&id) else {
            return;
        };
        if doc.error.is_some() || doc.idle {
            return;
        }
        let Some(config) = config else {
            doc.error = Some("The PDF Viewer requires a user configuration folder.".into());
            return;
        };
        // A retired session's valid textures remain available while preparing
        // a fresh lease. Clear metadata that belonged to an incomplete reload.
        if doc.displayed == doc.generation {
            doc.prior_sizes = std::mem::take(&mut doc.sizes);
            doc.generation += 1;
        }
        doc.reset_work();
        let generation = doc.generation;
        let path = doc.path.clone();
        let wake = ctx.clone();
        let needs_watch = !doc
            .changed
            .as_ref()
            .is_some_and(|watch| watch.file_watched && watch.policy_watched);
        #[cfg(test)]
        let fixture_publisher = self.fixture_publisher.clone();
        let (send, receive) = mpsc::sync_channel(1);
        if std::thread::Builder::new()
            .name("hedit-pdf-open".into())
            .spawn(move || {
                // Keep a complete watcher across worker generations so a
                // replacement cannot discard an unconsumed change event.
                let (watch, watch_owner) = needs_watch
                    .then(|| Changed::watch(&path, &config, wake.clone()))
                    .flatten()
                    .map_or((None, None), |(state, watcher, stopped)| {
                        (Some(state), Some((watcher, stopped)))
                    });
                let result = super::extensions::start_pdf(
                    config,
                    id,
                    generation,
                    path,
                    wake.clone(),
                    #[cfg(test)]
                    fixture_publisher,
                )
                .map(|worker| (worker, watch));
                let approved = result.is_ok();
                let sent = send.send(result).is_ok();
                wake.request_repaint();
                if approved && sent {
                    if let Some((_watcher, stopped)) = watch_owner {
                        // The document owns only the lifetime signal. Native
                        // watcher teardown stays on the background thread.
                        let _ = stopped.recv();
                    }
                }
            })
            .is_err()
        {
            doc.fail("The PDF Viewer could not start.".into());
            return;
        }
        self.running = Some(Running {
            id,
            generation,
            worker: Worker::Starting(receive),
            retiring: false,
        });
    }

    fn worker_error(&mut self, id: u64, error: Error) {
        if error == Error::Revoked {
            self.policy_changed();
        } else if let Some(doc) = self.docs.get_mut(&id) {
            doc.retry_on_change = matches!(
                error,
                Error::Preparation | Error::Worker(wire::WorkerError::InvalidPdf)
            );
            doc.fail(display_error(error));
        }
    }
}

impl Document {
    fn page_count(&self) -> u32 {
        if self.next_pages == 0 {
            self.pages
        } else {
            self.next_pages
        }
    }

    fn reset_work(&mut self) {
        self.next_pages = 0;
        self.sizes.clear();
        self.page_errors.clear();
        self.pending = None;
    }

    fn fail(&mut self, message: String) {
        if self.generation != self.displayed {
            self.reset_work();
        }
        self.error = Some(message);
    }

    fn clear_preview(&mut self) {
        self.displayed = 0;
        self.pages = 0;
        self.prior_sizes.clear();
        self.reset_work();
    }

    fn rejected(&mut self, error: wire::WorkerError) {
        use wire::WorkerError::*;
        let pending = self.pending.take();
        if matches!(
            error,
            GeometryLimit | RenderFailed | UnsupportedFeature | PageOutOfRange
        ) {
            if let Some(pending) = pending {
                self.page_errors.insert(pending.page(), error);
                return;
            }
        }
        self.fail(display_error(Error::Worker(error)));
    }
}

pub(super) fn is_pdf(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
}

pub(super) fn display_error(error: Error) -> String {
    use wire::WorkerError;
    match error {
        Error::Busy => "The PDF worker is busy. Retry shortly.",
        Error::Unavailable => "The confined PDF worker could not start.",
        Error::Preparation => "The local PDF snapshot or approved worker could not be verified.",
        Error::TimedOut => "The PDF worker exceeded its time limit.",
        Error::ResourceLimit
        | Error::Worker(
            WorkerError::ResourceLimit | WorkerError::InputLimit | WorkerError::GeometryLimit,
        ) => "This PDF exceeds the viewer's resource or geometry limits.",
        Error::Worker(WorkerError::EncryptedUnsupported) => "Encrypted PDFs are unsupported.",
        Error::Worker(WorkerError::InvalidPdf) => {
            "The PDF is invalid, incomplete, or has a damaged cross-reference table."
        }
        Error::Revoked => "PDF Viewer approval changed. Review it in Settings → Extensions.",
        Error::Unsupported | Error::Worker(WorkerError::ProtocolMismatch) => {
            "The PDF worker uses an incompatible protocol."
        }
        Error::InvalidReply | Error::InvalidRequest => {
            "The PDF viewer rejected an invalid page exchange."
        }
        Error::Cancelled => "PDF rendering was cancelled.",
        Error::Crashed => "The PDF worker stopped unexpectedly.",
        Error::Worker(_) => "The PDF worker could not render this page.",
    }
    .into()
}

impl HeditApp {
    pub(super) fn tab_target(&self) -> TabTarget {
        self.pdf_tabs
            .active(self.panes.focused_id())
            .map_or_else(|| TabTarget::Text(self.active().view.id), TabTarget::Pdf)
    }

    pub(super) fn showing_pdf(&self) -> bool {
        matches!(self.tab_target(), TabTarget::Pdf(_))
    }

    pub(super) fn opened_pdf(
        &mut self,
        ctx: &egui::Context,
        group: u64,
        path: PathBuf,
        focus: bool,
    ) -> Result<(), String> {
        self.pdf_tabs.open(group, path, focus)?;
        if focus {
            self.focus_pdf(ctx);
        }
        ctx.request_repaint();
        Ok(())
    }

    pub(super) fn focus_pdf(&mut self, ctx: &egui::Context) {
        self.leave_review();
        self.terminal.release_input();
        self.focus_editor = false;
        self.pdf_tabs.text_suspended = true;
        self.opens.interrupt_focus();
        ctx.memory_mut(|mem| {
            if let Some(id) = mem.focused() {
                mem.surrender_focus(id);
            }
        });
    }

    pub(super) fn pdf_tick(&mut self, ctx: &egui::Context) {
        let selected = match self.tab_target() {
            TabTarget::Pdf(id) => Some(id),
            _ => None,
        };
        self.pdf_tabs.text_suspended = selected.is_some();
        self.pdf_tabs.focused_group = self.panes.focused_id();
        self.pdf_tabs
            .tick(ctx, self.settings_files.dir.clone(), selected);
    }

    pub(super) fn pdf_tabs(&mut self, ui: &mut egui::Ui, pane: usize) -> bool {
        let group = self.panes.group_id(pane);
        let Some(view) = self.pdf_tabs.groups.get(&group) else {
            return false;
        };
        let mut select = None;
        let mut close = None;
        for &id in &view.tabs {
            let Some(doc) = self.pdf_tabs.docs.get(&id) else {
                continue;
            };
            ui.horizontal(|ui| {
                let title = doc.path.file_name().unwrap_or_default().to_string_lossy();
                if ui
                    .selectable_label(view.selected == Some(id), title)
                    .on_hover_text(doc.path.display().to_string())
                    .clicked()
                {
                    select = Some(id);
                }
                if super::controls::close_button(ui, "Close PDF tab").clicked() {
                    close = Some(id);
                }
            });
        }
        if let Some(id) = close {
            self.pdf_tabs.close(group, id);
        }
        if let Some(id) = select.filter(|id| Some(*id) != close) {
            if self.panes.focused != pane {
                self.focus_group(pane, false);
            }
            self.pdf_tabs.select_pdf(group, id);
            self.focus_pdf(ui.ctx());
            return true;
        }
        false
    }

    pub(super) fn pdf_pane(&mut self, ui: &mut egui::Ui, pane: usize) -> bool {
        let group = self.panes.group_id(pane);
        let Some(id) = self.pdf_tabs.active(group) else {
            return false;
        };
        if self.pdf_tabs.show(ui, group, id, &self.theme) {
            self.open_preferences(super::preferences::PreferencesPage::Extensions);
        }
        true
    }

    pub(super) fn close_pdf(&mut self, ctx: &egui::Context) -> bool {
        let group = self.panes.focused_id();
        let Some(id) = self.pdf_tabs.active(group) else {
            return false;
        };
        self.pdf_tabs.close(group, id);
        self.focus_editor = true;
        ctx.request_repaint();
        true
    }

    pub(super) fn pdf_shortcuts(&mut self, ctx: &egui::Context) {
        if self.handle_chords(ctx) {
            return;
        }
        self.escape(ctx);
        if self.dispatch_configured_keys(ctx, false, true) {
            return;
        }
        if self.dispatch_default_keys(
            ctx,
            &[
                Command::Open,
                Command::Close,
                Command::Switcher,
                Command::New,
                Command::Settings,
                Command::Quit,
                Command::Palette,
            ],
        ) {
            return;
        }
        self.tab_shortcuts(ctx);
        if self.palette || ctx.egui_wants_keyboard_input() {
            return;
        }
        let group = self.panes.focused_id();
        if let Some(state) = self.pdf_tabs.groups.get_mut(&group) {
            if let Some(id) = state.selected {
                let count = self.pdf_tabs.docs[&id].page_count();
                let view = state.views.entry(id).or_default();
                for (key, page) in [
                    (egui::Key::Home, 0),
                    (egui::Key::End, count.saturating_sub(1)),
                    (egui::Key::PageUp, view.page.saturating_sub(1)),
                    (
                        egui::Key::PageDown,
                        (view.page + 1).min(count.saturating_sub(1)),
                    ),
                ] {
                    if super::tab_switch::take_exact(ctx, egui::Modifiers::NONE, key) {
                        view.page = page;
                        view.within_page = 0.0;
                        view.jump = true;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
