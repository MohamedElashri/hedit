//! Bounded native watches. The UI receives a coalesced signal, never a queue of paths.
use super::*;
use notify::{event::ModifyKind, Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::sync::{atomic::AtomicU64, mpsc::SyncSender, Mutex};
use std::{
    collections::{BTreeSet, HashSet},
    ops::Bound::{Included, Unbounded},
    path::Path,
};

const MAX_DIRECTORIES: usize = 1024;
const MAX_PATH_BYTES: usize = 1024 * 1024;
const MAX_SCAN: Duration = Duration::from_secs(2);
const SETTLE: Duration = Duration::from_millis(180);
const MAX_DELAY: Duration = Duration::from_secs(1);
const RESCAN_DELAY: Duration = Duration::from_secs(1);
const MAX_TOPOLOGY_PATHS: usize = 64;

#[derive(Clone, Default, PartialEq, Eq)]
struct Configuration {
    roots: Vec<String>,
    files: Vec<String>,
    excludes: Vec<String>,
    metadata: Vec<String>,
}
impl Configuration {
    fn matches(&self, app: &HeditApp) -> bool {
        self.metadata == app.explorer.badges.metadata
            && self.excludes == app.settings.folder_exclude_patterns
            && self.roots.len() == app.workspace.folders.len()
            && self
                .roots
                .iter()
                .zip(&app.workspace.folders)
                .all(|(a, b)| *a == b.path)
            && self.files.iter().map(String::as_str).eq(app
                .workspace
                .open
                .iter()
                .filter_map(|b| b.page.info.path.as_deref()))
    }
    fn from_app(app: &HeditApp) -> Self {
        Self {
            roots: app
                .workspace
                .folders
                .iter()
                .map(|f| f.path.clone())
                .collect(),
            files: app
                .workspace
                .open
                .iter()
                .filter_map(|b| b.page.info.path.clone())
                .collect(),
            excludes: app.settings.folder_exclude_patterns.clone(),
            metadata: app.explorer.badges.metadata.clone(),
        }
    }
    fn normalized(mut self) -> Self {
        for path in self
            .roots
            .iter_mut()
            .chain(self.files.iter_mut())
            .chain(self.metadata.iter_mut())
        {
            let source = std::path::Path::new(path);
            let canonical = std::fs::canonicalize(source).ok().or_else(|| {
                let parent = std::fs::canonicalize(source.parent()?).ok()?;
                Some(parent.join(source.file_name()?))
            });
            if let Some(canonical) = canonical.and_then(|p| p.to_str().map(str::to_owned)) {
                *path = canonical;
            }
        }
        self
    }
    fn namespace_relevant(&self, path: &std::path::Path) -> bool {
        self.roots.iter().any(|root| {
            path.starts_with(root)
                && !self
                    .metadata
                    .iter()
                    .any(|m| path.starts_with(m) && !std::path::Path::new(root).starts_with(m))
        })
    }
    fn relevant(&self, path: &std::path::Path) -> bool {
        self.metadata.iter().any(|d| path.starts_with(d))
            || self.files.iter().any(|f| path == std::path::Path::new(f))
            || self
                .roots
                .iter()
                .any(|r| path.starts_with(r) || std::path::Path::new(r).starts_with(path))
    }
}
#[derive(Default)]
struct Signals {
    epoch: AtomicU64,
    events: AtomicU64,
    catalogue: AtomicBool,
    awake: AtomicBool,
    stop: AtomicBool,
}
impl Signals {
    fn changed(&self, ctx: &egui::Context) {
        self.events.fetch_add(1, Ordering::AcqRel);
        if !self.awake.swap(true, Ordering::AcqRel) {
            ctx.request_repaint();
        }
    }
}

fn settle_delay(first: Instant, last: Instant, now: Instant) -> Duration {
    SETTLE
        .saturating_sub(now.saturating_duration_since(last))
        .min(MAX_DELAY.saturating_sub(now.saturating_duration_since(first)))
}

#[derive(Default)]
struct TopologyChanges {
    pending: Option<(Instant, Instant)>,
    paths: BTreeSet<PathBuf>,
    rescan: bool,
}

impl TopologyChanges {
    fn record(&mut self, paths: &[PathBuf], now: Instant) {
        self.pending.get_or_insert((now, now)).1 = now;
        if self.rescan {
            return;
        }
        for path in paths {
            self.paths.insert(path.clone());
            if self.paths.len() > MAX_TOPOLOGY_PATHS {
                break;
            }
        }
        if paths.is_empty() || self.paths.len() > MAX_TOPOLOGY_PATHS {
            self.rescan = true;
            self.paths.clear();
        }
    }

    fn delay(&self, now: Instant, last_scan: Instant) -> Option<Duration> {
        self.pending.map(|(first, last)| {
            settle_delay(first, last, now)
                .max(RESCAN_DELAY.saturating_sub(now.saturating_duration_since(last_scan)))
        })
    }

    fn needs_scan(&self, watched: &BTreeSet<PathBuf>, limited: bool) -> bool {
        self.rescan
            || self.paths.iter().any(|path| {
                if watched
                    .range::<Path, _>((Included(path.as_path()), Unbounded))
                    .next()
                    .is_some_and(|directory| directory.starts_with(path))
                {
                    return true;
                }
                // A regular file or a staging directory gone by now does not
                // change which directories need watches when coverage is complete.
                match std::fs::symlink_metadata(path) {
                    Ok(metadata) => metadata.is_dir(),
                    Err(error) => limited || error.kind() != std::io::ErrorKind::NotFound,
                }
            })
    }
}

#[derive(Default)]
struct Mailbox {
    request: (u64, Configuration),
    status: Option<(u64, String)>,
    topology: TopologyChanges,
}
struct Worker {
    tx: SyncSender<()>,
    mailbox: Arc<Mutex<Mailbox>>,
    signals: Arc<Signals>,
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.signals.stop.store(true, Ordering::Release);
        let _ = self.tx.try_send(());
    }
}
#[derive(Default)]
pub(super) struct State {
    configuration: Option<Configuration>,
    worker: Option<Worker>,
    epoch: u64,
    seen: u64,
    pending: Option<(Instant, Instant)>,
    pub status: String,
    catalogue_changed: bool,
    remote_namespace: Option<(u64, u64)>,
    remote_sources: u64,
}
impl State {
    pub(super) fn retry(&mut self) {
        self.configuration = None;
    }
    fn poll(&mut self, ctx: &egui::Context, now: Instant) -> bool {
        let Some(worker) = &self.worker else {
            return false;
        };
        if let Ok(mut mailbox) = worker.mailbox.try_lock() {
            if let Some((epoch, status)) = mailbox.status.take() {
                if epoch == self.epoch {
                    self.status = status;
                }
            }
        }
        let events = worker.signals.events.load(Ordering::Acquire);
        if events != self.seen {
            self.seen = events;
            match &mut self.pending {
                Some((_, last)) => *last = now,
                None => self.pending = Some((now, now)),
            }
        }
        let Some((first, last)) = self.pending else {
            return false;
        };
        let due = settle_delay(first, last, now);
        if !due.is_zero() {
            ctx.request_repaint_after(due);
            return false;
        }
        self.pending = None;
        self.catalogue_changed = worker.signals.catalogue.swap(false, Ordering::AcqRel);
        worker.signals.awake.store(false, Ordering::Release);
        if worker.signals.events.load(Ordering::Acquire) != self.seen {
            ctx.request_repaint();
        }
        true
    }
    fn configure(&mut self, ctx: &egui::Context, configuration: Configuration) {
        self.epoch = self.epoch.wrapping_add(1);
        self.pending = None;
        if self.worker.is_none() {
            let signals = Arc::new(Signals::default());
            let mailbox = Arc::new(Mutex::new(Mailbox::default()));
            let (tx, rx) = mpsc::sync_channel(1);
            let (state, messages, wake, signal, callback_tx) = (
                signals.clone(),
                mailbox.clone(),
                ctx.clone(),
                signals.clone(),
                tx.clone(),
            );
            match thread::Builder::new()
                .name("hedit-workspace-watch".into())
                .spawn(move || run(state, messages, wake, rx, callback_tx))
            {
                Ok(_) => {
                    self.worker = Some(Worker {
                        tx,
                        signals: signal,
                        mailbox,
                    })
                }
                Err(error) => {
                    self.status =
                        format!("Automatic refresh unavailable: {error}. Use Refresh folder.");
                    self.configuration = Some(configuration);
                    return;
                }
            }
        }
        let worker = self.worker.as_ref().unwrap();
        worker.signals.epoch.store(self.epoch, Ordering::Release);
        {
            let mut mailbox = worker.mailbox.lock().unwrap_or_else(|e| e.into_inner());
            mailbox.request = (self.epoch, configuration.clone());
            mailbox.topology = TopologyChanges::default();
        }
        let _ = worker.tx.try_send(());
        self.configuration = Some(configuration);
        self.status = "Starting automatic refresh…".into();
    }
}
fn topology(kind: EventKind) -> bool {
    matches!(
        kind,
        EventKind::Create(_)
            | EventKind::Remove(_)
            | EventKind::Modify(ModifyKind::Name(_))
            | EventKind::Any
            | EventKind::Other
    )
}
fn interesting(event: &Event, configuration: &Configuration) -> bool {
    !matches!(event.kind, EventKind::Access(_))
        && !matches!(
            event.kind,
            EventKind::Modify(ModifyKind::Metadata(
                notify::event::MetadataKind::AccessTime
            ))
        )
        && (event.paths.is_empty() || event.paths.iter().any(|p| configuration.relevant(p)))
}
struct Plan {
    directories: BTreeSet<PathBuf>,
    limited: bool,
}
fn plan(configuration: &Configuration, current: impl Fn() -> bool) -> Plan {
    let started = Instant::now();
    let mut result = Plan {
        directories: BTreeSet::new(),
        limited: false,
    };
    let mut bytes = 0;
    let mut add = |path: PathBuf, result: &mut Plan| {
        if result.directories.contains(&path) {
            return;
        }
        let cost = path.as_os_str().len() * 2 + 128;
        if result.directories.len() >= MAX_DIRECTORIES || bytes + cost > MAX_PATH_BYTES {
            result.limited = true;
            return;
        }
        bytes += cost;
        result.directories.insert(path);
    };
    // Parent watches retain rename/recreate events for roots and atomic file saves.
    for path in configuration.roots.iter().chain(&configuration.files) {
        if let Some(parent) = std::path::Path::new(path).parent() {
            add(parent.to_owned(), &mut result);
        }
    }
    for path in &configuration.metadata {
        add(PathBuf::from(path), &mut result);
    }
    let mut queue = VecDeque::new();
    let mut queued_bytes = 0;
    for root in &configuration.roots {
        if queue.len() >= MAX_DIRECTORIES || queued_bytes + root.len() > MAX_PATH_BYTES {
            result.limited = true;
            continue;
        }
        queued_bytes += root.len();
        queue.push_back(PathBuf::from(root));
    }
    let mut seen = HashSet::new();
    while let Some(path) = queue.pop_front() {
        queued_bytes = queued_bytes.saturating_sub(path.as_os_str().len());
        if !current() {
            break;
        }
        if started.elapsed() >= MAX_SCAN || result.directories.len() >= MAX_DIRECTORIES {
            result.limited = true;
            break;
        }
        if !seen.insert(path.clone()) {
            continue;
        }
        add(path.clone(), &mut result);
        let Ok(listing) = hedit::folder::read_directory(path) else {
            continue;
        };
        result.limited |= listing.truncated;
        for entry in listing.entries {
            if entry.is_directory && !entry.is_symlink {
                if queue.len() + seen.len() >= MAX_DIRECTORIES
                    || queued_bytes + entry.path.len() > MAX_PATH_BYTES
                {
                    result.limited = true;
                    continue;
                }
                queued_bytes += entry.path.len();
                queue.push_back(PathBuf::from(entry.path));
            }
        }
    }
    result
}
fn run(
    signals: Arc<Signals>,
    mailbox: Arc<Mutex<Mailbox>>,
    ctx: egui::Context,
    rx: Receiver<()>,
    tx: SyncSender<()>,
) {
    let mut active: Option<RecommendedWatcher> = None;
    let mut epoch = 0;
    let mut last_scan = Instant::now() - RESCAN_DELAY;
    let mut watched = BTreeSet::new();
    let mut limited = false;
    loop {
        let delay = {
            let mailbox = mailbox.lock().unwrap_or_else(|e| e.into_inner());
            if mailbox.request.0 != epoch {
                Some(Duration::ZERO)
            } else {
                mailbox.topology.delay(Instant::now(), last_scan)
            }
        };
        let wait = if let Some(delay) = delay {
            rx.recv_timeout(delay).map(|_| ()).or_else(|e| {
                if matches!(e, mpsc::RecvTimeoutError::Timeout) {
                    Ok(())
                } else {
                    Err(e)
                }
            })
        } else {
            rx.recv().map_err(|_| mpsc::RecvTimeoutError::Disconnected)
        };
        if wait.is_err() || signals.stop.load(Ordering::Acquire) {
            break;
        }
        let (wanted, configuration, changes) = {
            let mut mailbox = mailbox.lock().unwrap_or_else(|e| e.into_inner());
            if mailbox.request.0 == epoch
                && mailbox.topology.delay(Instant::now(), last_scan) != Some(Duration::ZERO)
            {
                continue;
            }
            let (wanted, configuration) = mailbox.request.clone();
            (wanted, configuration, std::mem::take(&mut mailbox.topology))
        };
        if epoch == wanted && !changes.needs_scan(&watched, limited) {
            continue;
        }
        let configuration = configuration.normalized();
        epoch = wanted;
        let current = || {
            !signals.stop.load(Ordering::Acquire) && signals.epoch.load(Ordering::Acquire) == wanted
        };
        let signal = signals.clone();
        let wake = ctx.clone();
        let callback_configuration = configuration.clone();
        let sender = tx.clone();
        let changes = mailbox.clone();
        let mut next = match RecommendedWatcher::new(
            move |event: notify::Result<Event>| {
                if signal.epoch.load(Ordering::Acquire) != wanted
                    || signal.stop.load(Ordering::Acquire)
                {
                    return;
                }
                let (structural, catalogue): (Option<&[PathBuf]>, bool) = match &event {
                    Ok(event) if interesting(event, &callback_configuration) => {
                        let needs_rescan = event.need_rescan();
                        let namespace = event.paths.is_empty()
                            || event
                                .paths
                                .iter()
                                .any(|path| callback_configuration.namespace_relevant(path));
                        let catalogue = needs_rescan || (topology(event.kind) && namespace);
                        let structural = if needs_rescan {
                            Some(&[][..])
                        } else if topology(event.kind)
                            && (namespace
                                || event.paths.iter().any(|p| {
                                    callback_configuration
                                        .metadata
                                        .iter()
                                        .any(|m| p == Path::new(m))
                                }))
                        {
                            Some(if matches!(event.kind, EventKind::Any | EventKind::Other) {
                                &[][..]
                            } else {
                                &event.paths[..]
                            })
                        } else {
                            None
                        };
                        (structural, catalogue)
                    }
                    Ok(_) => return,
                    Err(_) => (Some(&[]), true),
                };
                if catalogue {
                    signal.catalogue.store(true, Ordering::Release);
                }
                if let Some(paths) = structural {
                    let mut mailbox = changes.lock().unwrap_or_else(|e| e.into_inner());
                    if mailbox.request.0 != wanted {
                        return;
                    }
                    mailbox.topology.record(paths, Instant::now());
                    drop(mailbox);
                    let _ = sender.try_send(());
                }
                signal.changed(&wake);
            },
            notify::Config::default().with_follow_symlinks(false),
        ) {
            Ok(watcher) => watcher,
            Err(error) => {
                mailbox.lock().unwrap_or_else(|e| e.into_inner()).status = Some((wanted, format!("Automatic refresh unavailable: {error}. Refresh folder or refocus to update.")));
                ctx.request_repaint();
                continue;
            }
        };
        let plan = plan(&configuration, current);
        let mut failed = 0;
        for path in &plan.directories {
            if !current() {
                break;
            }
            if next.watch(path, RecursiveMode::NonRecursive).is_err() {
                failed += 1;
            }
        }
        if !current() {
            continue;
        }
        // Install the replacement before releasing old watches, avoiding a refresh gap.
        active.replace(next);
        last_scan = Instant::now();
        let status = if plan.limited || failed > 0 {
            format!("Automatic refresh: {} folders · limited coverage. Refocus or Refresh folder for a full refresh.", plan.directories.len().saturating_sub(failed))
        } else {
            format!("Automatic refresh: {} folders", plan.directories.len())
        };
        watched = plan.directories;
        limited = plan.limited || failed > 0;
        mailbox.lock().unwrap_or_else(|e| e.into_inner()).status = Some((wanted, status));
        signals.catalogue.store(true, Ordering::Release);
        signals.changed(&ctx);
    }
}
impl HeditApp {
    pub(super) fn poll_workspace_watch(&mut self, ctx: &egui::Context) {
        if let Some(remote) = self.workspace.remote.clone() {
            self.poll_remote_workspace_watch(&remote);
            return;
        }
        if !self.settings.auto_refresh_workspace {
            self.workspace_watch = State::default();
            return;
        }
        if self
            .workspace_watch
            .configuration
            .as_ref()
            .is_none_or(|c| !c.matches(self))
        {
            let configuration = Configuration::from_app(self);
            if configuration.roots.is_empty() && configuration.files.is_empty() {
                self.workspace_watch = State::default();
                return;
            }
            self.workspace_watch.configure(ctx, configuration);
        }
        let changed = self.workspace_watch.poll(ctx, Instant::now());
        let refocused = quality::refocused(ctx);
        if (changed && self.workspace_watch.catalogue_changed) || refocused {
            self.project.invalidate();
        }
        if changed || refocused {
            self.invalidate_notebook_review();
            self.workspace_symbols = Default::default();
            self.explorer.badges.invalidate();
            self.poll_at = Instant::now() - Duration::from_secs(1);
        }
    }

    fn poll_remote_workspace_watch(&mut self, remote: &hedit::remote::Connection) {
        use hedit_remote::protocol::WatchMode;

        let enabled = self.settings.auto_refresh_workspace && !self.workspace.folders.is_empty();
        let status = remote.watch_workspace(enabled);
        let seen = &mut self.workspace_watch.remote_namespace;
        if !enabled {
            *seen = None;
            self.workspace_watch.status = "Automatic folder refresh is off.".into();
        } else if let Some((epoch, status)) = status {
            let current = (epoch, status.generation);
            if status.mode != WatchMode::Starting && *seen != Some(current) {
                *seen = Some(current);
                self.project.invalidate();
                self.explorer.badges.invalidate();
                self.invalidate_notebook_review();
            }
            self.workspace_watch.status = match status.mode {
                WatchMode::Starting => "Starting automatic SSH refresh…",
                WatchMode::Native => "Automatic refresh from the SSH host",
                WatchMode::Polling => "Automatic refresh checks the SSH host every five seconds",
                WatchMode::Limited => {
                    "Automatic SSH refresh has limited coverage. Use Refresh folders to rescan."
                }
                WatchMode::Unavailable => {
                    "Automatic SSH refresh is unavailable. Use Refresh folders to rescan."
                }
            }
            .into();
        } else {
            self.workspace_watch.status = if remote.status().0 {
                "Starting automatic SSH refresh…"
            } else {
                "Automatic SSH refresh resumes after reconnecting"
            }
            .into();
        }
        let sources = remote.source_change_generation();
        if sources != self.workspace_watch.remote_sources {
            self.workspace_watch.remote_sources = sources;
            self.invalidate_notebook_review();
            self.poll_at = Instant::now() - Duration::from_secs(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tests::finish_app_job;
    fn fixture() -> (tempfile::TempDir, egui::Context, HeditApp) {
        let dir = tempfile::tempdir().unwrap();
        settings_store::TEST_CONFIG_DIR.with(|p| *p.borrow_mut() = Some(dir.path().join("config")));
        let (workspace, _) = Workspace::restore(dir.path().join("session")).unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        app.choose_terminal(false);
        (dir, ctx, app)
    }
    fn wait(mut ready: impl FnMut() -> bool) {
        let start = Instant::now();
        while !ready() {
            assert!(
                start.elapsed() < Duration::from_secs(15),
                "native watch did not deliver an update"
            );
            thread::sleep(Duration::from_millis(10));
        }
    }
    #[test]
    fn event_floods_are_coalesced_with_a_maximum_latency_and_no_idle_work() {
        let ctx = egui::Context::default();
        let signals = Arc::new(Signals::default());
        let (tx, _rx) = mpsc::sync_channel(1);
        let mut state = State {
            worker: Some(Worker {
                tx,
                signals: signals.clone(),
                mailbox: Arc::new(Mutex::new(Mailbox::default())),
            }),
            ..Default::default()
        };
        let start = Instant::now();
        for _ in 0..10_000 {
            signals.changed(&ctx);
        }
        assert!(!state.poll(&ctx, start));
        for step in 1..10 {
            signals.changed(&ctx);
            assert!(!state.poll(&ctx, start + Duration::from_millis(step * 100)));
        }
        signals.changed(&ctx);
        assert!(state.poll(&ctx, start + MAX_DELAY));
        assert!(!state.poll(&ctx, start + MAX_DELAY + SETTLE));
        assert!(!signals.awake.load(Ordering::Acquire));
    }
    #[test]
    fn data_events_keep_filename_caches_warm() {
        let (_dir, ctx, mut app) = fixture();
        let signals = Arc::new(Signals::default());
        let (tx, _rx) = mpsc::sync_channel(1);
        app.workspace_watch = State {
            configuration: Some(Configuration::from_app(&app)),
            worker: Some(Worker {
                tx,
                signals: signals.clone(),
                mailbox: Arc::new(Mutex::new(Mailbox::default())),
            }),
            ..Default::default()
        };
        app.project.search = Some(Ok(hedit::folder::QuickOpen {
            entries: vec![],
            truncated: false,
            skipped_directories: 0,
        }));
        signals.changed(&ctx);
        app.poll_workspace_watch(&ctx);
        let past = Instant::now() - MAX_DELAY;
        app.workspace_watch.pending = Some((past, past));
        app.poll_workspace_watch(&ctx);
        assert!(app.project.search.is_some());
        signals.catalogue.store(true, Ordering::Release);
        signals.changed(&ctx);
        app.poll_workspace_watch(&ctx);
        app.workspace_watch.pending = Some((past, past));
        app.poll_workspace_watch(&ctx);
        assert!(app.project.search.is_none());
    }
    #[test]
    fn access_events_and_unrelated_parent_entries_do_not_invalidate_the_workspace() {
        let root = std::env::temp_dir().join("hedit-watch-root");
        let configuration = Configuration {
            roots: vec![root.to_string_lossy().into_owned()],
            ..Default::default()
        };
        let create =
            |path| Event::new(EventKind::Create(notify::event::CreateKind::File)).add_path(path);
        assert!(interesting(
            &create(root.join("src/new.rs")),
            &configuration
        ));
        assert!(!interesting(
            &create(root.with_file_name("unrelated.txt")),
            &configuration
        ));
        assert!(!interesting(
            &Event::new(EventKind::Access(notify::event::AccessKind::Any)).add_path(root),
            &configuration
        ));
    }

    #[test]
    fn settled_file_saves_keep_the_current_directory_watches() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        let existing = root.join("existing");
        std::fs::create_dir(&existing).unwrap();
        let watched = BTreeSet::from([root.clone(), existing.clone()]);
        let file = root.join("file.txt");
        std::fs::write(&file, "saved\n").unwrap();
        let staging = root.join(".hedit-save-test");
        let now = Instant::now();
        let mut changes = TopologyChanges::default();
        changes.record(&[file, staging.clone()], now);
        assert_eq!(changes.delay(now, now - RESCAN_DELAY), Some(SETTLE));
        assert!(!changes.needs_scan(&watched, false));

        // A directory kept for recovery must still get watched.
        std::fs::create_dir(&staging).unwrap();
        assert!(changes.needs_scan(&watched, false));

        // A directory that disappeared can have watches attached to its old inode.
        let mut changes = TopologyChanges::default();
        std::fs::remove_dir(&existing).unwrap();
        changes.record(&[existing], now);
        assert!(changes.needs_scan(&watched, false));
    }

    #[test]
    fn topology_batches_rescan_for_unknown_or_over_budget_events() {
        let now = Instant::now();
        let mut pathless = TopologyChanges::default();
        pathless.record(&[], now);
        assert!(pathless.needs_scan(&BTreeSet::new(), false));

        let mut overflowing = TopologyChanges::default();
        for n in 0..=MAX_TOPOLOGY_PATHS {
            overflowing.record(&[PathBuf::from(n.to_string())], now);
        }
        assert!(overflowing.paths.is_empty());
        assert!(overflowing.needs_scan(&BTreeSet::new(), false));
    }

    #[test]
    fn plans_include_root_and_file_parents_and_do_not_follow_directory_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(dir.path()).unwrap();
        let root = base.join("root");
        let child = root.join("child");
        std::fs::create_dir_all(&child).unwrap();
        let external = base.join("external");
        std::fs::create_dir(&external).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&external, root.join("linked")).unwrap();
        let configuration = Configuration {
            roots: vec![root.to_string_lossy().into_owned()],
            files: vec![external.join("open.rs").to_string_lossy().into_owned()],
            ..Default::default()
        };
        let result = plan(&configuration, || true);
        assert!(result.directories.contains(&base));
        assert!(result.directories.contains(&root));
        assert!(result.directories.contains(&child));
        assert!(result.directories.contains(&external));
        assert!(!result.directories.contains(&root.join("linked")));
        assert!(!result.limited);
    }
    #[test]
    fn native_events_refresh_cached_names_and_preserve_unsaved_content() {
        let (dir, ctx, mut app) = fixture();
        let root = dir.path().join("root");
        std::fs::create_dir(&root).unwrap();
        let path = root.join("open.rs");
        std::fs::write(&path, "old\n").unwrap();
        app.set_folder(hedit::folder::read_directory(root.clone()).unwrap());
        app.open(&ctx, Some(path.clone()));
        finish_app_job(&mut app, &ctx);
        app.poll_workspace_watch(&ctx);
        wait(|| {
            app.poll_workspace_watch(&ctx);
            app.workspace_watch.status.starts_with("Automatic refresh:")
        });
        // Drain the initial setup refresh before creating a new name.
        wait(|| {
            app.poll_workspace_watch(&ctx);
            app.workspace_watch.pending.is_none()
        });
        let roots = vec![root.clone()];
        app.project.search(&ctx, &roots, "new");
        wait(|| {
            app.project.search(&ctx, &roots, "new");
            !app.project.indexing()
        });
        assert!(app
            .project
            .search
            .as_ref()
            .unwrap()
            .as_ref()
            .unwrap()
            .entries
            .is_empty());
        app.workspace.open[app.workspace.active].page.text = "unsaved\n".into();
        app.workspace.edit(app.workspace.active, "old\n").unwrap();
        std::fs::write(root.join("new.rs"), "fn new() {}\n").unwrap();
        std::fs::write(&path, "outside\n").unwrap();
        wait(|| {
            app.poll_workspace_watch(&ctx);
            app.project.search.is_none()
        });
        wait(|| {
            app.poll_external(&ctx);
            app.active().external
        });
        assert!(app.active().external && app.active().page.info.dirty);
        assert_eq!(app.active().page.text, "unsaved\n");
        app.project.search(&ctx, &roots, "new");
        wait(|| {
            app.project.search(&ctx, &roots, "new");
            !app.project.indexing()
        });
        assert!(app
            .project
            .search
            .as_ref()
            .unwrap()
            .as_ref()
            .unwrap()
            .entries
            .iter()
            .any(|e| e.path.ends_with("new.rs")));
        app.settings.auto_refresh_workspace = false;
        app.poll_workspace_watch(&ctx);
        assert!(app.workspace_watch.worker.is_none());
    }

    #[test]
    fn followed_log_reloads_at_the_tail_after_a_disk_check() {
        let (dir, ctx, mut app) = fixture();
        let path = dir.path().join("active.log");
        let original = "line of log output\n".repeat(130_000);
        std::fs::write(&path, &original).unwrap();
        app.open(&ctx, Some(path.clone()));
        finish_app_job(&mut app, &ctx);
        app.execute(&ctx, Command::Follow);
        finish_app_job(&mut app, &ctx);
        assert!(app.active().follow);
        assert!(app.active().page.start > 0);

        let mut file = std::fs::OpenOptions::new().append(true).open(path).unwrap();
        std::io::Write::write_all(&mut file, b"latest line\n").unwrap();
        app.poll_at = Instant::now() - Duration::from_secs(1);
        wait(|| {
            app.poll_external(&ctx);
            app.receive(&ctx);
            app.active().page.text.ends_with("latest line\n")
        });
        assert!(app.active().page.start > 0);
        assert!(!app.active().external);
    }

    #[test]
    fn stale_disk_change_checks_are_discarded_after_an_edit() {
        let (dir, ctx, mut app) = fixture();
        let path = dir.path().join("active.txt");
        std::fs::write(&path, "original\n").unwrap();
        app.open(&ctx, Some(path));
        finish_app_job(&mut app, &ctx);
        let (send, result) = mpsc::sync_channel(1);
        let info = &app.active().page.info;
        let check = app
            .workspace
            .editor
            .get(info.id)
            .unwrap()
            .lock()
            .unwrap()
            .disk_change_probe()
            .unwrap();
        app.external_probe = Some(ExternalProbe {
            editor: Arc::downgrade(&app.workspace.editor),
            id: info.id,
            revision: info.revision,
            result,
        });
        let active = app.workspace.active;
        app.workspace.open[active].page.text = "unsaved\n".into();
        app.workspace.edit(active, "original\n").unwrap();
        send.send((check, true)).unwrap();

        app.poll_external(&ctx);
        assert!(!app.active().external);
        assert_eq!(app.active().page.text, "unsaved\n");
        assert!(!app.jobs.is_running());
    }
    #[test]
    fn reloads_preserve_the_cursor_of_the_current_group_in_a_shared_file() {
        let (dir, ctx, mut app) = fixture();
        let path = dir.path().join("shared.txt");
        std::fs::write(&path, "before contents\n").unwrap();
        app.open(&ctx, Some(path.clone()));
        finish_app_job(&mut app, &ctx);
        let id = app.active().view.id;
        app.split(1);
        app.focus_group(0, false);
        app.set_selections(vec![hedit::advanced::Selection::caret(2)]);
        std::fs::write(path, "after contents!\n").unwrap();
        let page = app
            .workspace
            .editor
            .get(id)
            .unwrap()
            .lock()
            .unwrap()
            .reload(0)
            .unwrap();
        app.focus_group(1, false);
        app.set_selections(vec![hedit::advanced::Selection::caret(7)]);
        let group = app.panes.focused_id();
        app.tx
            .send(Ok(Action::Reloaded(id, page, Some((2, 2)))))
            .unwrap();
        app.receive(&ctx);
        assert_eq!(app.panes.focused_id(), group);
        assert_eq!(app.active().view.head, 7);
        app.focus_group(0, false);
        assert_eq!(app.active().view.head, 2);
    }
    #[test]
    fn a_background_reload_keeps_the_selected_document_and_group() {
        let (dir, ctx, mut app) = fixture();
        let one = dir.path().join("one.txt");
        let two = dir.path().join("two.txt");
        std::fs::write(&one, "before\n").unwrap();
        std::fs::write(&two, "other\n").unwrap();
        app.open(&ctx, Some(one.clone()));
        finish_app_job(&mut app, &ctx);
        let id = app.active().view.id;
        app.open(&ctx, Some(two));
        finish_app_job(&mut app, &ctx);
        let current = app.active().view.id;
        let group = app.panes.focused_id();
        std::fs::write(one, "after\n").unwrap();
        let page = app
            .workspace
            .editor
            .get(id)
            .unwrap()
            .lock()
            .unwrap()
            .reload(0)
            .unwrap();
        app.tx
            .send(Ok(Action::Reloaded(id, page, Some((0, 0)))))
            .unwrap();
        app.receive(&ctx);
        assert_eq!(app.active().view.id, current);
        assert_eq!(app.panes.focused_id(), group);
        assert_eq!(
            app.workspace
                .open
                .iter()
                .find(|b| b.view.id == id)
                .unwrap()
                .page
                .text,
            "after\n"
        );
    }
}

#[cfg(test)]
mod boundary_tests {
    use super::*;
    #[test]
    fn watch_plans_stop_at_the_directory_budget() {
        let dir = tempfile::tempdir().unwrap();
        for n in 0..MAX_DIRECTORIES + 20 {
            std::fs::create_dir(dir.path().join(format!("child-{n}"))).unwrap();
        }
        let config = Configuration {
            roots: vec![dir.path().to_string_lossy().into_owned()],
            ..Default::default()
        };
        let result = plan(&config, || true);
        assert!(result.limited);
        assert!(result.directories.len() <= MAX_DIRECTORIES);
        assert!(result.directories.contains(dir.path()));
    }
    #[cfg(unix)]
    #[test]
    fn native_watch_events_match_canonical_paths_through_a_root_alias() {
        let dir = tempfile::tempdir().unwrap();
        let actual = dir.path().join("actual");
        let alias = dir.path().join("alias");
        std::fs::create_dir(&actual).unwrap();
        std::os::unix::fs::symlink(&actual, &alias).unwrap();
        let ctx = egui::Context::default();
        let mut state = State::default();
        state.configure(
            &ctx,
            Configuration {
                roots: vec![alias.to_string_lossy().into_owned()],
                ..Default::default()
            },
        );
        let start = Instant::now();
        while !state.status.starts_with("Automatic refresh:") {
            state.poll(&ctx, Instant::now());
            assert!(
                start.elapsed() < Duration::from_secs(15),
                "{}",
                state.status
            );
            thread::sleep(Duration::from_millis(10));
        }
        let signals = state.worker.as_ref().unwrap().signals.clone();
        let before = signals.events.load(Ordering::Acquire);
        std::fs::write(actual.join("new.rs"), "fn new() {}\n").unwrap();
        let start = Instant::now();
        while signals.events.load(Ordering::Acquire) == before {
            assert!(start.elapsed() < Duration::from_secs(15));
            thread::sleep(Duration::from_millis(10));
        }
    }
    #[test]
    fn native_watches_survive_root_deletion_recreation_and_atomic_file_saves() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("root");
        std::fs::create_dir(&root).unwrap();
        let ctx = egui::Context::default();
        let mut state = State::default();
        state.configure(
            &ctx,
            Configuration {
                roots: vec![root.to_string_lossy().into_owned()],
                ..Default::default()
            },
        );
        let wait = |state: &mut State, expected: &str| {
            let start = Instant::now();
            loop {
                state.poll(&ctx, Instant::now());
                if state.status.starts_with(expected) {
                    break;
                }
                assert!(
                    start.elapsed() < Duration::from_secs(15),
                    "{}",
                    state.status
                );
                thread::sleep(Duration::from_millis(10));
            }
        };
        wait(&mut state, "Automatic refresh: 2 folders");
        std::fs::remove_dir(&root).unwrap();
        wait(&mut state, "Automatic refresh: 1 folders");
        std::fs::create_dir(&root).unwrap();
        wait(&mut state, "Automatic refresh: 2 folders");
        let signals = state.worker.as_ref().unwrap().signals.clone();
        let before = signals.events.load(Ordering::Acquire);
        let path = root.join("file.rs");
        std::fs::write(&path, "before").unwrap();
        std::fs::write(root.join("replacement.tmp"), "after").unwrap();
        std::fs::rename(root.join("replacement.tmp"), path).unwrap();
        let start = Instant::now();
        while signals.events.load(Ordering::Acquire) == before {
            assert!(start.elapsed() < Duration::from_secs(15));
            thread::sleep(Duration::from_millis(10));
        }
    }
}
