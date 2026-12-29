//! Connect to SSH hosts and workspaces, and control the active remote session.
use super::*;
use hedit::icons::{self, Icon};
use hedit::remote::{
    diagnostics::{Event as Diagnostic, Failure as DiagnosticFailure, Log, SetupPhase},
    explorer::Catalog,
    Config as RemoteConfig,
};
use hedit_remote::{
    client::{Routing, SshTarget},
    ssh_config,
};
use std::sync::atomic::{AtomicBool, Ordering};
mod folder_picker;
mod host_import;
mod host_watch;
mod workspace_groups;
mod workspace_picker;
use folder_picker::FolderPicker;
use host_import::ImportHosts;
use host_watch::HostWatch;
use workspace_picker::WorkspacePicker;

// The two SSH pickers use the same path field, action and directory list geometry.
fn path_width(ui: &egui::Ui) -> f32 {
    (ui.available_width()
        - controls::action_width(ui, "Browse")
        - ui.spacing().item_spacing.x
        - 2.0 * ui.spacing().button_padding.x)
        .max(0.0)
}

fn directory_rows(ui: &egui::Ui) -> (f32, f32) {
    let row =
        ui.spacing().interact_size.y.max(
            ui.text_style_height(&egui::TextStyle::Button) + 2.0 * ui.spacing().button_padding.y,
        );
    let reserved = 5.0 * (row + ui.spacing().item_spacing.y) + 32.0;
    (
        row,
        (ui.ctx().viewport_rect().height() - reserved).clamp(row, 230.0),
    )
}

pub(super) struct MenuStatus<'a> {
    pub host: &'a str,
    pub root: &'a str,
    pub connected: bool,
    pub trusted: bool,
    pub pending: usize,
    pub detail: String,
}

impl<'a> From<&'a hedit::remote::Connection> for MenuStatus<'a> {
    fn from(remote: &'a hedit::remote::Connection) -> Self {
        let (connected, trusted, pending, detail) = remote.status();
        Self {
            host: &remote.config.target.host,
            root: &remote.config.root,
            connected,
            trusted,
            pending,
            detail,
        }
    }
}

#[derive(Default)]
pub(super) struct RemoteUi {
    dialog: bool,
    connect_picker: Option<ConnectPicker>,
    folder_picker: Option<FolderPicker>,
    workspace_picker: Option<WorkspacePicker>,
    import_hosts: Option<ImportHosts>,
    selected_config: String,
    load_started: bool,
    query: String,
    catalog: Option<Catalog>,
    catalog_error: Option<String>,
    hosts: ssh_config::Hosts,
    loading: Option<mpsc::Receiver<Result<DiscoveredHosts, String>>>,
    _host_watch: Option<HostWatch>,
    host_changes: Arc<AtomicBool>,
    refresh_hosts_at: Option<Instant>,
    saving: Option<mpsc::Receiver<Result<Catalog, String>>>,
    host: String,
    user: String,
    port: String,
    routing: Routing,
    root: String,
    helper: String,
    state: String,
    config: String,
    manual_helper: bool,
    interactive_auth: bool,
    config_dialog: bool,
    takeover: bool,
    editing: Option<RemoteConfig>,
    pub picker: Option<Picker>,
    pub task_review: Option<super::build_panel::RemoteTaskReview>,
    pub path: String,
    pending: Option<mpsc::Receiver<Result<(), String>>>,
    opening_profile: Option<WorkspaceOpen>,
    connecting: Option<Connecting>,
    connection_stage: SetupPhase,
    diagnostics: Log,
    retry: Option<(RemoteConfig, Option<RemoteConfig>)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CatalogLoad {
    Read,
    ApplyConfig,
    SyncHosts,
}

struct DiscoveredHosts {
    catalog: Result<Catalog, String>,
    hosts: ssh_config::Hosts,
    watch: Option<HostWatch>,
    mode: CatalogLoad,
}

struct Connecting {
    events: mpsc::Receiver<ConnectEvent>,
    cancel: Arc<AtomicBool>,
    host: String,
    implicit_home: bool,
    original_profile: Option<RemoteConfig>,
}
struct WorkspaceOpen {
    config: RemoteConfig,
    original: Option<RemoteConfig>,
    implicit_home: bool,
    cancel: Arc<AtomicBool>,
}
impl Drop for Connecting {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}
enum ConnectEvent {
    Progress(SetupPhase),
    Prepared(Result<RemoteConfig, String>),
}
struct ConnectPicker {
    query: String,
    selected: usize,
    focus: bool,
    error: Option<String>,
}

enum ConnectChoice<'a> {
    Host(&'a str),
    Workspace(&'a RemoteConfig),
}

impl ConnectChoice<'_> {
    fn label(&self) -> String {
        match self {
            Self::Host(host) => format!("Connect to {host} · Remote home"),
            Self::Workspace(config) => {
                let target = &config.target;
                let mut host = target.host.clone();
                if let Some(user) = &target.user {
                    host = format!("{user}@{host}");
                }
                if target.port != 0 {
                    host.push_str(&format!(":{}", target.port));
                }
                let root = if config.root.is_empty() {
                    "Remote home"
                } else {
                    &config.root
                };
                format!("Reopen {host} · {root}")
            }
        }
    }

    fn config(&self, ssh_config: Option<PathBuf>) -> RemoteConfig {
        match self {
            Self::Host(input) => {
                let (user, host) = input
                    .split_once('@')
                    .map_or((None, *input), |(user, host)| (Some(user.into()), host));
                RemoteConfig {
                    target: SshTarget {
                        routing: Default::default(),
                        host: host.into(),
                        user,
                        port: 0,
                        config: ssh_config,
                        helper: String::new(),
                        state: String::new(),
                    },
                    root: String::new(),
                    managed: true,
                    interactive_auth: false,
                    takeover: false,
                }
            }
            Self::Workspace(config) => (*config).clone(),
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Picker {
    Open,
    Save(u64),
    ProjectTasks,
}
impl RemoteUi {
    pub(super) fn overlay_open(&self) -> bool {
        self.dialog
            || self.config_dialog
            || self.picker.is_some()
            || self.task_review.is_some()
            || self.connect_picker.is_some()
            || self.connecting.is_some()
            || self.opening_profile.is_some()
            || self.folder_picker.is_some()
            || self.workspace_picker.is_some()
            || self.import_hosts.is_some()
    }

    pub(super) fn close_overlay(&mut self) {
        self.dialog = false;
        self.config_dialog = false;
        self.picker = None;
        self.task_review = None;
        self.connect_picker = None;
        self.folder_picker = None;
        self.workspace_picker = None;
        self.import_hosts = None;
    }

    fn ready(&self) -> bool {
        self.loading.is_none()
            && self.saving.is_none()
            && self.connecting.is_none()
            && self.pending.is_none()
    }

    fn can_save_catalog(&self) -> bool {
        self.catalog.is_some() && self.catalog_error.is_none()
    }

    fn ssh_config(&self) -> Option<PathBuf> {
        self.catalog
            .as_ref()
            .and_then(|catalog| catalog.config.clone())
    }

    fn connect_choices<'a>(&'a self, query: &'a str) -> Vec<ConnectChoice<'a>> {
        let query = query.trim();
        let filter = query.to_ascii_lowercase();
        let mut choices = Vec::new();
        let exact_host = self
            .hosts
            .aliases
            .iter()
            .find(|host| host.eq_ignore_ascii_case(query));
        if let Some(host) = exact_host {
            choices.push(ConnectChoice::Host(host));
        } else if !query.is_empty() && !query.contains(['/', ' ']) {
            choices.push(ConnectChoice::Host(query));
        }
        choices.extend(
            self.hosts
                .aliases
                .iter()
                .filter(|host| {
                    !host.eq_ignore_ascii_case(query) && host.to_ascii_lowercase().contains(&filter)
                })
                .map(|host| ConnectChoice::Host(host)),
        );
        if let Some(catalog) = &self.catalog {
            choices.extend(catalog.workspaces.iter().rev().filter_map(|config| {
                let choice = ConnectChoice::Workspace(config);
                choice
                    .label()
                    .to_ascii_lowercase()
                    .contains(&filter)
                    .then_some(choice)
            }));
        }
        choices
    }

    fn saved_workspace(&self, config: &RemoteConfig) -> Option<&RemoteConfig> {
        let requested = &config.target;
        self.catalog.as_ref()?.workspaces.iter().find(|saved| {
            let target = &saved.target;
            target.host.eq_ignore_ascii_case(&requested.host)
                && target.user == requested.user
                && target.port == requested.port
                && target.config == requested.config
                && saved.root == config.root
        })
    }

    fn updated_catalog(
        &self,
        config: RemoteConfig,
        original: Option<&RemoteConfig>,
        opened_home: Option<bool>,
    ) -> Result<Option<Catalog>, String> {
        let Some(mut catalog) = self.catalog.clone() else {
            return Ok(None);
        };
        if let Some(index) =
            original.and_then(|original| catalog.workspaces.iter().position(|p| p == original))
        {
            if catalog.workspaces[index] != config {
                catalog.remove(index);
            }
        }
        if let Some(implicit_home) = opened_home {
            catalog.remember_opened(config, implicit_home && original.is_none())?;
        } else {
            catalog.remember(config)?;
        }
        Ok((self.catalog.as_ref() != Some(&catalog)).then_some(catalog))
    }

    fn edit(&mut self, config: Option<&RemoteConfig>, default_config: &str) {
        self.editing = config.cloned();
        self.manual_helper = config.is_some_and(|c| !c.managed);
        self.routing = config.map(|c| c.target.routing).unwrap_or_default();
        self.interactive_auth = config.is_some_and(|c| c.interactive_auth);
        self.host = config.map(|c| c.target.host.clone()).unwrap_or_default();
        self.user = config
            .and_then(|c| c.target.user.clone())
            .unwrap_or_default();
        self.port = config
            .filter(|c| c.target.port != 0)
            .map(|c| c.target.port.to_string())
            .unwrap_or_default();
        self.root = config.map(|c| c.root.clone()).unwrap_or_default();
        self.helper = config.map(|c| c.target.helper.clone()).unwrap_or_default();
        self.state = config.map(|c| c.target.state.clone()).unwrap_or_default();
        self.config = config
            .and_then(|c| c.target.config.as_ref())
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| default_config.into());
        self.takeover = false;
        self.dialog = true;
    }
    fn connection_config(&self) -> Result<RemoteConfig, String> {
        let port = if self.port.trim().is_empty() {
            0
        } else {
            let port = self
                .port
                .trim()
                .parse::<u16>()
                .map_err(|_| "Invalid SSH port.")?;
            if port == 0 {
                return Err("Invalid SSH port.".into());
            }
            port
        };
        let config = RemoteConfig {
            target: SshTarget {
                routing: self.routing,
                host: self.host.trim().into(),
                user: (!self.user.trim().is_empty()).then(|| self.user.trim().into()),
                port,
                config: (!self.config.trim().is_empty()).then(|| self.config.trim().into()),
                helper: self.helper.trim().into(),
                state: if !self.manual_helper
                    && self.editing.as_ref().is_some_and(|c| {
                        c.root != self.root.trim() && c.target.state == self.state.trim()
                    }) {
                    String::new()
                } else {
                    self.state.trim().into()
                },
            },
            root: self.root.trim().into(),
            managed: !self.manual_helper,
            interactive_auth: self.interactive_auth,
            takeover: self.takeover,
        };
        let mut validate = Catalog::default();
        validate.remember(config.clone())?;
        Ok(config)
    }
}
impl HeditApp {
    pub(super) fn open_remote_folder(&mut self, ctx: &egui::Context) {
        if self.remote_ui.folder_picker.is_some() {
            return;
        }
        if let Some(remote) = self.workspace.remote.clone() {
            self.close_transient(ctx);
            self.remote_ui.folder_picker = Some(FolderPicker::open(ctx, &remote));
            self.focus_editor = false;
            ctx.request_repaint();
        }
    }

    pub(super) fn show_ssh_picker(&mut self, ctx: &egui::Context) {
        if self.workspace.remote.is_some()
            || self.remote_ui.connecting.is_some()
            || self.remote_ui.pending.is_some()
        {
            self.show_remote_explorer(ctx);
            return;
        }
        self.ensure_remote_catalog(ctx);
        self.remote_ui.connect_picker = Some(ConnectPicker {
            query: String::new(),
            selected: 0,
            focus: true,
            error: None,
        });
        self.focus_editor = false;
        ctx.request_repaint();
    }

    fn ssh_picker(&mut self, ctx: &egui::Context) -> Option<RemoteConfig> {
        let mut picker = self.remote_ui.connect_picker.take()?;
        let input_id = egui::Id::unique("ssh-connect-input");
        let focused = ctx.memory(|memory| memory.has_focus(input_id));
        let take = |key| focused && ctx.input_mut(|input| input.consume_key(Modifiers::NONE, key));
        let down = take(Key::ArrowDown);
        let up = take(Key::ArrowUp);
        let enter = take(Key::Enter);
        let ready = self.remote_ui.ready();
        let mut choice = None;
        let mut advanced = false;
        let shown = egui::Modal::new(egui::Id::unique("ssh-connect-picker")).show(ctx, |ui| {
            ui.set_width((ctx.viewport_rect().width() - 40.0).clamp(0.0, 460.0));
            controls::dialog_heading(ui, "Connect via SSH");
            let input = crate::app::bidi_view::field(ui, &mut picker.query, |edit| {
                edit.id(input_id)
                    .hint_text("Hostname, SSH alias, user@host, or workspace path")
                    .desired_width(f32::INFINITY)
            });
            if picker.focus {
                input.request_focus();
                picker.focus = false;
            }
            if input.changed() {
                picker.selected = 0;
                picker.error = None;
            }
            let choices = self.remote_ui.connect_choices(&picker.query);
            let adjusted = if down {
                picker.selected.saturating_add(1)
            } else if up {
                picker.selected.saturating_sub(1)
            } else {
                picker.selected
            };
            picker.selected = adjusted.min(choices.len().saturating_sub(1));
            if self.remote_ui.loading.is_some() {
                ui.label("Reading SSH configuration…");
            } else if choices.is_empty() {
                ui.label("Enter a hostname, SSH alias, or user@host.");
            }
            egui::ScrollArea::vertical()
                .max_height(250.0_f32.min(ctx.viewport_rect().height() * 0.45))
                .show(ui, |ui| {
                    for (index, option) in choices.iter().enumerate() {
                        let selected = index == picker.selected;
                        let row = ui.add_enabled(
                            ready,
                            egui::Button::new(option.label()).selected(selected).wrap(),
                        );
                        controls::focus_outline(ui, &row);
                        if selected && (up || down || input.changed()) {
                            row.scroll_to_me(Some(egui::Align::Center));
                        }
                        if row.clicked() || (ready && selected && enter) {
                            choice = Some(option.config(self.remote_ui.ssh_config()));
                        }
                    }
                });
            if let Some(error) = &picker.error {
                notifications::Kind::Error.inline(ui, &self.theme, error);
            }
            advanced = controls::secondary_button(ui, "Connection settings…", ready).clicked();
            if advanced {
                choice = choices
                    .get(picker.selected)
                    .map(|option| option.config(self.remote_ui.ssh_config()));
            }
        });
        if shown.should_close() {
            self.focus_editor = true;
            return None;
        }
        if advanced {
            let default_config = if choice.is_none() {
                self.remote_ui.selected_config.clone()
            } else {
                String::new()
            };
            self.remote_ui.edit(choice.as_ref(), &default_config);
            return None;
        }
        if let Some(config) = choice {
            match config.validate() {
                Ok(()) => {
                    self.focus_editor = true;
                    return Some(config);
                }
                Err(error) => {
                    picker.error = Some(format!(
                        "Check the SSH host and connection settings. {error}"
                    ));
                    picker.focus = true;
                    ctx.request_repaint();
                }
            }
        }
        self.remote_ui.connect_picker = Some(picker);
        None
    }

    pub(super) fn show_remote_explorer(&mut self, ctx: &egui::Context) {
        self.close_transient(ctx);
        if self.source_control.open {
            self.leave_review();
            self.focus_editor = true;
        }
        self.settings.show_sidebar = true;
        self.distraction_free = false;
        self.sidebar = workbench_navigation::Sidebar::Remote;
        self.ensure_remote_catalog(ctx);
    }
    pub(super) fn ensure_remote_catalog(&mut self, ctx: &egui::Context) {
        if self.remote_ui.catalog.is_none() && !self.remote_ui.load_started {
            self.load_remote_catalog(ctx, CatalogLoad::Read);
        }
    }
    fn load_remote_catalog(&mut self, ctx: &egui::Context, mode: CatalogLoad) {
        if !self.remote_ui.ready() {
            return;
        }
        self.remote_ui.load_started = true;
        let path = self
            .settings_files
            .dir
            .as_ref()
            .map(|p| p.join("ssh-workspaces.json"));
        let selected = self.remote_ui.selected_config.trim().to_owned();
        if mode == CatalogLoad::ApplyConfig
            && !selected.is_empty()
            && !std::path::Path::new(&selected).is_absolute()
        {
            self.error = Some("Use an absolute local SSH config path.".into());
            return;
        }
        let previous = self.remote_ui.catalog.clone().unwrap_or_default();
        let scan_only = mode == CatalogLoad::SyncHosts && self.remote_ui.catalog_error.is_none();
        let host_changes = self.remote_ui.host_changes.clone();
        let repaint = ctx.clone();
        self.remote_ui.loading = Some(remote_worker(ctx, move || {
            let mut catalog = if scan_only {
                Ok(previous.clone())
            } else if let Some(path) = &path {
                Catalog::load(path)
            } else {
                Ok(previous.clone())
            };
            if mode == CatalogLoad::ApplyConfig {
                let catalog = catalog.as_mut().map_err(|error| error.clone())?;
                let original = catalog.clone();
                let config = (!selected.is_empty()).then(|| PathBuf::from(selected));
                if let Some(config) = &config {
                    hedit_core::file_io::open_regular(config)
                        .map_err(|error| format!("Cannot read the selected SSH config: {error}"))?;
                }
                catalog.config = config;
                if *catalog != original {
                    if let Some(path) = &path {
                        catalog.save(path, &original)?;
                    }
                }
            }
            // A damaged saved-workspaces file must not hide valid SSH aliases.
            let config = catalog.as_ref().unwrap_or(&previous).config.as_deref();
            let home = directories::BaseDirs::new()
                .map(|d| d.home_dir().to_owned())
                .ok_or("Cannot find your home directory.")?;
            let mut watch = HostWatch::new(repaint, host_changes);
            let mut hosts = ssh_config::discover_with(config, &home, |path, scope| {
                if let Some(watch) = &mut watch {
                    watch.observe(path, scope);
                }
            });
            if watch.as_ref().is_none_or(HostWatch::incomplete) {
                hosts.warnings.push(
                    "Automatic SSH updates could not watch every config path. Use Refresh to check for changes."
                        .into(),
                );
            }
            Ok(DiscoveredHosts {
                catalog,
                hosts,
                watch,
                mode,
            })
        }));
    }

    fn sync_remote_hosts(&mut self, ctx: &egui::Context, now: Instant) {
        if self.remote_ui.host_changes.swap(false, Ordering::AcqRel) {
            self.remote_ui
                .refresh_hosts_at
                .get_or_insert(now + Duration::from_millis(150));
        }
        if let Some(at) = self.remote_ui.refresh_hosts_at {
            if now < at {
                ctx.request_repaint_after(at - now);
            } else if self.remote_ui.ready() {
                self.remote_ui.refresh_hosts_at = None;
                self.load_remote_catalog(ctx, CatalogLoad::SyncHosts);
            }
        }
    }
    fn save_remote_catalog(&mut self, ctx: &egui::Context, catalog: Catalog) {
        if self.remote_ui.saving.is_some() || self.remote_ui.catalog_error.is_some() {
            return;
        }
        let Some(path) = self
            .settings_files
            .dir
            .as_ref()
            .map(|p| p.join("ssh-workspaces.json"))
        else {
            self.remote_ui.catalog = Some(catalog);
            return;
        };
        let expected = self.remote_ui.catalog.clone().unwrap_or_default();
        self.remote_ui.saving = Some(remote_worker(ctx, move || {
            catalog.save(&path, &expected).map(|()| catalog)
        }));
    }
    fn launch_remote(
        &mut self,
        ctx: &egui::Context,
        config: RemoteConfig,
        original_profile: Option<RemoteConfig>,
    ) {
        if self.remote_ui.pending.is_some() || self.remote_ui.connecting.is_some() {
            return;
        }
        self.remote_ui.retry =
            (!config.takeover).then(|| (config.clone(), original_profile.clone()));
        if config.managed {
            let (tx, rx) = mpsc::channel();
            let cancel = Arc::new(AtomicBool::new(false));
            self.remote_ui.connecting = Some(Connecting {
                events: rx,
                cancel: cancel.clone(),
                host: config.target.host.clone(),
                implicit_home: config.root.is_empty() && config.target.state.is_empty(),
                original_profile,
            });
            self.remote_ui.connection_stage = SetupPhase::Connect;
            self.remote_ui
                .diagnostics
                .record(Diagnostic::Setup(SetupPhase::Connect));
            let ctx = ctx.clone();
            thread::spawn(move || {
                let result = hedit::remote::bootstrap::prepare(config, &cancel, |phase| {
                    let _ = tx.send(ConnectEvent::Progress(phase));
                    ctx.request_repaint();
                });
                let _ = tx.send(ConnectEvent::Prepared(result));
                ctx.request_repaint();
            });
            return;
        }
        let opening = WorkspaceOpen {
            config,
            original: original_profile,
            implicit_home: false,
            cancel: Arc::default(),
        };
        self.spawn_remote_window(ctx, opening);
    }

    fn spawn_remote_window(&mut self, ctx: &egui::Context, opening: WorkspaceOpen) {
        if self.remote_ui.pending.is_some() {
            return;
        }
        let config = opening.config.clone();
        let cancel = opening.cancel.clone();
        self.remote_ui.opening_profile = Some(opening);
        self.remote_ui.diagnostics.record(Diagnostic::Launch);
        self.remote_background(ctx, move || {
            let control = tempfile::tempdir().map_err(|e| e.to_string())?;
            let cancel_file = control.path().join("cancel");
            config
                .target
                .validate_settings(false)
                .map_err(|e| format!("Invalid SSH settings: {e}"))?;
            let mut command = std::process::Command::new(
                hedit::windows::executable().map_err(|e| e.to_string())?,
            );
            command.args([
                "--ssh",
                &config.target.host,
                "--ssh-root",
                &config.root,
                "--ssh-helper",
                &config.target.helper,
                "--ssh-state",
                &config.target.state,
            ]);
            if config.target.port != 0 {
                command.args(["--ssh-port", &config.target.port.to_string()]);
            }
            if let Some(user) = &config.target.user {
                command.args(["--ssh-user", user]);
            }
            if let Some(path) = &config.target.config {
                command.arg("--ssh-config").arg(path);
            }
            if config.target.routing.jump {
                command.arg("--ssh-use-config-jump");
            }
            if config.target.routing.forwards {
                command.arg("--ssh-forward-config-ports");
            }
            if config.takeover {
                command.arg("--ssh-takeover");
            }
            if config.interactive_auth {
                command.arg("--ssh-interactive");
            }
            let child = command
                .env(crate::launcher::STARTUP_CANCEL_VARIABLE, &cancel_file)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .map_err(|e| e.to_string())?;
            let timeout = Duration::from_secs(40)
                + if config.interactive_auth {
                    hedit::remote::askpass::AUTH_TIMEOUT
                } else {
                    Duration::ZERO
                };
            wait_for_window(child, timeout, &cancel, &cancel_file)
        });
    }

    fn complete_remote_workspace_open(&mut self, ctx: &egui::Context, result: Result<(), String>) {
        let Some(opening) = self.remote_ui.opening_profile.take() else {
            if let Err(error) = result {
                self.error = Some(error);
            }
            return;
        };
        if let Err(error) = result {
            if opening.cancel.load(Ordering::Relaxed) {
                self.notice = "SSH connection cancelled.".into();
                self.remote_ui.retry = None;
                self.remote_ui
                    .diagnostics
                    .record(Diagnostic::SetupCancelled);
                return;
            }
            let event = Diagnostic::LaunchFailed(DiagnosticFailure::classify(&error));
            self.remote_ui.diagnostics.record(event);
            self.error = Some(event.to_string());
            return;
        }
        self.remote_ui.diagnostics.record(Diagnostic::WindowReady);
        self.remote_ui.retry = None;
        match self.remote_ui.updated_catalog(
            opening.config,
            opening.original.as_ref(),
            Some(opening.implicit_home),
        ) {
            Ok(Some(catalog)) => self.save_remote_catalog(ctx, catalog),
            Ok(None) => (),
            Err(error) => self.error = Some(error),
        }
    }
    pub(super) fn remote_explorer(&mut self, ui: &mut egui::Ui) {
        let ready = self.remote_ui.ready();
        let local = self.workspace.remote.is_none();
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let m = hedit::ui_style::Metrics::for_ui(ui);
            let width = (ui.available_width() - 3.0 * (m.control + 2.0)).max(0.0);
            ui.allocate_ui_with_layout(
                egui::vec2(width, m.control),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui.set_min_width(width);
                    ui.add(egui::Label::new(RichText::new("SSH Hosts").strong()).truncate());
                },
            );
            if ui
                .add_enabled_ui(ready && local, |ui| {
                    icons::button(ui, Icon::Add, "Connect via SSH")
                })
                .inner
                .clicked()
            {
                self.show_ssh_picker(ui.ctx());
            }
            if ui
                .add_enabled_ui(ready, |ui| {
                    icons::button(ui, Icon::Refresh, "Refresh SSH hosts")
                })
                .inner
                .clicked()
            {
                self.load_remote_catalog(ui.ctx(), CatalogLoad::Read);
            }
            let more = Icon::More.texture(ui.ctx(), m.icon);
            let (options, _) = egui::menu::MenuButton::from_button(
                egui::Button::image((more.id(), egui::Vec2::splat(m.icon)))
                    .frame(false)
                    .min_size(egui::Vec2::splat(m.control)),
            )
            .ui(ui, |ui| {
                if ui.button("SSH configuration…").clicked() {
                    self.remote_ui.config_dialog = true;
                    ui.close();
                }
                let can_manage = ready && self.remote_ui.can_save_catalog();
                if ui
                    .add_enabled(can_manage, egui::Button::new("Manage visible hosts..."))
                    .clicked()
                {
                    self.manage_visible_ssh_hosts(ui.ctx());
                    ui.close();
                }
                if ui.button("Show SSH Output").clicked() {
                    self.show_ssh_output();
                    ui.close();
                }
            });
            options.widget_info(|| {
                egui::WidgetInfo::labeled(egui::Role::Button, true, "SSH host options")
            });
            controls::focus_outline(ui, &options);
            options.on_hover_text("SSH host options");
        });
        let filter = crate::app::bidi_view::prose_field(ui, &mut self.remote_ui.query, |edit| {
            edit.hint_text("Filter hosts and folders")
                .desired_width(f32::INFINITY)
        });
        workbench_navigation::focus_sidebar_control(workbench_navigation::Sidebar::Remote, &filter);
        if self.remote_ui.loading.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Reading SSH configuration…");
            });
        }
        if self.remote_ui.pending.is_some() && self.remote_ui.opening_profile.is_none() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Updating SSH session…");
            });
        }
        if self.remote_ui.saving.is_some() {
            ui.weak("Saving SSH settings…");
        }
        if let Some(error) = &self.remote_ui.catalog_error {
            egui::CollapsingHeader::new("Saved SSH settings unavailable").show(ui, |ui| {
                notifications::Kind::Warning.inline(ui, &self.theme, error);
            });
        }
        if let Some(catalog) = &self.remote_ui.catalog {
            if self.remote_ui.catalog_error.is_none() {
                let hidden = self
                    .remote_ui
                    .hosts
                    .aliases
                    .iter()
                    .filter(|alias| !catalog.imports.includes(alias))
                    .count();
                if hidden > 0
                    && ui
                        .add_enabled(
                            ready,
                            egui::Button::new(format!(
                                "{hidden} hidden SSH {}",
                                if hidden == 1 { "host" } else { "hosts" }
                            ))
                            .frame(false),
                        )
                        .on_hover_text("Manage which SSH hosts appear here")
                        .clicked()
                {
                    self.manage_visible_ssh_hosts(ui.ctx());
                }
            }
        }
        if !self.remote_ui.hosts.warnings.is_empty() {
            egui::CollapsingHeader::new("SSH configuration warnings").show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("ssh-config-warnings")
                    .max_height(100.0)
                    .show(ui, |ui| {
                        for warning in &self.remote_ui.hosts.warnings {
                            notifications::Kind::Warning.inline(ui, &self.theme, warning);
                        }
                    });
            });
        }
        if ready && self.remote_ui.retry.is_some() {
            if let Some(failure) = self
                .remote_ui
                .diagnostics
                .entries()
                .back()
                .filter(|event| event.is_failure())
            {
                notifications::Kind::Warning.inline(ui, &self.theme, &failure.to_string());
                ui.horizontal_wrapped(|ui| {
                    if controls::secondary_button(ui, "Retry", true).clicked() {
                        if let Some((config, original)) = self.remote_ui.retry.take() {
                            self.launch_remote(ui.ctx(), config, original);
                        }
                    }
                    if controls::secondary_button(ui, "SSH Output", true).clicked() {
                        self.show_ssh_output();
                    }
                });
            }
        }
        self.remote_session_controls(ui);
        ui.separator();
        match workspace_groups::show(ui, &self.remote_ui, ready, local) {
            Some(workspace_groups::Action::Edit(config)) => self.remote_ui.edit(Some(&config), ""),
            Some(workspace_groups::Action::Open(config)) => {
                self.launch_remote(ui.ctx(), config, None)
            }
            Some(workspace_groups::Action::Browse(config)) => {
                self.close_transient(ui.ctx());
                self.remote_ui.workspace_picker = Some(WorkspacePicker::new(ui.ctx(), config));
                self.focus_editor = false;
                ui.ctx().request_repaint();
            }
            Some(workspace_groups::Action::Remove(index)) => {
                if let Some(mut catalog) = self.remote_ui.catalog.clone() {
                    catalog.remove(index);
                    self.save_remote_catalog(ui.ctx(), catalog);
                }
            }
            Some(workspace_groups::Action::SshConfig) => self.remote_ui.config_dialog = true,
            None => (),
        }
    }

    fn manage_visible_ssh_hosts(&mut self, ctx: &egui::Context) {
        self.close_transient(ctx);
        if let Some(catalog) = &self.remote_ui.catalog {
            self.remote_ui.import_hosts = Some(ImportHosts::new(
                &catalog.imports,
                &self.remote_ui.hosts.aliases,
            ));
        }
        self.focus_editor = false;
        ctx.request_repaint();
    }

    fn remote_session_controls(&mut self, ui: &mut egui::Ui) {
        if let Some(remote) = self.workspace.remote.clone() {
            ui.separator();
            let (connected, trusted, pending, status) = remote.status();
            ui.strong(format!("SSH · {}", remote.config.target.host));
            ui.label(&remote.config.root);
            ui.label(if connected {
                "Connected"
            } else {
                "Disconnected"
            });
            ui.label(format!(
                "{pending} pending edits · {}",
                if trusted {
                    "Execution trusted"
                } else {
                    "Execution restricted"
                }
            ));
            ui.label(status);
            let forwarded = remote.forwarded_ports();
            if !forwarded.is_empty() {
                let ports = forwarded
                    .iter()
                    .map(u16::to_string)
                    .collect::<Vec<_>>()
                    .join(", ");
                ui.label(format!("Forwarded localhost ports · {ports}"));
            }
            ui.horizontal_wrapped(|ui| {
                if controls::secondary_button(
                    ui,
                    "Reconnect",
                    self.remote_ui.pending.is_none() && !connected,
                )
                .clicked()
                {
                    let remote = remote.clone();
                    self.request_ssh_reconnect(ui.ctx(), remote);
                }
                if controls::secondary_button(ui, "Disconnect", self.remote_ui.pending.is_none())
                    .clicked()
                {
                    let remote = remote.clone();
                    self.remote_background(ui.ctx(), move || remote.disconnect());
                }
            });
            let trust_label = if trusted {
                "Revoke execution trust"
            } else {
                "Trust workspace…"
            };
            if connected && controls::secondary_button(ui, trust_label, true).clicked() {
                if trusted {
                    self.remote_background(ui.ctx(), move || remote.trust(false));
                } else {
                    self.remote_ui.dialog = true;
                }
            }
        }
    }
    pub(super) fn remote_new(&mut self, ctx: &egui::Context) {
        if let Some(remote) = self.workspace.remote.clone() {
            let id = self.workspace.editor.id();
            self.job(ctx, move || {
                let mut doc = remote.scratch(id)?;
                let page = doc.page(0)?;
                Ok(Action::Add(Box::new(doc), page, None))
            });
        }
    }
    pub(super) fn review_remote_project_task(&mut self, ctx: &egui::Context) {
        if self.remote_ui.dialog {
            return;
        }
        let Some(remote) = &self.workspace.remote else {
            return;
        };
        let Some(review) = self.remote_ui.task_review.take() else {
            return;
        };
        let (connected, trusted, _, _) = remote.status();
        let project = remote.relative(&review.project).ok();
        let location = project.as_ref().map(|path| {
            let path = hedit_core::wire_path::from_bytes(path.clone());
            let root = PathBuf::from(&remote.config.root)
                .join(path.parent().unwrap_or(std::path::Path::new("")));
            format!(
                "{}:{}",
                remote.config.target.host,
                root.join(&review.task.working_dir).display()
            )
        });
        let modal = controls::command_review(
            ctx,
            &review.task.name,
            location.as_deref(),
            &review.task.shell_cmd,
            |ui| {
                let run = controls::primary_button(
                    ui,
                    &self.theme,
                    "Run task",
                    connected && trusted && location.is_some() && !self.jobs.is_running(),
                )
                .clicked();
                let trust = connected
                    && !trusted
                    && controls::secondary_button(ui, "Trust SSH workspace…", true).clicked();
                (run, trust, controls::cancel_button(ui).clicked())
            },
        );
        let (run, trust, cancel) = modal.inner;
        if run {
            self.start_remote_project_task(ctx, review);
        } else if trust {
            self.remote_ui.dialog = true;
            self.remote_ui.task_review = Some(review);
        } else if !cancel && !modal.should_close() {
            self.remote_ui.task_review = Some(review);
        }
    }

    pub(super) fn remote_controls(&mut self, ctx: &egui::Context) {
        loop {
            let event = self
                .remote_ui
                .connecting
                .as_ref()
                .map(|task| task.events.try_recv());
            match event {
                Some(Ok(ConnectEvent::Progress(phase))) => {
                    if self.remote_ui.connection_stage != phase {
                        self.remote_ui.connection_stage = phase;
                        self.remote_ui.diagnostics.record(Diagnostic::Setup(phase));
                    }
                }
                Some(Ok(ConnectEvent::Prepared(result))) => {
                    let connecting = self.remote_ui.connecting.take();
                    let cancelled = connecting
                        .as_ref()
                        .is_some_and(|t| t.cancel.load(Ordering::Relaxed));
                    if cancelled {
                        self.notice = "SSH connection cancelled.".into();
                        self.remote_ui.retry = None;
                        self.remote_ui
                            .diagnostics
                            .record(Diagnostic::SetupCancelled);
                        break;
                    }
                    match result {
                        Ok(config) => {
                            let opening = WorkspaceOpen {
                                config,
                                original: connecting
                                    .as_ref()
                                    .and_then(|task| task.original_profile.clone()),
                                implicit_home: connecting
                                    .as_ref()
                                    .is_some_and(|task| task.implicit_home),
                                cancel: Arc::default(),
                            };
                            self.spawn_remote_window(ctx, opening);
                        }
                        Err(error) => {
                            let event = Diagnostic::SetupFailed(
                                self.remote_ui.connection_stage,
                                DiagnosticFailure::classify(&error),
                            );
                            self.remote_ui.diagnostics.record(event);
                            self.error = Some(event.to_string());
                        }
                    }
                    break;
                }
                Some(Err(mpsc::TryRecvError::Disconnected)) => {
                    self.remote_ui.connecting = None;
                    self.remote_ui
                        .diagnostics
                        .record(Diagnostic::SetupWorkerStopped);
                    self.error = Some(Diagnostic::SetupWorkerStopped.to_string());
                    break;
                }
                _ => break,
            }
        }
        if self.remote_ui.config_dialog {
            let mut open = true;
            let mut refresh = false;
            let mut edit = false;
            let ready = self.remote_ui.ready();
            egui::Window::new("SSH configuration")
                .open(&mut open)
                .collapsible(false)
                .show(ctx, |ui| {
                    ui.label("SSH config (blank uses ~/.ssh/config and system config)");
                    ui.text_edit_singleline(&mut self.remote_ui.selected_config);
                    ui.horizontal_wrapped(|ui| {
                        edit = controls::secondary_button(ui, "Open SSH config…", true).clicked();
                        refresh =
                            controls::primary_button(ui, &self.theme, "Apply and refresh", ready)
                                .clicked();
                    });
                });
            self.remote_ui.config_dialog = open;
            if refresh {
                self.load_remote_catalog(ctx, CatalogLoad::ApplyConfig);
            }
            if edit {
                let selected = self.remote_ui.selected_config.trim();
                let selected = (!selected.is_empty()).then(|| PathBuf::from(selected));
                self.open_ssh_config(ctx, selected);
            }
        }
        if let Some(result) = remote_worker_result(&mut self.remote_ui.pending, "SSH operation") {
            self.complete_remote_workspace_open(ctx, result);
            ctx.request_repaint();
        }
        if let Some(result) =
            remote_worker_result(&mut self.remote_ui.loading, "SSH configuration load")
        {
            match result {
                Ok(DiscoveredHosts {
                    catalog,
                    hosts,
                    watch,
                    mode,
                }) => {
                    match catalog {
                        Ok(catalog) => {
                            self.remote_ui.catalog_error = None;
                            if mode != CatalogLoad::SyncHosts {
                                self.remote_ui.selected_config = catalog
                                    .config
                                    .as_ref()
                                    .map(|p| p.to_string_lossy().into_owned())
                                    .unwrap_or_default();
                            }
                            self.remote_ui.catalog = Some(catalog);
                        }
                        Err(error) => self.remote_ui.catalog_error = Some(error),
                    }
                    self.remote_ui.hosts = hosts;
                    self.remote_ui._host_watch = watch;
                }
                Err(error) => self.error = Some(error),
            }
        }
        if let Some(result) = remote_worker_result(&mut self.remote_ui.saving, "SSH workspace save")
        {
            match result {
                Ok(catalog) => self.remote_ui.catalog = Some(catalog),
                Err(error) => self.error = Some(error),
            }
        }
        self.sync_remote_hosts(ctx, Instant::now());
        if let Some(mut import) = self.remote_ui.import_hosts.take() {
            let (cancel, imports) = import.show(
                ctx,
                &self.theme,
                &self.remote_ui.hosts.aliases,
                self.remote_ui.ready(),
            );
            if let Some(imports) = imports {
                if let Some(mut catalog) = self.remote_ui.catalog.clone() {
                    match catalog.set_imports(imports) {
                        Ok(()) if Some(&catalog) != self.remote_ui.catalog.as_ref() => {
                            self.save_remote_catalog(ctx, catalog);
                        }
                        Ok(()) => {}
                        Err(error) => {
                            self.error = Some(error);
                            self.remote_ui.import_hosts = Some(import);
                        }
                    }
                }
            } else if !cancel {
                self.remote_ui.import_hosts = Some(import);
            }
        }
        let remote = self.workspace.remote.clone();
        if let Some(remote) = &remote {
            for event in remote.take_diagnostics() {
                self.remote_ui.diagnostics.record(event);
            }
            if let Some((operation, error)) = remote.take_save_notice() {
                self.build.cancel_save(&operation);
                self.error = Some(error);
            }
            if !self.jobs.is_running() {
                self.apply_recovered_ssh_save(ctx, remote);
            }
        }
        if let Some(mut picker) = self.remote_ui.workspace_picker.take() {
            match picker.show(ctx, &self.theme) {
                workspace_picker::Outcome::Browsing => {
                    self.remote_ui.workspace_picker = Some(picker)
                }
                workspace_picker::Outcome::Closed => (),
                workspace_picker::Outcome::Open(config) => {
                    let config = self
                        .remote_ui
                        .saved_workspace(&config)
                        .cloned()
                        .unwrap_or(config);
                    self.launch_remote(ctx, config, None);
                }
                workspace_picker::Outcome::Configure(config) => {
                    if let Some(saved) = self.remote_ui.saved_workspace(&config).cloned() {
                        self.launch_remote(ctx, saved, None);
                    } else {
                        self.remote_ui.edit(Some(&config), "");
                    }
                }
            }
        }
        if let Some(config) = self.ssh_picker(ctx) {
            self.show_remote_explorer(ctx);
            self.launch_remote(ctx, config, None);
        }
        if self.remote_ui.dialog {
            let mut open = true;
            let mut connect = false;
            let mut save = false;
            let mut trust = false;
            egui::Window::new(if remote.is_some() { "Trust SSH workspace" } else { "Connect via SSH" })
                .open(&mut open).collapsible(false).resizable(false).vscroll(true).default_width(520.0).show(ctx, |ui| {
                    ui.set_width((ctx.viewport_rect().width() - 56.0).clamp(0.0, 520.0));
                    if remote.is_some() {
                        ui.label("Git, builds, and terminals execute code with your SSH account’s permissions. Repository configuration, hooks, filters, and build scripts may run programs. Trust only a workspace and host you control.");
                        trust = controls::secondary_button(ui, "Trust this connection for execution", self.remote_ui.pending.is_none()).clicked();
                    } else {
                        ui.label("Pinned SSH host keys · recovery stays on the host");
                        let stacked = ui.available_width() < 38.0 * self.settings.ui_font_size;
                        let field_width = if stacked { ui.available_width() - 12.0 } else { ui.available_width() * 0.45 };
                        egui::Grid::new(("ssh-fields", stacked)).num_columns(if stacked {1} else {2}).max_col_width(ui.available_width()).show(ui, |ui| {
                            for (label, value) in [
                                ("Host / SSH alias", &mut self.remote_ui.host),
                                ("User (from SSH config)", &mut self.remote_ui.user),
                                ("Port (from SSH config)", &mut self.remote_ui.port),
                                ("Workspace (blank opens remote home)", &mut self.remote_ui.root),
                                ("Recovery directory (automatic if blank)", &mut self.remote_ui.state),
                                ("SSH config (blank uses default)", &mut self.remote_ui.config),
                            ] {
                                let title = ui.label(label);
                                if stacked { ui.end_row(); }
                                ui.add(egui::TextEdit::singleline(value).desired_width(field_width)).labelled_by(title.id);
                                ui.end_row();
                            }
                        });
                        ui.add_enabled(cfg!(unix), egui::Checkbox::new(&mut self.remote_ui.routing.jump, "Use SSH config jump hosts"));
                        ui.add_enabled(cfg!(unix), egui::Checkbox::new(&mut self.remote_ui.routing.forwards, "Forward SSH config ports to localhost"));
                        ui.checkbox(&mut self.remote_ui.manual_helper,"Use a manually installed helper");
                        if self.remote_ui.manual_helper {
                            ui.label("Installed helper (absolute)");ui.text_edit_singleline(&mut self.remote_ui.helper);
                        } else {ui.label("The matching helper is installed automatically for your remote user.");}
                        ui.checkbox(&mut self.remote_ui.takeover, "Take over an existing writer (fences its edits)");
                        ui.add_enabled(
                            hedit::remote::askpass::SUPPORTED || self.remote_ui.interactive_auth,
                            egui::Checkbox::new(&mut self.remote_ui.interactive_auth, "Allow interactive SSH authentication"),
                        ).on_hover_text("Prompt locally for a password, passphrase, or verification code.");
                        ui.label("SSH keys remain managed by OpenSSH and your agent.");
                        ui.horizontal_wrapped(|ui| {
                            let ready = self.remote_ui.pending.is_none() && self.remote_ui.saving.is_none() && self.remote_ui.connecting.is_none();
                            connect = controls::primary_button(ui, &self.theme, "Open remote window", ready).clicked();
                            save = controls::secondary_button(ui, "Save workspace", ready && self.remote_ui.can_save_catalog()).clicked();
                        });
                    }
                });
            self.remote_ui.dialog = open;
            if trust {
                if let Some(remote) = remote.clone() {
                    self.remote_background(ctx, move || remote.trust(true));
                }
                self.remote_ui.dialog = false;
            }
            if connect || save {
                match self.remote_ui.connection_config() {
                    Ok(config) => {
                        if connect {
                            let original = self.remote_ui.editing.take();
                            self.launch_remote(ctx, config, original);
                            self.remote_ui.dialog = false;
                            return;
                        }
                        match self.remote_ui.updated_catalog(
                            config.clone(),
                            self.remote_ui.editing.as_ref(),
                            None,
                        ) {
                            Ok(Some(catalog)) => self.save_remote_catalog(ctx, catalog),
                            Ok(None) => (),
                            Err(error) => {
                                self.error = Some(error);
                                return;
                            }
                        }
                        self.remote_ui.dialog = false;
                    }
                    Err(error) => self.error = Some(error),
                }
            }
        }
        if let Some(browser) = self.remote_ui.folder_picker.as_mut() {
            let outcome = remote
                .as_ref()
                .map_or(folder_picker::Outcome::Closed, |remote| {
                    browser.show(ctx, remote, &self.theme)
                });
            match outcome {
                folder_picker::Outcome::Browsing => (),
                folder_picker::Outcome::Closed => {
                    self.remote_ui.folder_picker = None;
                    self.focus_editor = true;
                }
                folder_picker::Outcome::Opened(listing) => {
                    self.remote_ui.folder_picker = None;
                    self.sidebar = workbench_navigation::Sidebar::Files;
                    self.set_folder(listing);
                    self.focus_editor = true;
                }
            }
        }
        if let Some(picker) = self.remote_ui.picker {
            let mut open = true;
            let mut submit = false;
            egui::Window::new(match picker {
                Picker::Open => "Open remote file",
                Picker::Save(_) => "Save on SSH host",
                Picker::ProjectTasks => "Open SSH project definition",
            })
            .open(&mut open)
            .collapsible(false)
            .show(ctx, |ui| {
                ui.label(match picker {
                    Picker::ProjectTasks => "Path to a .hedit-project file in the SSH workspace",
                    Picker::Open => "File path relative to the SSH workspace",
                    Picker::Save(_) => "Save path relative to the SSH workspace",
                });
                let response = ui.text_edit_singleline(&mut self.remote_ui.path);
                submit = controls::primary_button(ui, &self.theme, "Continue", true).clicked()
                    || (response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)));
            });
            let cancelled = !open
                || matches!(picker, Picker::Save(_))
                    && self.close_flow.is_some()
                    && ctx.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape));
            if cancelled {
                self.remote_ui.picker = None;
                if matches!(picker, Picker::Save(_)) && self.close_flow.is_some() {
                    self.cancel_close();
                }
            } else if submit {
                if let Some(remote) = remote {
                    match remote.path(&self.remote_ui.path) {
                        Ok(path) => {
                            self.remote_ui.picker = None;
                            match picker {
                                Picker::Open => self.open(ctx, Some(path)),
                                Picker::Save(id) => {
                                    self.save_to_path(ctx, id, Some(path));
                                    if !self.jobs.is_running() && self.close_flow.is_some() {
                                        self.cancel_close();
                                    }
                                }
                                Picker::ProjectTasks => {
                                    self.load_remote_project_tasks(ctx, path, None)
                                }
                            }
                        }
                        Err(e) => self.error = Some(e),
                    }
                }
            }
        }
        self.ssh_connection_progress(ctx);
        schedule_backpressure_repaint(
            ctx,
            self.workspace
                .remote
                .as_deref()
                .and_then(hedit::remote::Connection::backpressure_repaint_after),
        );
    }

    fn ssh_connection_progress(&self, ctx: &egui::Context) {
        let (host, phase, cancel) = if let Some(task) = &self.remote_ui.connecting {
            (
                task.host.as_str(),
                self.remote_ui.connection_stage.label(),
                &task.cancel,
            )
        } else if let Some(opening) = &self.remote_ui.opening_profile {
            (
                opening.config.target.host.as_str(),
                "Opening workspace and restoring buffers",
                &opening.cancel,
            )
        } else {
            return;
        };
        let cancelling = cancel.load(Ordering::Relaxed);
        let modal = egui::Modal::new(egui::Id::unique("ssh-connection-progress")).show(ctx, |ui| {
            controls::dialog_heading(ui, &format!("Connecting to {host}"));
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(if cancelling { "Cancelling…" } else { phase });
            });
            controls::secondary_button(ui, "Cancel", !cancelling).clicked()
        });
        let escape = modal.is_top_modal
            && !modal.any_popup_open
            && ctx.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape));
        if modal.inner || escape {
            cancel.store(true, Ordering::Relaxed);
        }
    }
    /// Keep connection state in the menu bar, with the full identity in the menu.
    pub(super) fn remote_menu(&mut self, ui: &mut egui::Ui, status: &MenuStatus<'_>) {
        let MenuStatus {
            host,
            root,
            connected,
            trusted,
            pending,
            detail,
        } = status;
        let (connected, trusted, pending) = (*connected, *trusted, *pending);
        let state = if !connected {
            "disconnected".to_owned()
        } else if pending > 0 {
            format!("{pending} pending")
        } else if trusted {
            "trusted".into()
        } else {
            "restricted".into()
        };
        let color = if !connected || pending > 0 {
            self.theme.warning
        } else {
            self.theme.muted
        };
        let font = egui::FontId::proportional(11.0);
        let full_label = format!("SSH · {host} · {state}");
        let width = ui.fonts_mut(|fonts| {
            fonts
                .layout_no_wrap(full_label.clone(), font.clone(), color.color())
                .size()
                .x
        });
        let label = if width <= ui.available_width() * 0.2 {
            full_label
        } else {
            format!("SSH · {state}")
        };
        ui.menu_button(RichText::new(label).font(font).color(color.color()), |ui| {
            ui.set_width((ui.ctx().viewport_rect().width() - 24.0).clamp(0.0, 320.0));
            egui::ScrollArea::vertical()
                .max_height((ui.ctx().viewport_rect().height() * 0.2).min(120.0))
                .show(ui, |ui| {
                    ui.add(
                        egui::Label::new(RichText::new(format!("SSH · {host}")).strong()).wrap(),
                    );
                    ui.add(egui::Label::new(*root).wrap());
                    ui.add(egui::Label::new(detail).wrap());
                });
            ui.label(if trusted {
                "Execution trusted for this connection"
            } else {
                "Execution restricted"
            });
            ui.separator();
            if !connected
                && ui
                    .add_enabled(
                        self.remote_ui.pending.is_none(),
                        egui::Button::new("Reconnect"),
                    )
                    .clicked()
            {
                if let Some(connection) = self.workspace.remote.clone() {
                    self.request_ssh_reconnect(ui.ctx(), connection);
                }
                ui.close();
            }
            if ui
                .add_enabled(
                    self.remote_ui.pending.is_none(),
                    egui::Button::new("Disconnect"),
                )
                .clicked()
            {
                if let Some(connection) = self.workspace.remote.clone() {
                    self.remote_background(ui.ctx(), move || connection.disconnect());
                }
                ui.close();
            }
            if ui.button("Remote Explorer").clicked() {
                self.show_remote_explorer(ui.ctx());
                ui.close();
            }
            if ui.button("Show SSH Output").clicked() {
                self.show_ssh_output();
                ui.close();
            }
            if connected
                && ui
                    .add_enabled(
                        self.remote_ui.pending.is_none(),
                        egui::Button::new(if trusted {
                            "Revoke execution trust"
                        } else {
                            "Trust for Git, builds and terminal…"
                        })
                        .wrap(),
                    )
                    .clicked()
            {
                if trusted {
                    if let Some(connection) = self.workspace.remote.clone() {
                        self.remote_background(ui.ctx(), move || connection.trust(false));
                    }
                } else {
                    self.remote_ui.dialog = true;
                }
                ui.close();
            }
            if ui
                .add_enabled(
                    connected && !self.jobs.is_running(),
                    egui::Button::new("New remote file"),
                )
                .clicked()
            {
                self.remote_new(ui.ctx());
                ui.close();
            }
            if ui
                .add_enabled(
                    connected && !self.jobs.is_running(),
                    egui::Button::new("Open remote path…"),
                )
                .clicked()
            {
                self.remote_ui.picker = Some(Picker::Open);
                self.remote_ui.path.clear();
                ui.close();
            }
        })
        .response
        .on_hover_text(format!("{host}\n{detail}\nRecovery stays on the SSH host."));
    }
    fn remote_background(
        &mut self,
        ctx: &egui::Context,
        job: impl FnOnce() -> Result<(), String> + Send + 'static,
    ) {
        if self.remote_ui.pending.is_some() {
            return;
        }
        self.remote_ui.pending = Some(remote_worker(ctx, job));
    }

    pub(super) fn ssh_output_contents(&mut self, ui: &mut egui::Ui) {
        let ready = self.remote_ui.ready();
        let log = &self.remote_ui.diagnostics;
        let remote = self.workspace.remote.clone();
        let mut retry = false;
        let mut reconnect = false;
        let mut config = false;
        ui.horizontal_wrapped(|ui| {
            if controls::secondary_button(ui, "Copy SSH summary", !log.entries().is_empty())
                .clicked()
            {
                ui.ctx().copy_text(log.summary());
            }
            if let Some(remote) = &remote {
                reconnect =
                    controls::secondary_button(ui, "Reconnect", ready && !remote.status().0)
                        .clicked();
            } else {
                retry = controls::secondary_button(
                    ui,
                    "Retry",
                    ready && self.remote_ui.retry.is_some(),
                )
                .clicked();
                config = controls::secondary_button(ui, "Open SSH config…", true).clicked();
            }
        });
        if log.entries().is_empty() {
            ui.weak("No SSH connection activity in this window.");
        } else {
            egui::ScrollArea::vertical()
                .id_salt("ssh-output")
                .stick_to_bottom(true)
                .show(ui, |ui| {
                    for &event in log.entries() {
                        let text = RichText::new(event.to_string());
                        ui.label(if event.is_failure() {
                            text.color(self.theme.warning.color())
                        } else {
                            text
                        });
                    }
                });
        }
        if retry {
            if let Some((target, original)) = self.remote_ui.retry.take() {
                self.launch_remote(ui.ctx(), target, original);
            }
        }
        if reconnect {
            if let Some(remote) = remote {
                self.request_ssh_reconnect(ui.ctx(), remote);
            }
        }
        if config {
            let selected = self.remote_ui.retry.as_ref().map_or_else(
                || self.remote_ui.ssh_config(),
                |(config, _)| config.target.config.clone(),
            );
            self.open_ssh_config(ui.ctx(), selected);
        }
    }

    fn request_ssh_reconnect(
        &mut self,
        ctx: &egui::Context,
        remote: Arc<hedit::remote::Connection>,
    ) {
        self.remote_background(ctx, move || {
            remote.reconnect().map_err(|error| {
                Diagnostic::ReconnectFailed(DiagnosticFailure::classify(&error)).to_string()
            })
        });
    }

    fn apply_recovered_ssh_save(
        &mut self,
        ctx: &egui::Context,
        remote: &hedit::remote::Connection,
    ) {
        let Some(save) = remote.recovered_save() else {
            return;
        };
        let mut locked = false;
        for id in self
            .workspace
            .open
            .iter()
            .map(|b| b.view.id)
            .chain(self.workspace.closed.iter().map(|view| view.id))
        {
            let Ok(shared) = self.workspace.editor.get(id) else {
                continue;
            };
            let Ok(mut document) = shared.try_lock() else {
                locked = true;
                continue;
            };
            let Some(info) = document.confirm_remote_save(&save.from, &save.target, save.sequence)
            else {
                continue;
            };
            drop(document);
            if let Some(view) = self.workspace.closed.iter_mut().find(|view| view.id == id) {
                view.name.clone_from(&info.name);
            }
            remote.acknowledge_recovered_save();
            let _ = self.tx.send(Ok(Action::Saved {
                view: id,
                source_revision: info.revision,
                info,
                operation: Some(save.operation),
            }));
            return;
        }
        if locked {
            ctx.request_repaint_after(Duration::from_millis(30));
        } else {
            remote.acknowledge_recovered_save();
            self.notice = "The SSH host confirmed the earlier Save.".into();
        }
    }

    fn open_ssh_config(&mut self, ctx: &egui::Context, selected: Option<PathBuf>) {
        if self.workspace.remote.is_some() {
            self.error = Some("Open the local SSH config from a local editor window.".into());
            return;
        }
        let path = selected
            .or_else(|| directories::BaseDirs::new().map(|d| d.home_dir().join(".ssh/config")));
        if let Some(path) = path {
            if !path.is_absolute() {
                self.error = Some("Use an absolute local SSH config path.".into());
            } else {
                self.open(ctx, Some(path));
                self.remote_ui.config_dialog = false;
            }
        }
    }
}

fn remote_worker<T: Send + 'static>(
    ctx: &egui::Context,
    job: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> mpsc::Receiver<Result<T, String>> {
    struct RepaintOnExit(egui::Context);
    impl Drop for RepaintOnExit {
        fn drop(&mut self) {
            self.0.request_repaint();
        }
    }
    let (tx, rx) = mpsc::channel();
    let repaint = RepaintOnExit(ctx.clone());
    let _ = thread::Builder::new().spawn(move || {
        // Drop the sender before waking the UI, including on unwind.
        let _repaint = repaint;
        let sender = tx;
        let _ = sender.send(job());
    });
    rx
}

fn remote_worker_result<T>(
    pending: &mut Option<mpsc::Receiver<Result<T, String>>>,
    operation: &str,
) -> Option<Result<T, String>> {
    let result = match pending.as_ref()?.try_recv() {
        Ok(result) => result,
        Err(mpsc::TryRecvError::Empty) => return None,
        Err(mpsc::TryRecvError::Disconnected) => Err(format!("{operation} stopped. Try again.")),
    };
    *pending = None;
    Some(result)
}

fn schedule_backpressure_repaint(ctx: &egui::Context, delay: Option<Duration>) {
    if let Some(delay) = delay {
        ctx.request_repaint_after(delay);
    }
}

fn wait_for_window(
    mut child: std::process::Child,
    timeout: Duration,
    cancel: &AtomicBool,
    cancel_file: &std::path::Path,
) -> Result<(), String> {
    use std::io::Read;
    // Keep a bounded sample for classification while draining the pipe so a
    // noisy launcher cannot stall waiting for stderr to become writable.
    let diagnostics = child.stderr.take().map(|mut stderr| {
        let (tx, rx) = mpsc::sync_channel(1);
        thread::spawn(move || {
            const LIMIT: usize = 8192;
            let mut bytes = Vec::new();
            let mut chunk = [0; 4096];
            loop {
                match stderr.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(count) => bytes.extend_from_slice(&chunk[..count.min(LIMIT - bytes.len())]),
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }
            let _ = tx.send(bytes);
        });
        rx
    });
    let start = Instant::now();
    let mut stopping = None;
    let timeout_error = "SSH window startup timed out. Check the host and helper configuration.";
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            break status;
        }
        if let Some((since, timed_out)) = stopping {
            if Instant::now().saturating_duration_since(since) > Duration::from_secs(2) {
                let _ = child.kill();
                let _ = child.wait();
                return Err(if timed_out {
                    timeout_error
                } else {
                    "SSH window startup cancelled."
                }
                .into());
            }
        } else {
            let timed_out = start.elapsed() >= timeout;
            if timed_out || cancel.load(Ordering::Relaxed) {
                let _ = std::fs::write(cancel_file, []);
                stopping = Some((Instant::now(), timed_out));
            }
        }
        thread::sleep(Duration::from_millis(50));
    };
    if status.success() {
        return Ok(());
    }
    if stopping.is_some_and(|(_, timed_out)| timed_out) {
        return Err(timeout_error.into());
    }
    let bytes = diagnostics
        .and_then(|rx| rx.recv_timeout(Duration::from_millis(250)).ok())
        .unwrap_or_default();
    Err(format!(
        "Cannot open SSH window: {}",
        String::from_utf8_lossy(&bytes)
    ))
}

#[cfg(test)]
pub(super) fn live_test_workspace(storage: &std::path::Path) -> Workspace {
    let fixture: serde_json::Value = serde_json::from_str(
        &std::env::var("HEDIT_REMOTE_TEST_CONFIG").expect("missing disposable SSH fixture"),
    )
    .unwrap();
    let config = hedit::remote::Config {
        target: hedit_remote::client::SshTarget {
            routing: Default::default(),
            host: "lab".into(),
            user: None,
            port: fixture["port"].as_u64().unwrap() as u16,
            config: Some(fixture["config"].as_str().unwrap().into()),
            helper: fixture["helper"].as_str().unwrap().into(),
            state: fixture["state"].as_str().unwrap().into(),
        },
        root: fixture["root"].as_str().unwrap().into(),
        managed: false,
        interactive_auth: false,
        takeover: false,
    };
    let (workspace, errors) = Workspace::connect_remote(storage.join("client"), config).unwrap();
    assert!(errors.is_empty());
    workspace
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> (tempfile::TempDir, egui::Context, HeditApp) {
        let dir = tempfile::tempdir().unwrap();
        let (workspace, _) = Workspace::restore(dir.path().join("session")).unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        app.remote_ui.catalog = Some(Catalog::default());
        app.remote_ui.hosts.aliases = vec!["devbox".into(), "cluster".into()];
        (dir, ctx, app)
    }
    fn frame(
        ctx: &egui::Context,
        app: &mut HeditApp,
        size: egui::Vec2,
        events: Vec<egui::Event>,
    ) -> egui::FullOutput {
        crate::app::tests::run_pass(
            ctx,
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                events,
                ..Default::default()
            },
            |ctx| {
                app.remote_controls(ctx);
                app.shortcuts(ctx);
                ctx.root_ui(|root| app.chrome(root));
                ctx.root_ui(|root| app.workbench_panel(root));
                ctx.root_ui(|root| app.editor(root));
                app.command_palette(ctx);
            },
        )
    }

    fn picker_frame(
        ctx: &egui::Context,
        app: &mut HeditApp,
        events: Vec<egui::Event>,
    ) -> Option<RemoteConfig> {
        let mut choice = None;
        let _ = crate::app::tests::run_pass(
            ctx,
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(720.0, 480.0),
                )),
                events,
                ..Default::default()
            },
            |ctx| choice = app.ssh_picker(ctx),
        );
        choice
    }

    #[test]
    fn palette_connect_command_opens_picker_and_escape_closes_it() {
        let (_dir, ctx, mut app) = app();
        let size = egui::vec2(720.0, 480.0);
        app.execute(&ctx, Command::Palette);
        frame(&ctx, &mut app, size, vec![]);
        frame(
            &ctx,
            &mut app,
            size,
            vec![
                egui::Event::Text("Connect via SSH".into()),
                crate::app::tests::key(Key::Enter, Modifiers::NONE),
            ],
        );
        assert!(!app.palette);
        assert!(app.remote_ui.overlay_open());
        assert!(app.remote_ui.connect_picker.is_some());
        frame(&ctx, &mut app, size, vec![]);
        frame(
            &ctx,
            &mut app,
            size,
            vec![crate::app::tests::key(Key::Escape, Modifiers::NONE)],
        );
        assert!(!app.remote_ui.overlay_open());
        assert!(app.remote_ui.connecting.is_none());
    }

    #[test]
    fn escape_cancels_setup_and_window_startup_without_saving_a_profile() {
        let (_dir, ctx, mut app) = app();
        let size = egui::vec2(720.0, 480.0);
        let (events, rx) = mpsc::channel();
        let cancel_setup = Arc::<AtomicBool>::default();
        app.remote_ui.connecting = Some(Connecting {
            events: rx,
            cancel: cancel_setup.clone(),
            host: "devbox".into(),
            implicit_home: true,
            original_profile: None,
        });
        frame(&ctx, &mut app, size, vec![]);
        frame(
            &ctx,
            &mut app,
            size,
            vec![crate::app::tests::key(Key::Escape, Modifiers::NONE)],
        );
        assert!(cancel_setup.load(Ordering::Relaxed));
        let config = ConnectChoice::Host("devbox").config(None);
        events
            .send(ConnectEvent::Prepared(Ok(config.clone())))
            .unwrap();
        frame(&ctx, &mut app, size, vec![]);
        assert!(!app.remote_ui.overlay_open());

        let (opened, rx) = mpsc::channel();
        let cancel_launch = Arc::<AtomicBool>::default();
        app.remote_ui.pending = Some(rx);
        app.remote_ui.opening_profile = Some(WorkspaceOpen {
            config,
            original: None,
            implicit_home: true,
            cancel: cancel_launch.clone(),
        });
        frame(&ctx, &mut app, size, vec![]);
        frame(
            &ctx,
            &mut app,
            size,
            vec![crate::app::tests::key(Key::Escape, Modifiers::NONE)],
        );
        assert!(cancel_launch.load(Ordering::Relaxed));
        opened
            .send(Err("SSH window startup cancelled.".into()))
            .unwrap();
        frame(&ctx, &mut app, size, vec![]);
        assert!(!app.remote_ui.overlay_open());
        assert!(app
            .remote_ui
            .catalog
            .as_ref()
            .unwrap()
            .workspaces
            .is_empty());
        assert_eq!(app.notice, "SSH connection cancelled.");
    }

    #[test]
    fn ssh_picker_distinguishes_host_home_from_saved_workspace() {
        let (dir, ctx, mut app) = app();
        let key = |key| crate::app::tests::key(key, Modifiers::NONE);
        let ssh_config = dir.path().join("custom-config");
        let mut workspace = ConnectChoice::Host("devbox").config(Some(ssh_config.clone()));
        workspace.root = "/projects/demo repo".into();
        workspace.target.state = "/private/saved-recovery".into();
        let catalog = app.remote_ui.catalog.as_mut().unwrap();
        catalog.config = Some(ssh_config.clone());
        catalog.remember(workspace.clone()).unwrap();

        for (query, use_arrow, saved) in [
            ("DEVBOX", false, false),
            ("devbox", true, true),
            ("demo repo", false, true),
        ] {
            app.show_ssh_picker(&ctx);
            picker_frame(&ctx, &mut app, vec![]);
            picker_frame(&ctx, &mut app, vec![egui::Event::Text(query.into())]);
            if use_arrow {
                picker_frame(&ctx, &mut app, vec![key(Key::ArrowDown)]);
            }
            let choice = picker_frame(&ctx, &mut app, vec![key(Key::Enter)]).unwrap();
            if saved {
                assert_eq!(choice, workspace);
            } else {
                assert_eq!(choice.target.host, "devbox");
                assert_eq!(choice.target.config.as_ref(), Some(&ssh_config));
                assert!(choice.managed && choice.root.is_empty() && choice.target.state.is_empty());
            }
        }
    }

    #[test]
    fn ssh_picker_validates_direct_user_and_host_without_launching() {
        let (_dir, ctx, mut app) = app();
        let key = |key| crate::app::tests::key(key, Modifiers::NONE);
        app.show_ssh_picker(&ctx);
        picker_frame(&ctx, &mut app, vec![]);
        picker_frame(&ctx, &mut app, vec![egui::Event::Text("-invalid".into())]);
        assert!(picker_frame(&ctx, &mut app, vec![key(Key::Enter)]).is_none());
        assert!(app
            .remote_ui
            .connect_picker
            .as_ref()
            .unwrap()
            .error
            .is_some());

        app.show_ssh_picker(&ctx);
        picker_frame(&ctx, &mut app, vec![]);
        picker_frame(
            &ctx,
            &mut app,
            vec![egui::Event::Text("editor@remote.example".into())],
        );
        let choice = picker_frame(&ctx, &mut app, vec![key(Key::Enter)]).unwrap();
        assert_eq!(choice.target.host, "remote.example");
        assert_eq!(choice.target.user.as_deref(), Some("editor"));
        assert_eq!(choice.target.port, 0);
        assert!(choice.target.config.is_none());
        assert!(choice.root.is_empty());
    }

    #[test]
    fn ssh_picker_defaults_to_the_typed_address_ahead_of_a_partial_alias() {
        let (_dir, ctx, mut app) = app();
        app.remote_ui.hosts.aliases = vec!["dev.example.net-staging".into()];
        let key = |key| crate::app::tests::key(key, Modifiers::NONE);
        for alternate in [false, true] {
            app.show_ssh_picker(&ctx);
            picker_frame(&ctx, &mut app, vec![]);
            picker_frame(
                &ctx,
                &mut app,
                vec![egui::Event::Text("dev.example.net".into())],
            );
            if alternate {
                picker_frame(&ctx, &mut app, vec![key(Key::ArrowDown)]);
            }
            let choice = picker_frame(&ctx, &mut app, vec![key(Key::Enter)]).unwrap();
            assert_eq!(
                choice.target.host,
                if alternate {
                    "dev.example.net-staging"
                } else {
                    "dev.example.net"
                }
            );
        }
    }

    #[test]
    fn startup_replaces_the_edited_profile_and_marks_it_recent_only_on_success() {
        let (_dir, ctx, mut app) = app();
        app.settings_files.dir = None;
        let mut original = ConnectChoice::Host("devbox").config(None);
        original.root = "/original".into();
        original.target.state = "/private/original".into();
        app.remote_ui
            .catalog
            .as_mut()
            .unwrap()
            .remember(original.clone())
            .unwrap();
        let mut resolved = original.clone();
        resolved.root = "/renamed".into();
        resolved.target.state = "/private/renamed".into();

        for result in [Err("SSH window failed in test.".into()), Ok(())] {
            let success = result.is_ok();
            app.remote_ui.opening_profile = Some(WorkspaceOpen {
                config: resolved.clone(),
                implicit_home: false,
                original: Some(original.clone()),
                cancel: Arc::default(),
            });
            app.complete_remote_workspace_open(&ctx, result);
            let expected = if success { &resolved } else { &original };
            let catalog = app.remote_ui.catalog.as_ref().unwrap();
            assert_eq!(
                catalog.workspaces.as_slice(),
                std::slice::from_ref(expected)
            );
            assert_eq!(catalog.open_order(expected).is_some(), success);
        }
    }

    #[test]
    fn stopped_ssh_ui_workers_release_controls_and_keep_saved_profiles() {
        let (_dir, ctx, mut app) = app();
        fn abandoned<T>() -> mpsc::Receiver<T> {
            let (tx, rx) = mpsc::channel();
            drop(tx);
            rx
        }
        let original = app.remote_ui.catalog.clone().unwrap();
        app.remote_ui.pending = Some(abandoned());
        app.remote_ui.loading = Some(abandoned());
        app.remote_ui.saving = Some(abandoned());
        assert!(!app.remote_ui.ready());

        app.remote_controls(&ctx);
        assert!(app.remote_ui.ready());
        assert!(app.remote_ui.catalog.as_ref() == Some(&original));
        assert_eq!(
            app.error.as_deref(),
            Some("SSH workspace save stopped. Try again.")
        );
    }

    #[test]
    fn setup_failure_explains_host_key_and_agent_errors() {
        let redact = |stage, error| {
            Diagnostic::SetupFailed(stage, DiagnosticFailure::classify(error)).to_string()
        };
        let stage = SetupPhase::Connect;
        let host_key = redact(stage, "Host key verification failed.");
        assert!(host_key.contains("Verify the host key in OpenSSH"));
        let auth = redact(stage, "editor@devbox: Permission denied (publickey).");
        assert!(auth.contains("load your key into the SSH agent"));
        assert!(!auth.contains("editor@devbox"));
        let other = redact(SetupPhase::InstallHelper, "Unsafe directory permissions.");
        assert!(other.contains("helper installation"));
        assert!(other.contains("Check the permissions and free space"));
    }

    #[test]
    fn ssh_output_copies_only_classified_connection_events() {
        use crate::app::tests::text_rect;

        let (_dir, ctx, mut app) = app();
        let (tx, events) = mpsc::channel();
        tx.send(ConnectEvent::Progress(SetupPhase::CheckHelper))
            .unwrap();
        tx.send(ConnectEvent::Prepared(Err(
            "editor@private.example: Permission denied (publickey). token=private".into(),
        )))
        .unwrap();
        app.remote_ui.connecting = Some(Connecting {
            events,
            cancel: Arc::new(AtomicBool::new(false)),
            host: "private.example".into(),
            implicit_home: false,
            original_profile: None,
        });
        app.execute(&ctx, Command::SshOutput);
        let size = egui::vec2(960.0, 650.0);
        frame(&ctx, &mut app, size, vec![]);
        let layout = frame(&ctx, &mut app, size, vec![]);
        let pos = layout
            .shapes
            .iter()
            .find_map(|shape| text_rect(&shape.shape, "Copy SSH summary"))
            .unwrap()
            .center();
        let mouse = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        frame(
            &ctx,
            &mut app,
            size,
            vec![egui::Event::PointerMoved(pos), mouse(true)],
        );
        let output = frame(&ctx, &mut app, size, vec![mouse(false)]);
        let copy = output
            .platform_output
            .commands
            .iter()
            .find_map(|command| match command {
                egui::OutputCommand::CopyText(text) => Some(text),
                _ => None,
            })
            .unwrap();
        assert!(copy.contains("Installed helper check"));
        assert!(copy.contains("SSH agent"));
        assert!(!copy.contains("private.example"));
        assert!(!copy.contains("token=private"));
        assert!(!app.error.as_deref().unwrap().contains("token=private"));
    }

    #[test]
    fn remote_explorer_is_available_from_the_activity_bar_and_filters_hosts() {
        use crate::app::tests::text_rect;
        use hedit::icons::Icon;
        let (_dir, ctx, mut app) = app();
        let size = egui::vec2(720.0, 480.0);
        for _ in 0..3 {
            frame(&ctx, &mut app, size, vec![]);
        }
        let output = frame(&ctx, &mut app, size, vec![]);
        let rect = output
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Mesh(mesh) if Icon::Remote.matches_texture(&ctx, mesh.texture_id) => {
                    Some(mesh.calc_bounds())
                }
                _ => None,
            })
            .expect("visible Remote Explorer activity icon");
        for pressed in [true, false] {
            frame(
                &ctx,
                &mut app,
                size,
                vec![
                    egui::Event::PointerMoved(rect.center()),
                    egui::Event::PointerButton {
                        pos: rect.center(),
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    },
                ],
            );
        }
        assert_eq!(app.sidebar, workbench_navigation::Sidebar::Remote);
        app.remote_ui.query = "dev".into();
        for _ in 0..3 {
            frame(&ctx, &mut app, size, vec![]);
        }
        let output = frame(&ctx, &mut app, size, vec![]);
        assert!(output
            .shapes
            .iter()
            .any(|s| text_rect(&s.shape, "devbox").is_some_and(|r| s.clip_rect.contains_rect(r))));
        assert!(!output
            .shapes
            .iter()
            .any(|s| text_rect(&s.shape, "cluster").is_some()));
    }

    #[test]
    fn remote_explorer_can_show_selected_hosts_or_all_hosts() {
        let (_dir, ctx, mut app) = app();
        let size = egui::vec2(880.0, 650.0);
        app.show_remote_explorer(&ctx);
        let click = |app: &mut HeditApp, label| click_remote_control(&ctx, app, size, label);
        let options = "SSH host options";
        click(&mut app, options);
        click(&mut app, "Manage visible hosts...");
        click(&mut app, "Clear selection");
        click(&mut app, "devbox");
        click(&mut app, "Show selected");
        let imports = &app.remote_ui.catalog.as_ref().unwrap().imports;
        assert!(imports.includes("devbox"));
        assert!(!imports.includes("cluster"));
        let output = frame(&ctx, &mut app, size, vec![]);
        assert!(remote_text(&output, "devbox").is_some());
        assert!(remote_text(&output, "cluster").is_none());
        assert!(!app.remote_ui.connect_choices("cluster").is_empty());

        click(&mut app, "1 hidden SSH host");
        click(&mut app, "Show all hosts");
        assert!(app
            .remote_ui
            .catalog
            .as_ref()
            .unwrap()
            .imports
            .includes("future"));
    }

    fn remote_text(output: &egui::FullOutput, label: &str) -> Option<egui::Rect> {
        output.shapes.iter().rev().find_map(|shape| {
            crate::app::tests::text_rect(&shape.shape, label)
                .filter(|rect| shape.clip_rect.contains(rect.center()))
        })
    }

    fn click_remote_control(
        ctx: &egui::Context,
        app: &mut HeditApp,
        size: egui::Vec2,
        label: &str,
    ) {
        frame(ctx, app, size, vec![]);
        let output = frame(ctx, app, size, vec![]);
        let position = if label == "SSH host options" {
            output.shapes.iter().find_map(|shape| {
                Icon::More
                    .matches_texture(ctx, shape.shape.texture_id())
                    .then(|| shape.shape.visual_bounding_rect())
            })
        } else {
            remote_text(&output, label)
        }
        .unwrap_or_else(|| panic!("missing control {label}"))
        .center();
        for pressed in [true, false] {
            frame(
                ctx,
                app,
                size,
                vec![
                    egui::Event::PointerMoved(position),
                    egui::Event::PointerButton {
                        pos: position,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    },
                ],
            );
        }
    }

    #[test]
    fn host_rows_expand_recent_folders_without_connecting() {
        let (_dir, ctx, mut app) = app();
        let size = egui::vec2(880.0, 650.0);
        let mut profile = ConnectChoice::Host("devbox").config(None);
        profile.root = "/work/reader".into();
        app.remote_ui
            .catalog
            .as_mut()
            .unwrap()
            .remember_opened(profile, false)
            .unwrap();
        app.show_remote_explorer(&ctx);
        let render = |app: &mut HeditApp| {
            frame(&ctx, app, size, vec![]);
            frame(&ctx, app, size, vec![])
        };
        assert!(remote_text(&render(&mut app), "/work/reader").is_none());
        click_remote_control(&ctx, &mut app, size, "devbox");
        assert!(remote_text(&render(&mut app), "/work/reader").is_some());
        assert!(app.remote_ui.connecting.is_none());
        assert!(app.remote_ui.pending.is_none());
        click_remote_control(&ctx, &mut app, size, "devbox");
        assert!(remote_text(&render(&mut app), "/work/reader").is_none());
        app.remote_ui.query = "reader".into();
        let output = render(&mut app);
        assert!(remote_text(&output, "/work/reader").is_some());
        assert!(remote_text(&output, "cluster").is_none());
        app.remote_ui.query.clear();
        assert!(remote_text(&render(&mut app), "/work/reader").is_none());
    }

    #[test]
    fn remote_explorer_filters_and_draws_arabic_workspace_names() {
        let (_dir, ctx, mut app) = app();
        settings_store::set_editor_font(&ctx, None);
        let size = egui::vec2(880.0, 650.0);
        let name = "\u{0628}\u{062a}";
        let mut profile = ConnectChoice::Host("devbox").config(None);
        profile.root = format!("/work/{name}");
        let root = profile.root.clone();
        app.remote_ui
            .catalog
            .as_mut()
            .unwrap()
            .remember(profile)
            .unwrap();
        app.show_remote_explorer(&ctx);
        click_remote_control(&ctx, &mut app, size, "Filter hosts and folders");
        frame(&ctx, &mut app, size, vec![egui::Event::Paste(name.into())]);
        assert_eq!(app.remote_ui.query, name);
        let output = frame(&ctx, &mut app, size, vec![]);
        assert!(remote_text(&output, "cluster").is_none());
        let workspace = output
            .shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) if text.galley.text() == root => Some(&text.galley),
                _ => None,
            })
            .expect("rendered matching workspace");
        let glyphs = &workspace.rows[0].glyphs;
        assert!(glyphs[6].pos.x > glyphs[7].pos.x);
    }

    #[test]
    fn browsing_a_saved_folder_retains_the_exact_endpoints_recovery_settings() {
        let (_dir, _ctx, mut app) = app();
        let mut saved = ConnectChoice::Host("user@DEVBOX").config(None);
        saved.root = "/work/reader".into();
        saved.managed = false;
        saved.target.helper = "/private/helper".into();
        saved.target.state = "/private/journal".into();
        app.remote_ui
            .catalog
            .as_mut()
            .unwrap()
            .remember(saved.clone())
            .unwrap();

        let mut chosen = ConnectChoice::Host("user@devbox").config(None);
        chosen.root.clone_from(&saved.root);
        assert!(app.remote_ui.saved_workspace(&chosen) == Some(&saved));
        chosen.target.port = 2222;
        assert!(app.remote_ui.saved_workspace(&chosen).is_none());
        chosen.target.port = 0;
        chosen.root = "/work/other".into();
        assert!(app.remote_ui.saved_workspace(&chosen).is_none());
    }

    fn finish_discovery(app: &mut HeditApp, ctx: &egui::Context) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while app.remote_ui.loading.is_some() {
            app.remote_controls(ctx);
            assert!(Instant::now() < deadline, "SSH discovery did not finish");
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn ssh_discovery_still_refreshes_hosts_when_the_catalog_cannot_be_read() {
        let (dir, ctx, mut app) = app();
        let settings = dir.path().join("settings");
        std::fs::create_dir(&settings).unwrap();
        app.settings_files.dir = Some(settings.clone());
        let config = dir.path().join("ssh-config");
        std::fs::write(&config, "Host refreshed\n").unwrap();
        app.remote_ui.catalog.as_mut().unwrap().config = Some(config.clone());
        let catalog_path = settings.join("ssh-workspaces.json");
        std::fs::write(&catalog_path, "invalid JSON").unwrap();
        app.load_remote_catalog(&ctx, CatalogLoad::Read);
        finish_discovery(&mut app, &ctx);
        assert_eq!(app.remote_ui.hosts.aliases, ["refreshed"]);
        assert_eq!(app.remote_ui.ssh_config(), Some(config));
        assert!(app.remote_ui.catalog_error.is_some());
        assert!(!app.remote_ui.can_save_catalog());
        app.save_remote_catalog(&ctx, Catalog::default());
        assert_eq!(
            std::fs::read_to_string(catalog_path).unwrap(),
            "invalid JSON"
        );
    }

    #[test]
    fn an_unreadable_ssh_config_does_not_replace_the_active_config() {
        let (dir, ctx, mut app) = app();
        let config = dir.path().join("active-config");
        std::fs::write(&config, "Host devbox\n").unwrap();
        app.remote_ui.selected_config = config.to_string_lossy().into_owned();
        app.load_remote_catalog(&ctx, CatalogLoad::ApplyConfig);
        finish_discovery(&mut app, &ctx);
        app.remote_ui.selected_config = dir
            .path()
            .join("missing-config")
            .to_string_lossy()
            .into_owned();
        app.load_remote_catalog(&ctx, CatalogLoad::ApplyConfig);
        finish_discovery(&mut app, &ctx);
        assert_eq!(app.remote_ui.hosts.aliases, ["devbox"]);
        assert_eq!(app.remote_ui.ssh_config(), Some(config));
        assert!(app
            .error
            .as_deref()
            .is_some_and(|message| message.starts_with("Cannot read the selected SSH config")));
    }

    #[cfg(unix)]
    #[test]
    fn remote_explorer_updates_when_a_config_parent_symlink_changes() {
        use std::os::unix::fs::symlink;
        let (dir, ctx, mut app) = app();
        for (folder, alias) in [("old", "first"), ("new", "second")] {
            std::fs::create_dir(dir.path().join(folder)).unwrap();
            std::fs::write(
                dir.path().join(folder).join("config"),
                format!("Host {alias}\n"),
            )
            .unwrap();
        }
        let active = dir.path().join("ssh");
        let next = dir.path().join("replacement");
        symlink("old", &active).unwrap();
        symlink("new", &next).unwrap();
        app.remote_ui.selected_config = active.join("config").to_string_lossy().into_owned();
        app.load_remote_catalog(&ctx, CatalogLoad::ApplyConfig);
        finish_discovery(&mut app, &ctx);
        assert_eq!(app.remote_ui.hosts.aliases, ["first"]);
        std::fs::rename(next, active).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while app.remote_ui.hosts.aliases != ["second"] {
            app.remote_controls(&ctx);
            assert!(
                Instant::now() < deadline,
                "the config symlink replacement was missed"
            );
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn ssh_imports_follow_config_replacements_and_new_include_files() {
        use hedit::remote::explorer::HostImports;
        use std::io::Write;

        let (dir, ctx, mut app) = app();
        let config = dir.path().join("ssh-config");
        let includes = dir.path().join("included");
        let pattern = includes.join("*.conf").to_string_lossy().replace('\\', "/");
        let configured = |hosts: &str| format!("Include \"{pattern}\"\n{hosts}");
        std::fs::write(&config, configured("Host devbox\n  User first\n")).unwrap();
        app.remote_ui.selected_config = config.to_string_lossy().into_owned();
        app.load_remote_catalog(&ctx, CatalogLoad::ApplyConfig);
        let wait = |app: &mut HeditApp, aliases: &[&str]| {
            let start = Instant::now();
            loop {
                app.remote_controls(&ctx);
                if app.remote_ui.loading.is_none() && app.remote_ui.hosts.aliases == aliases {
                    break;
                }
                assert!(
                    start.elapsed() < Duration::from_secs(15),
                    "expected {aliases:?}, found {:?}: {:?}",
                    app.remote_ui.hosts.aliases,
                    app.error,
                );
                thread::sleep(Duration::from_millis(10));
            }
        };
        wait(&mut app, &["devbox"]);
        app.remote_ui
            .catalog
            .as_mut()
            .unwrap()
            .set_imports(HostImports::Selected(["devbox".into()].into()))
            .unwrap();

        app.remote_ui.selected_config = "unapplied config path".into();
        let mut replacement = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        replacement
            .write_all(configured("Host renamed\n  User second\n").as_bytes())
            .unwrap();
        replacement.persist(&config).unwrap();
        wait(&mut app, &["renamed"]);
        let imports = &app.remote_ui.catalog.as_ref().unwrap().imports;
        assert!(!imports.includes("renamed"));
        assert_eq!(app.remote_ui.selected_config, "unapplied config path");

        std::fs::create_dir(&includes).unwrap();
        let restored = includes.join("devbox.conf");
        std::fs::write(&restored, "Host DevBox\n  User current\n  Port 2222\n").unwrap();
        wait(&mut app, &["DevBox", "renamed"]);
        assert!(app
            .remote_ui
            .catalog
            .as_ref()
            .unwrap()
            .imports
            .includes("DevBox"));
        let target = ConnectChoice::Host("DevBox")
            .config(app.remote_ui.ssh_config())
            .target;
        assert_eq!(target.config.as_ref(), Some(&config));
        assert_eq!(target.user, None);
        assert_eq!(target.port, 0);

        app.remote_ui
            .catalog
            .as_mut()
            .unwrap()
            .set_imports(HostImports::All)
            .unwrap();
        std::fs::remove_file(restored).unwrap();
        std::fs::write(includes.join("new.conf"), "Host new-alias\n").unwrap();
        wait(&mut app, &["new-alias", "renamed"]);
        assert!(app
            .remote_ui
            .catalog
            .as_ref()
            .unwrap()
            .imports
            .includes("new-alias"));
    }

    #[test]
    fn remote_navigation_preserves_documents_with_and_without_the_activity_bar() {
        use crate::app::tests::text_rect;
        use hedit::icons::Icon;
        let (_dir, ctx, mut app) = app();
        let size = egui::vec2(720.0, 480.0);
        app.workspace.open[0].page.text = "Keep this draft".into();
        app.workspace.edit(0, "").unwrap();
        for (activity_bar, icon) in [
            (true, Icon::Remote),
            (true, Icon::Files),
            (true, Icon::Remote),
            (false, Icon::Files),
            (false, Icon::Remote),
            (false, Icon::Files),
        ] {
            app.settings.show_activity_bar = activity_bar;
            for _ in 0..3 {
                frame(&ctx, &mut app, size, vec![]);
            }
            let output = frame(&ctx, &mut app, size, vec![]);
            let rect = output
                .shapes
                .iter()
                .find_map(|s| {
                    if !activity_bar && icon == Icon::Files {
                        return text_rect(&s.shape, "Files");
                    }
                    match &s.shape {
                        egui::Shape::Mesh(mesh) if icon.matches_texture(&ctx, mesh.texture_id) => {
                            Some(mesh.calc_bounds())
                        }
                        _ => None,
                    }
                })
                .expect("visible navigation control");
            for pressed in [true, false] {
                frame(
                    &ctx,
                    &mut app,
                    size,
                    vec![
                        egui::Event::PointerMoved(rect.center()),
                        egui::Event::PointerButton {
                            pos: rect.center(),
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: Modifiers::NONE,
                        },
                    ],
                );
            }
            assert_eq!(
                app.sidebar,
                if icon == Icon::Remote {
                    workbench_navigation::Sidebar::Remote
                } else {
                    workbench_navigation::Sidebar::Files
                }
            );
            assert_eq!(app.active().page.text, "Keep this draft");
        }
    }
    #[test]
    fn ssh_form_inherits_config_and_escape_closes_it() {
        let (dir, ctx, mut app) = app();
        let ssh_config = dir.path().join("config");
        app.remote_ui.edit(None, &ssh_config.to_string_lossy());
        app.remote_ui.host = "devbox".into();
        app.remote_ui.root = "/project".into();
        app.remote_ui.helper = "/opt/hedit-remote".into();
        app.remote_ui.state = "/private/recovery".into();
        let config = app.remote_ui.connection_config().unwrap();
        assert_eq!(config.target.port, 0);
        assert!(config.target.user.is_none());
        assert_eq!(config.target.config.unwrap(), ssh_config);
        frame(&ctx, &mut app, egui::vec2(720.0, 480.0), vec![]);
        frame(
            &ctx,
            &mut app,
            egui::vec2(720.0, 480.0),
            vec![crate::app::tests::key(Key::Escape, Modifiers::NONE)],
        );
        assert!(!app.remote_ui.dialog);
        app.remote_ui.port = "0".into();
        assert!(app.remote_ui.connection_config().is_err());
    }
    #[test]
    fn new_connections_need_only_a_host_and_manual_paths_are_explicit() {
        let (_dir, _ctx, mut app) = app();
        app.remote_ui.edit(None, "");
        app.remote_ui.host = "devbox".into();
        let config = app.remote_ui.connection_config().unwrap();
        assert!(config.managed && config.root.is_empty() && config.target.helper.is_empty());
        app.remote_ui.manual_helper = true;
        assert!(app.remote_ui.connection_config().is_err());
    }
    #[test]
    fn enabling_automatic_helpers_retains_existing_recovery_and_new_roots_get_new_storage() {
        let (_dir, _ctx, mut app) = app();
        let original = RemoteConfig {
            target: SshTarget {
                routing: Default::default(),
                host: "devbox".into(),
                user: None,
                port: 0,
                config: None,
                helper: "/old/helper".into(),
                state: "/private/existing-drafts".into(),
            },
            root: "/work/project".into(),
            managed: false,
            interactive_auth: false,
            takeover: false,
        };
        app.remote_ui.edit(Some(&original), "");
        app.remote_ui.manual_helper = false;
        let config = app.remote_ui.connection_config().unwrap();
        assert!(config.managed);
        assert_eq!(config.target.state, original.target.state);
        app.remote_ui.root = "/work/other".into();
        assert!(app
            .remote_ui
            .connection_config()
            .unwrap()
            .target
            .state
            .is_empty());
        app.remote_ui.state = "/private/other-recovery".into();
        assert_eq!(
            app.remote_ui.connection_config().unwrap().target.state,
            "/private/other-recovery"
        );
    }
    #[test]
    fn host_connection_settings_are_on_the_context_menu_without_starting_ssh() {
        use crate::app::tests::text_rect;
        let (_dir, ctx, mut app) = app();
        let size = egui::vec2(720.0, 480.0);
        app.show_remote_explorer(&ctx);
        for _ in 0..4 {
            frame(&ctx, &mut app, size, vec![]);
        }
        let output = frame(&ctx, &mut app, size, vec![]);
        let row = output
            .shapes
            .iter()
            .find_map(|s| text_rect(&s.shape, "devbox"))
            .unwrap();
        for pressed in [true, false] {
            frame(
                &ctx,
                &mut app,
                size,
                vec![
                    egui::Event::PointerMoved(row.center()),
                    egui::Event::PointerButton {
                        pos: row.center(),
                        button: egui::PointerButton::Secondary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    },
                ],
            );
        }
        let output = frame(&ctx, &mut app, size, vec![]);
        let settings = output
            .shapes
            .iter()
            .find_map(|s| text_rect(&s.shape, "Connection settings…"))
            .unwrap();
        for pressed in [true, false] {
            frame(
                &ctx,
                &mut app,
                size,
                vec![
                    egui::Event::PointerMoved(settings.center()),
                    egui::Event::PointerButton {
                        pos: settings.center(),
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    },
                ],
            );
        }
        assert!(app.remote_ui.dialog);
        assert_eq!(app.remote_ui.host, "devbox");
        assert!(!app.remote_ui.manual_helper);
        assert!(app.remote_ui.connecting.is_none());
    }
    #[test]
    #[ignore = "writes Remote Explorer PNG previews to HEDIT_PREVIEW_DIR"]
    fn export_remote_explorer() {
        let path =
            PathBuf::from(std::env::var_os("HEDIT_PREVIEW_DIR").expect("set HEDIT_PREVIEW_DIR"));
        std::fs::create_dir_all(&path).unwrap();
        for (name, size) in [
            ("small", egui::vec2(720.0, 480.0)),
            ("large", egui::vec2(1280.0, 820.0)),
        ] {
            let (_dir, ctx, mut app) = app();
            app.show_remote_explorer(&ctx);
            for dialog in [false, true] {
                if dialog {
                    app.remote_ui.edit(None, "");
                    app.remote_ui.host = "devbox".into();
                }
                for _ in 0..4 {
                    frame(&ctx, &mut app, size, vec![]);
                }
                let output = frame(&ctx, &mut app, size, vec![]);
                let svg = crate::preview::export(
                    &output.shapes,
                    [size.x, size.y],
                    app.theme.background.color(),
                );
                let fonts = resvg::usvg::FontdbResolver::system();
                let resolvers = resvg::usvg::Resolvers {
                    font: &fonts,
                    ..Default::default()
                };
                let tree =
                    resvg::usvg::Tree::from_str(&svg, &resvg::usvg::Options::default(), &resolvers)
                        .unwrap();
                let mut pixels =
                    resvg::tiny_skia::Pixmap::new(size.x as u32, size.y as u32).unwrap();
                resvg::render(
                    &tree,
                    resvg::tiny_skia::Transform::identity(),
                    &mut pixels.as_mut(),
                );
                pixels
                    .save_png(path.join(format!(
                        "remote-{name}-{}.png",
                        if dialog { "dialog" } else { "explorer" }
                    )))
                    .unwrap();
            }
        }
    }

    #[test]
    fn ssh_receipt_ui_schedules_a_deadline_but_no_offline_poll() {
        let ctx = egui::Context::default();
        let frame = |delay| {
            crate::app::tests::run_pass(
                &ctx,
                egui::RawInput {
                    predicted_dt: 0.0,
                    ..Default::default()
                },
                |ctx| schedule_backpressure_repaint(ctx, delay),
            )
            .viewport_output[&egui::ViewportId::ROOT]
                .repaint_delay
        };
        for _ in 0..2 {
            frame(None);
        }
        let deadline = Duration::from_millis(1250);
        assert_eq!(frame(Some(deadline)), deadline);
        assert_eq!(frame(None), Duration::MAX);
    }

    #[test]
    #[ignore = "requires the disposable SSH fixture from make test-remote-live"]
    fn checkpoint_defers_remote_view_while_a_document_job_is_busy() {
        let directory = tempfile::tempdir().unwrap();
        let workspace = live_test_workspace(directory.path());
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        let document = app.workspace.editor.get(app.active().view.id).unwrap();
        let (ready, started) = mpsc::channel();
        let (release, wait) = mpsc::channel();
        let worker = thread::spawn(move || {
            let _document = document.lock().unwrap();
            ready.send(()).unwrap();
            // A bounded hold makes the unfixed UI block observable without
            // leaving a deadlocked test worker behind after failure.
            let _ = wait.recv_timeout(Duration::from_secs(2));
        });
        started.recv_timeout(Duration::from_secs(5)).unwrap();
        app.start_test_job(None);
        let before = Instant::now();
        app.checkpoint(&ctx);
        let elapsed = before.elapsed();
        let _ = release.send(());
        worker.join().unwrap();
        assert!(
            elapsed < Duration::from_millis(500),
            "remote checkpoint blocked the UI for {elapsed:?} while a document job held its lock"
        );
        assert!(!app.checkpoint_pending);
        app.clear_test_job();
        app.checkpoint(&ctx);
        let before = Instant::now();
        while app.checkpoint_pending {
            assert!(before.elapsed() < Duration::from_secs(10));
            app.receive(&ctx);
            thread::sleep(Duration::from_millis(5));
        }
        assert!(app.error.is_none(), "{:?}", app.error);
        assert!(!directory.path().join("client").exists());
    }
}
