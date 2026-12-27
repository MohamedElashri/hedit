//! Window-local notification history and bounded operation logs.
use super::*;
use hedit::icons::Icon;
use std::path::Path;
const MAX_ENTRIES: usize = 128;
const MAX_BYTES: usize = 256 * 1024;
const MAX_MESSAGE_CHARS: usize = 4096;
const MAX_LOGS: usize = 8;
const MAX_LOG_BYTES: usize = 8 * 1024 * 1024;
const MAX_LOG_VIEW_BYTES: usize = 64 * 1024;

fn message_preview(message: &str) -> &str {
    match message.char_indices().nth(MAX_MESSAGE_CHARS) {
        Some((cutoff, _)) => &message[..cutoff],
        None => message,
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Action {
    RetrySave {
        view: u64,
        path: Option<String>,
        save_as: bool,
    },
    Output {
        run: u64,
    },
    LanguageSession {
        session: u64,
    },
    GitLog {
        scope: u64,
    },
    Checkpoint,
    SaveDraftAs {
        view: u64,
    },
    SearchRun {
        run: u64,
    },
    UpdateRun {
        run: u64,
    },
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Info,
    Success,
    Warning,
    Error,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Source {
    #[default]
    Editor,
    Save,
    Recovery,
    Build,
    Language,
    Git,
    Search,
    Settings,
    Updates,
}
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum SeverityFilter {
    #[default]
    All,
    Errors,
    Warnings,
    Information,
}
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Tab {
    #[default]
    Attention,
    History,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Scope {
    #[default]
    Editor,
    Open(u64),
    Save(u64),
    Recovery,
    Build(u64),
    Git(u64),
    Language(u64),
    LanguageOperation(u64),
    Search(u64),
    Settings,
    Updates(u64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Lifecycle {
    Open,
    Resolved,
    Superseded,
    Dismissed,
    Recorded,
}

pub(super) struct Event {
    pub scope: Scope,
    pub kind: Kind,
    pub message: String,
    pub context: Option<Context>,
    pub action: Option<Action>,
}

#[derive(PartialEq, Eq)]
pub(super) enum Context {
    Text(String),
    LanguageServer { id: String, root: PathBuf },
}

impl From<String> for Context {
    fn from(text: String) -> Self {
        Self::Text(text)
    }
}

impl Context {
    fn label(&self) -> std::borrow::Cow<'_, str> {
        match self {
            Self::Text(text) => text.as_str().into(),
            Self::LanguageServer { id, root } => format!("{id} · {}", root.display()).into(),
        }
    }

    fn bytes(&self) -> usize {
        match self {
            Self::Text(text) => text.len(),
            Self::LanguageServer { id, root } => id.len() + root.as_os_str().len(),
        }
    }
}

struct Entry {
    id: u64,
    kind: Kind,
    source: Source,
    scope: Scope,
    lifecycle: Lifecycle,
    context: Option<Context>,
    time: std::time::SystemTime,
    message: String,
    truncated: bool,
    action: Option<Action>,
    count: u32,
    read: bool,
    has_log: bool,
}

struct Log {
    entry: u64,
    text: String,
}

#[derive(Default)]
pub(super) struct State {
    pub open: bool,
    focus_requested: bool,
    entries: VecDeque<Entry>,
    bytes: usize,
    next: u64,
    logs: VecDeque<Log>,
    log_bytes: usize,
    shown_log: Option<(u64, usize)>,
    expanded: Option<u64>,
    tab: Tab,
    seen_error: Option<String>,
    seen_notice: String,
    seen_git: Option<(u64, String)>,
    active: Option<(Source, Option<Action>)>,
    active_entry: Option<u64>,
    filter: SeverityFilter,
    query: String,
    pub pending_save: Option<(jobs::Id, Action)>,
}
impl Action {
    fn label(&self) -> &'static str {
        match self {
            Self::RetrySave { .. } => "Retry save",
            Self::Output { .. } => "Open output",
            Self::LanguageSession { .. } => "Open Language Servers",
            Self::GitLog { .. } => "Open Git output",
            Self::Checkpoint => "Retry checkpoint",
            Self::SaveDraftAs { .. } => Command::SaveAs.label(),
            Self::SearchRun { .. } => "Open Search",
            Self::UpdateRun { .. } => "Open Updates",
        }
    }

    fn source(&self) -> Source {
        match self {
            Self::RetrySave { .. } => Source::Save,
            Self::Output { .. } => Source::Build,
            Self::LanguageSession { .. } => Source::Language,
            Self::GitLog { .. } => Source::Git,
            Self::Checkpoint | Self::SaveDraftAs { .. } => Source::Recovery,
            Self::SearchRun { .. } => Source::Search,
            Self::UpdateRun { .. } => Source::Updates,
        }
    }

    fn scope(&self) -> Scope {
        match *self {
            Self::RetrySave { view, .. } => Scope::Save(view),
            Self::Checkpoint | Self::SaveDraftAs { .. } => Scope::Recovery,
            Self::Output { run } => Scope::Build(run),
            Self::GitLog { scope } => Scope::Git(scope),
            Self::LanguageSession { session } => Scope::Language(session),
            Self::SearchRun { run } => Scope::Search(run),
            Self::UpdateRun { run } => Scope::Updates(run),
        }
    }

    fn current(&self, app: &HeditApp) -> bool {
        match self {
            Self::Output { run } => app.build.run_id == *run,
            Self::GitLog { scope } => app.source_control.notification_output_is_current(*scope),
            Self::LanguageSession { session } => app.languages.notification_session() == *session,
            Self::SearchRun { run } => app.quality.folder_generation == *run,
            Self::UpdateRun { run } => app.updates.notification_run() == *run,
            _ => true,
        }
    }

    fn available(&self, app: &HeditApp) -> bool {
        !app.closing
            && self.current(app)
            && match self {
                Self::RetrySave { view, path, .. } => {
                    !app.jobs.is_running()
                        && app
                            .workspace
                            .open
                            .iter()
                            .any(|buffer| buffer.view.id == *view && buffer.page.info.path == *path)
                }
                Self::Checkpoint => app.can_checkpoint(),
                Self::SaveDraftAs { view } => {
                    app.checkpoint_error.is_some()
                        && app.workspace.remote.is_none()
                        && app.editor_input_enabled()
                        && !app.source_control.open
                        && app.active().view.id == *view
                        && (app.active().page.info.dirty || app.notebooks.dirty(*view))
                        && app.command_enabled(Command::SaveAs)
                }
                _ => true,
            }
    }

    fn button(&self, ui: &mut egui::Ui, app: &HeditApp) -> egui::Response {
        let response = ui.add_enabled(self.available(app), egui::Button::new(self.label()).small());
        match self {
            Self::Output { run } if app.build.run_id != *run => {
                response.on_disabled_hover_text("A newer build replaced this output")
            }
            Self::GitLog { scope }
                if !app.source_control.notification_output_is_current(*scope) =>
            {
                response.on_disabled_hover_text("The active Git repository changed")
            }
            Self::RetrySave { .. } => response.on_disabled_hover_text(
                "Retry when the original document is open and the editor is idle",
            ),
            Self::SaveDraftAs { .. } => response
                .on_hover_text(format!("Save {} to disk", app.active().view.name))
                .on_disabled_hover_text("Select a modified local tab when the editor is idle"),
            _ if !self.current(app) => response.on_disabled_hover_text("This operation has ended"),
            _ => response,
        }
    }
}

impl Scope {
    fn source(self) -> Source {
        match self {
            Self::Editor | Self::Open(_) => Source::Editor,
            Self::Save(_) => Source::Save,
            Self::Recovery => Source::Recovery,
            Self::Build(_) => Source::Build,
            Self::Git(_) => Source::Git,
            Self::Language(_) | Self::LanguageOperation(_) => Source::Language,
            Self::Search(_) => Source::Search,
            Self::Settings => Source::Settings,
            Self::Updates(_) => Source::Updates,
        }
    }
}

impl Lifecycle {
    fn label(self) -> Option<&'static str> {
        match self {
            Self::Open | Self::Recorded => None,
            Self::Resolved => Some("Resolved"),
            Self::Superseded => Some("Superseded"),
            Self::Dismissed => Some("Dismissed"),
        }
    }
}

impl Source {
    fn label(self) -> &'static str {
        match self {
            Self::Editor => "Editor",
            Self::Save => "Save",
            Self::Recovery => "Recovery",
            Self::Build => "Build",
            Self::Language => "Language servers",
            Self::Git => "Git",
            Self::Search => "Search",
            Self::Settings => "Settings",
            Self::Updates => "Updates",
        }
    }
}

impl Kind {
    fn label(self) -> &'static str {
        match self {
            Self::Error => "Error",
            Self::Warning => "Warning",
            Self::Success => "Success",
            Self::Info => "Information",
        }
    }

    pub(in crate::app) fn color(self, theme: &Theme) -> egui::Color32 {
        match self {
            Self::Error => theme.error.color(),
            Self::Warning => theme.warning.color(),
            Self::Success => theme.success.color(),
            Self::Info => theme.muted.color(),
        }
    }

    pub(in crate::app) fn diagnostic(severity: u8) -> Self {
        match severity {
            1 => Self::Error,
            2 => Self::Warning,
            _ => Self::Info,
        }
    }

    pub(in crate::app) fn marker(self, ui: &mut egui::Ui, theme: &Theme) {
        let icon = match self {
            Self::Error => Some(Icon::Error),
            Self::Warning => Some(Icon::Warning),
            Self::Success => Some(Icon::Check),
            Self::Info => None,
        };
        let (rect, _) = ui.allocate_exact_size(egui::vec2(14.0, 14.0), egui::Sense::hover());
        if let Some(icon) = icon {
            icon.paint(ui, rect, self.color(theme));
        } else {
            ui.painter()
                .circle_filled(rect.center(), 2.5, self.color(theme));
        }
    }

    pub(in crate::app) fn inline(self, ui: &mut egui::Ui, theme: &Theme, message: &str) {
        ui.horizontal_top(|ui| {
            self.marker(ui, theme);
            ui.vertical(|ui| {
                ui.label(
                    RichText::new(self.label())
                        .strong()
                        .color(self.color(theme)),
                );
                ui.add(egui::Label::new(message).wrap().selectable(true));
            });
        });
    }
}
impl Entry {
    fn keeps_retry(&self) -> bool {
        self.lifecycle == Lifecycle::Open
            && matches!(
                self.action,
                Some(Action::Checkpoint | Action::RetrySave { .. })
            )
    }

    fn caption(&self) -> String {
        let secs = self
            .time
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        format!(
            "{:02}:{:02}:{:02} UTC",
            secs / 3600 % 24,
            secs / 60 % 60,
            secs % 60
        )
    }

    fn bytes(&self) -> usize {
        self.message.len()
            + self.context.as_ref().map_or(0, Context::bytes)
            + match &self.action {
                Some(Action::RetrySave {
                    path: Some(path), ..
                }) => path.len(),
                _ => 0,
            }
    }

    fn matches(&self, filter: SeverityFilter, query: &str) -> bool {
        let severity = match filter {
            SeverityFilter::All => true,
            SeverityFilter::Errors => self.kind == Kind::Error,
            SeverityFilter::Warnings => self.kind == Kind::Warning,
            SeverityFilter::Information => matches!(self.kind, Kind::Info | Kind::Success),
        };
        severity
            && (query.is_empty()
                || self.message.to_lowercase().contains(query)
                || self
                    .context
                    .as_ref()
                    .is_some_and(|context| context.label().to_lowercase().contains(query))
                || self.source.label().to_lowercase().contains(query))
    }
}
impl State {
    pub(super) fn seen_status(&mut self, notice: &str) {
        notice.clone_into(&mut self.seen_notice);
    }

    pub fn unread(&self) -> usize {
        self.entries.iter().filter(|e| !e.read).count()
    }

    fn clear_history(&mut self) {
        let history: Vec<_> = self
            .entries
            .iter()
            .filter(|entry| entry.lifecycle != Lifecycle::Open)
            .map(|entry| entry.id)
            .collect();
        for id in history {
            self.remove(id);
        }
    }

    fn dismiss_entry(&mut self, id: u64) {
        if let Some(entry) = self.entries.iter_mut().find(|entry| entry.id == id) {
            entry.read = true;
            if entry.lifecycle == Lifecycle::Open && !entry.keeps_retry() {
                entry.lifecycle = Lifecycle::Dismissed;
            }
        }
    }

    pub(super) fn take_save_retry(&mut self, job: Option<jobs::Id>) -> Option<Action> {
        if self
            .pending_save
            .as_ref()
            .is_some_and(|(id, _)| Some(*id) == job)
        {
            self.pending_save.take().map(|(_, action)| action)
        } else {
            None
        }
    }
    #[cfg(test)]
    fn push(&mut self, kind: Kind, source: Source, message: String, action: Option<Action>) {
        let scope = action.as_ref().map_or(Scope::Editor, Action::scope);
        assert_eq!(scope.source(), source);
        self.record(
            Event {
                scope,
                kind,
                message,
                context: None,
                action,
            },
            None,
        );
    }

    pub(super) fn record(&mut self, event: Event, log: Option<String>) -> Option<u64> {
        let Event {
            scope,
            kind,
            mut message,
            context,
            action,
        } = event;
        let length = message_preview(&message).len();
        let truncated = length < message.len();
        if truncated {
            message.truncate(length);
            message.push('…');
            message.shrink_to_fit();
        }
        if message.trim().is_empty() {
            return None;
        }
        let time = std::time::SystemTime::now();
        let lifecycle = if matches!(kind, Kind::Error | Kind::Warning) {
            Lifecycle::Open
        } else {
            Lifecycle::Recorded
        };
        if !truncated && log.is_none() {
            if let Some((index, _)) = self
                .entries
                .iter()
                .enumerate()
                .rev()
                .take(
                    if scope == Scope::Editor || lifecycle == Lifecycle::Recorded {
                        1
                    } else {
                        MAX_ENTRIES
                    },
                )
                .find(|(_, entry)| {
                    !entry.truncated
                        && entry.scope == scope
                        && entry.lifecycle == lifecycle
                        && entry.kind == kind
                        && entry.message == message
                        && entry.context == context
                        && entry.action == action
                })
            {
                let mut previous = self.entries.remove(index).unwrap();
                previous.count = previous.count.saturating_add(1);
                previous.time = time;
                let id = previous.id;
                self.entries.push_back(previous);
                return Some(id);
            }
        }
        self.next = self.next.wrapping_add(1);
        let entry = Entry {
            id: self.next,
            kind,
            source: scope.source(),
            scope,
            lifecycle,
            context,
            time,
            message,
            truncated,
            action,
            count: 1,
            read: false,
            has_log: log.is_some(),
        };
        let id = entry.id;
        self.bytes += entry.bytes();
        self.entries.push_back(entry);
        while self.entries.len() > MAX_ENTRIES || self.bytes > MAX_BYTES {
            // A burst of routine notices must not displace a pending recovery or save warning.
            let victim = self
                .entries
                .iter()
                .find(|entry| {
                    entry.lifecycle != Lifecycle::Open
                        || !matches!(entry.scope, Scope::Recovery | Scope::Save(_))
                })
                .unwrap_or(&self.entries[0])
                .id;
            self.remove(victim);
        }
        if let Some(log) = log.filter(|_| self.entries.iter().any(|entry| entry.id == id)) {
            self.store_log(id, log);
        }
        Some(id)
    }
    pub(super) fn unread_kind(&self) -> Kind {
        if self
            .entries
            .iter()
            .any(|entry| !entry.read && entry.kind == Kind::Error)
        {
            Kind::Error
        } else if self
            .entries
            .iter()
            .any(|entry| !entry.read && entry.kind == Kind::Warning)
        {
            Kind::Warning
        } else {
            Kind::Info
        }
    }
    fn remove(&mut self, id: u64) {
        if let Some(index) = self.entries.iter().position(|e| e.id == id) {
            let entry = self.entries.remove(index).unwrap();
            self.bytes = self.bytes.saturating_sub(entry.bytes());
        }
        if let Some(index) = self.logs.iter().position(|log| log.entry == id) {
            self.log_bytes -= self.logs.remove(index).unwrap().text.len();
        }
        if self.expanded == Some(id) {
            self.expanded = None;
        }
    }

    fn store_log(&mut self, entry: u64, mut text: String) {
        if text.len() > MAX_LOG_BYTES {
            text.truncate(text.floor_char_boundary(MAX_LOG_BYTES));
            text.shrink_to_fit();
        }
        self.log_bytes += text.len();
        self.logs.push_back(Log { entry, text });
        while self.logs.len() > MAX_LOGS || self.log_bytes > MAX_LOG_BYTES {
            self.log_bytes -= self.logs.pop_front().unwrap().text.len();
        }
    }

    fn log(&self, id: u64) -> Option<&str> {
        self.logs
            .iter()
            .find(|log| log.entry == id)
            .map(|log| log.text.as_str())
    }

    fn set_lifecycle(&mut self, matches: impl Fn(&Entry) -> bool, lifecycle: Lifecycle) {
        for entry in &mut self.entries {
            if (entry.lifecycle == Lifecycle::Open
                || entry.lifecycle == Lifecycle::Dismissed && lifecycle != Lifecycle::Dismissed
                || entry.lifecycle == Lifecycle::Recorded && lifecycle == Lifecycle::Superseded)
                && matches(entry)
            {
                entry.lifecycle = lifecycle;
                entry.read = true;
            }
        }
    }

    pub(super) fn end_scope(&mut self, scope: Scope, lifecycle: Lifecycle) {
        self.set_lifecycle(|entry| entry.scope == scope, lifecycle);
    }

    pub(super) fn resolve_context(&mut self, scope: Scope, context: &str) {
        self.set_lifecycle(
            |entry| {
                entry.scope == scope
                    && matches!(&entry.context, Some(Context::Text(text)) if text == context)
            },
            Lifecycle::Resolved,
        );
    }

    pub(super) fn end_server_notices(
        &mut self,
        session: u64,
        lifecycle: Lifecycle,
        matches: impl Fn(&str, &Path) -> bool,
    ) {
        self.set_lifecycle(
            |entry| entry.scope == Scope::Language(session)
                && matches!(&entry.context, Some(Context::LanguageServer { id: server, root: workspace })
                    if matches(server, workspace)),
            lifecycle,
        );
    }

    pub(super) fn record_git(&mut self, scope: u64, context: Option<String>, message: String) {
        self.seen_git = Some((scope, message.clone()));
        self.record(
            Event {
                scope: Scope::Git(scope),
                kind: Kind::Error,
                context: context.map(Into::into),
                message: message.clone(),
                action: Some(Action::GitLog { scope }),
            },
            Some(message),
        );
    }

    fn retire_actions(&mut self, matches: impl Fn(&Action) -> bool) {
        for entry in &mut self.entries {
            if entry.action.as_ref().is_some_and(&matches) {
                let old_size = entry.bytes();
                entry.action = None;
                self.bytes -= old_size - entry.bytes();
                if matches!(entry.lifecycle, Lifecycle::Open | Lifecycle::Dismissed) {
                    entry.lifecycle = Lifecycle::Resolved;
                    entry.read = true;
                }
            }
        }
    }
}
impl HeditApp {
    pub(super) fn notify(&mut self, kind: Kind, message: String, action: Option<Action>) {
        let scope = action.as_ref().map_or(Scope::Editor, Action::scope);
        self.notifications.record(
            Event {
                scope,
                kind,
                message,
                action,
                context: None,
            },
            None,
        );
    }

    pub(super) fn warn(&mut self, source: Source, message: String) {
        debug_assert_eq!(source, Source::Settings);
        self.notifications.record(
            Event {
                scope: Scope::Settings,
                kind: Kind::Warning,
                message: message.clone(),
                action: None,
                context: None,
            },
            None,
        );
        self.notice = message;
        self.notifications.seen_notice.clone_from(&self.notice);
    }

    pub(super) fn present_error(&mut self, error: String, action: Option<Action>) {
        let scope = action.as_ref().map_or(Scope::Editor, Action::scope);
        let context = match &action {
            Some(Action::RetrySave { path, .. }) => {
                Some(path.as_deref().unwrap_or("Untitled").to_owned().into())
            }
            _ => None,
        };
        self.present_failure(Event {
            scope,
            kind: Kind::Error,
            message: error,
            action,
            context,
        });
    }

    pub(super) fn present_failure(&mut self, event: Event) {
        self.observe_editor_error();
        let scope = event.scope;
        let error = event.message.clone();
        let action = event.action.clone();
        let id = self.notifications.record(event, None);
        self.notifications.active_entry = id;
        if scope == Scope::Recovery {
            if let Some(entry) = self
                .notifications
                .entries
                .iter_mut()
                .find(|entry| Some(entry.id) == id)
            {
                entry.read = false;
            }
        }
        self.notifications.active = Some((scope.source(), action));
        self.notifications.seen_error = Some(error.clone());
        self.transient_error = None;
        self.error = Some(error);
    }

    pub(super) fn dismiss_error(&mut self) -> bool {
        self.observe_editor_error();
        let active = self.notifications.active_entry;
        self.notifications.set_lifecycle(
            |entry| {
                Some(entry.id) == active && matches!(entry.scope, Scope::Editor | Scope::Open(_))
            },
            Lifecycle::Dismissed,
        );
        self.clear_error_banner()
    }

    pub(super) fn archive_transient_error(&mut self) {
        let active = self.notifications.active_entry;
        if let Some(entry) = self
            .notifications
            .entries
            .iter_mut()
            .find(|entry| Some(entry.id) == active && entry.lifecycle == Lifecycle::Open)
        {
            entry.lifecycle = Lifecycle::Recorded;
        }
        self.clear_error_banner();
    }

    fn clear_error_banner(&mut self) -> bool {
        self.notifications.active_entry = None;
        self.notifications.active = None;
        self.notifications.seen_error = None;
        self.transient_error = None;
        self.error.take().is_some()
    }

    pub(super) fn resolve_alert(&mut self, matches: impl Fn(&Action) -> bool) {
        self.observe_editor_error();
        self.notifications.retire_actions(&matches);
        if self
            .notifications
            .active
            .as_ref()
            .and_then(|(_, action)| action.as_ref())
            .is_some_and(matches)
        {
            self.dismiss_error();
        }
    }

    pub(super) fn resolve_save_alerts(&mut self, view: u64) {
        self.resolve_alert(
            |action| matches!(action, Action::RetrySave { view: target, .. } if *target == view),
        );
    }

    pub(super) fn observe_editor_error(&mut self) {
        if self.notifications.seen_error != self.error {
            self.notifications.seen_error.clone_from(&self.error);
            self.notifications.active = None;
            self.notifications.active_entry = None;
            if let Some(error) = self.error.clone() {
                let action = error
                    .starts_with(CHECKPOINT_FAILED)
                    .then_some(Action::Checkpoint);
                let source = action.as_ref().map_or(Source::Editor, Action::source);
                let scope = action.as_ref().map_or(Scope::Editor, Action::scope);
                self.notifications.active = Some((source, action.clone()));
                self.notifications.active_entry = self.notifications.record(
                    Event {
                        scope,
                        kind: Kind::Error,
                        message: error,
                        action,
                        context: None,
                    },
                    None,
                );
            }
        }
    }

    pub(super) fn observe_notice(&mut self) {
        if self.notifications.seen_notice != self.notice {
            self.notifications.seen_notice = self.notice.clone();
            if self.notice != "Ready." && self.notice != "File saved." {
                self.notify(Kind::Info, self.notice.clone(), None);
            }
        }
    }

    pub(super) fn observe_notifications(&mut self) {
        self.observe_editor_error();
        self.observe_notice();
        let git = self.source_control.notification_error();
        if self
            .notifications
            .seen_git
            .as_ref()
            .map(|(scope, error)| (*scope, error.as_str()))
            != git
        {
            if let Some((scope, error)) = git.map(|(scope, error)| (scope, error.to_owned())) {
                self.notifications.record_git(
                    scope,
                    self.source_control.notification_root(),
                    error,
                );
            } else {
                self.notifications.seen_git = None;
            }
        }
        let workspace = &self.workspace;
        let git = &self.source_control;
        let session = self.languages.notification_session();
        let build = self.build.run_id;
        let search = self.quality.folder_generation;
        let update = self.updates.notification_run();
        self.notifications.set_lifecycle(
            |entry| match entry.scope {
                Scope::Git(scope) => !git.notification_output_is_current(scope),
                Scope::Language(previous) | Scope::LanguageOperation(previous) => previous != session,
                Scope::Search(run) => run != search,
                Scope::Updates(run) => run != update,
                Scope::Build(run) => run != build,
                _ => matches!(&entry.action, Some(Action::RetrySave { view, path, .. }) if
                    !workspace.open.iter().any(|buffer| buffer.view.id == *view && buffer.page.info.path == *path)),
            },
            Lifecycle::Superseded,
        );
        if self.notifications.active.as_ref().is_some_and(|(_, action)| {
            matches!(action, Some(Action::RetrySave { view, path, .. }) if !self.workspace.open.iter().any(|buffer| buffer.view.id == *view && buffer.page.info.path == *path))
        }) {
            self.dismiss_error();
        }
    }

    pub(super) fn publish_notification(&mut self, event: Event, log: Option<String>) {
        self.notifications.record(event, log);
    }

    pub(super) fn toggle_notifications(&mut self) {
        self.notifications.open = !self.notifications.open;
        self.notifications.focus_requested = self.notifications.open;
    }

    pub(super) fn notification_action(&mut self, ctx: &egui::Context, action: Action) {
        if self.closing || !action.current(self) {
            return;
        }
        match &action {
            Action::RetrySave {
                view,
                path,
                save_as,
            } => {
                if self.jobs.is_running() {
                    return;
                }
                let Some(index) = self
                    .workspace
                    .open
                    .iter()
                    .position(|b| b.view.id == *view && b.page.info.path == *path)
                else {
                    self.notice = "Open the original file before retrying this save.".into();
                    return;
                };
                self.select_tab(index);
                if self
                    .notifications
                    .active
                    .as_ref()
                    .is_some_and(|(_, active)| active.as_ref() == Some(&action))
                {
                    self.dismiss_error();
                }
                self.save_file(ctx, *save_as);
            }
            Action::Output { run } => {
                if self.build.run_id != *run {
                    return;
                }
                self.show_build_output();
            }
            Action::LanguageSession { .. } => {
                self.open_preferences(PreferencesPage::LanguageServers)
            }
            Action::GitLog { scope } => {
                if !self.source_control.notification_output_is_current(*scope) {
                    return;
                }
                self.show_git_sidebar(ctx);
                if self.source_control.notification_output_is_current(*scope) {
                    self.source_control.open_notification_output();
                }
            }
            Action::Checkpoint => {
                if self.can_checkpoint() {
                    self.checkpoint_error = None;
                    self.checkpoint(ctx);
                }
            }
            Action::SaveDraftAs { .. } => {
                if !action.available(self) {
                    return;
                }
                self.execute(ctx, Command::SaveAs);
            }
            Action::SearchRun { .. } => self.show_search_sidebar(),
            Action::UpdateRun { .. } => self.show_updates(),
        }
        self.notifications.open = false;
    }
}

mod ui;

#[cfg(test)]
mod tests;
