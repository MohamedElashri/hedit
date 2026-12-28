#[cfg(test)]
mod accessibility_tests;
mod accessible_tabs;
mod advanced_edit;
mod auto_complete;
mod bidi_view;
mod build_panel;
mod changes;
mod chords;
mod chrome;
mod clipboard_lines;
mod close;
#[cfg(test)]
mod close_tests;
mod commands;
mod conflict_blocks;
mod controls;
mod counterpart;
#[cfg(test)]
mod counterpart_tests;
#[cfg(test)]
mod cursor_tests;
mod definitions;
mod document_navigation;
mod edit_actions;
#[cfg(test)]
mod editing_tests;
#[cfg(test)]
mod editor_command_tests;
mod editor_ime;
mod editor_interaction;
mod editor_layout;
mod explorer;
mod extensions;
pub(crate) use extensions::run_plugin_cli;
mod file_history;
mod file_reference;
#[cfg(test)]
mod file_reference_tests;
#[cfg(test)]
mod filesystem_operation_tests;
mod find_live;
mod find_tools;
mod fold_gutter;
mod folder_search;
#[cfg(test)]
mod folder_search_tests;
#[cfg(test)]
mod folding_tests;
mod font_picker;
mod goto_anything;
mod goto_matches;
#[cfg(test)]
mod goto_tests;
mod group_tabs;
mod inlay_hints;
#[cfg(test)]
mod interaction_tests;
mod jobs;
mod language_servers;
#[cfg(test)]
mod long_line_tests;
mod macros;
mod markdown;
#[cfg(test)]
mod markdown_document_tests;
#[cfg(test)]
mod markdown_layout_tests;
mod markdown_media;
#[cfg(test)]
mod markdown_pane_tests;
#[cfg(test)]
mod markdown_reader_tests;
mod markdown_scroll;
mod markdown_style;
#[cfg(test)]
mod markdown_tests;
mod markup_selection;
#[cfg(test)]
mod markup_selection_tests;
mod minimap;
mod native_perf;
#[cfg(test)]
mod navigation_bug_tests;
mod notebooks;
mod notifications;
mod opening;
#[cfg(test)]
mod overlay_tests;
mod overlays;
mod page_turn;
mod panes;
mod paste_history;
mod pdf_viewer;
mod pinned_search;
mod preferences;
mod project;
#[cfg(test)]
mod project_format_tests;
mod project_settings;
#[cfg(test)]
mod project_settings_tests;
#[cfg(test)]
mod project_state_tests;
mod quality;
#[cfg(test)]
mod quality_tests;
mod quality_windows;
#[cfg(test)]
mod recovery_tests;
#[cfg(test)]
mod regression_tests;
mod remote;
#[cfg(test)]
mod render_tests;
mod row_index;
#[cfg(test)]
mod rtl_tests;
mod rust_tests;
#[cfg(test)]
mod save_format_tests;
#[cfg(test)]
mod screenshot_tests;
mod settings_browser;
mod settings_navigation;
mod settings_pages;
mod settings_scope;
mod settings_store;
#[cfg(test)]
mod settings_tests;
mod shortcut_preset;
mod snippet_fields;
mod source_control;
mod spell_check;
mod sticky_scope;
mod tab_strip;
mod tab_switch;
#[cfg(test)]
mod tab_tests;
mod table_preview;
mod terminal_panel;
#[cfg(test)]
mod terminal_tests;
#[cfg(feature = "terminal")]
mod terminal_text;
mod themes;
mod tree_row;
mod trim_indent;
mod updates;
mod user_guide;
mod view_commands;
mod wait;
mod workbench;
mod workbench_navigation;
mod workbench_panel;
#[cfg(test)]
mod workbench_ui_tests;
mod workspace_symbols;
mod workspace_trust;
mod workspace_undo;
mod workspace_watch;

use commands::Command;
use eframe::egui::{self, FontId, Key, Modifiers, RichText};
use hedit::{
    brand,
    debugger::{DebugSession, State},
    document::{DiskChangeProbe, Document, Info, Page, PAGE_SIZE},
    session::SessionStore,
    syntax,
    theme::{Rgb, Role, Theme},
    workspace::{Buffer, Workspace},
};
use preferences::PreferencesPage;
use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};

enum Action {
    JobCompleted(Box<jobs::Completion>),
    NotebookEdit(Box<notebooks::Completion>),
    ExtensionDeferred(Box<extensions::DeferredEvent>),
    ExtensionWorkspace(extensions::WorkspaceRefresh),
    ExtensionSave(extensions::SaveResult),
    Quality(Box<quality::Event>),
    Add(Box<Document>, Page, Option<opening::Position>),
    AddTemplate(Box<Document>, Page, extensions::Template),
    Activate(u64, Option<opening::Position>),
    ReopenRead(u64, Page, Option<opening::Position>),
    Folder(hedit::folder::FolderListing),
    Folders(Vec<hedit::folder::FolderListing>),
    Created(String, bool),
    ExplorerEntry(u64, Result<explorer::EntryOutcome, String>),
    RefactorApplied(Box<language_servers::refactor::Applied>),
    Page(u64, Page, Option<(usize, usize)>),
    PageTurn(Result<Page, String>),
    GotoPreview(u64, Result<(Page, usize), String>),
    Reloaded(u64, Page, Option<(usize, usize)>),
    History(
        u64,
        Page,
        bool,
        Vec<hedit::advanced::Selection>,
        Option<hedit::document::HistorySplice>,
        usize,
    ),
    CopyFileLocation(String),
    Saved {
        view: u64,
        source_revision: u64,
        info: Info,
        operation: Option<hedit::remote::SaveId>,
    },
    BuildSaveFailed {
        operation: hedit::remote::SaveId,
        failure: hedit::remote::SaveFailure,
    },
    SaveTo(u64, PathBuf),
    SaveCancelled,
    Discarded(u64, Option<Page>),
    LocalDiscarded(u64, u64, Option<PathBuf>),
    ThemeImported(Theme),
    DebugProgram(PathBuf),
    DebugStarted(DebugSession),
    MarkdownLinkResolved(markdown::LinkOrigin, Result<markdown::LinkReview, String>),
    OpenFailed(String),
    OpenProject(PathBuf),
    ProjectLoaded(Box<quality::LoadedProject>),
    OpenPdf {
        path: PathBuf,
        existing: Option<pdf_viewer::ExistingPdf>,
    },
    /// A font loaded for the `font_face` setting.
    /// A font for `font_face`: its name, file bytes, and face index.
    Font(String, Vec<u8>, u32),
    FontFailed(String, String),
    TerminalFont(u64, String, Result<(Vec<u8>, u32), String>),
    UiFont(u64, String, Result<(Vec<u8>, u32), String>),
    /// Installed font families, for the font picker.
    FontFamilies(Vec<hedit::fonts::Family>),
    /// System fonts for other scripts are ready.
    FallbackFonts,
    Notice(String),
    Nothing,
}
type SoftState = ((u64, u64), Vec<hedit::advanced::Selection>);
const CHECKPOINT_FAILED: &str = "RECOVERY CHECKPOINT FAILED";
const FILE_ERROR_TIME: Duration = Duration::from_secs(5);
/// Job outcomes that are expected answers, shown as notices rather than errors.
const ROUTINE: [&str; 2] = ["No matches found.", "Search cancelled."];

struct Checkpoint {
    generation: u64,
    result: Result<(), String>,
}

/// Wakes the window when another `hedit` process sends files, so an idle
/// window needs no redraw timer. Stops when the app is dropped.
struct RequestWatch {
    stop: Arc<AtomicBool>,
    queued: Receiver<PathBuf>,
}
impl RequestWatch {
    fn start(ctx: &egui::Context, directory: PathBuf) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&stop);
        let ctx = ctx.clone();
        let (sender, queued) = mpsc::sync_channel(1);
        thread::spawn(move || {
            while !flag.load(Ordering::Relaxed) {
                if let Some(path) = hedit::ipc::next_request_path(&directory) {
                    if let Err(mpsc::TrySendError::Disconnected(_)) = sender.try_send(path) {
                        return;
                    }
                    ctx.request_repaint();
                }
                thread::sleep(Duration::from_millis(250));
            }
        });
        Self { stop, queued }
    }

    fn take(&self) -> Option<Result<hedit::ipc::Incoming, String>> {
        hedit::ipc::receive_path(&self.queued.try_recv().ok()?)
    }
}
impl Drop for RequestWatch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

struct ExternalProbe {
    editor: std::sync::Weak<hedit::Editor>,
    id: u64,
    revision: u64,
    result: Receiver<(DiskChangeProbe, bool)>,
}

pub struct HeditApp {
    native_perf: Option<native_perf::Trace>,
    remote_ui: remote::RemoteUi,
    activation: hedit::activation::Window,
    requests: RequestWatch,
    quality: quality::Quality,
    source_control: source_control::SourceControl,
    sidebar: workbench_navigation::Sidebar,
    workspace: Workspace,
    project: project::ProjectBrowser,
    tx: Sender<Result<Action, String>>,
    rx: Receiver<Result<Action, String>>,
    checkpoint_tx: Sender<Checkpoint>,
    checkpoint_rx: Receiver<Checkpoint>,
    checkpoint_pending: bool,
    project_checkpoint_due: bool,
    discard_job: Option<jobs::Id>,
    checkpoint_worker: Option<jobs::CheckpointWorker>,
    checkpoint_at: Instant,
    checkpoint_error: Option<String>,
    generation: u64,
    persisted: u64,
    last_saved: Option<Instant>,
    jobs: jobs::Foreground,
    opens: opening::Opens,
    goto_matches: goto_matches::TargetCache,
    closing: bool,
    close_flow: Option<close::CloseFlow>,
    close_key_held: Option<Key>,
    exit_ready: bool,
    /// Shared with main: relaunch only after the UI and session lock are dropped.
    restart_requested: Arc<AtomicBool>,
    pending_paths: VecDeque<opening::PathRequest>,
    error: Option<String>,
    /// File-open errors expire; keep the message so a newer error is not hidden.
    transient_error: Option<(String, Instant)>,
    notice: String,
    /// The notice on display in the status bar and when it appeared.
    notice_shown: (String, Instant),
    settings: hedit::settings::Settings,
    settings_files: settings_store::SettingsFiles,
    /// The command whose shortcut is being recorded on the Key Bindings page.
    key_capture: Option<settings_pages::KeyCapture>,
    /// `hedit -w` requests waiting for their files to close.
    waits: Vec<wait::Wait>,
    build: build_panel::BuildState,
    panel_state: workbench_panel::State,
    notifications: notifications::State,
    terminal: terminal_panel::TerminalState,
    /// The first key of a two-key shortcut that is waiting for its second.
    chord: Option<egui::KeyboardShortcut>,
    /// Selection history for Undo/Redo selection change: (view, cursors).
    soft_history: (Vec<SoftState>, Vec<SoftState>, Option<SoftState>),
    tab_cycle: tab_switch::TabCycle,
    tab_strip: tab_strip::Cache,
    pdf_tabs: pdf_viewer::Tabs,
    /// Text copied or cut in hedit, newest first.
    paste_history: Vec<String>,
    /// A list shown in the palette instead of files or commands.
    pick_list: Option<commands::PickList>,
    extensions: Vec<extensions::Contribution>,
    extension_manager: extensions::Manager,
    lua_transform: Option<extensions::LuaTransform>,
    broker_command: Option<extensions::BrokerCommand>,
    broker_deferred: VecDeque<extensions::DeferredEvent>,
    broker_deferred_running: bool,
    plugin_services: extensions::Services,
    /// Tab moves through the fields of the snippet inserted last.
    snippet: Option<snippet_fields::SnippetSession>,
    auto: auto_complete::AutoComplete,
    languages: language_servers::LanguageServers,
    /// The focused editor's caret on screen, for the completion list.
    caret_screen: Option<egui::Rect>,
    /// The view, name range, and pointer position of a name the pointer rests on.
    hover_target: Option<(u64, (usize, usize), egui::Pos2)>,
    hover: Option<definitions::Hover>,
    fold_cache: fold_gutter::FoldCache,
    spell: spell_check::SpellCheck,
    macros: macros::Macros,
    /// Text copied as whole lines, which pastes above the cursor's line.
    line_clip: Option<String>,
    /// The next paste is Paste and indent.
    paste_indent: bool,
    /// Files used recently, newest first.
    recent_files: Vec<String>,
    /// A scroll position for a view, applied without moving its cursor.
    scroll_request: Option<(u64, f64)>,
    pending_page: Option<page_turn::Origin>,
    /// A line holding only the indentation Enter added.
    auto_indent: Option<trim_indent::AutoIndent>,
    /// Cursors made by Add cursor above/below and the column they keep.
    line_cursor_goal: Option<(Vec<hedit::advanced::Selection>, usize)>,
    live_find: find_live::LiveFind,
    row_indexes: [row_index::Cache; panes::MAX_GROUPS],
    minimaps: [minimap::Cache; panes::MAX_GROUPS],
    sticky_scopes: [sticky_scope::Cache; panes::MAX_GROUPS],
    markdown: markdown::Markdown,
    notebooks: notebooks::Workbench,
    tables: table_preview::Previews,
    /// Where the cursor was before Go to Anything previewed a result.
    goto_origin: Option<goto_anything::Origin>,
    workspace_symbols: workspace_symbols::Index,
    goto_preview_epoch: u64,
    goto_preview_running: bool,
    /// The `font_face` in use, or being loaded.
    font_applied: String,
    /// The `font_face` font file, kept to rebuild the fonts when fallbacks load.
    editor_font: Option<Arc<egui::FontData>>,
    editor_font_loading: Option<String>,
    terminal_font: Option<Arc<egui::FontData>>,
    terminal_font_applied: Option<String>,
    terminal_font_generation: u64,
    terminal_font_loading: Option<u64>,
    ui_font: workbench::FontState,
    /// Installed font families, once listed.
    font_families: Option<Vec<hedit::fonts::Family>>,
    /// Open the font picker when the families arrive.
    font_picker_pending: bool,
    /// Installed families are being listed.
    fonts_listing: bool,
    /// An input method is composing text (it sent a non-empty preedit).
    ime_composing: bool,
    editor_preedit: Option<editor_ime::Preedit>,
    key_filter: String,
    panes: panes::Panes,
    pinned_search: pinned_search::Tabs,
    document_navigation: document_navigation::State,
    rectangle_start: Option<(usize, usize)>,
    extra_layouts: [editor_layout::LayoutCache; panes::MAX_GROUPS - 1],
    projections: [editor_layout::ProjectionCache; panes::MAX_GROUPS],
    distraction_free: bool,
    fullscreen: bool,
    preferences_page: PreferencesPage,
    settings_browser: settings_browser::State,
    settings_scope: settings_scope::State,
    shortcut_preset: shortcut_preset::State,
    workspace_watch: workspace_watch::State,
    explorer: explorer::State,
    goto_open: bool,
    goto_focus: bool,
    replace_open: bool,
    commands_only: bool,
    palette_focus: bool,
    palette_index: usize,
    about_open: bool,
    guide: user_guide::Guide,
    window_title: String,
    find_open: bool,
    find_focus: bool,
    query: String,
    replacement: String,
    palette: bool,
    palette_query: String,
    syntax_query: String,
    syntax_focus: bool,
    syntax_matches: Vec<syntax::Language>,
    syntax_last_query: String,
    editor_layout: editor_layout::LayoutCache,
    goto: String,
    gpu_open: bool,
    debug: Option<DebugSession>,
    debug_program: String,
    debug_args: String,
    breakpoint: String,
    console: String,
    sanitizer: String,
    poll_at: Instant,
    external_probe: Option<ExternalProbe>,
    focus_editor: bool,
    theme: Theme,
    preferences_open: bool,
    appearance: themes::Appearance,
    /// The menu-bar menu shown last frame, to highlight its title.
    open_menu: Option<&'static str>,
    rename_target: Option<u64>,
    unsaved_file_name: String,
    unsaved_file_name_focus: bool,
    shelf_open: bool,
    shelf_query: String,
    bookmarks_open: bool,
    updates: updates::Updates,
}
// A piped note must survive even if the display fails to start. At this
// point the old split layout still refers to the previous process's IDs.
pub(crate) fn checkpoint_stdin(workspace: &Workspace) -> Result<(), String> {
    let mut view = workspace.view();
    if let Some(layout) = view.pane_views.take() {
        if let Ok(mut panes) = serde_json::from_value::<panes::Panes>(layout) {
            panes.remap(&workspace.restored_layout.ids, &workspace.open);
            view.pane_views = panes.snapshot(workspace, None);
        }
    }
    workspace.store.save(&workspace.editor, view)
}

impl HeditApp {
    pub fn request_activation(&mut self, ctx: &egui::Context, launch: hedit::activation::Launch) {
        self.activation.request(ctx, launch);
        self.focus_editor = true;
    }
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        workspace: Workspace,
        errors: Vec<String>,
        paths: Vec<PathBuf>,
        restart_requested: Arc<AtomicBool>,
    ) -> Self {
        let mut app = Self::from_context(&cc.egui_ctx, cc.storage, workspace, errors, paths);
        if let Some(data) = std::env::var_os("HEDIT_CONFIG_DIR")
            .map(PathBuf::from)
            .or_else(|| {
                directories::ProjectDirs::from("", "hedit", "hedit")
                    .map(|dirs| dirs.data_local_dir().to_owned())
            })
        {
            app.source_control.use_saved_trust(&data);
        }
        app.native_perf = native_perf::Trace::from_env(cc);
        app.restart_requested = restart_requested;
        // SAFETY: the app owns this value and releases it in on_exit, before
        // eframe destroys the root window and its display connection.
        app.activation = unsafe { hedit::activation::Window::new(cc) };
        app
    }
    fn from_context(
        ctx: &egui::Context,
        storage: Option<&dyn eframe::Storage>,
        mut workspace: Workspace,
        errors: Vec<String>,
        paths: Vec<PathBuf>,
    ) -> Self {
        if let Some(remote) = &workspace.remote {
            let ctx = ctx.clone();
            remote.set_wake(Arc::new(move || ctx.request_repaint()));
        }
        let storage = if workspace.remote.is_some() {
            None
        } else {
            storage
        };
        let mut errors = errors;
        let mut appearance_warning = None;
        let theme = match storage.and_then(|s| s.get_string("theme")) {
            Some(json) => match Theme::from_json(&json) {
                Ok(theme) => themes::refresh_saved_theme(theme),
                Err(error) => {
                    appearance_warning =
                        Some(format!("Saved appearance could not be loaded: {error}"));
                    Theme::default()
                }
            },
            None => Theme::default(),
        };
        theme.apply(ctx);
        // Ctrl/Cmd +, -, and 0 change the editor font, not the whole interface.
        ctx.options_mut(|o| o.zoom_with_keyboard = false);
        let appearance = themes::Appearance::load(storage, &theme);
        let (tx, rx) = mpsc::channel();
        let (checkpoint_tx, checkpoint_rx) = mpsc::channel();
        let project = project::ProjectBrowser::new(&workspace.folders);
        let (mut settings, config, settings_files, setting_feedback) =
            settings_store::load(storage, workspace.store.directory());
        errors.extend(setting_feedback.errors);
        let (extensions, extension_errors) = extensions::load(settings_files.dir.as_deref());
        errors.extend(extension_errors);
        // The session remembers whether this workspace's folders were shown.
        if let Some(folder) = workspace.folders.first() {
            settings.show_folders = folder.visible;
        }
        let layout = std::mem::take(&mut workspace.restored_layout);
        let mut panes: panes::Panes = layout
            .panes
            .and_then(|value| serde_json::from_value(value).ok())
            .or_else(|| storage.and_then(|s| eframe::get_value(s, "panes")))
            .unwrap_or_default();
        if !layout.ids.is_empty() {
            panes.remap(&layout.ids, &workspace.open);
        }
        panes.normalize();
        let mut app = Self {
            native_perf: None,
            remote_ui: Default::default(),
            activation: Default::default(),
            requests: RequestWatch::start(ctx, workspace.store.directory().to_owned()),
            quality: Default::default(),
            source_control: source_control::SourceControl::load(storage),
            sidebar: storage
                .and_then(|s| eframe::get_value(s, "workbench-sidebar"))
                .unwrap_or_default(),
            project,
            workspace,
            tx,
            rx,
            checkpoint_tx,
            checkpoint_rx,
            checkpoint_pending: false,
            project_checkpoint_due: false,
            discard_job: None,
            checkpoint_worker: None,
            checkpoint_at: Instant::now() - Duration::from_secs(3),
            checkpoint_error: None,
            generation: 1,
            persisted: 0,
            last_saved: None,
            jobs: jobs::Foreground::default(),
            opens: Default::default(),
            goto_matches: Default::default(),
            closing: false,
            close_flow: None,
            close_key_held: None,
            exit_ready: false,
            restart_requested: Arc::new(AtomicBool::new(false)),
            pending_paths: paths.into_iter().map(Into::into).collect(),
            error: if errors.is_empty() {
                None
            } else {
                Some(errors.join("\n"))
            },
            transient_error: None,
            notice: "Ready.".into(),
            notice_shown: ("Ready.".into(), Instant::now()),
            settings,
            settings_files,
            key_capture: None,
            waits: Vec::new(),
            build: Default::default(),
            panel_state: Default::default(),
            notifications: Default::default(),
            terminal: Default::default(),
            chord: None,
            soft_history: Default::default(),
            tab_cycle: Default::default(),
            tab_strip: Default::default(),
            pdf_tabs: Default::default(),
            paste_history: Vec::new(),
            pick_list: None,
            extensions,
            extension_manager: extensions::Manager::default(),
            lua_transform: None,
            broker_command: None,
            broker_deferred: VecDeque::new(),
            broker_deferred_running: false,
            plugin_services: extensions::Services::default(),
            snippet: None,
            auto: Default::default(),
            languages: Default::default(),
            caret_screen: None,
            hover_target: None,
            hover: None,
            fold_cache: Default::default(),
            spell: Default::default(),
            macros: Default::default(),
            line_clip: None,
            paste_indent: false,
            scroll_request: None,
            pending_page: None,
            auto_indent: None,
            recent_files: storage
                .and_then(|s| eframe::get_value(s, "recent_files"))
                .unwrap_or_default(),
            line_cursor_goal: None,
            live_find: Default::default(),
            row_indexes: Default::default(),
            sticky_scopes: Default::default(),
            minimaps: Default::default(),
            markdown: Default::default(),
            notebooks: Default::default(),
            tables: Default::default(),
            goto_origin: None,
            workspace_symbols: Default::default(),
            goto_preview_epoch: 0,
            goto_preview_running: false,
            font_applied: String::new(),
            editor_font: None,
            editor_font_loading: None,
            terminal_font: None,
            terminal_font_applied: None,
            ui_font: workbench::FontState::default(),
            terminal_font_generation: 0,
            terminal_font_loading: None,
            font_families: None,
            font_picker_pending: false,
            fonts_listing: false,
            ime_composing: false,
            editor_preedit: None,
            key_filter: String::new(),
            rectangle_start: None,
            pinned_search: Default::default(),
            panes,
            document_navigation: Default::default(),
            extra_layouts: Default::default(),
            projections: Default::default(),
            distraction_free: false,
            fullscreen: false,
            preferences_page: PreferencesPage::Editor,
            settings_browser: settings_browser::State::default(),
            settings_scope: settings_scope::State::default(),
            shortcut_preset: shortcut_preset::State::default(),
            workspace_watch: workspace_watch::State::default(),
            explorer: explorer::State::default(),
            goto_open: false,
            goto_focus: false,
            replace_open: false,
            commands_only: false,
            palette_focus: false,
            palette_index: 0,
            about_open: false,
            guide: user_guide::Guide::default(),
            window_title: String::new(),
            find_open: false,
            find_focus: false,
            query: String::new(),
            replacement: String::new(),
            palette: false,
            palette_query: String::new(),
            goto: String::new(),
            gpu_open: false,
            debug: None,
            debug_program: String::new(),
            debug_args: "[]".into(),
            breakpoint: String::new(),
            console: String::new(),
            sanitizer: "memcheck".into(),
            poll_at: Instant::now(),
            external_probe: None,
            focus_editor: true,
            syntax_query: String::new(),
            syntax_focus: true,
            syntax_matches: syntax::Language::ALL.to_vec(),
            syntax_last_query: String::new(),
            editor_layout: editor_layout::LayoutCache::default(),
            theme,
            preferences_open: false,
            appearance,
            open_menu: None,
            rename_target: None,
            unsaved_file_name: String::new(),
            unsaved_file_name_focus: false,
            shelf_open: false,
            shelf_query: String::new(),
            bookmarks_open: false,
            updates: Default::default(),
        };
        // Install the bundled document fonts before the first frame. Tests do
        // not read system fonts unless they explicitly load fallbacks.
        let ready = settings_store::fallback_fonts_ready();
        settings_store::set_editor_font(ctx, None);
        if !cfg!(test) && !ready {
            settings_store::load_fallback_fonts(app.tx.clone(), ctx);
        }
        app.quality.project_path = layout.project_path;
        app.init_quality(storage);
        app.quality.config = config;
        app.apply_settings();
        app.sync_groups();
        for warning in setting_feedback
            .warnings
            .into_iter()
            .chain(app.apply_theme_settings(ctx))
            .chain(appearance_warning)
        {
            app.warn(notifications::Source::Settings, warning);
        }
        app
    }
    /// Whether the window holds nothing worth reopening: no folders, no
    /// closed files, and only empty, unnamed files.
    fn workspace_is_empty(&self) -> bool {
        self.workspace.folders.is_empty()
            && self.workspace.closed.is_empty()
            && self.workspace.recently_closed.is_empty()
            && self.workspace.open.iter().all(|b| {
                b.page.info.size == 0 && b.page.info.path.is_none() && b.view.custom_name.is_none()
            })
    }
    fn changed(&mut self) {
        self.workspace.refresh_untitled_names();
        self.generation = self.generation.wrapping_add(1);
    }
    fn report(&mut self, result: Result<(), String>) {
        if let Err(error) = result {
            self.present_error(error, None);
        } else {
            self.changed();
            self.focus_editor = true;
        }
    }
    fn finish_opened_document(
        &mut self,
        doc: Document,
        page: Page,
        cursor: Option<usize>,
        group: Option<u64>,
        background: bool,
        template: Option<extensions::Template>,
    ) {
        let result = self.workspace.add(doc, page);
        if result.is_ok() {
            if !background {
                self.leave_review();
            }
            let buffer = &mut self.workspace.open[self.workspace.active];
            if let Some(cursor) = cursor {
                buffer.view.anchor = cursor;
                buffer.view.head = cursor;
                buffer.reveal_cursor = true;
                buffer.view.notebook_source = notebooks::is_notebook(&buffer.page.info);
            }
            self.attach_open_tab(group, self.active().view.id);
            if let Some(template) = template {
                self.fill_extension_template(template);
            }
        }
        self.report(result);
        self.apply_format_preferences();
        if !background {
            self.finish_preview();
            self.navigation_mark();
        }
    }
    fn active(&self) -> &Buffer {
        &self.workspace.open[self.workspace.active]
    }
    fn session_view(&self) -> hedit::session::SessionView {
        self.session_view_except(None)
    }
    fn session_view_except(&self, omit: Option<u64>) -> hedit::session::SessionView {
        let mut view = self.workspace.view();
        if let Some(id) = omit {
            view.open.retain(|tab| tab.id != id);
        }
        if self.workspace.remote.is_none() {
            view.project_path = self.quality.project_path.clone();
            view.pane_views = self.panes.snapshot(&self.workspace, omit);
        }
        view
    }

    fn can_checkpoint(&self) -> bool {
        // A save/reload job can hold a remote document lock while waiting for
        // SSH. Its host journal already owns content recovery; defer view
        // metadata until the job finishes instead of waiting on the UI thread.
        !self.checkpoint_pending
            && !self.discard_job.is_some_and(|id| self.jobs.owns(id))
            && !self.notebooks.has_draft()
            && !self
                .quality
                .project_switch
                .is_some_and(|id| self.jobs.owns(id))
            && (!self.jobs.is_running() || self.workspace.remote.is_none())
    }
    fn checkpoint_failed(&mut self, error: String) {
        if self.closing || self.checkpoint_error.as_ref() != Some(&error) {
            self.present_error(
                format!(
                    "{CHECKPOINT_FAILED}\n{error}\nKeep hedit open and save your files to disk."
                ),
                Some(notifications::Action::Checkpoint),
            );
            self.checkpoint_error = Some(error);
        }
        self.cancel_close();
    }
    fn checkpoint(&mut self, ctx: &egui::Context) {
        if !self.can_checkpoint() {
            return;
        }
        self.checkpoint_at = Instant::now();
        if let Some(remote) = self.workspace.remote.clone() {
            let view = match self.workspace.remote_view() {
                Ok(view) => view,
                Err(error) => {
                    self.checkpoint_failed(error);
                    return;
                }
            };
            self.checkpoint_job(ctx, self.generation, move || {
                remote.metadata(Some(view)).map(|_| ())
            });
            return;
        }
        let store: Arc<SessionStore> = Arc::clone(&self.workspace.store);
        let snapshot = match hedit::session::SessionSnapshot::capture(
            &self.workspace.editor,
            self.session_view(),
        ) {
            Ok(snapshot) => snapshot,
            Err(error) => {
                self.checkpoint_failed(error);
                return;
            }
        };
        // Background operations may hold a document lock while scanning a large
        // file. Never block the UI here; the next edit/result or exit also saves
        // project state, while the recovery worker can wait independently.
        let project_state = if self.jobs.is_running() {
            None
        } else {
            self.quality
                .project_path
                .clone()
                .map(|path| (path, self.project_snapshot()))
        };
        self.project_checkpoint_due =
            self.quality.project_path.is_some() && project_state.is_none();
        self.checkpoint_job(ctx, self.generation, move || {
            store.save_snapshot(snapshot).and_then(|()| {
                if let Some((ref path, state)) = project_state {
                    hedit::projects::save_workspace_for_session(path, &state?.read()?, &store)
                } else {
                    Ok(())
                }
            })
        });
    }
    fn open(&mut self, ctx: &egui::Context, path: Option<PathBuf>) {
        self.open_path(ctx, path.map(Into::into), true, None);
    }
    fn open_existing(&mut self, ctx: &egui::Context, path: PathBuf) {
        self.open_path(ctx, Some(path.into()), false, None);
    }
    fn open_existing_location(
        &mut self,
        ctx: &egui::Context,
        path: PathBuf,
        line: u64,
        column: u64,
    ) {
        self.open_path(ctx, Some(path.into()), false, Some((line, column)));
    }
    fn open_path(
        &mut self,
        ctx: &egui::Context,
        request: Option<opening::PathRequest>,
        allow_new: bool,
        location: Option<(u64, u64)>,
    ) {
        self.open_checked_path(ctx, request, allow_new, location, None);
    }

    fn open_markdown_file(&mut self, ctx: &egui::Context, link: markdown::FileLink) {
        self.open_checked_path(ctx, Some(link.path.clone().into()), false, None, Some(link));
    }

    fn open_checked_path(
        &mut self,
        ctx: &egui::Context,
        request: Option<opening::PathRequest>,
        allow_new: bool,
        location: Option<(u64, u64)>,
        link: Option<markdown::FileLink>,
    ) {
        let forwarded = request.as_ref().is_some_and(|request| request.forwarded);
        let path = request.map(|request| request.path);
        if let Some(remote) = self.workspace.remote.clone() {
            let Some(path) = path else {
                self.remote_ui.picker = Some(remote::Picker::Open);
                self.remote_ui.path.clear();
                return;
            };
            if !hedit_core::backend::is_remote(&path) {
                self.reject_open(
                    forwarded,
                    "Open remote files using paths inside this SSH workspace.",
                );
                return;
            }
            let (path, location) = if location.is_some() {
                (path, location)
            } else {
                opening::remote_location(&path)
            };
            if pdf_viewer::is_pdf(&path) {
                self.reject_open(forwarded, "PDF viewing is available for local files.");
                return;
            }
            if let Some(buffer) = self
                .workspace
                .open
                .iter()
                .find(|b| b.page.info.path.as_deref() == path.to_str())
            {
                let id = buffer.view.id;
                if let Some(index) = self.workspace.open.iter().position(|b| b.view.id == id) {
                    self.select_tab(index);
                    if let Some((line, column)) = location {
                        self.jump_to_line(ctx, line as usize, Some(column as usize));
                    }
                    self.focus_editor = true;
                }
                return;
            }
            if let Some((index, view)) =
                self.workspace.closed.iter().enumerate().find(|(_, view)| {
                    self.workspace
                        .editor
                        .get(view.id)
                        .ok()
                        .and_then(|doc| {
                            doc.lock()
                                .ok()
                                .map(|doc| doc.remote_location() == Some(path.as_path()))
                        })
                        .unwrap_or(false)
                })
            {
                let Some((line, column)) = location else {
                    if !self.queue_reopen(ctx, index, forwarded) && forwarded {
                        self.reject_open(forwarded, "This file is already reopening.");
                    }
                    return;
                };
                let id = view.id;
                let editor = self.workspace.editor.clone();
                let label = view.name.clone();
                self.queue_open(ctx, label, forwarded, move || {
                    opening::read_reopened(&editor, id, 0, Some((line, column)))
                });
                return;
            }
            let editor = self.workspace.editor.clone();
            let label = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            self.queue_open(ctx, label, forwarded, move || {
                let mut doc = if location.is_none() && hedit::notebook::is_notebook(&path) {
                    remote.open_notebook(editor.id(), &path)?
                } else {
                    remote.open(editor.id(), &path)?
                };
                if let Some(page) = doc.unloaded_page() {
                    return Ok(Action::Add(Box::new(doc), page, None));
                }
                let (line, column) = location.unwrap_or((1, 1));
                let (page, cursor) = doc.page_at_location(line, column)?;
                let position = location.map(|(line, column)| opening::Position {
                    line,
                    column,
                    cursor,
                });
                Ok(Action::Add(Box::new(doc), page, position))
            });
            return;
        }
        self.navigation_mark();
        let editor = Arc::clone(&self.workspace.editor);
        let closed_paths: Vec<_> = self
            .workspace
            .closed
            .iter()
            .filter_map(|view| {
                let doc = self.workspace.editor.get(view.id).ok()?;
                let path = doc.lock().ok()?.info().path?;
                Some((path, view.id, view.page_start))
            })
            .collect();
        let open_paths: Vec<_> = self
            .workspace
            .open
            .iter()
            .map(|b| (b.page.info.path.clone(), b.page.info.id))
            .collect();
        let group = self.panes.focused_id();
        let open_pdfs: Vec<_> = self
            .pdf_tabs
            .open_paths()
            .map(|(id, path)| {
                let already_in_group = self
                    .pdf_tabs
                    .group_targets(group)
                    .any(|tab| tab == pdf_viewer::TabTarget::Pdf(id));
                let existing = pdf_viewer::ExistingPdf {
                    id,
                    group: already_in_group.then_some(group),
                };
                (existing, path.to_owned())
            })
            .collect();
        let label = path.as_ref().and_then(|p| p.file_name()).map_or_else(
            || "file picker…".into(),
            |p| p.to_string_lossy().into_owned(),
        );
        let open = move || -> Result<Action, String> {
            let path = match path {
                Some(path) => path,
                None => match rfd::FileDialog::new()
                    .set_title("Open in hedit")
                    .pick_file()
                {
                    Some(p) => p,
                    None => return Ok(Action::Nothing),
                },
            };
            let linked_file = link
                .as_ref()
                .map(markdown::FileLink::verified_open)
                .transpose()?;
            if linked_file.is_none() && path.is_dir() {
                if !allow_new {
                    return Err("The referenced file is now a directory.".into());
                }
                return hedit::folder::read_directory(path).map(Action::Folder);
            }
            if allow_new && path.extension().is_some_and(|ext| ext == "hedit-project") {
                return Ok(Action::OpenProject(path));
            }
            let (path, line, col, plain_path) = match location {
                Some((line, column)) => (path, line, column, false),
                None if linked_file.is_some() => (path, 1, 1, true),
                None => {
                    let (file, line, col) = hedit::cli::location(&path);
                    let plain_path = file == path;
                    (file, line, col, plain_path)
                }
            };
            let path = if path.is_absolute() {
                path
            } else {
                std::env::current_dir()
                    .map_err(|e| e.to_string())?
                    .join(path)
            };
            let canonical_path = match &link {
                Some(link) => link.path.clone(),
                None => std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone()),
            };
            let canonical = canonical_path.to_string_lossy();
            if let Some((_, id)) = open_paths
                .iter()
                .find(|(p, _)| p.as_deref() == Some(canonical.as_ref()))
            {
                if plain_path {
                    return Ok(Action::Activate(*id, None));
                }
                let shared = editor.get(*id)?;
                let mut doc = shared.lock().map_err(|e| e.to_string())?.clone();
                let (page, cursor) = doc.page_at_location(line, col)?;
                return Ok(Action::Page(*id, page, Some((cursor, cursor))));
            }
            if let Some((tab, _)) = open_pdfs.iter().find(|(_, path)| path == &canonical_path) {
                return Ok(Action::OpenPdf {
                    path: canonical_path,
                    existing: Some(*tab),
                });
            }
            if let Some((_, id, start)) = closed_paths
                .iter()
                .find(|(p, _, _)| p == canonical.as_ref())
            {
                let location = (!plain_path).then_some((line, col));
                return opening::read_reopened(&editor, *id, *start, location);
            }
            if pdf_viewer::is_pdf(&path) {
                match hedit_broker::viewer::Source::pdf_path(&path) {
                    Ok(Some(path)) => {
                        return Ok(Action::OpenPdf {
                            path,
                            existing: None,
                        })
                    }
                    Ok(None) => {}
                    Err(error) if allow_new && error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => {
                        return Err(format!("Could not verify the selected PDF: {error}"))
                    }
                }
            }
            let mut doc = if let Some(file) = linked_file {
                Document::open_verified_file(editor.id(), canonical_path, file)?
            } else if allow_new {
                Document::open_or_new(editor.id(), &path)?
            } else {
                Document::open(editor.id(), &path)?
            };
            let (page, cursor) = doc.page_at_location(line, col)?;
            Ok(Action::Add(
                Box::new(doc),
                page,
                (!plain_path).then_some(opening::Position {
                    line,
                    column: col,
                    cursor,
                }),
            ))
        };
        self.queue_open(ctx, label, forwarded, move || {
            Ok(open().unwrap_or_else(Action::OpenFailed))
        });
    }
    fn reject_open(&mut self, forwarded: bool, error: &str) {
        if forwarded {
            self.incoming_failed(error);
        }
        self.present_error(error.into(), None);
    }
    fn load_page(&mut self, ctx: &egui::Context, offset: u64, reload: bool) {
        let editor = Arc::clone(&self.workspace.editor);
        let id = self.active().page.info.id;
        let selection = (self.active().view.anchor, self.active().view.head);
        if reload && (self.active().page.info.dirty || self.notebooks.dirty(id)) {
            self.error = Some(
                "This file has unsaved changes. Use Save As to keep them before reloading.".into(),
            );
            return;
        }
        self.job(ctx, move || {
            let shared = editor.get(id)?;
            let mut doc = shared.lock().map_err(|e| e.to_string())?;
            let page = if reload {
                doc.reload(offset)?
            } else {
                let offset = if offset == u64::MAX {
                    doc.info().size.saturating_sub(PAGE_SIZE)
                } else {
                    offset
                };
                doc.load_page(offset)?
            };
            let count = page.text.chars().count();
            Ok(if reload {
                Action::Reloaded(
                    id,
                    page,
                    Some((selection.0.min(count), selection.1.min(count))),
                )
            } else {
                Action::Page(id, page, None)
            })
        });
    }
    fn save_file(&mut self, ctx: &egui::Context, save_as: bool) {
        self.cancel_editor_preedit(ctx);
        let id = self.active().view.id;
        if self.notebooks.dirty(id) {
            self.defer_notebook_command(
                ctx,
                if save_as {
                    Command::SaveAs
                } else {
                    Command::Save
                },
            );
            return;
        }
        if self.workspace.remote.is_some() && (save_as || self.active().page.info.path.is_none()) {
            self.remote_ui.picker = Some(remote::Picker::Save(id));
            self.remote_ui.path.clear();
            return;
        }
        if save_as || self.active().page.info.path.is_none() {
            let name = self
                .active()
                .view
                .custom_name
                .clone()
                .unwrap_or_else(|| self.active().view.name.clone());
            let directory = self
                .active()
                .page
                .info
                .path
                .as_ref()
                .and_then(|p| std::path::Path::new(p).parent().map(|p| p.to_path_buf()))
                .or_else(|| {
                    self.workspace
                        .folders
                        .first()
                        .map(|f| PathBuf::from(&f.path))
                });
            self.job(ctx, move || {
                let mut dialog = rfd::FileDialog::new()
                    .set_title("Save file — hedit")
                    .set_file_name(name);
                if let Some(directory) = directory {
                    dialog = dialog.set_directory(directory);
                }
                Ok(match dialog.save_file() {
                    Some(path) => Action::SaveTo(id, path),
                    None => Action::SaveCancelled,
                })
            });
        } else {
            self.save_to_path(ctx, id, None);
        }
    }
    fn save_to_path(&mut self, ctx: &egui::Context, id: u64, target: Option<PathBuf>) {
        self.save_to_path_then(ctx, id, target, false);
    }
    fn save_to_path_then(
        &mut self,
        ctx: &egui::Context,
        id: u64,
        target: Option<PathBuf>,
        build_after: bool,
    ) {
        if self.jobs.is_running() {
            return;
        }
        let Some(index) = self.workspace.open.iter().position(|b| b.view.id == id) else {
            return;
        };
        if self.notebooks.dirty(id) {
            self.notice = "Apply or copy the pending notebook cell edit before saving.".into();
            return;
        }
        let retry = notifications::Action::RetrySave {
            view: id,
            path: self.workspace.open[index].page.info.path.clone(),
            save_as: target.is_some(),
        };
        let target = match target
            .map(|path| hedit::document::save_destination(&path))
            .transpose()
        {
            Ok(target) => target,
            Err(error) => {
                self.present_error(error, Some(retry));
                return;
            }
        };
        if let Some(target) = target.as_deref() {
            let open_elsewhere = self.workspace.open.iter().any(|buffer| {
                buffer.view.id != id
                    && buffer
                        .page
                        .info
                        .path
                        .as_deref()
                        .is_some_and(|path| std::path::Path::new(path) == target)
            });
            if open_elsewhere {
                self.present_error(
                    "This file is already open in another tab.".into(),
                    Some(retry),
                );
                return;
            }
        }
        self.workspace.active = index;
        if !self.notebook_visible() && self.unloaded_remote_buffer() {
            self.notice = "Wait for the SSH source to load before saving.".into();
            return;
        }
        if !self.notebook_visible() && !self.format_before_save_for(target.as_deref()) {
            if let Some(error) = self.error.take() {
                self.present_error(error, Some(retry));
            }
            return;
        }
        let operation = if build_after {
            let operation = match hedit::remote::SaveId::new() {
                Ok(operation) => operation,
                Err(error) => {
                    self.present_error(error, Some(retry));
                    return;
                }
            };
            self.build
                .wait_for_save(&self.workspace.open[index].page.info, operation.clone());
            Some(operation)
        } else {
            None
        };
        let editor = Arc::clone(&self.workspace.editor);
        let history = self.file_history_root();
        let remote = self.workspace.remote.clone();
        self.job(ctx, move || {
            let result = (|| {
                let shared = editor.get(id)?;
                let mut doc = shared.lock().map_err(|error| error.to_string())?;
                let source_revision = doc.info().revision;
                let info = match (&remote, &operation) {
                    (Some(remote), Some(operation)) => {
                        doc.save_remote_via(target.as_deref(), |path, target, sequence| {
                            remote.save_with_id(path, target, sequence, None, operation.clone())
                        })
                    }
                    _ => file_history::save(&mut doc, target, history).map_err(Into::into),
                }?;
                Ok::<_, hedit::remote::SaveFailure>((source_revision, info))
            })();
            match (result, operation) {
                (Ok((source_revision, info)), operation) => Ok(Action::Saved {
                    view: id,
                    source_revision,
                    info,
                    operation,
                }),
                (Err(failure), Some(operation)) => {
                    Ok(Action::BuildSaveFailed { operation, failure })
                }
                (Err(failure), None) => Err(failure.to_string()),
            }
        });
        self.notifications.pending_save = self.jobs.active_id().map(|id| (id, retry));
    }
    fn history(&mut self, ctx: &egui::Context, redo: bool) {
        let id = self.active().page.info.id;
        if self.notebooks.dirty(id) {
            self.notice =
                "Apply or discard the pending notebook cell edit before using history.".into();
            return;
        }
        let offset = self.active().page.start;
        let revision = self.active().page.info.revision;
        let cursors = self.selections();
        let buffer = self.active();
        let target = if redo {
            &buffer.cursor_redo
        } else {
            &buffer.cursor_undo
        };
        let head = target
            .last()
            .and_then(|ranges| ranges.last())
            .map_or(0, |s| s.head);
        let editor = Arc::clone(&self.workspace.editor);
        self.job(ctx, move || {
            let shared = editor.get(id)?;
            let mut document = shared.lock().map_err(|e| e.to_string())?;
            let splice = document.history_splice(redo);
            let (page, skipped) = document.history_at_cursor(redo, offset, revision, head)?;
            Ok(Action::History(id, page, redo, cursors, splice, skipped))
        });
    }
    fn find(&mut self, ctx: &egui::Context) {
        self.find_advanced(ctx, false);
    }
    fn replace_selection(&mut self) {
        self.replace_advanced(false);
    }
    fn goto_line(&mut self, ctx: &egui::Context) {
        let Ok(line) = self.goto.parse::<u64>() else {
            self.error = Some("Enter a positive line number.".into());
            return;
        };
        if line == 0 {
            return;
        }
        self.goto_location(ctx, line, 1);
    }
    fn goto_location(&mut self, ctx: &egui::Context, line: u64, column: u64) {
        self.navigation_mark();
        let id = self.active().page.info.id;
        let editor = Arc::clone(&self.workspace.editor);
        self.job(ctx, move || {
            let shared = editor.get(id)?;
            let mut doc = shared.lock().map_err(|e| e.to_string())?;
            let (page, cursor) = doc.page_at_location(line, column)?;
            Ok(Action::Page(id, page, Some((cursor, cursor))))
        });
    }
    fn receive(&mut self, ctx: &egui::Context) {
        self.receive_folder_search(ctx);
        self.opens.pump(ctx);
        loop {
            if self.workspace.editor.workspace_commit_pending() && self.broker_deferred.len() >= 64
            {
                break;
            }
            let deferred = if !self.broker_deferred_running
                && !self.workspace.editor.workspace_commit_pending()
            {
                self.broker_deferred.pop_front()
            } else {
                None
            };
            let (event, request, job) = if let Some(deferred) = deferred {
                let Some(deferred) = self.reload_broker_deferred(ctx, deferred) else {
                    continue;
                };
                (deferred.event, deferred.request, deferred.job)
            } else if let Ok(event) = self.rx.try_recv() {
                match event {
                    Ok(Action::JobCompleted(completion)) => {
                        (completion.event, None, Some(completion.id))
                    }
                    Ok(Action::ExtensionDeferred(deferred)) => {
                        self.broker_deferred_running = false;
                        (deferred.event, deferred.request, deferred.job)
                    }
                    event => (event, None, None),
                }
            } else if !self.jobs.is_running() {
                match self.opens.take() {
                    Some((request, event)) => (event, Some(request), None),
                    None => break,
                }
            } else {
                break;
            };
            if job.is_some_and(|id| !self.jobs.owns(id)) {
                continue;
            }
            if request
                .as_ref()
                .is_some_and(|request| !self.opens.tracks(request))
            {
                continue;
            }
            if self.defer_broker_event(&event) {
                self.broker_deferred.push_back(extensions::DeferredEvent {
                    event,
                    request,
                    job,
                    refresh: true,
                });
                continue;
            }
            if let Some(request) = &request {
                self.opens.finish(request);
            }
            let restore_focus = job.and_then(|id| self.jobs.finish(id));
            let foreground = job.is_some();
            let retry = self.notifications.take_save_retry(job);
            let forwarded = request.as_ref().is_some_and(|request| request.forwarded)
                || job.is_some_and(|id| self.quality.incoming_job == Some(id));
            if let Ok(
                Action::Page(id, page, _)
                | Action::Reloaded(id, page, _)
                | Action::ReopenRead(id, page, _)
                | Action::History(id, page, ..)
                | Action::Discarded(id, Some(page)),
            ) = &event
            {
                if self.workspace.open.iter().any(|buffer| {
                    buffer.page.info.id == *id && buffer.page.info.revision > page.info.revision
                }) {
                    if request.is_some() {
                        self.report_stale_open_location(forwarded);
                    }
                    continue;
                }
            }
            if let Ok(Action::Saved { view: id, info, .. }) = &event {
                if self.workspace.open.iter().any(|buffer| {
                    buffer.page.info.id == *id && buffer.page.info.revision > info.revision
                }) {
                    continue;
                }
            }
            let background = request
                .as_ref()
                .is_some_and(|request| !self.open_focus(request))
                || matches!(&event, Ok(Action::Reloaded(id, ..)) if *id != self.active().view.id);
            let keep_view = background.then(|| (self.active().view.id, self.focus_editor));
            if request.is_some() {
                if self.closing {
                    continue;
                }
                if let Ok(Action::Page(id, page, _)) = &event {
                    if self
                        .workspace
                        .open
                        .iter()
                        .find(|b| b.view.id == *id)
                        .is_none_or(|b| {
                            b.page.info.revision != page.info.revision
                                || b.page.info.path != page.info.path
                        })
                    {
                        self.report_stale_open_location(forwarded);
                        continue;
                    }
                }
            }
            let event = if request.is_some() {
                event.map(|action| self.reconcile_open(action))
            } else {
                event
            };
            if forwarded {
                if let Err(error) | Ok(Action::OpenFailed(error)) = &event {
                    self.incoming_failed(error);
                }
            }
            if background {
                match &event {
                    Ok(Action::Activate(..) | Action::Page(..)) => continue,
                    Ok(Action::OpenFailed(error)) | Err(error) => {
                        self.report_open_failure(request.as_ref(), true, error.clone());
                        continue;
                    }
                    _ => (),
                }
            }
            if let Some(request) = &request {
                self.quality.preview_request = request.preview
                    && !background
                    && !matches!(&event,Ok(Action::Activate(id,..)|Action::Page(id,..)) if self.group_contains(request.group(),*id))
                    && matches!(
                        &event,
                        Ok(Action::Add(..)
                            | Action::Activate(..)
                            | Action::ReopenRead(..)
                            | Action::Page(..))
                    );
            }
            let opened = matches!(
                &event,
                Ok(Action::Add(..)
                    | Action::AddTemplate(..)
                    | Action::Activate(..)
                    | Action::ReopenRead(..)
                    | Action::Page(..))
            );
            let reloaded = matches!(&event, Ok(Action::Reloaded(..)));
            if opened && !background {
                self.pdf_tabs.select_text(self.panes.focused_id());
            }
            match event {
                Ok(Action::JobCompleted(_) | Action::ExtensionDeferred(_)) => {
                    unreachable!("worker results are unwrapped before dispatch")
                }
                Ok(Action::RefactorApplied(applied)) => self.finish_refactor(ctx, *applied),
                Ok(Action::ExtensionWorkspace(refresh)) => self.refresh_broker_buffers(refresh),
                Ok(Action::ExplorerEntry(token, outcome)) => {
                    self.finish_explorer_entry(ctx, token, outcome)
                }
                Ok(Action::Quality(event)) => self.quality_event(ctx, *event),
                Ok(Action::GotoPreview(epoch, result)) => self.finish_goto_preview(epoch, result),
                Ok(Action::PageTurn(result)) => self.finish_page_turn(ctx, result),
                Ok(Action::Activate(id, position)) => {
                    if let Some(index) = self
                        .workspace
                        .open
                        .iter()
                        .position(|b| b.page.info.id == id)
                    {
                        self.leave_review();
                        self.workspace.active = index;
                        if let Some(position) = position {
                            self.jump_to_line(
                                ctx,
                                position.line as usize,
                                Some(position.column as usize),
                            );
                        }
                        self.changed();
                        self.focus_editor = true;
                        self.finish_preview();
                        self.navigation_mark();
                    }
                }
                Ok(Action::ReopenRead(id, page, position)) => {
                    self.apply_reopen_read(
                        ctx,
                        id,
                        page,
                        position.map(|position| position.cursor),
                        !background,
                    );
                    if self.active().view.id == id {
                        self.attach_open_tab(request.as_ref().map(opening::Request::group), id);
                    }
                }
                Ok(Action::OpenProject(path)) => match self.start_project_load(ctx, Some(path)) {
                    Ok(()) if forwarded => self.quality.incoming_job = self.jobs.active_id(),
                    Ok(()) => (),
                    Err(error) => {
                        if forwarded {
                            self.incoming_failed(&error);
                        }
                        self.present_error(error, None);
                    }
                },
                Ok(Action::ProjectLoaded(project)) => {
                    if let Err(error) = self.finish_project_load(ctx, *project) {
                        if forwarded {
                            self.incoming_failed(&error);
                        }
                        self.present_error(error, None);
                    }
                }
                Ok(Action::OpenPdf { path, .. }) => {
                    let result = if self.workspace.remote.is_none() {
                        self.sync_groups();
                        let group = request
                            .as_ref()
                            .map(opening::Request::group)
                            .filter(|group| self.panes.has_group(*group))
                            .unwrap_or_else(|| self.panes.focused_id());
                        self.opened_pdf(ctx, group, path, !background)
                    } else {
                        Err("PDF viewing is available for local files.".into())
                    };
                    if let Err(error) = result {
                        if forwarded {
                            self.incoming_failed(&error);
                        }
                        self.report_open_failure(request.as_ref(), background, error);
                    }
                }
                Ok(Action::Folder(listing)) => self.set_folder(listing),
                Ok(Action::Folders(listings)) => {
                    for listing in listings {
                        self.set_folder(listing);
                    }
                }
                Ok(Action::Created(path, directory)) => {
                    self.refresh_folder();
                    if directory {
                        self.project.expanded.insert(path);
                        self.sync_folder_view();
                    } else {
                        self.pending_paths.push_back(PathBuf::from(path).into());
                    }
                }
                Ok(Action::Add(doc, page, position)) => {
                    self.finish_opened_document(
                        *doc,
                        page,
                        position.map(|position| position.cursor),
                        request.as_ref().map(opening::Request::group),
                        background,
                        None,
                    );
                }
                Ok(Action::AddTemplate(doc, page, template)) => {
                    self.finish_opened_document(*doc, page, None, None, false, Some(template));
                }
                Ok(Action::History(id, page, redo, current, splice, skipped)) => {
                    if let Some(index) = self
                        .workspace
                        .open
                        .iter()
                        .position(|b| b.page.info.id == id)
                    {
                        self.workspace.active = index;
                        let buffer = &mut self.workspace.open[index];
                        let selection = if redo {
                            buffer.cursor_redo.pop()
                        } else {
                            buffer.cursor_undo.pop()
                        };
                        if selection.is_some() {
                            if redo {
                                buffer.cursor_undo.push(current);
                            } else {
                                buffer.cursor_redo.push(current);
                            }
                        }
                        if let Some(edit) = splice {
                            buffer.remap_bookmarks(edit);
                        } else if !buffer.page.info.paged
                            && !page.info.paged
                            && buffer.page.text != page.text
                        {
                            // Recovery files saved by older versions lack explicit splice data.
                            let (start, end, added) =
                                hedit::workspace::splice(&buffer.page.text, &page.text);
                            buffer.remap_bookmarks(hedit::document::HistorySplice {
                                start: start as u64,
                                removed: (end - start) as u64,
                                inserted: added.len() as u64,
                            });
                        }
                        buffer.set_page(page);
                        buffer.external = false;
                        if let Some(mut selection) = selection {
                            if skipped > 0 {
                                // Don't turn off-page cursors into extra edits at column zero.
                                selection.retain_mut(|range| {
                                    if range.head < skipped {
                                        return false;
                                    }
                                    range.head -= skipped;
                                    range.anchor = range.anchor.saturating_sub(skipped);
                                    true
                                });
                            }
                            self.set_selections(selection);
                        } else {
                            let b = &mut self.workspace.open[index];
                            b.view.anchor = 0;
                            b.view.head = 0;
                        }
                        self.focus_editor = true;
                        self.changed();
                    }
                }
                Ok(Action::Page(id, page, selection) | Action::Reloaded(id, page, selection)) => {
                    if let Some(index) = self
                        .workspace
                        .open
                        .iter()
                        .position(|b| b.page.info.id == id)
                    {
                        if !reloaded {
                            self.leave_review();
                        }
                        let selection = if reloaded {
                            let count = page.text.chars().count();
                            let current = &self.workspace.open[index].view;
                            Some((current.anchor.min(count), current.head.min(count)))
                        } else {
                            selection
                        };
                        self.workspace.active = index;
                        if !reloaded && selection.is_some() {
                            self.reveal_source_location(ctx);
                        }
                        let buffer = &mut self.workspace.open[index];
                        if reloaded {
                            buffer.cursor_undo.clear();
                            buffer.cursor_redo.clear();
                            buffer.pending_selection = None;
                        }
                        buffer.set_page(page);
                        if reloaded {
                            buffer.changes.clear();
                        }
                        buffer.external = false;
                        if let Some((anchor, head)) = selection {
                            buffer.view.anchor = anchor;
                            buffer.view.head = head;
                            buffer.reveal_cursor = true;
                        } else {
                            buffer.view.anchor = 0;
                            buffer.view.head = 0;
                            buffer.view.scroll_top = 0.0;
                        }
                        self.changed();
                        // Background reloads update their buffer without stealing the current group.
                        if !background {
                            self.focus_editor = !self.find_input_focused(ctx);
                            self.navigation_mark();
                        }
                    }
                }
                Ok(Action::NotebookEdit(result)) => self.finish_notebook_edit(*result),
                Ok(Action::ExtensionSave(result)) => self.complete_extension_save(ctx, result),
                Ok(Action::SaveTo(id, path)) if foreground => {
                    self.save_to_path(ctx, id, Some(path));
                    // Formatting can fail before a save worker starts, after
                    // the native Save As dialog has already returned a path.
                    if !self.jobs.is_running() {
                        self.cancel_close();
                    }
                }
                Ok(Action::SaveCancelled) if foreground => {
                    // Cancel a pending tab closure, but let an app shutdown
                    // preserve the unsaved buffer through session recovery.
                    if self.close_flow.is_some() {
                        self.cancel_close();
                    }
                    self.focus_editor = !self.closing;
                }
                Ok(Action::SaveTo(..) | Action::SaveCancelled) => (),
                Ok(Action::LocalDiscarded(id, revision, path)) => {
                    self.finish_discard(id, revision, path)
                }
                Ok(Action::Discarded(id, page)) => {
                    if let Some(index) = self.workspace.open.iter().position(|b| b.view.id == id) {
                        if let Some(page) = page {
                            let buffer = &mut self.workspace.open[index];
                            let mut view = buffer.view.clone();
                            view.page_start = page.start;
                            let count = page.text.chars().count();
                            view.anchor = view.anchor.min(count);
                            view.head = view.head.min(count);
                            *buffer = Buffer::new(page, Some(view));
                        } else if let Err(error) = self.workspace.forget(index) {
                            self.error = Some(error);
                            self.cancel_close();
                        }
                    }
                    self.changed();
                }
                Ok(Action::Saved {
                    view: id,
                    source_revision,
                    info,
                    operation,
                }) => {
                    self.resolve_save_alerts(id);
                    if notebooks::is_notebook(&info) {
                        self.invalidate_notebook_review();
                    }
                    if let Some(scope) = &mut self.quality.scope {
                        scope.saved(id, source_revision, info.revision);
                    }
                    self.build.saved(operation.as_ref(), source_revision, &info);
                    self.notify(
                        notifications::Kind::Success,
                        format!("Saved {}.", info.name),
                        None,
                    );
                    // Compare resolved paths: the config folder may be reached
                    // through a symlink, such as /var → /private/var on macOS.
                    let resolve = |p: PathBuf| std::fs::canonicalize(&p).unwrap_or(p);
                    let settings_file = info.path.as_deref().map(|p| resolve(PathBuf::from(p)))
                        == self.settings_path().map(resolve);
                    let new_path = self
                        .workspace
                        .open
                        .iter()
                        .find(|b| b.view.id == id)
                        .is_some_and(|b| b.page.info.path != info.path);
                    if let Some(buffer) = self
                        .workspace
                        .open
                        .iter_mut()
                        .find(|b| b.page.info.id == id)
                    {
                        buffer.page.info = info;
                        buffer.refresh_name();
                        buffer.external = false;
                        self.plugin_services
                            .note_save(buffer.page.info.id, buffer.page.info.revision);
                    }
                    if new_path {
                        self.refresh_folder();
                        if self.active().view.id == id {
                            self.apply_format_preferences();
                        }
                    } else {
                        self.explorer.badges.invalidate();
                    }
                    self.notice = "File saved.".into();
                    self.changed();
                    if settings_file {
                        self.reload_settings(ctx);
                    }
                }
                Ok(Action::ThemeImported(theme)) => self.add_imported_theme(ctx, theme),
                Ok(Action::Font(name, bytes, index)) => {
                    if self.editor_font_loading.as_deref() == Some(&name) {
                        self.editor_font_loading = None;
                    }
                    if self.settings.font_face.trim() == name {
                        self.editor_font = Some(settings_store::shared_font((bytes, index)));
                        self.rebuild_fonts(ctx);
                    }
                }
                Ok(Action::FontFailed(name, error)) => {
                    if self.editor_font_loading.as_deref() == Some(&name) {
                        self.editor_font_loading = None;
                    }
                    if self.settings.font_face.trim() == name {
                        self.editor_font = None;
                        self.rebuild_fonts(ctx);
                        self.warn(
                            notifications::Source::Settings,
                            format!("Font “{name}”: {error} Using the built-in font."),
                        );
                    }
                }
                Ok(Action::TerminalFont(generation, name, result)) => {
                    if self.terminal_font_loading == Some(generation) {
                        self.terminal_font_loading = None;
                    }
                    if generation == self.terminal_font_generation
                        && self
                            .settings
                            .terminal_font
                            .as_ref()
                            .is_some_and(|font| font.face.trim() == name)
                    {
                        match result {
                            Ok(font) => {
                                self.terminal_font = Some(settings_store::shared_font(font))
                            }
                            Err(error) => {
                                self.terminal_font = None;
                                self.warn(
                                    notifications::Source::Settings,
                                    format!("Terminal font: {error} Using the built-in font."),
                                );
                            }
                        }
                        self.rebuild_fonts(ctx);
                    }
                }
                Ok(Action::UiFont(generation, name, result)) => {
                    self.finish_ui_font(ctx, generation, name, result);
                }
                Ok(Action::FontFamilies(families)) => {
                    self.font_families = Some(families);
                    self.fonts_listing = false;
                    if std::mem::take(&mut self.font_picker_pending) {
                        self.open_font_picker(ctx);
                    }
                }
                Ok(Action::FallbackFonts) => {
                    self.rebuild_fonts(ctx);
                }
                Ok(Action::CopyFileLocation(location)) => {
                    ctx.copy_text(location);
                    self.notice = "File location copied.".into();
                }
                Ok(Action::OpenFailed(error)) => {
                    self.quality.preview_request = false;
                    self.report_open_failure(request.as_ref(), false, error);
                }
                Ok(Action::DebugProgram(path)) => {
                    self.debug_program = path.to_string_lossy().into_owned();
                }
                Ok(Action::DebugStarted(session)) => self.debug = Some(session),
                Ok(Action::MarkdownLinkResolved(origin, result)) => {
                    self.receive_markdown_link(ctx, origin, result);
                }
                Ok(Action::Notice(message)) => self.notice = message,
                Ok(Action::Nothing) => (),
                Err(error) if ROUTINE.contains(&error.as_str()) => {
                    self.quality.match_status = error.trim_end_matches('.').into();
                    self.notice = error;
                }
                Ok(Action::BuildSaveFailed { operation, failure }) => {
                    if matches!(failure, hedit::remote::SaveFailure::Definitive(_)) {
                        self.build.cancel_save(&operation);
                    }
                    self.report_worker_error(
                        failure.to_string(),
                        foreground,
                        request.is_some(),
                        retry,
                    );
                }
                Err(error) => self.report_worker_error(error, foreground, request.is_some(), retry),
            }
            if request.is_some() && !background {
                self.finish_markdown_link(ctx, opened);
            }
            if let Some((view, focus)) = keep_view {
                if let Some(index) = self.workspace.open.iter().position(|b| b.view.id == view) {
                    self.workspace.active = index;
                }
                self.focus_editor = focus;
            }
            if let Some(id) = restore_focus {
                // Disabling TextEdit during a slow job drops keyboard focus.
                // Restore only the same pane, and leave any newly focused
                // search/dialog input alone. Save-as can start a second job.
                if !self.jobs.pass_focus_to_active(id)
                    && self.editor_id() == id
                    && ctx.memory(|m| m.focused().is_none())
                {
                    ctx.memory_mut(|m| m.request_focus(id));
                }
            }
            self.observe_editor_error();
            self.observe_notice();
        }
        while let Ok(checkpoint) = self.checkpoint_rx.try_recv() {
            // The worker has published its result. Project jobs may also hold
            // its handle to order their writes off the UI thread.
            self.checkpoint_worker = None;
            self.checkpoint_pending = false;
            match checkpoint.result {
                Ok(()) => {
                    self.checkpoint_error = None;
                    self.persisted = checkpoint.generation;
                    self.last_saved = Some(Instant::now());
                    self.resolve_alert(|action| {
                        matches!(action, notifications::Action::Checkpoint)
                    });
                }
                Err(error) => self.checkpoint_failed(error),
            }
        }
        self.expire_error(Instant::now());
        self.pump_notebooks(ctx);
        if self.closing && self.notebooks.draft_failed() {
            self.cancel_close();
            self.error =
                Some("Apply or copy the pending notebook cell edit before closing.".into());
        }
        self.advance_close();
        self.run_saved_build(ctx);
        if !self.jobs.is_running() && !self.closing && self.opens.room() {
            if let Some(request) = self.pending_paths.pop_front() {
                self.open_path(ctx, Some(request), true, None);
            }
        }
        if self.closing
            && self.close_flow.is_none()
            && !self.jobs.is_running()
            && !self.checkpoint_pending
            && !self.notebooks.has_draft()
            && !self.updates.installing()
        {
            if self.generation == self.persisted
                && !self.project_checkpoint_due
                && self.checkpoint_error.is_none()
            {
                self.exit_ready = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            } else {
                self.checkpoint(ctx);
            }
        } else if (self.generation != self.persisted
            || (self.project_checkpoint_due && !self.jobs.is_running()))
            && self.checkpoint_at.elapsed() >= Duration::from_secs(2)
        {
            self.checkpoint(ctx);
        }
    }
    fn report_stale_open_location(&mut self, forwarded: bool) {
        let error = "The file changed while opening. Open the location again.";
        if forwarded {
            self.incoming_failed(error);
        }
        self.notice = error.into();
    }

    fn report_open_failure(
        &mut self,
        request: Option<&opening::Request>,
        background: bool,
        error: String,
    ) {
        let kind = if background && ROUTINE.contains(&error.as_str()) {
            notifications::Kind::Info
        } else {
            notifications::Kind::Error
        };
        let scope = request.map_or(notifications::Scope::Editor, |request| {
            notifications::Scope::Open(request.id)
        });
        let event = notifications::Event {
            scope,
            kind,
            context: request.map(|request| request.label.clone().into()),
            message: error.clone(),
            action: None,
        };
        if background {
            self.publish_notification(event, None);
            if request.is_some() {
                self.notifications
                    .end_scope(scope, notifications::Lifecycle::Superseded);
            }
        } else {
            self.present_failure(event);
            self.transient_error = Some((error, Instant::now()));
            self.cancel_close();
        }
    }

    fn report_worker_error(
        &mut self,
        error: String,
        foreground: bool,
        open_request: bool,
        retry: Option<notifications::Action>,
    ) {
        if foreground {
            self.notebooks.worker_failed(&error);
        }
        if foreground || open_request {
            self.cancel_close();
        }
        self.present_error(error, retry);
    }

    fn expire_error(&mut self, now: Instant) {
        if let Some((message, shown)) = &self.transient_error {
            if self.error.as_ref() != Some(message) {
                self.transient_error = None;
            } else if now.saturating_duration_since(*shown) >= FILE_ERROR_TIME {
                self.archive_transient_error();
            }
        }
    }
    /// When the next frame is needed without input: soon while work is in
    /// flight, at the next checkpoint or git refresh, or never when idle.
    fn next_wake(&self, ctx: &egui::Context) -> Option<Duration> {
        let working = self.jobs.is_running()
            || (self.closing && self.close_flow.is_none())
            || self.checkpoint_pending
            || self.updates.active()
            || self
                .lua_transform
                .as_ref()
                .is_some_and(extensions::LuaTransform::needs_poll)
            || self.quality.incoming.is_some()
            || !self.pending_paths.is_empty()
            || self
                .debug
                .as_ref()
                .is_some_and(|d| d.state != State::Exited);
        if working {
            return Some(Duration::from_millis(50));
        }
        let due = |since: Instant, every: Duration| every.saturating_sub(since.elapsed());
        [
            self.source_control.due(),
            self.plugin_services.next_wake(),
            self.transient_error
                .as_ref()
                .map(|(_, shown)| due(*shown, FILE_ERROR_TIME)),
            ((self.generation != self.persisted
                || self.project_checkpoint_due && !self.jobs.is_running())
                && !self.notebooks.has_draft())
            .then(|| due(self.checkpoint_at, Duration::from_secs(2))),
            // Followed logs and files on disk are checked once a second.
            (self.active().follow
                && self.external_probe.is_none()
                && !self.jobs.is_running()
                && !self.closing)
                .then(|| due(self.poll_at, Duration::from_secs(1))),
            self.settings_due(),
            self.wait_due(),
            self.git_refresh_delay(ctx),
        ]
        .into_iter()
        .flatten()
        .min()
    }
    fn poll_external(&mut self, ctx: &egui::Context) {
        if self.jobs.is_running() || self.closing {
            return;
        }
        if let Some(probe) = &self.external_probe {
            let result = match probe.result.try_recv() {
                Ok(result) => Some(result),
                Err(mpsc::TryRecvError::Disconnected) => None,
                Err(mpsc::TryRecvError::Empty) => return,
            };
            let active = &self.active().page.info;
            let same_revision =
                std::ptr::eq(probe.editor.as_ptr(), Arc::as_ptr(&self.workspace.editor))
                    && probe.id == active.id
                    && probe.revision == active.revision;
            self.external_probe = None;
            if same_revision
                && result.is_some_and(|(check, changed)| {
                    changed
                        && self
                            .workspace
                            .editor
                            .get(self.active().page.info.id)
                            .is_ok_and(|doc| doc.try_lock().is_ok_and(|doc| check.is_current(&doc)))
                })
            {
                self.external_file_changed(ctx);
                return;
            }
        }
        if self.poll_at.elapsed() < Duration::from_secs(1) && !quality::refocused(ctx) {
            return;
        }
        self.poll_at = Instant::now();
        let info = &self.active().page.info;
        let Ok(document) = self.workspace.editor.get(info.id) else {
            return;
        };
        let Ok(doc) = document.try_lock() else {
            return;
        };
        if let Some(check) = doc.disk_change_probe() {
            drop(doc);
            let (send, result) = mpsc::sync_channel(1);
            self.external_probe = Some(ExternalProbe {
                editor: Arc::downgrade(&self.workspace.editor),
                id: info.id,
                revision: info.revision,
                result,
            });
            let ctx = ctx.clone();
            thread::spawn(move || {
                let changed = check.changed();
                let _ = send.send((check, changed));
                ctx.request_repaint();
            });
        } else if doc.external_change().0 {
            self.external_file_changed(ctx);
        }
    }

    fn external_file_changed(&mut self, ctx: &egui::Context) {
        let buffer = &mut self.workspace.open[self.workspace.active];
        buffer.external = true;
        if !buffer.page.info.dirty && !self.notebooks.dirty(buffer.page.info.id) {
            let offset = if buffer.follow {
                u64::MAX
            } else {
                buffer.page.start
            };
            self.load_page(ctx, offset, true);
        }
    }
    /// Keyboard layouts such as Arabic on GNOME commit each letter through the
    /// input method without composing first. egui only accepts a commit at the
    /// caret where composition began, so after the first letter it dropped
    /// them all; type such commits as plain text instead.
    fn plain_ime_commits(&mut self, ctx: &egui::Context) {
        if self.source_control.open && !self.preferences_open && self.project.create.is_none() {
            return;
        }
        ctx.input_mut(|input| {
            for event in &mut input.events {
                let egui::Event::Ime(ime) = event else {
                    continue;
                };
                match ime {
                    egui::ImeEvent::Preedit { text, .. } => self.ime_composing = !text.is_empty(),
                    egui::ImeEvent::Commit(text)
                        if !std::mem::take(&mut self.ime_composing)
                            && !matches!(text.as_str(), "" | "\n" | "\r") =>
                    {
                        *event = egui::Event::Text(std::mem::take(text));
                    }
                    _ => {}
                }
            }
        });
    }
    fn shortcuts(&mut self, ctx: &egui::Context) {
        self.editor_ime(ctx);
        if self.close_flow.is_some() || self.close_key_held.is_some() {
            self.filter_close_repeats(ctx);
        }
        if self.source_control.prompt.is_some() || self.quality.local_run_review.is_some() {
            self.escape(ctx);
            return;
        }
        if self.close_flow.is_some() {
            return;
        }
        if self.guide.open {
            self.escape(ctx);
            return;
        }
        if self.terminal_shortcuts(ctx) {
            return;
        }
        if self.preferences_open {
            self.plain_ime_commits(ctx);
            if !self.capture_binding(ctx) {
                self.settings_shortcuts(ctx);
                self.escape(ctx);
            }
            return;
        }
        if self.showing_pdf() {
            self.pdf_shortcuts(ctx);
            return;
        }
        self.plain_ime_commits(ctx);
        if self.explorer_shortcuts(ctx) {
            return;
        }
        self.play_step(ctx, Instant::now());
        self.record_input(ctx);
        if self.capture_binding(ctx) {
            return;
        }
        self.track_selection();
        self.track_recent_tabs(ctx);
        self.track_recent_file();
        self.sync_snippet();
        self.trim_auto_indent();
        self.update_completion(ctx);
        self.update_spelling(ctx);
        if !self.jobs.is_running() && !self.closing && self.handle_chords(ctx) {
            return;
        }
        // Escape still closes windows while a background job runs.
        self.escape(ctx);
        if self.notebook_shortcuts(ctx) {
            return;
        }
        if self.jobs.is_running() || self.closing {
            return;
        }
        let cmd = Modifiers::COMMAND;
        let take = |modifiers, key| tab_switch::take_exact(ctx, modifiers, key);
        self.dispatch_default_key(ctx, Command::SourceControl);
        for command in [
            Command::SinglePane,
            Command::SplitColumns,
            Command::Columns3,
            Command::Columns4,
            Command::Grid,
            Command::SplitRows,
            Command::Rows3,
        ] {
            // Consume coalesced repeats and their paired text before drawing.
            while self.dispatch_default_key(ctx, command) {}
        }
        if cfg!(target_os = "macos") {
            self.dispatch_all_defaults(
                ctx,
                &[
                    Command::DistractionFree,
                    Command::Fullscreen,
                    Command::Replace,
                ],
            );
            // On macOS Control+Cmd+G is global. Alt+F3 requires editor focus.
            if !self.overridden(Command::AllOccurrences)
                && Command::AllOccurrences
                    .default_keys()
                    .next()
                    .is_some_and(|key| take(key.modifiers, key.logical_key))
            {
                self.execute(ctx, Command::AllOccurrences);
            }
        }
        self.tab_shortcuts(ctx);
        self.dispatch_all_defaults(
            ctx,
            &[
                Command::ClearBookmarks,
                Command::SelectBookmarks,
                Command::PlayMacro,
                Command::RecordMacro,
            ],
        );
        // Alt+Enter selects every match from the Find field or the editor.
        if !self.query.is_empty() {
            self.dispatch_default_key(ctx, Command::SelectAllMatches);
        }
        self.quality_shortcuts(ctx);
        if self.git_review_shortcuts(ctx) {
            return;
        }
        self.filter_overridden_clipboard(ctx);
        if self.overridden(Command::SelectAll) {
            let _ = tab_switch::take_exact(ctx, cmd, Key::A);
        }
        self.dispatch_all_defaults(
            ctx,
            &[
                Command::Palette,
                Command::Switcher,
                Command::RerunProjectTask,
                Command::FolderSidebar,
                Command::MovePane,
                Command::FocusPane,
                Command::BuildWith,
                Command::Build,
                Command::PreviousResult,
                Command::NextResult,
                Command::NewWindow,
                Command::New,
                Command::OpenFolder,
                Command::Open,
                Command::SaveAs,
                Command::UserGuide,
                Command::Save,
                Command::Reopen,
                Command::Close,
                Command::Bookmark,
                Command::PreviousBookmark,
                Command::NextBookmark,
                Command::Rename,
                Command::Settings,
                Command::Find,
                Command::FocusGroup1,
                Command::FocusGroup2,
                Command::FocusGroup3,
                Command::FocusGroup4,
                Command::ResetZoom,
                Command::Goto,
                Command::Wrap,
                Command::Quit,
            ],
        );
        if !cfg!(target_os = "macos") {
            self.dispatch_default_key(ctx, Command::Replace);
            self.dispatch_default_keys(ctx, &[Command::DistractionFree, Command::Fullscreen]);
        }
        // Let single-line search and debugger inputs keep their own undo history.
        let editor_id = self.editor_id();
        if self.focus_editor
            && !self.source_control.open
            && !self.notebook_visible()
            && self.panes.mode != 0
            && !self.markdown_preview_only()
            && !self.preferences_open
            && !self.palette
            && !self.find_focus
            && !self.goto_focus
            && !ctx.memory(|m| m.has_focus(editor_id))
        {
            ctx.memory_mut(|m| m.request_focus(editor_id));
        }
        if !self.source_control.open
            && !self.notebook_visible()
            && !self.notebooks.dirty(self.active().view.id)
            && !self.markdown_preview_only()
            && ctx.memory(|m| m.has_focus(editor_id))
        {
            self.completion_keys(ctx);
            self.clipboard_events(ctx);
            self.dispatch_all_defaults(
                ctx,
                &[
                    Command::PreviousMisspelling,
                    Command::NextMisspelling,
                    Command::ToggleSpellCheck,
                    Command::AddCursorAbove,
                    Command::AddCursorBelow,
                    Command::SortLines,
                    Command::ScrollLineUp,
                    Command::ScrollLineDown,
                    Command::QuickFindPrevious,
                    Command::QuickFindNext,
                    Command::UseSelectionForReplace,
                    Command::UseSelectionForFind,
                    Command::GotoReferences,
                    Command::GotoDefinition,
                    Command::SwitchCounterpart,
                    Command::OpenFileReference,
                    Command::ExpandToTag,
                    Command::SortLinesIgnoreCase,
                    Command::ToggleBlockComment,
                    Command::WrapLines,
                    Command::Transpose,
                ],
            );
            if !cfg!(target_os = "macos") {
                self.dispatch_all_defaults(
                    ctx,
                    &[Command::DeleteToLineStart, Command::DeleteToLineEnd],
                );
            }
            self.dispatch_all_defaults(
                ctx,
                &[
                    Command::Duplicate,
                    Command::NextOccurrence,
                    Command::SplitLines,
                    Command::AllOccurrences,
                    Command::ExpandSelection,
                    Command::ExpandToBrackets,
                    Command::ExpandToIndentation,
                    Command::SoftRedo,
                    Command::SoftUndo,
                    Command::Fold,
                    Command::Unfold,
                    Command::DeleteLine,
                    Command::InsertBefore,
                    Command::InsertAfter,
                    Command::MoveUp,
                    Command::MoveDown,
                    Command::SelectLine,
                    Command::JoinLines,
                    Command::JumpToBracket,
                    Command::ToggleComment,
                    Command::Indent,
                    Command::Unindent,
                ],
            );
            if take(Modifiers::SHIFT, Key::Tab) {
                if !self.next_field(true) {
                    self.execute(ctx, Command::Unindent);
                }
            } else if take(Modifiers::NONE, Key::Tab) && !self.next_field(false) {
                self.insert_indentation();
            }
            self.advanced_input(ctx);
            if !self.settings.auto_indent
                && self.active().page.info.eol == "CRLF"
                && take(Modifiers::NONE, Key::Enter)
            {
                self.insert_crlf();
            }
            self.dispatch_default_keys(ctx, &[Command::Redo, Command::Undo]);
        }
        if self.take_default_key(ctx, Command::ZoomIn) {
            self.settings.font_size = (self.settings.font_size + 1.0).min(28.0);
        }
        if self.take_default_key(ctx, Command::ZoomOut) {
            self.settings.font_size = (self.settings.font_size - 1.0).max(10.0);
        }
    }
    fn editor(&mut self, root: &mut egui::Ui) {
        let context = root.ctx().clone();
        let ctx = &context;
        self.apply_editor_style(ctx);
        root.reset_style();
        self.sync_review_group();
        self.error_banner(root);
        if self.source_control.open && self.panes.mode == 0 {
            self.source_control_editor(root);
            self.finish_tab_drag(ctx);
            return;
        }
        self.markdown.retain_documents(&self.workspace.open);
        self.retain_table_previews();
        let theme = self.theme.clone();
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(theme.background.color())
                    .corner_radius(14)
                    .shadow(egui::epaint::Shadow {
                        offset: [0, 2],
                        blur: 6,
                        spread: 0,
                        color: egui::Color32::from_black_alpha(if theme.dark { 48 } else { 22 }),
                    })
                    .outer_margin(egui::Margin {
                        right: 4,
                        ..Default::default()
                    })
                    .inner_margin(egui::Margin::symmetric(4, 6)),
            )
            .show(root, |ui| {
                self.pane_layout(ui);
            });
        self.git_prompt(ctx);
        self.finish_tab_drag(ctx);
    }
    fn editor_pane(&mut self, ui: &mut egui::Ui, pane_id: usize, index: usize) {
        if self.pdf_pane(ui, pane_id) || self.pinned_search_pane(ui, pane_id) {
            return;
        }
        self.document_breadcrumbs(ui, pane_id, index);
        if self.notebook_pane(ui, pane_id, index) {
            return;
        }
        if self.workspace.remote.is_some() && self.workspace.open[index].source_pending() {
            self.show_unloaded_source(ui, index);
        } else if !self.table_pane(ui, pane_id, index) {
            self.markdown_pane(ui, pane_id, index);
        }
    }

    fn editor_source_for(&mut self, ui: &mut egui::Ui, pane_id: usize, index: usize) {
        if self.distraction_free {
            let mut rect = ui.available_rect_before_wrap();
            let width = ui
                .fonts_mut(|f| f.glyph_width(&FontId::monospace(self.settings.font_size), ' '))
                * 100.0
                + 60.0;
            if rect.width() > width {
                let margin = (rect.width() - width) / 2.0;
                rect.min.x += margin;
                rect.max.x -= margin;
            }
            ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                self.editor_surface(ui, pane_id, index)
            });
        } else {
            self.editor_surface(ui, pane_id, index);
        }
    }
    fn editor_input_enabled(&self) -> bool {
        !self.closing
            && !self.pdf_tabs.text_suspended
            && !self.showing_pdf()
            && self
                .workspace
                .remote
                .as_ref()
                .is_none_or(|remote| remote.writable())
            && !self.active().follow
            && !self
                .workspace
                .editor
                .workspace_document_frozen(self.active().view.id)
            && !self.preferences_open
            && !self.palette
            && !self.plugin_services.open
            && self.rename_target.is_none()
            && !self.shelf_open
            && !self.bookmarks_open
            && !self.goto_open
            && !self.about_open
            && !self.guide.open
            && !self.updates.open
            && self.project.create.is_none()
            && self.quality.file_action.is_none()
    }

    fn external_file_banner_for(&mut self, ui: &mut egui::Ui, index: usize) {
        let context = ui.ctx().clone();
        let ctx = &context;
        if self.workspace.open[index].external {
            let active = index == self.workspace.active;
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(
                    self.theme.warning.color(),
                    "File changed outside hedit. Your open text has been kept.",
                );
                let ready = active && !self.jobs.is_running() && !self.closing;
                let clean = !self.workspace.open[index].page.info.dirty
                    && !self.notebooks.dirty(self.workspace.open[index].view.id);
                if controls::secondary_button(ui, "Reload file", ready && clean).clicked() {
                    self.load_page(ctx, self.workspace.open[index].page.start, true);
                }
                if controls::secondary_button(ui, "Compare changes…", ready).clicked() {
                    self.compare_disk(ctx, false);
                }
                if controls::secondary_button(ui, "Save file as…", ready).clicked() {
                    self.save_file(ctx, true);
                }
            });
        }
    }

    fn editor_surface(&mut self, ui: &mut egui::Ui, pane_id: usize, index: usize) {
        let context = ui.ctx().clone();
        let ctx = &context;
        let theme = self.theme.clone();
        let focused = pane_id == self.panes.focused;
        let markdown_split = self.markdown_available_for(index)
            && self.workspace.open[index].view.markdown_view == hedit::session::MarkdownView::Split;
        self.external_file_banner_for(ui, index);
        if self.workspace.open[index].page.info.paged {
            let page = &self.workspace.open[index].page;
            let mut target = None;
            ui.add_enabled_ui(!self.jobs.is_running() && !self.closing, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let before = page.start > 0;
                    let after = page.end < page.info.size;
                    for (label, enabled, offset) in [
                        ("|‹ Start", before, 0),
                        ("‹ Previous", before, page.start.saturating_sub(PAGE_SIZE)),
                        ("Next ›", after, page.end),
                        ("End ›|", after, page.info.size.saturating_sub(PAGE_SIZE)),
                    ] {
                        if controls::secondary_button(ui, label, enabled).clicked() {
                            target = Some(offset);
                        }
                    }
                    ui.label(format!(
                        "Bytes {}–{} of {}",
                        page.start, page.end, page.info.size
                    ));
                })
            });
            if let Some(offset) = target {
                if !focused {
                    self.focus_group(pane_id, false);
                }
                self.load_page(ctx, offset, false);
            }
        }
        // The editor's right-click menu, worked out before borrowing the buffer.
        let context_menu: Vec<Vec<(Command, &str, String, bool)>> = [
            &[
                Command::Cut,
                Command::Copy,
                Command::Paste,
                Command::PasteHistory,
            ][..],
            &[Command::SelectAll, Command::ExpandSelection][..],
            &[
                Command::GotoDefinition,
                Command::GotoReferences,
                Command::OpenFileReference,
            ][..],
            &[Command::ToggleComment, Command::ToggleBlockComment][..],
            &[Command::CopyPath, Command::RevealInSidebar][..],
        ]
        .iter()
        .filter(|_| focused)
        .map(|group| {
            group
                .iter()
                .map(|&c| (c, c.label(), self.shortcut_text(c), self.command_enabled(c)))
                .collect()
        })
        .collect();
        let mut context_command = None;
        let git_markers_fresh = index == self.workspace.active && self.editor_mini_diff_ready();
        let blame_menu = focused.then(|| self.editor_blame_menu()).flatten();
        let blame_rows = (pane_id == self.panes.focused)
            .then(|| self.editor_blame_rows(ctx))
            .flatten();
        let mut toggle_blame = false;
        let mut spell_choice = None;
        let active_view = self.workspace.open[index].view.id;
        let misspelled: Vec<std::ops::Range<usize>> = if self.settings.spell_check {
            self.misspellings(active_view)
                .map(<[_]>::to_vec)
                .unwrap_or_default()
        } else {
            vec![]
        };
        let mut word_menu_at = None;
        let saving_document = self.saving_document();
        let accepts_input = focused
            && (!self.jobs.is_running() || saving_document)
            && !self.notebooks.dirty(active_view)
            && self.editor_input_enabled();
        let editable = accepts_input && !saving_document;
        let saving = accepts_input && saving_document;
        let find_matches = self.find_highlights_for(ctx, pane_id, index);
        let mut editor_view = if focused {
            panes::CursorView::take_source(&mut self.workspace.open[index])
        } else {
            self.panes
                .take_background_cursor(pane_id, &self.workspace.open[index])
        };
        let word_matches = self.selection_highlights_in(ctx, pane_id, index, &editor_view);
        let buffer = &mut self.workspace.open[index];
        let base_id = egui::Id::unique(("editor", buffer.page.info.id, buffer.page.start));
        let id = if pane_id == 0 {
            base_id
        } else {
            // TextEdit uses id.with(row_index) for accessibility text rows.
            base_id.with(("pane", pane_id))
        };
        let source_index = self.projections[pane_id].source_index(&buffer.page.text);
        let count = source_index.chars;
        editor_view.anchor = editor_view.anchor.min(count);
        editor_view.head = editor_view.head.min(count);
        editor_view.folds.retain(|f| {
            f.end <= count && !(f.start < editor_view.head && editor_view.head < f.end)
        });
        let projection = self.projections[pane_id]
            .projection(buffer.view.tab_size.unwrap_or(4), &editor_view.folds);
        let mut display = std::borrow::Cow::Borrowed(projection.text.as_str());
        let original_selection = hedit::advanced::Selection {
            anchor: editor_view.anchor,
            head: editor_view.head,
        };
        // Lines with right-to-left text are drawn by hedit; see bidi_view.
        let rtl_layout = if pane_id == 0 {
            &self.editor_layout
        } else {
            &self.extra_layouts[pane_id - 1]
        }
        .last()
        .filter(|(galley, bidi)| bidi.any() && galley.text() == projection.text);
        if let Some((galley, bidi)) = &rtl_layout {
            // Left and Right move across right-to-left text as it appears.
            let display_head = projection.display(editor_view.head);
            let step = ctx.input(|i| {
                i.events.iter().find_map(|event| match event {
                    egui::Event::Key {
                        key: key @ (Key::ArrowLeft | Key::ArrowRight),
                        pressed: true,
                        modifiers,
                        ..
                    } if !modifiers.ctrl && !modifiers.alt && !modifiers.command => {
                        Some((*key, *modifiers))
                    }
                    _ => None,
                })
            });
            if let Some((key, modifiers)) =
                step.filter(|_| focused && ctx.memory(|m| m.has_focus(id)))
            {
                let next = if !modifiers.shift && editor_view.anchor != editor_view.head {
                    Some(bidi_view::visual_selection_edge(
                        galley,
                        bidi,
                        projection.display(editor_view.anchor),
                        display_head,
                        key == Key::ArrowRight,
                    ))
                } else {
                    bidi_view::visual_step(galley, bidi, display_head, key == Key::ArrowRight)
                };
                if let Some(next) = next {
                    ctx.input_mut(|i| i.consume_key(modifiers, key));
                    editor_view.head = projection.source(next);
                    if !modifiers.shift {
                        editor_view.anchor = editor_view.head;
                    }
                }
            }
        }
        let rtl_text = rtl_layout.is_some();
        {
            let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
            state.clear_undoer();
            let anchor = projection.display(editor_view.anchor);
            let head = projection.display(editor_view.head);
            // Keep egui's preferred column and soft-wrap affinity across repaints.
            // Explicit navigation and changed display text must discard that state.
            if focused && buffer.reveal_cursor
                || !self.row_indexes[pane_id].text_matches(&projection)
                || state.cursor.char_range().is_none_or(|range| {
                    range.primary.index.0 != head || range.secondary.index.0 != anchor
                })
            {
                state
                    .cursor
                    .set_char_range(Some(egui::text::CCursorRange::two(
                        egui::text::CCursor::new(anchor),
                        egui::text::CCursor::new(head),
                    )));
            }
            state.store(ctx, id);
        }
        if !ctx.input(|i| i.pointer.primary_down()) {
            self.rectangle_start = None;
        }
        if ctx.input(|i| {
            i.pointer.primary_pressed()
                && i.modifiers.alt
                && i.modifiers.shift
                && i.pointer
                    .interact_pos()
                    .is_some_and(|p| ui.clip_rect().contains(p))
        }) {
            self.rectangle_start = Some((pane_id, original_selection.head));
        }
        let language = buffer.language();
        let typography = editor_layout::Font::from_settings(ui, &self.settings);
        let font_size = typography.size;
        let wrap = self.settings.word_wrap || self.distraction_free;
        let column_width =
            ui.fonts_mut(|fonts| fonts.glyph_width(&FontId::monospace(font_size), ' '));
        let wrap_limit = if self.settings.wrap_width == 0 {
            if self.distraction_free {
                column_width * 100.0
            } else {
                f32::INFINITY
            }
        } else {
            column_width * f32::from(self.settings.wrap_width)
        };
        // Reuse a matching primary layout while keeping each group's view local.
        let document = (buffer.view.id, buffer.page.start);
        let layout_cache = if pane_id == 0 {
            self.editor_layout.activate(document);
            &mut self.editor_layout
        } else {
            let cache = &mut self.extra_layouts[pane_id - 1];
            cache.activate(document);
            cache.offer_shared(&self.editor_layout);
            cache
        };
        layout_cache.custom = extensions::language_pack_for(&self.extensions, buffer)
            .and_then(extensions::Contribution::language_definition)
            .cloned();
        if focused && !projection.is_identity() {
            if let Some((galley, _)) = layout_cache.last() {
                accessible_tabs::input(ctx, id, &projection, &galley);
            }
        }
        layout_cache.set_semantic(
            self.languages.semantic_for(buffer),
            &projection,
            &editor_view.folds,
        );
        let hints = self
            .settings
            .show_inlay_hints
            .then(|| self.languages.inlay.get(buffer))
            .flatten();
        let display_inlays = layout_cache.set_inlays(hints, &projection, &editor_view.folds);
        let row_height = ui.fonts_mut(|f| f.row_height(&typography.id()));
        let line_height = typography.line_height;
        // Like Sublime, the last line can scroll up to the top: the editor is a
        // window's height taller than its text, so clicks there place the cursor.
        let rows = if self.settings.scroll_past_end && !buffer.follow {
            let lines = source_index.lines();
            let visible = (ui.available_height() / line_height.unwrap_or(row_height)) as usize;
            lines + visible.saturating_sub(2)
        } else {
            30
        };
        let map_area = ui.available_rect_before_wrap();
        let mut editor_area = map_area;
        if self.settings.show_minimap && !self.distraction_free && map_area.width() > 300.0 {
            editor_area.max.x -= 76.0;
        }
        let gutter = typography.gutter_width(source_index.lines(), self.settings.line_numbers);
        let text_width = (editor_area.width() - gutter - 2.0).max(0.0);
        layout_cache.rtl_right_edge = if wrap {
            text_width.min(wrap_limit)
        } else {
            text_width
        };
        // Row directions of the latest layout, for drawing right-to-left text.
        let latest_bidi = std::cell::RefCell::new(Arc::default());
        let mut layouter = |ui: &egui::Ui, text: &dyn egui::TextBuffer, wrap_width: f32| {
            let galley = layout_cache.layout(
                ui,
                text.as_str(),
                language,
                typography,
                if wrap {
                    wrap_width.min(wrap_limit)
                } else {
                    f32::INFINITY
                },
                &theme,
            );
            if let Some((_, bidi)) = layout_cache.last() {
                *latest_bidi.borrow_mut() = bidi;
            }
            galley
        };
        let markdown_navigation = focused
            && (buffer.reveal_cursor
                || self
                    .scroll_request
                    .is_some_and(|(view, _)| view == buffer.view.id)
                || ctx.memory(|m| m.has_focus(id))
                    && ctx.input(|input| {
                        input.events.iter().any(|event| {
                            matches!(
                                event,
                                egui::Event::Key { pressed: true, .. }
                                    | egui::Event::Text(_)
                                    | egui::Event::Ime(egui::ImeEvent::Commit(_))
                            )
                        })
                    }));
        let mut scroll = egui::ScrollArea::both()
            .id_salt((
                "page-scroll",
                buffer.page.info.id,
                buffer.page.start,
                pane_id,
            ))
            .auto_shrink([false, false])
            .stick_to_bottom(buffer.follow);
        if !focused || buffer.restore_cursor {
            scroll = scroll
                .vertical_scroll_offset(editor_view.scroll_top as f32)
                .horizontal_scroll_offset(editor_view.scroll_left as f32);
        } else if let Some(top) = self
            .scroll_request
            .take_if(|(view, _)| *view == buffer.view.id)
        {
            // Scrolling alone leaves the cursor where it is, even off screen.
            scroll = scroll.vertical_scroll_offset(top.1 as f32);
        }
        if markdown_split {
            if let Some(top) = self.markdown.scroll.source_offset(buffer.view.id, pane_id) {
                if !markdown_navigation {
                    scroll = scroll.vertical_scroll_offset(top);
                }
            }
        }
        let mut markdown_layout = None;
        let restore = !focused || buffer.restore_cursor;
        let gutter_color = self.theme.muted.color();
        let gutter_background = self.theme.background.color();
        let gutter_text = self.theme.text.color();
        let current_line = source_index
            .line_column(
                &buffer.page.text,
                editor_view.head,
                buffer.view.tab_size.unwrap_or(4) as usize,
            )
            .0
            + 1;
        // Fold arrows: open blocks while the pointer is over the gutter, and
        // folded blocks always.
        let gutter_hovered = ctx
            .pointer_hover_pos()
            .is_some_and(|p| editor_area.contains(p) && p.x < editor_area.left() + gutter + 4.0);
        let fold_heads = if gutter > 0.0 && !buffer.page.info.paged && gutter_hovered {
            self.fold_cache.heads(
                buffer.view.id,
                buffer.page.info.revision,
                buffer.view.tab_size.unwrap_or(4) as usize,
                &buffer.page.text,
            )
        } else {
            Arc::default()
        };
        let folded_heads = if gutter > 0.0 && !editor_view.folds.is_empty() {
            self.fold_cache.folded(
                buffer.view.id,
                buffer.page.info.revision,
                &editor_view.folds,
                &buffer.page.text,
            )
        } else {
            Arc::default()
        };
        let sticky = self.settings.show_sticky_scope
            && !self.distraction_free
            && self.sticky_scopes[pane_id].refresh(buffer);
        let mut sticky_top = None;
        let mut fold_click: Option<(hedit::advanced::Fold, bool)> = None;
        let mut git_hunk_click = None;
        // Move the text out for this frame instead of copying a page of up to
        // 2 MiB; it goes back, possibly edited, right after the editor is drawn.
        let old = std::mem::take(&mut buffer.page.text);
        let mut edited_page = None;
        let mut known_splice = None;
        let scroll_output = ui
            .scope_builder(egui::UiBuilder::new().max_rect(editor_area), |ui| {
                ui.set_clip_rect(ui.clip_rect().intersect(editor_area));
                scroll.show(ui, |ui| {
                    use egui::emath::GuiRounding as _;
                    let content_top = ui.max_rect().top();
                    // TextEdit snaps glyphs to pixels. Match that edge so a fractional
                    // gutter cannot clip the caret at the start of a line.
                    let text_left =
                        (ui.clip_rect().left() + gutter).round_to_pixels(ui.pixels_per_point());
                    let gutter_rect = egui::Rect::from_min_max(
                        ui.clip_rect().min,
                        egui::pos2(text_left, ui.clip_rect().bottom()),
                    );
                    let gutter_painter = ui.painter().clone();
                    ui.horizontal_top(|ui| {
                        if gutter > 0.0 {
                            ui.add_space(gutter);
                        }
                        ui.set_clip_rect(ui.clip_rect().intersect(egui::Rect::from_min_max(
                            egui::pos2(gutter_rect.right(), ui.clip_rect().top()),
                            ui.clip_rect().max,
                        )));
                        let mut editor_text = clipboard_lines::EditorText {
                            text: &mut display,
                            change: None,
                            crlf: buffer.page.info.eol == "CRLF",
                            index: projection.is_identity().then(|| source_index.clone()),
                        };
                        // Keep the hit target live for the first click into another split.
                        // Keep the focused editor selectable while the save holds the document.
                        let mut read_only_text = projection.text.as_str();
                        let text: &mut dyn egui::TextBuffer = if focused && !saving {
                            &mut editor_text
                        } else {
                            &mut read_only_text
                        };
                        let edit = egui::TextEdit::multiline(text)
                            .paint_selection(false)
                            .id(id)
                            .font(FontId::monospace(font_size))
                            .code_editor()
                            .lock_focus(true)
                            .frame(egui::Frame::NONE)
                            .desired_rows(rows)
                            .horizontal_overflow(!wrap)
                            .desired_width(if wrap {
                                ui.available_width()
                            } else {
                                f32::INFINITY
                            })
                            .layouter(&mut layouter)
                            .interactive(editable || saving || !focused);
                        // Asking again resets egui's key filter, and the next
                        // arrow or Tab press would move focus out of the editor.
                        if focused && self.focus_editor && !ctx.memory(|m| m.has_focus(id)) {
                            ctx.memory_mut(|m| m.request_focus(id));
                        }
                        let line_background = ui.painter().add(egui::Shape::Noop);
                        let selection_background = ui.painter().add(egui::Shape::Noop);
                        let caret_color = ui.visuals().text_cursor.stroke.color;
                        let selection_color = ui.visuals().selection.bg_fill;
                        if rtl_text {
                            ui.visuals_mut().text_cursor.stroke.color = egui::Color32::TRANSPARENT;
                        }
                        let mut output = edit.show(ui);
                        ctx.accesskit_node_builder(id, |node| {
                            node.set_label(buffer.view.name.clone())
                        });
                        if !wrap {
                            // Let the last caret clear the clip edge at maximum scroll.
                            ui.add_space(2.0);
                        }
                        let widget_index = editor_text.index;
                        known_splice = editor_text.change.filter(|_| widget_index.is_some());
                        let row_index = self.row_indexes[pane_id].get(&output.galley);
                        let visible_rows =
                            row_index.visible(&output.galley, output.galley_pos, ui.clip_rect());
                        if sticky {
                            let first = output
                                .galley
                                .cursor_from_pos(egui::vec2(
                                    0.0,
                                    ui.clip_rect().top() - output.galley_pos.y,
                                ))
                                .index
                                .0;
                            sticky_top = Some(
                                source_index
                                    .line_column(
                                        &old,
                                        projection.source(first),
                                        usize::from(buffer.view.tab_size.unwrap_or(4)),
                                    )
                                    .0
                                    + 1,
                            );
                        }
                        if markdown_split {
                            markdown_layout = Some((
                                Arc::clone(&output.galley),
                                Arc::clone(&projection),
                                output.galley_pos.y - content_top,
                            ));
                        }

                        let bidi_rows: Arc<bidi_view::BidiRows> = latest_bidi.take();
                        if let Some(inlays) = &display_inlays {
                            inlays.paint(
                                ui,
                                &output,
                                &bidi_rows,
                                visible_rows.clone(),
                                font_size,
                                &theme,
                            );
                        }
                        let completed_drag = editor_interaction::complete_drag(
                            ui,
                            &mut output,
                            &bidi_rows,
                            projection.display(original_selection.anchor),
                        );
                        if bidi_rows.any() {
                            bidi_view::accessibility(ctx, id, &output.galley, &bidi_rows);
                            bidi_view::interact(
                                ui,
                                &mut output,
                                &bidi_rows,
                                selection_background,
                                visible_rows.clone(),
                                bidi_view::Look {
                                    caret: egui::Stroke::new(
                                        self.settings.caret_width,
                                        caret_color,
                                    ),
                                    blink: self.settings.caret_blink,
                                    selection: selection_color,
                                },
                            );
                        }
                        accessible_tabs::publish(ctx, id, &projection, &output.galley);
                        if !bidi_rows.any() && output.response.has_focus() {
                            if let Some(range) = &output.cursor_range {
                                // egui skips the caret for read-only buffers.
                                if saving && ctx.input(|input| input.focused) {
                                    let caret =
                                        egui::text_selection::text_cursor_state::cursor_rect(
                                            &output.galley,
                                            &range.primary,
                                            row_height,
                                        )
                                        .translate(
                                            output.galley_pos.to_vec2()
                                                - egui::vec2(output.galley.rect.left(), 0.0),
                                        );
                                    egui::text_selection::visuals::paint_cursor_end(
                                        ui.painter(),
                                        ui.visuals(),
                                        caret,
                                    );
                                }
                                ui.painter().set(
                                    selection_background,
                                    egui::Shape::Vec(
                                        editor_interaction::selection_rects(
                                            &output.galley,
                                            range,
                                            visible_rows.clone(),
                                        )
                                        .into_iter()
                                        .map(|r| {
                                            egui::Shape::rect_filled(
                                                r.translate(output.galley_pos.to_vec2()),
                                                0.0,
                                                selection_color,
                                            )
                                        })
                                        .collect(),
                                    ),
                                );
                            }
                        }
                        if self.settings.highlight_line {
                            if let Some(range) = &output.cursor_range {
                                let caret = output
                                    .galley
                                    .pos_from_cursor(range.primary)
                                    .translate(output.galley_pos.to_vec2());
                                let rect = egui::Rect::from_min_max(
                                    egui::pos2(ui.clip_rect().left(), caret.top()),
                                    egui::pos2(ui.clip_rect().right(), caret.bottom()),
                                );
                                ui.painter().set(
                                    line_background,
                                    egui::Shape::rect_filled(
                                        rect.intersect(ui.clip_rect()),
                                        0.0,
                                        self.theme.elevated.color().gamma_multiply(0.35),
                                    ),
                                );
                            }
                        }
                        for fold in editor_view.folds.clone() {
                            let display_start = projection.display(fold.start);
                            if projection.source(display_start) != fold.start {
                                continue;
                            }
                            let cursor = egui::text::CCursor::new(display_start);
                            let position = output
                                .galley
                                .pos_from_cursor(cursor)
                                .translate(output.galley_pos.to_vec2());
                            if !position.intersects(ui.clip_rect()) {
                                continue;
                            }
                            let lines = old[hedit::advanced::byte(&old, fold.start)
                                ..hedit::advanced::byte(&old, fold.end)]
                                .bytes()
                                .filter(|c| *c == b'\n')
                                .count()
                                .max(1);
                            let button = egui::Rect::from_min_size(
                                position.left_top(),
                                egui::vec2(140.0, position.height()),
                            );
                            if ui
                                .put(
                                    button,
                                    egui::Button::new(format!("▸ {lines} lines folded")).small(),
                                )
                                .clicked()
                            {
                                editor_view.folds.retain(|f| *f != fold);
                                self.focus_editor = true;
                                self.generation = self.generation.wrapping_add(1);
                            }
                        }
                        if self.settings.draw_indent_guides {
                            for r in visible_rows.clone() {
                                let row = &output.galley.rows[r];
                                if row_index.row(r).first
                                    && output.galley_pos.y + row.rect().bottom()
                                        >= ui.clip_rect().top()
                                    && output.galley_pos.y + row.rect().top()
                                        <= ui.clip_rect().bottom()
                                {
                                    let spaces =
                                        row.glyphs.iter().take_while(|g| g.chr == ' ').count();
                                    for col in
                                        (0..spaces)
                                            .step_by(buffer.view.tab_size.unwrap_or(4).clamp(1, 8)
                                                as usize)
                                    {
                                        let x = output.galley_pos.x + column_width * col as f32;
                                        ui.painter().vline(
                                            x,
                                            (output.galley_pos.y + row.rect().top())
                                                ..=(output.galley_pos.y + row.rect().bottom()),
                                            egui::Stroke::new(
                                                1.0_f32,
                                                self.theme.muted.color().gamma_multiply(0.22),
                                            ),
                                        );
                                    }
                                }
                            }
                        }
                        // egui paints the main selection only while the editor has
                        // focus; keep a found match visible while typing in Find.
                        let primary = hedit::advanced::Selection {
                            anchor: editor_view.anchor,
                            head: editor_view.head,
                        };
                        let unfocused = (!output.response.has_focus()
                            && primary.start() != primary.end())
                        .then_some(primary);
                        // Find matches are filled; other occurrences of a selected
                        // word are outlined.
                        for (ranges, fill, stroke) in [
                            (
                                &find_matches,
                                self.theme.warning.color().gamma_multiply(0.22),
                                egui::Stroke::new(
                                    1.0_f32,
                                    self.theme.warning.color().gamma_multiply(0.7),
                                ),
                            ),
                            (
                                &word_matches,
                                egui::Color32::TRANSPARENT,
                                egui::Stroke::new(
                                    1.0_f32,
                                    self.theme.muted.color().gamma_multiply(0.8),
                                ),
                            ),
                        ] {
                            if let Some(ranges) = ranges {
                                if output.response.changed() {
                                    continue;
                                }
                                find_live::paint_ranges(
                                    ui.painter(),
                                    find_live::View {
                                        galley: &output.galley,
                                        rows: &row_index,
                                        projection: &projection,
                                    },
                                    &bidi_rows,
                                    output.galley_pos,
                                    ui.clip_rect(),
                                    ranges,
                                    (fill, stroke),
                                );
                            }
                        }
                        if self.settings.match_brackets && primary.start() == primary.end() {
                            let pair =
                                hedit::advanced::matching_bracket(&old, primary.head, 100_000);
                            for at in pair.into_iter().flat_map(|(a, b)| [a, b]) {
                                let display = projection.display(at);
                                if projection.source(display) != at {
                                    continue; // Folded away.
                                }
                                let glyph = bidi_view::glyph_rect(&output.galley, display)
                                    .filter(|r| r.width() > 0.0);
                                if let Some(glyph) = glyph {
                                    let glyph = glyph.translate(output.galley_pos.to_vec2());
                                    ui.painter().hline(
                                        glyph.x_range(),
                                        glyph.bottom() - 1.0,
                                        egui::Stroke::new(1.0_f32, self.theme.accent.color()),
                                    );
                                }
                            }
                        }
                        for selection in editor_view.selections.iter().chain(unfocused.iter()) {
                            let start = projection.display(selection.start());
                            let end = projection.display(selection.end());
                            let offset = output.galley_pos.to_vec2();
                            if start == end {
                                let caret =
                                    bidi_view::caret_rect(&output.galley, &bidi_rows, start)
                                        .translate(offset);
                                ui.painter().vline(
                                    caret.left(),
                                    caret.y_range(),
                                    egui::Stroke::new(
                                        self.settings.caret_width,
                                        self.theme.accent.color(),
                                    ),
                                );
                            } else {
                                for rect in bidi_view::range_rects_in_rows(
                                    &output.galley,
                                    &bidi_rows,
                                    start,
                                    end,
                                    visible_rows.clone(),
                                ) {
                                    ui.painter().rect_filled(
                                        rect.translate(offset),
                                        0.0,
                                        self.theme.accent.color().gamma_multiply(0.22),
                                    );
                                }
                            }
                        }
                        for &column in &self.settings.rulers {
                            let x = output.galley_pos.x + column_width * f32::from(column);
                            ui.painter().vline(
                                x,
                                ui.clip_rect().y_range(),
                                egui::Stroke::new(
                                    1.0_f32,
                                    self.theme.muted.color().gamma_multiply(0.25),
                                ),
                            );
                        }
                        if self.settings.draw_white_space {
                            let mut source_chars = row_index::SourceChars::new(&old, &source_index);
                            for r in visible_rows.clone() {
                                let row = &output.galley.rows[r];
                                let row_start = row_index.row(r).start;
                                for (n, glyph) in row.glyphs.iter().enumerate() {
                                    let position = row_start + n;
                                    let source = projection.source(position);
                                    let mut center = output.galley_pos
                                        + glyph.pos.to_vec2()
                                        + egui::vec2(glyph.advance_width / 2.0, -3.0);
                                    if source_chars.get(source) == Some('\t') {
                                        if projection.display(source) == position {
                                            let width = projection.display(source + 1) - position;
                                            center.x += glyph.advance_width
                                                * (width.saturating_sub(1)) as f32
                                                / 2.0;
                                            ui.painter().text(
                                                center,
                                                egui::Align2::CENTER_CENTER,
                                                "→",
                                                FontId::monospace(font_size - 2.0),
                                                self.theme.muted.color(),
                                            );
                                        }
                                    } else if glyph.chr == ' ' {
                                        ui.painter().circle_filled(
                                            center,
                                            0.8,
                                            self.theme.muted.color().gamma_multiply(0.65),
                                        );
                                    }
                                }
                            }
                        }
                        if let Some(blame) =
                            blame_rows.as_ref().filter(|_| !output.response.changed())
                        {
                            for r in visible_rows.clone() {
                                let line = row_index.row(r).line;
                                if projection.source_lines.get(line) == Some(&current_line)
                                    && (r + 1 == output.galley.rows.len()
                                        || row_index.row(r + 1).line != line)
                                {
                                    let row = &output.galley.rows[r];
                                    let position = output.galley_pos
                                        + egui::vec2(
                                            row.rect().right() + 16.0,
                                            row.rect().center().y,
                                        );
                                    blame.paint(ui, current_line, position, theme.muted.color());
                                    break;
                                }
                            }
                        }
                        if gutter > 0.0 {
                            gutter_painter.rect_filled(gutter_rect, 0.0, gutter_background);
                            // The text's row is clipped to the text, which would
                            // make the gutter's markers and arrows unreachable by the pointer.
                            let mut gutter_ui =
                                ui.new_child(egui::UiBuilder::new().max_rect(gutter_rect));
                            gutter_ui.set_clip_rect(gutter_rect);
                            for r in visible_rows.clone() {
                                let row = &output.galley.rows[r];
                                let display_line = row_index.row(r).line;
                                if row_index.row(r).first {
                                    let position = egui::pos2(
                                        gutter_rect.right() - 12.0,
                                        output.galley_pos.y + row.rect().center().y,
                                    );
                                    if gutter_rect
                                        .contains(egui::pos2(gutter_rect.center().x, position.y))
                                    {
                                        let source_line = *projection
                                            .source_lines
                                            .get(display_line)
                                            .unwrap_or(&1);
                                        if self
                                            .quality
                                            .git_lines
                                            .get(&buffer.view.id)
                                            .is_some_and(|lines| lines.contains(&source_line))
                                        {
                                            let mark = egui::Rect::from_min_size(
                                                egui::pos2(
                                                    gutter_rect.left() + 2.0,
                                                    position.y - row.rect().height() / 2.0,
                                                ),
                                                egui::vec2(5.0, row.rect().height()),
                                            );
                                            gutter_painter.rect_filled(
                                                mark,
                                                0.0,
                                                self.theme.warning.color(),
                                            );
                                            if let Some(diff) =
                                                self.quality.git_cache.get(&buffer.view.id)
                                            {
                                                let sense = if git_markers_fresh {
                                                    egui::Sense::click()
                                                } else {
                                                    egui::Sense::hover()
                                                };
                                                let marker = gutter_ui
                                                    .interact(
                                                        mark.expand2(egui::vec2(3.0, 0.0)),
                                                        gutter_ui.scope_id().with((
                                                            "git-hunk",
                                                            buffer.view.id,
                                                            source_line,
                                                        )),
                                                        sense,
                                                    )
                                                    .on_hover_ui(|ui| {
                                                        ui.set_max_width(620.0);
                                                        if git_markers_fresh {
                                                            ui.strong("Click to inspect changes");
                                                        }
                                                        let hunk = hedit::intelligence::hunk_at(
                                                            diff,
                                                            source_line,
                                                        );
                                                        ui.label(RichText::new(hunk).monospace());
                                                    });
                                                if git_markers_fresh && marker.hovered() {
                                                    ctx.set_cursor_icon(
                                                        egui::CursorIcon::PointingHand,
                                                    );
                                                }
                                                if marker.clicked() {
                                                    git_hunk_click =
                                                        Some((source_line, mark.right_bottom()));
                                                }
                                            }
                                        }
                                        let folded = folded_heads
                                            .iter()
                                            .find(|(line, _)| *line == source_line);
                                        let open = (gutter_hovered && folded.is_none())
                                            .then(|| {
                                                fold_heads
                                                    .iter()
                                                    .find(|(line, _)| *line == source_line)
                                            })
                                            .flatten();
                                        if let Some(&(_, fold)) = folded.or(open) {
                                            let center =
                                                egui::pos2(gutter_rect.right() - 6.0, position.y);
                                            let target = egui::Rect::from_center_size(
                                                center,
                                                egui::vec2(12.0, row.rect().height()),
                                            );
                                            let response = gutter_ui
                                                .interact(
                                                    target,
                                                    gutter_ui.scope_id().with((
                                                        "fold-arrow",
                                                        buffer.view.id,
                                                        source_line,
                                                    )),
                                                    egui::Sense::click(),
                                                )
                                                .on_hover_text(if folded.is_some() {
                                                    "Unfold"
                                                } else {
                                                    "Fold"
                                                });
                                            fold_gutter::arrow(
                                                &gutter_painter,
                                                center,
                                                folded.is_some(),
                                                if response.hovered() {
                                                    gutter_text
                                                } else {
                                                    gutter_color
                                                },
                                            );
                                            if response.clicked() {
                                                fold_click = Some((fold, folded.is_some()));
                                            }
                                        }
                                        gutter_painter.text(
                                            position,
                                            egui::Align2::RIGHT_CENTER,
                                            projection
                                                .source_lines
                                                .get(display_line)
                                                .unwrap_or(&1)
                                                .to_string(),
                                            typography.gutter_font(),
                                            if projection.source_lines.get(display_line)
                                                == Some(&current_line)
                                            {
                                                gutter_text
                                            } else {
                                                gutter_color
                                            },
                                        );
                                    }
                                }
                            }
                        }
                        if focused && self.focus_editor {
                            if !output.response.has_focus() {
                                output.response.request_focus();
                            }
                            self.focus_editor = false;
                        }
                        // A pointer resting on a name shows its definitions.
                        let rested = ctx.input(|i| i.pointer.time_since_last_movement());
                        if output.response.hovered()
                            && self.settings.show_definitions
                            && rested <= 0.6
                        {
                            ctx.request_repaint_after(Duration::from_secs_f32(0.61 - rested));
                        }
                        if output.response.hovered()
                            && self.settings.show_definitions
                            && ctx.input(|i| {
                                !i.pointer.any_down() && i.pointer.time_since_last_movement() > 0.6
                            })
                        {
                            if let Some(at) = ctx.pointer_hover_pos() {
                                let relative = at - output.galley_pos;
                                let index = bidi_view::hit(&output.galley, &bidi_rows, relative)
                                    .unwrap_or_else(|| {
                                        output.galley.cursor_from_pos(relative).index.0
                                    });
                                // Only over the text itself, not the space after a line.
                                let caret =
                                    bidi_view::caret_rect(&output.galley, &bidi_rows, index);
                                let close = (caret.center().x - relative.x).abs() < font_size;
                                let source = projection.source(index);
                                // The text is in `old` while the editor is drawn.
                                let word = hedit::advanced::word(&old, source);
                                if close && word.start() < word.end() {
                                    self.hover_target =
                                        Some((buffer.view.id, (word.start(), word.end()), at));
                                }
                            }
                        }
                        if output.response.has_focus() {
                            self.caret_screen = output.cursor_range.and_then(|range| {
                                let rect = bidi_view::caret_rect(
                                    &output.galley,
                                    &bidi_rows,
                                    range.primary.index.0,
                                )
                                .translate(output.galley_pos.to_vec2());
                                ui.clip_rect().contains(rect.center()).then_some(rect)
                            });
                            if let Some(preedit) = &self.editor_preedit {
                                preedit.paint(ui, id, self.caret_screen, typography.id(), &theme);
                            }
                        }
                        if focused && restore && buffer.reveal_cursor {
                            // TextEdit only returns a cursor range when focused.
                            // Find keeps focus in its field, so reveal the stored
                            // selection head in display coordinates instead.
                            let head = output.cursor_range.map_or_else(
                                || projection.display(editor_view.head),
                                |range| range.primary.index.0,
                            );
                            let rect = bidi_view::caret_rect(&output.galley, &bidi_rows, head)
                                .translate(output.galley_pos.to_vec2());
                            ui.scroll_to_rect(rect, Some(egui::Align::Center));
                        }
                        if let Some(range) = output.cursor_range {
                            let previous = (editor_view.anchor, editor_view.head);
                            let selection = hedit::advanced::Selection {
                                anchor: range.secondary.index.0,
                                head: range.primary.index.0,
                            };
                            if focused && output.response.changed() {
                                let edited_index = widget_index.filter(|_| {
                                    known_splice.is_some() && editor_view.folds.is_empty()
                                });
                                let edited = if let Some(index) = &edited_index {
                                    hedit::advanced::Batch {
                                        text: std::mem::take(&mut display).into_owned(),
                                        selections: vec![hedit::advanced::Selection {
                                            anchor: selection.anchor.min(index.chars),
                                            head: selection.head.min(index.chars),
                                        }],
                                    }
                                } else {
                                    projection.edited(&old, &display, selection)
                                };
                                let touched = if editor_view.folds.is_empty() {
                                    false
                                } else {
                                    let (a, b, _) =
                                        hedit::workspace::splice(&projection.text, &display);
                                    projection.touches_fold(
                                        projection.text[..a].chars().count(),
                                        projection.text[..b].chars().count(),
                                    )
                                };
                                if !(original_selection.anchor == original_selection.head
                                    && touched)
                                {
                                    edited_page = Some((edited.text, edited_index));
                                }
                                let selected = edited.selections[0];
                                editor_view.anchor = selected.anchor;
                                editor_view.head = selected.head;
                                editor_view.folds.clear();
                                self.generation = self.generation.wrapping_add(1);
                            } else {
                                editor_view.anchor = projection.source(selection.anchor);
                                editor_view.head = projection.source(selection.head);
                            }
                            if completed_drag
                                || output.response.clicked()
                                || output.response.dragged()
                            {
                                let modifiers = ctx.input(|i| i.modifiers);
                                if modifiers.alt && !buffer.page.info.paged {
                                    let head = editor_view.head;
                                    if modifiers.shift {
                                        let mut ranges = hedit::advanced::rectangle(
                                            edited_page
                                                .as_ref()
                                                .map_or(old.as_str(), |(text, _)| text.as_str()),
                                            self.rectangle_start
                                                .filter(|(pane, _)| *pane == pane_id)
                                                .map_or(
                                                    original_selection.anchor,
                                                    |(_, anchor)| anchor,
                                                ),
                                            head,
                                            buffer.view.tab_size.unwrap_or(4) as usize,
                                        );
                                        if let Some(primary) = ranges.pop() {
                                            editor_view.anchor = primary.anchor;
                                            editor_view.head = primary.head;
                                        }
                                        editor_view.selections = ranges;
                                    } else if output.response.clicked()
                                        && editor_view.selections.len()
                                            < hedit::advanced::MAX_SELECTIONS - 1
                                    {
                                        editor_view.selections.push(original_selection);
                                    }
                                } else {
                                    editor_view.selections.clear();
                                }
                                if let Some(at) = output.response.interact_pointer_pos() {
                                    let cursor =
                                        output.galley.cursor_from_pos(at - output.galley_pos);
                                    let source = projection.source(cursor.index.0);
                                    editor_view
                                        .folds
                                        .retain(|f| !(f.start <= source && source <= f.end));
                                }
                            }
                            if previous != (editor_view.anchor, editor_view.head) {
                                self.generation = self.generation.wrapping_add(1);
                            }
                        }
                        // Misspelled words on screen get a red underline.
                        if !misspelled.is_empty() {
                            let clip = ui.clip_rect();
                            let top = output
                                .galley
                                .cursor_from_pos(egui::vec2(0.0, clip.top() - output.galley_pos.y))
                                .index
                                .0;
                            let bottom = output
                                .galley
                                .cursor_from_pos(egui::vec2(
                                    f32::MAX,
                                    clip.bottom() - output.galley_pos.y,
                                ))
                                .index
                                .0;
                            let painter = ui.painter();
                            let stroke = egui::Stroke::new(1.2_f32, self.theme.error.color());
                            for range in &misspelled {
                                let (a, b) = (
                                    projection.display(range.start),
                                    projection.display(range.end),
                                );
                                if b < top || a > bottom || a >= b {
                                    continue;
                                }
                                let offset = output.galley_pos.to_vec2();
                                let start = bidi_view::caret_rect(&output.galley, &bidi_rows, a)
                                    .translate(offset);
                                let end = bidi_view::caret_rect(&output.galley, &bidi_rows, b)
                                    .translate(offset);
                                if (start.center().y - end.center().y).abs() > 1.0 {
                                    continue;
                                }
                                let y = start.bottom() - 1.0;
                                let (left, right) =
                                    (start.left().min(end.left()), start.left().max(end.left()));
                                // A gentle wave, as other editors draw it.
                                let mut points = vec![];
                                let mut x = left;
                                let mut up = false;
                                while x < right {
                                    points.push(egui::pos2(x, if up { y - 1.5 } else { y }));
                                    x += 2.0;
                                    up = !up;
                                }
                                points.push(egui::pos2(right, y));
                                painter.add(egui::Shape::line(points, stroke));
                            }
                        }
                        for (number, decoration) in self
                            .plugin_services
                            .decorations(buffer.page.info.id, buffer.page.info.revision)
                            .enumerate()
                        {
                            let a = projection.display(decoration.start);
                            let b = projection.display(decoration.finish);
                            let start = bidi_view::caret_rect(&output.galley, &bidi_rows, a)
                                .translate(output.galley_pos.to_vec2());
                            if !ui.clip_rect().intersects(start) {
                                continue;
                            }
                            let end = bidi_view::caret_rect(&output.galley, &bidi_rows, b)
                                .translate(output.galley_pos.to_vec2());
                            let color = match decoration.severity {
                                Some(crate::plugin_runtime::service::Severity::Error) => {
                                    theme.error.color()
                                }
                                Some(crate::plugin_runtime::service::Severity::Warning) => {
                                    theme.warning.color()
                                }
                                _ => theme.accent.color(),
                            };
                            let right = if (start.center().y - end.center().y).abs() < 1.0 {
                                start.left().max(end.left()).max(start.left() + 4.0)
                            } else {
                                start.left() + 12.0
                            };
                            let underline = egui::Rect::from_min_max(
                                egui::pos2(start.left().min(end.left()), start.bottom() - 2.0),
                                egui::pos2(right, start.bottom()),
                            );
                            ui.painter().hline(
                                underline.x_range(),
                                underline.bottom(),
                                egui::Stroke::new(1.2_f32, color),
                            );
                            ui.interact(
                                underline.expand(3.0),
                                id.with(("plugin-decoration", number)),
                                egui::Sense::hover(),
                            )
                            .on_hover_text(&decoration.text);
                            if gutter > 0.0 {
                                gutter_painter.circle_filled(
                                    egui::pos2(gutter_rect.left() + 4.0, start.center().y),
                                    2.5,
                                    color,
                                );
                            }
                            if decoration.severity.is_none() {
                                let cursor = output
                                    .galley
                                    .cursor_from_pos(start.center() - output.galley_pos);
                                let row = output.galley.layout_from_cursor(cursor).row;
                                if let Some(row) = output.galley.rows.get(row) {
                                    let position = egui::pos2(
                                        output.galley_pos.x + row.rect().right() + 12.0,
                                        start.top(),
                                    );
                                    if position.x < ui.clip_rect().right() {
                                        let galley = ui.painter().layout(
                                            decoration.text.chars().take(160).collect(),
                                            FontId::monospace((font_size - 2.0).max(8.0)),
                                            theme.muted.color(),
                                            (ui.clip_rect().right() - position.x).min(320.0),
                                        );
                                        ui.painter().galley(position, galley, theme.muted.color());
                                    }
                                }
                            }
                        }
                        // Right-clicking outside the selection moves the cursor there.
                        if output.response.secondary_clicked() {
                            if let Some(at) = output.response.interact_pointer_pos() {
                                let relative = at - output.galley_pos;
                                let index = bidi_view::hit(&output.galley, &bidi_rows, relative)
                                    .unwrap_or_else(|| {
                                        output.galley.cursor_from_pos(relative).index.0
                                    });
                                let source = projection.source(index);
                                word_menu_at = Some(source);
                                // Until the word is looked up, show no stale entries.
                                self.spell.menu = None;
                                let (a, b) = (
                                    editor_view.anchor.min(editor_view.head),
                                    editor_view.anchor.max(editor_view.head),
                                );
                                if a == b || source < a || source > b {
                                    editor_view.anchor = source;
                                    editor_view.head = source;
                                    editor_view.selections.clear();
                                    buffer.restore_cursor = true;
                                }
                            }
                        }
                        output.response.context_menu(|ui| {
                            if let Some(menu) = &self.spell.menu {
                                if menu.suggestions.is_empty() {
                                    ui.weak("No suggestions");
                                }
                                for word in &menu.suggestions {
                                    if ui.button(RichText::new(word).strong()).clicked() {
                                        spell_choice =
                                            Some(spell_check::SpellAction::Replace(word.clone()));
                                        ui.close();
                                    }
                                }
                                if ui
                                    .button(format!("Add “{}” to dictionary", menu.word))
                                    .clicked()
                                {
                                    spell_choice = Some(spell_check::SpellAction::Add);
                                    ui.close();
                                }
                                if ui.button(format!("Ignore “{}”", menu.word)).clicked() {
                                    spell_choice = Some(spell_check::SpellAction::Ignore);
                                    ui.close();
                                }
                                ui.separator();
                            }
                            for (n, group) in context_menu.iter().enumerate() {
                                if n > 0 {
                                    ui.separator();
                                }
                                for (command, label, shortcut, enabled) in group {
                                    let button =
                                        egui::Button::new(*label).shortcut_text(shortcut.as_str());
                                    if ui.add_enabled(*enabled, button).clicked() {
                                        context_command = Some(*command);
                                        ui.close();
                                    }
                                }
                            }
                            if let Some(label) = blame_menu {
                                ui.separator();
                                if ui.button(label).clicked() {
                                    toggle_blame = true;
                                    ui.close();
                                }
                            }
                        });
                        // Backend history is authoritative across pages. Do not retain a
                        // second, potentially large TextEdit undo history.
                        output.state.clear_undoer();
                        output.state.store(ctx, id);
                        edited_page.as_ref().is_some_and(|(text, _)| *text != old)
                    })
                    .inner
                })
            })
            .inner;
        // Keep the previous text only when it changed; history needs it.
        let previous = match edited_page {
            Some((text, index)) if text != old => {
                buffer.page.text = text;
                Some((old, index))
            }
            _ => {
                buffer.page.text = old;
                None
            }
        };
        if let Some((fold, folded)) = fold_click.filter(|_| previous.is_none()) {
            if folded {
                editor_view.folds.retain(|f| *f != fold);
            } else {
                editor_view.folds.push(fold);
                // A cursor inside would unfold it again; keep it at the header.
                if fold.start < editor_view.head && editor_view.head < fold.end {
                    editor_view.anchor = fold.start;
                    editor_view.head = fold.start;
                }
                editor_view.selections.clear();
            }
            buffer.restore_cursor = true;
            self.generation = self.generation.wrapping_add(1);
        }
        let mut minimap_target = None;
        if self.settings.show_minimap && !self.distraction_free && map_area.width() > 300.0 {
            let map = egui::Rect::from_min_max(
                egui::pos2(map_area.right() - 68.0, map_area.top()),
                map_area.max,
            );
            ui.painter().rect_filled(map, 0.0, self.theme.panel.color());
            let samples = self.minimaps[pane_id].get(&projection, map.height());
            for (n, sample) in samples.iter().enumerate() {
                let y = map.top() + n as f32 * (map.height() / samples.len() as f32).min(2.0);
                ui.painter().hline(
                    (map.left() + sample.leading as f32 * 0.45)
                        ..=(map.left() + sample.width as f32 * 0.45),
                    y,
                    egui::Stroke::new(0.7_f32, self.theme.muted.color().gamma_multiply(0.5)),
                );
            }
            let content = scroll_output.content_size.y.max(map.height());
            let start = (scroll_output.state.clamped_offset().y / content).clamp(0.0, 1.0);
            let fraction = (map.height() / content).min(1.0);
            let viewport = egui::Rect::from_min_size(
                egui::pos2(map.left(), map.top() + start * map.height()),
                egui::vec2(map.width(), (fraction * map.height()).max(8.0)),
            );
            ui.painter().rect_filled(
                viewport.intersect(map),
                0.0,
                self.theme.accent.color().gamma_multiply(0.12),
            );
            let response = ui.interact(
                map,
                egui::Id::unique(("minimap", pane_id)),
                egui::Sense::click_and_drag(),
            );
            if let Some(pos) = response.interact_pointer_pos() {
                minimap_target = Some(
                    (((pos.y - map.top()) / map.height()) * content - map.height() / 2.0).max(0.0)
                        as f64,
                );
            }
            if buffer.page.info.paged {
                ui.painter().text(
                    map.left_top(),
                    egui::Align2::LEFT_TOP,
                    "PAGE",
                    FontId::monospace(9.0),
                    self.theme.muted.color(),
                );
            }
        }
        let prior_scroll_top = editor_view.scroll_top;
        if editor_view.scroll_top != scroll_output.state.clamped_offset().y as f64
            || editor_view.scroll_left != scroll_output.state.clamped_offset().x as f64
        {
            editor_view.scroll_top = scroll_output.state.clamped_offset().y as f64;
            editor_view.scroll_left = scroll_output.state.clamped_offset().x as f64;
            self.generation = self.generation.wrapping_add(1);
        }
        if let Some(target) = minimap_target {
            editor_view.scroll_top = target;
        }
        if focused {
            editor_view.apply_source(buffer);
            buffer.restore_cursor = minimap_target.is_some();
            buffer.reveal_cursor = false;
            if let Some((old, edited_index)) = previous {
                let b = &mut self.workspace.open[index];
                let mut cursors = b.view.selections.clone();
                cursors.push(original_selection);
                b.pending_selection = Some(cursors);
                match self.workspace.commit_page_edit(index, old, known_splice) {
                    Ok(None) => {
                        if let Some(edited_index) = edited_index {
                            self.projections[pane_id].commit_source_index(
                                &self.workspace.open[index].page.text,
                                edited_index,
                            );
                        }
                        self.changed();
                    }
                    Ok(Some(warning)) => {
                        self.changed();
                        self.focus_editor = true;
                        self.error = Some(warning);
                    }
                    Err(error) => {
                        self.error = Some(error);
                        return;
                    }
                }
            } else if editable && self.active().page.info.paged {
                self.page_turn_input(ui, &scroll_output, prior_scroll_top, original_selection);
            }
        } else {
            self.panes.save_background_cursor(pane_id, editor_view);
        }
        if let Some((galley, projection, inset)) = markdown_layout {
            self.markdown.scroll.source(
                active_view,
                pane_id,
                markdown_scroll::Source {
                    viewport: markdown_scroll::Viewport::new(&scroll_output, editor_area),
                    galley,
                    projection,
                    inset,
                    revision: self.workspace.open[index].page.info.revision,
                    navigation: markdown_navigation,
                },
            );
        }
        if !focused {
            return;
        }
        if let Some(line) = sticky_top.and_then(|top| {
            self.sticky_scopes[pane_id].show(
                ui,
                editor_area.intersect(scroll_output.inner_rect),
                top,
                &theme,
            )
        }) {
            self.jump_to_line(ctx, line, None);
        }
        if let Some(at) = word_menu_at {
            if self.settings.spell_check {
                self.word_menu_at(active_view, at);
            }
        }
        if let Some(action) = spell_choice {
            self.focus_editor = true;
            self.spell_action(action);
        }
        if let Some(command) = context_command {
            self.focus_editor = true;
            self.execute(ui.ctx(), command);
        }
        if toggle_blame {
            self.focus_editor = true;
            self.toggle_editor_blame(ctx);
        }
        if let Some((line, position)) = git_hunk_click {
            self.open_editor_mini_diff(pane_id, line, position);
        }
        self.editor_mini_diff(ctx, pane_id);
    }
    fn gpu(&mut self, root: &mut egui::Ui) {
        let context = root.ctx().clone();
        let ctx = &context;
        let theme = self.theme.clone();
        if !hedit::debugger::LOCAL_TOOLS_SUPPORTED || !self.gpu_open {
            return;
        }
        egui::Panel::bottom("gpu").resizable(true).default_size(285.0).min_size(160.0).show(root, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("CUDA / GPU").strong().color(theme.accent.color()));
                ui.label(RichText::new("NVIDIA tools · Linux").small().color(theme.muted.color()));
                if let Some(debug) = &self.debug { ui.label(format!("{:?}", debug.state)); }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if controls::close_button(ui, "Hide CUDA panel").clicked() { self.gpu_open = false; }
                });
            });
            egui::ScrollArea::vertical().id_salt("cuda-panel-content").show(ui, |ui| {
                let live = self.debug.as_ref().is_some_and(|d| d.state != State::Exited);
                ui.add_enabled_ui(!live, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Executable");
                        ui.add(egui::TextEdit::singleline(&mut self.debug_program).desired_width(280.0).hint_text("/path/to/cuda-program")).accessible_name("Executable");
                        if controls::secondary_button(ui, "Browse…", !self.jobs.is_running()).clicked() {
                            // Native dialogs block; run it off the UI thread like the others.
                            self.job(ctx, || Ok(rfd::FileDialog::new().pick_file().map_or(Action::Nothing, Action::DebugProgram)));
                        }
                        ui.label("Args (JSON)");
                        ui.add(egui::TextEdit::singleline(&mut self.debug_args).desired_width(180.0).hint_text("[\"arg one\", \"arg2\"]")).accessible_name("Args (JSON)");
                    });
                    ui.horizontal_wrapped(|ui| {
                        if controls::secondary_button(ui, "Tool settings…", true).clicked() {
                            self.open_preferences(PreferencesPage::Tools);
                        }
                        let can_start = !self.jobs.is_running() && !self.closing;
                        if controls::primary_button(ui, &theme, "Start CUDA-GDB", can_start).clicked() {
                            let debugger = self.settings.cuda_gdb_path.clone();
                            let program = PathBuf::from(&self.debug_program);
                            let args = self.debug_args.clone();
                            self.job(ctx, move || {
                                let args = serde_json::from_str::<Vec<String>>(&args)
                                    .map_err(|e| format!("Arguments must be a JSON array of strings: {e}"))?;
                                DebugSession::launch(&debugger, &program, &args, None).map(Action::DebugStarted)
                            });
                        }
                        egui::ComboBox::from_id_salt("sanitizer").selected_text(&self.sanitizer).show_ui(ui, |ui| {
                            for tool in ["memcheck", "racecheck", "initcheck", "synccheck"] { ui.selectable_value(&mut self.sanitizer, tool.into(), tool); }
                        });
                        if controls::secondary_button(ui, "Run sanitizer", can_start).clicked() {
                            let program = PathBuf::from(&self.debug_program);
                            let args = self.debug_args.clone();
                            let tool = self.sanitizer.clone();
                            self.job(ctx, move || {
                                let args = serde_json::from_str::<Vec<String>>(&args)
                                    .map_err(|e| format!("Arguments must be a JSON array of strings: {e}"))?;
                                DebugSession::sanitizer(&program, &args, &tool).map(Action::DebugStarted)
                            });
                        }
                        if controls::secondary_button(ui, "GPU info", can_start).clicked() {
                            self.job(ctx, || DebugSession::gpu_info().map(Action::DebugStarted));
                        }
                    });
                });
                if let Some(debug) = &mut self.debug {
                    let mi = debug.accepts_commands();
                    ui.horizontal_wrapped(|ui| {
                        for (label, command) in [("Run", "-exec-run"), ("Continue", "-exec-continue"), ("Pause", "-exec-interrupt --all"),
                            ("Step", "-exec-step"), ("Next", "-exec-next"), ("Finish", "-exec-finish"), ("Stack", "-stack-list-frames"), ("Locals", "-stack-list-variables --all-values")] {
                            if controls::compact_button_enabled(ui, label, mi).clicked() { if let Err(e) = debug.send(command) { self.error = Some(e); } }
                        }
                        if controls::destructive_button(ui, &theme, "Stop", live).clicked() { debug.stop(); }
                        if controls::compact_button(ui, "Clear output").clicked() { debug.transcript.clear(); }
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut self.breakpoint).desired_width(180.0).hint_text("kernel_name or file.cu:42")).accessible_name("Breakpoint");
                        if controls::secondary_button(ui, "Add breakpoint", mi).clicked() { if let Err(e) = debug.breakpoint(&self.breakpoint) { self.error = Some(e); } }
                        for (label, command) in [("Devices", "info cuda devices"), ("Kernels", "info cuda kernels"), ("Threads", "info cuda threads"), ("Warps", "info cuda warps")] {
                            if controls::compact_button_enabled(ui, label, mi).clicked() { if let Err(e) = debug.console(command) { self.error = Some(e); } }
                        }
                    });
                    ui.horizontal_wrapped(|ui| {
                        let response = ui.add_enabled(mi, egui::TextEdit::singleline(&mut self.console).desired_width(ui.available_width().min(420.0)).hint_text("GDB command: cuda kernel 0, print value, break ...")).accessible_name("GDB command");
                        let enter = response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                        if controls::secondary_button(ui, "Send", mi).clicked() || mi && enter {
                            match debug.console(&self.console) {
                                Ok(()) => self.console.clear(),
                                Err(error) => self.error = Some(error),
                            }
                            response.request_focus();
                        }
                    });
                    egui::ScrollArea::vertical().id_salt("debug-output").max_height(ui.available_height().max(120.0)).stick_to_bottom(true).show(ui, |ui| {
                        ui.add(egui::Label::new(RichText::new(&debug.transcript).monospace().size(12.0)).selectable(true));
                    });
                } else {
                    ui.label(RichText::new("Build with nvcc -g -G, then select the executable. Start loads symbols; Run launches it. CUDA Toolkit tools are optional.").small().color(theme.muted.color()));
                }
            });
        });
    }
    fn open_appearance(&mut self) {
        self.open_preferences(PreferencesPage::Appearance);
    }
    fn import_theme(&mut self, ctx: &egui::Context) {
        self.job(ctx, || {
            let Some(path) = rfd::FileDialog::new()
                .set_title("Import a theme")
                .add_filter("Themes", &["json", "tmTheme"])
                .add_filter("hedit theme", &["json"])
                .add_filter("TextMate or Sublime color scheme", &["tmTheme"])
                .pick_file()
            else {
                return Ok(Action::Nothing);
            };
            Theme::load_import(&path).map(Action::ThemeImported)
        });
    }
    fn export_theme(&mut self, ctx: &egui::Context) {
        if let Err(error) = self.theme.validate() {
            self.error = Some(error);
            return;
        }
        let theme = self.theme.clone();
        self.job(ctx, move || {
            let Some(path) = rfd::FileDialog::new()
                .set_title("Export hedit theme")
                .add_filter("hedit theme", &["json"])
                .set_file_name("my-hedit-theme.json")
                .save_file()
            else {
                return Ok(Action::Nothing);
            };
            theme.export(&path)?;
            Ok(Action::Notice(format!(
                "Theme exported to {}",
                path.display()
            )))
        });
    }
    fn open_unsaved_file_name(&mut self) {
        if self.active().page.info.path.is_some() {
            self.error = Some(
                "Only unsaved files can be named. Use Save As to save a copy of a saved file."
                    .into(),
            );
            return;
        }
        self.rename_target = Some(self.active().page.info.id);
        self.unsaved_file_name = self.active().view.custom_name.clone().unwrap_or_default();
        self.unsaved_file_name_focus = true;
    }
    fn toggle_bookmark(&mut self) {
        let result = self.workspace.toggle_bookmark(self.workspace.active);
        match result {
            Ok(added) => {
                self.notice = if added {
                    "Bookmark added."
                } else {
                    "Bookmark removed."
                }
                .into();
                self.changed();
            }
            Err(error) => self.error = Some(error),
        }
    }
    fn adjacent_bookmark(&mut self, ctx: &egui::Context, forward: bool) {
        if let Some(offset) = self
            .workspace
            .adjacent_bookmark(self.workspace.active, forward)
        {
            self.go_to_offset(ctx, offset);
        } else {
            self.notice = "No bookmarks in this file.".into();
        }
    }
    fn go_to_offset(&mut self, ctx: &egui::Context, offset: u64) {
        if !self.quality.replaying {
            self.navigation_mark();
        }
        let id = self.active().page.info.id;
        let editor = Arc::clone(&self.workspace.editor);
        self.job(ctx, move || {
            let shared = editor.get(id)?;
            let mut document = shared.lock().map_err(|e| e.to_string())?;
            let offset = offset.min(document.info().size);
            let page = document.page(offset.saturating_sub(4096))?;
            let mut local = offset
                .saturating_sub(page.start)
                .min(page.text.len() as u64) as usize;
            while !page.text.is_char_boundary(local) {
                local -= 1;
            }
            let cursor = page.text[..local].chars().count();
            Ok(Action::Page(id, page, Some((cursor, cursor))))
        });
    }
    fn buffer_tools(&mut self, ctx: &egui::Context) {
        if let Some(id) = self.rename_target {
            let mut open = true;
            let mut apply = false;
            let mut cancel = false;
            egui::Window::new("Name unsaved file")
                .id(egui::Id::unique("unsaved-file-name"))
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .default_width(360.0)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.label(
                        "Choose a tab name for this unsaved file. This does not save it to disk.",
                    );
                    let response =
                        bidi_view::prose_field(ui, &mut self.unsaved_file_name, |edit| {
                            edit.char_limit(80)
                                .desired_width(f32::INFINITY)
                                .hint_text("Investigation notes")
                        });
                    if self.unsaved_file_name_focus {
                        response.request_focus();
                        self.unsaved_file_name_focus = false;
                    }
                    let enter = response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    ui.label(
                        RichText::new("Leave blank to use the first nonempty line again.")
                            .small()
                            .color(self.theme.muted.color()),
                    );
                    match controls::dialog_buttons(
                        ui,
                        &self.theme,
                        "Apply",
                        !self.jobs.is_running() && !self.closing,
                        enter,
                    ) {
                        controls::Choice::Confirm => apply = true,
                        controls::Choice::Cancel => cancel = true,
                        controls::Choice::None => {}
                    }
                });
            open &= !cancel;
            if apply && !self.jobs.is_running() && !self.closing {
                if let Some(index) = self
                    .workspace
                    .open
                    .iter()
                    .position(|b| b.page.info.id == id)
                {
                    let result = self
                        .workspace
                        .name_scratchpad(index, &self.unsaved_file_name);
                    if result.is_ok() {
                        self.rename_target = None;
                    }
                    self.report(result);
                } else {
                    self.rename_target = None;
                }
            }
            if !open {
                self.rename_target = None;
                self.focus_editor = true;
            }
        }
        if self.shelf_open {
            let mut open = true;
            let mut restore = None;
            let shown = egui::Window::new("Closed files")
                .open(&mut open)
                .default_width(480.0)
                .collapsible(false)
                .show(ctx, |ui| {
                    let count = self.workspace.closed.len() + self.workspace.recently_closed.len();
                    if self.workspace.remote.is_none() {
                        ui.label(
                            "Reopen the current file from disk. Only the last 10 paths are kept.",
                        );
                    } else {
                        ui.label("Closed SSH files keep their text, names, and bookmarks.");
                    }
                    let filter = bidi_view::prose_field(ui, &mut self.shelf_query, |edit| {
                        edit.desired_width(f32::INFINITY)
                            .hint_text("Filter closed files…")
                    })
                    .accessible_name("Filter closed files");
                    // Type to filter as soon as the window appears.
                    if !ctx.memory(|m| m.areas().visible_last_frame(&ui.layer_id())) {
                        filter.request_focus();
                    }
                    if count == 0 {
                        ui.label("No recently closed files.");
                    }
                    let filter = self.shelf_query.to_lowercase();
                    let mut matches = 0;
                    egui::ScrollArea::vertical()
                        .max_height(320.0)
                        .show(ui, |ui| {
                            for (index, path) in
                                self.workspace.recently_closed.iter().enumerate().rev()
                            {
                                let label = path.to_string_lossy();
                                if !label.to_lowercase().contains(&filter) {
                                    continue;
                                }
                                matches += 1;
                                ui.horizontal(|ui| {
                                    if controls::secondary_button(
                                        ui,
                                        "Reopen",
                                        !self.jobs.is_running() && !self.closing,
                                    )
                                    .clicked()
                                    {
                                        restore = Some(self.workspace.closed.len() + index);
                                    }
                                    ui.add(egui::Label::new(label.as_ref()).truncate())
                                        .on_hover_text(label.as_ref());
                                });
                            }
                            for (index, view) in self.workspace.closed.iter().enumerate().rev() {
                                if !view.name.to_lowercase().contains(&filter) {
                                    continue;
                                }
                                matches += 1;
                                ui.push_id(view.id, |ui| {
                                    ui.horizontal(|ui| {
                                        if controls::secondary_button(
                                            ui,
                                            "Reopen",
                                            !self.jobs.is_running() && !self.closing,
                                        )
                                        .clicked()
                                        {
                                            restore = Some(index);
                                        }
                                        ui.label(&view.name);
                                        if !view.bookmarks.is_empty() {
                                            ui.label(
                                                RichText::new(format!(
                                                    "{} bookmarks",
                                                    view.bookmarks.len()
                                                ))
                                                .small()
                                                .color(self.theme.muted.color()),
                                            );
                                        }
                                    })
                                });
                            }
                        });
                    if matches == 0 && count > 0 {
                        ui.label("No closed files match that name.");
                    }
                });
            self.shelf_open = open && !overlays::clicked_away(ctx, &shown);
            if let Some(index) = restore {
                if self.reopen_closed(ctx, index) {
                    self.shelf_open = false;
                }
            }
            if !open {
                self.focus_editor = true;
            }
        }
        if self.bookmarks_open {
            let mut open = true;
            let mut target = None;
            let bookmarks = self.active().view.bookmarks.clone();
            let shown = egui::Window::new("Bookmarks")
                .open(&mut open)
                .default_width(480.0)
                .collapsible(false)
                .show(ctx, |ui| {
                    ui.label(RichText::new(&self.active().view.name).strong());
                    if controls::secondary_button(
                        ui,
                        &format!(
                            "Toggle at cursor · {}",
                            self.shortcut_text(Command::Bookmark)
                        ),
                        !self.jobs.is_running() && !self.closing,
                    )
                    .clicked()
                    {
                        self.toggle_bookmark();
                    }
                    if bookmarks.is_empty() {
                        ui.label(format!(
                            "No bookmarks yet. Mark a position with {}.",
                            Command::Bookmark.shortcut()
                        ));
                    }
                    egui::ScrollArea::vertical()
                        .max_height(300.0)
                        .show(ui, |ui| {
                            for bookmark in bookmarks {
                                if controls::secondary_button(
                                    ui,
                                    &format!("{}  ·  byte {}", bookmark.label, bookmark.offset),
                                    !self.jobs.is_running() && !self.closing,
                                )
                                .clicked()
                                {
                                    target = Some(bookmark.offset);
                                }
                            }
                        });
                    ui.label(
                        RichText::new(
                            "F2 next · Shift+F2 previous. Positions are kept between launches.",
                        )
                        .small()
                        .color(self.theme.muted.color()),
                    );
                });
            self.bookmarks_open = open && !overlays::clicked_away(ctx, &shown);
            if let Some(offset) = target {
                self.bookmarks_open = false;
                self.go_to_offset(ctx, offset);
            }
            if !open {
                self.focus_editor = true;
            }
        }
    }
}
impl HeditApp {
    /// Process incoming work even when eframe suspends painting a hidden window.
    fn poll_window(&mut self, ctx: &egui::Context) {
        if ctx.input(|input| input.viewport().visible().unwrap_or(true)) {
            self.note_open_input(ctx);
        }
        self.remote_controls(ctx);
        self.review_remote_project_task(ctx);
        self.poll_updates();
        self.receive(ctx);
        self.poll_language_servers(ctx);
        self.poll_incoming(ctx);
        self.activation.update(ctx);
        self.poll_workspace_watch(ctx);
        self.project.poll();
        self.poll_source_control(ctx);
        if self.quality.preview.is_some_and(|id| {
            self.workspace
                .open
                .iter()
                .any(|b| b.view.id == id && (b.page.info.dirty || self.notebooks.dirty(id)))
        }) {
            self.quality.preview = None;
        }
        if let Some(debug) = &mut self.debug {
            debug.poll();
            if let Some(error) = debug.take_error() {
                self.error = Some(error);
            }
        }
        self.poll_external(ctx);
        self.poll_git(ctx);
        if ctx.input(|i| i.viewport().close_requested()) && !self.exit_ready {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            if !self.defer_notebook_command(ctx, Command::Quit) {
                self.request_quit();
            }
        }
        self.poll_build(ctx);
        self.poll_terminal(ctx);
        self.track_waits();
        self.persist_settings();
        if let Some(after) = self.next_wake(ctx) {
            ctx.request_repaint_after(after);
        }
    }
}

impl eframe::App for HeditApp {
    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw: &mut egui::RawInput) {
        if let Some(trace) = &self.native_perf {
            trace.input(raw);
        }
    }
    fn persist_egui_memory(&self) -> bool {
        self.workspace.remote.is_none()
    }

    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_window(ctx);
    }

    fn ui(&mut self, root: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let context = root.ctx().clone();
        let ctx = &context;
        if let Some(trace) = &self.native_perf {
            trace.begin_frame(ctx);
        }
        self.opening_bar(root);
        self.pdf_tick(ctx);
        self.language_information(ctx);
        self.sync_appearance(ctx);
        // Follow full screen changes made outside hedit, such as by the window manager.
        if let Some(fullscreen) = ctx.input(|i| i.viewport().fullscreen) {
            self.fullscreen = fullscreen;
        }
        if quality::refocused(ctx) {
            self.reload_settings(ctx);
            self.refresh_extensions_on_focus(ctx);
        }
        self.shortcuts(ctx);
        let pdf_title = self.pdf_tabs.title(self.panes.focused_id());
        let title = format!(
            "{}{}{}{} — hedit",
            pdf_title.as_deref().unwrap_or(&self.active().view.name),
            if pdf_title.is_none()
                && (self.active().page.info.dirty || self.notebooks.dirty(self.active().view.id))
            {
                " •"
            } else {
                ""
            },
            match (
                self.workspace.remote.as_ref(),
                self.workspace.folders.as_slice()
            ) {
                (Some(remote), _) => format!(
                    " — {}",
                    std::path::Path::new(&remote.config.root)
                        .file_name()
                        .unwrap_or_else(|| std::ffi::OsStr::new(&remote.config.root))
                        .to_string_lossy()
                ),
                (None, []) => String::new(),
                (None, [folder]) => format!(
                    " — {}",
                    std::path::Path::new(&folder.path)
                        .file_name()
                        .unwrap_or_else(|| std::ffi::OsStr::new(&folder.path))
                        .to_string_lossy()
                ),
                (None, folders) => format!(" — {} folders", folders.len()),
            },
            self.workspace
                .remote
                .as_ref()
                .map_or(String::new(), |r| format!(
                    " [SSH {}]",
                    r.config.target.host
                ))
        );
        ctx.accesskit_node_builder(egui::accesskit_root_id(), |node| {
            node.set_label(title.clone())
        });
        if self.window_title != title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.window_title = title;
        }
        self.chrome(root);
        self.gpu(root);
        self.search_panel(root);
        self.workbench_panel(root);
        self.editor(root);
        self.finish_notebook_frame();
        if !self.jobs.is_running() && !self.closing {
            self.command_palette(ctx);
        }
        self.preferences(ctx);
        self.buffer_tools(ctx);
        self.updates_window(ctx);
        self.quality_windows(ctx);
        self.record_copies(ctx);
        self.close_dialog(ctx);
        self.poll_lua_transform(ctx);
        self.poll_broker_command(ctx);
        self.poll_plugin_services(ctx);
        self.terminal_onboarding(ctx);
        self.notification_center(ctx);
        self.observe_transient_focus(ctx);
        let paths: Vec<_> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|file| file.path().to_path_buf())
                .collect()
        });
        self.pending_paths
            .extend(paths.into_iter().map(opening::PathRequest::from));
        self.persist_settings();
        if let Some(after) = self.next_wake(ctx) {
            ctx.request_repaint_after(after);
        }
        if let Some(trace) = &self.native_perf {
            trace.end_frame(ctx);
        }
    }
    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        if self.workspace.remote.is_some() {
            return;
        }
        self.source_control.save(storage);
        eframe::set_value(storage, "workbench-sidebar", &self.sidebar);
        eframe::set_value(storage, "recent_projects", &self.quality.recent);
        eframe::set_value(storage, "recent_files", &self.recent_files);
        eframe::set_value(storage, "project_path", &self.quality.project_path);
        eframe::set_value(storage, "project_settings", &self.quality.project_settings);
        let mut theme = self.theme.clone();
        if theme.name.trim().is_empty() {
            theme.name = "My theme".into();
        }
        if let Ok(json) = theme.to_json() {
            storage.set_string("theme", json);
        }
        self.appearance.save(storage);
        self.flush_settings();
    }
    fn auto_save_interval(&self) -> Duration {
        Duration::from_secs(2)
    }
    fn on_exit(&mut self, gl: Option<&eframe::glow::Context>) {
        self.pdf_tabs.stop();
        if let Some(debug) = self.debug.take() {
            debug.shutdown();
        }
        if let Some(trace) = &mut self.native_perf {
            trace.close(gl);
        }
        if self.workspace.remote.is_some() {
            self.cancel_build();
            #[cfg(feature = "terminal")]
            for tab in &mut self.terminal.tabs {
                tab.session.stop();
            }
        }
        if !self.exit_ready {
            self.restart_requested.store(false, Ordering::Relaxed);
        }
        self.activation = Default::default();
        self.release_waits();
        if let Some(worker) = self.checkpoint_worker.take() {
            worker.wait();
        }
        // Normal quit already waited for this exact generation. Unexpected
        // exits and late changes still get the synchronous fallback.
        let durable = self.exit_ready
            && self.generation == self.persisted
            && !self.project_checkpoint_due
            && self.checkpoint_error.is_none();
        let checkpoint = if durable {
            Ok(())
        } else if self.workspace.remote.is_none() {
            self.workspace
                .store
                .save(&self.workspace.editor, self.session_view())
        } else {
            self.workspace.checkpoint()
        };
        if let Err(error) = &checkpoint {
            self.restart_requested.store(false, Ordering::Relaxed);
            eprintln!("hedit: final recovery checkpoint failed: {error}");
        }
        if self.workspace.remote.is_some() {
            return;
        }
        if checkpoint.is_ok() && self.workspace_is_empty() {
            if let Err(error) =
                hedit::windows::remember_empty_close(self.workspace.store.directory())
            {
                eprintln!("hedit: could not update the window restore marker: {error}");
            }
        }
        if durable {
            return;
        }
        if let Some(path) = &self.quality.project_path {
            if let Err(error) = self
                .project_snapshot()
                .and_then(quality::ProjectSnapshot::read)
                .and_then(|state| {
                    hedit::projects::save_workspace_for_session(path, &state, &self.workspace.store)
                })
            {
                eprintln!("hedit: final project workspace checkpoint failed: {error}");
            }
        }
    }
}
impl Drop for HeditApp {
    fn drop(&mut self) {
        self.lua_transform.take();
        self.broker_command.take();
        self.plugin_services.suspend();
        self.languages.service.take();
        if let Some(worker) = self.checkpoint_worker.take() {
            worker.wait();
        }
    }
}
fn format_bytes(bytes: u64) -> String {
    if bytes >= 1024 * 1024 * 1024 {
        format!("{:.2} GiB", bytes as f64 / (1024.0 * 1024.0 * 1024.0))
    } else if bytes >= 1024 * 1024 {
        format!("{:.1} MiB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}
pub fn preload_fonts() {
    thread::spawn(settings_store::initialize_fallback_fonts);
}

pub fn icon() -> egui::IconData {
    brand::icon()
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn run_pass(
        ctx: &egui::Context,
        input: egui::RawInput,
        run: impl FnMut(&egui::Context),
    ) -> egui::FullOutput {
        let mut output = ctx.run_pass(input, run);
        output.textures_delta.clear();
        output
    }

    pub(super) fn frame(
        ctx: &egui::Context,
        app: &mut HeditApp,
        events: Vec<egui::Event>,
    ) -> egui::FullOutput {
        frame_size(ctx, app, events, egui::vec2(1280.0, 820.0))
    }
    pub(super) fn frame_size(
        ctx: &egui::Context,
        app: &mut HeditApp,
        events: Vec<egui::Event>,
        size: egui::Vec2,
    ) -> egui::FullOutput {
        let mut output = frame_with_textures(ctx, app, events, size);
        output.textures_delta.clear();
        output
    }

    pub(super) fn frame_with_textures(
        ctx: &egui::Context,
        app: &mut HeditApp,
        events: Vec<egui::Event>,
        size: egui::Vec2,
    ) -> egui::FullOutput {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            focused: true,
            events,
            ..Default::default()
        };
        let output = run_app_frame(ctx, app, input);
        assert!(!output.shapes.is_empty());
        output
    }

    pub(super) fn run_app_frame(
        ctx: &egui::Context,
        app: &mut HeditApp,
        mut input: egui::RawInput,
    ) -> egui::FullOutput {
        let mut frame = eframe::Frame::_new_kittest();
        eframe::App::raw_input_hook(app, ctx, &mut input);
        let mut output = ctx.run_ui(input, |root| {
            eframe::App::logic(app, root.ctx(), &mut frame);
            eframe::App::ui(app, root, &mut frame);
        });
        eframe::App::output_hook(app, ctx, &mut output);
        output
    }
    pub(super) fn key(key: Key, modifiers: Modifiers) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    pub(super) fn finish_app_job(app: &mut HeditApp, ctx: &egui::Context) {
        let started = Instant::now();
        while app.jobs.is_running()
            || app.opens.pending()
            || app.quality.folder_task.is_some()
            || !app.pending_paths.is_empty()
        {
            assert!(
                started.elapsed() < Duration::from_secs(5),
                "background job timed out"
            );
            app.receive(ctx);
            thread::sleep(Duration::from_millis(5));
        }
        assert!(app.error.is_none(), "{:?}", app.error);
    }

    #[test]
    fn folder_tree_opens_nested_files_and_preserves_edits_and_cursor() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("project");
        std::fs::create_dir_all(root.join("src")).unwrap();
        let path = root.join("src/main.rs");
        std::fs::write(&path, "fn main() {}\n").unwrap();
        let (workspace, _) = Workspace::restore(directory.path().join("session")).unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        app.open(&ctx, Some(root.clone()));
        finish_app_job(&mut app, &ctx);
        assert_eq!(
            app.workspace.folders[0].path,
            std::fs::canonicalize(&root).unwrap().to_str().unwrap()
        );
        frame(&ctx, &mut app, vec![]);
        click_label(&ctx, &mut app, "src");
        let started = Instant::now();
        loop {
            let output = frame(&ctx, &mut app, vec![]);
            if output
                .shapes
                .iter()
                .any(|s| text_rect(&s.shape, "main.rs").is_some())
            {
                break;
            }
            assert!(started.elapsed() < Duration::from_secs(5));
            thread::sleep(Duration::from_millis(5));
        }
        click_label(&ctx, &mut app, "main.rs");
        finish_app_job(&mut app, &ctx);
        assert_eq!(app.active().page.text, "fn main() {}\n");
        let id = app.active().page.info.id;
        let index = app.workspace.active;
        let old = app.active().page.text.clone();
        app.workspace.open[index].page.text = "// unsaved λ\nfn main() {}\n".into();
        app.workspace.edit(index, &old).unwrap();
        app.workspace.open[index].view.head = 5;
        app.open(&ctx, Some(path.clone()));
        finish_app_job(&mut app, &ctx);
        assert_eq!(app.active().page.info.id, id);
        assert_eq!(app.active().view.head, 5);
        assert_eq!(app.workspace.open.len(), 2);
        assert!(app.workspace.close(index).is_err());
        app.open(&ctx, Some(path));
        finish_app_job(&mut app, &ctx);
        assert_eq!(app.active().page.info.id, id);
        assert!(app.active().page.text.starts_with("// unsaved λ"));
        assert_eq!(app.active().view.head, 5);
        app.execute(&ctx, Command::CloseFolder);
        assert!(app.workspace.folders.is_empty());
        assert_eq!(app.active().page.info.id, id);
        assert!(app.active().page.info.dirty);
    }

    #[test]
    fn folder_palette_finds_unopened_file_and_accepts_enter() {
        use std::path::Path;

        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("project");
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/unique.rs"), "// found").unwrap();
        let (workspace, _) = Workspace::restore(directory.path().join("session")).unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        app.open(&ctx, Some(root));
        finish_app_job(&mut app, &ctx);
        app.execute(&ctx, Command::Switcher);
        app.palette_query = "srcunq".into();
        let started = Instant::now();
        loop {
            frame(&ctx, &mut app, vec![]);
            if app.project.search.is_some() {
                break;
            }
            assert!(started.elapsed() < Duration::from_secs(5));
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            Path::new(
                &app.project
                    .search
                    .as_ref()
                    .unwrap()
                    .as_ref()
                    .unwrap()
                    .entries[0]
                    .name
            ),
            Path::new("src/unique.rs")
        );
        frame(&ctx, &mut app, vec![key(Key::Enter, Modifiers::NONE)]);
        finish_app_job(&mut app, &ctx);
        assert!(!app.palette);
        assert_eq!(app.active().page.text, "// found");
        let id = app.active().page.info.id;
        let count = app.workspace.open.len();
        app.execute(&ctx, Command::Switcher);
        app.palette_query = "srcunq".into();
        frame(&ctx, &mut app, vec![]);
        frame(&ctx, &mut app, vec![key(Key::Enter, Modifiers::NONE)]);
        assert!(
            !app.palette,
            "fuzzy matches must also select already open files"
        );
        assert_eq!(app.active().page.info.id, id);
        assert_eq!(app.workspace.open.len(), count);
    }

    #[test]
    fn tabs_stay_above_the_editor_and_leave_the_sidebar_full_height() {
        let directory = tempfile::tempdir().unwrap();
        let (workspace, _) = Workspace::restore(directory.path().join("session")).unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        for size in [egui::vec2(1280.0, 820.0), egui::vec2(720.0, 480.0)] {
            for sidebar in [true, false] {
                app.settings.show_sidebar = sidebar;
                for _ in 0..3 {
                    frame_size(&ctx, &mut app, vec![], size);
                }
                let panel = |name| {
                    egui::containers::panel::PanelState::load(
                        &ctx,
                        ctx.viewport_id().root_ui_id().with(name),
                    )
                    .unwrap()
                    .outer_rect
                };
                let tabs = panel("tabs");
                let menu = panel("menu-bar");
                let status = panel("status");
                assert!((tabs.top() - menu.bottom()).abs() <= 1.0);
                assert!((tabs.right() - size.x).abs() <= 1.0);
                assert_eq!(status.left(), 0.0, "status bar remains full width");
                if sidebar {
                    let side = panel("buffers");
                    assert!(
                        (tabs.left() - side.right()).abs() <= 1.0,
                        "tabs must begin at the editor's left edge"
                    );
                    assert!(
                        (side.top() - menu.bottom()).abs() <= 1.0,
                        "sidebar starts directly below the menu"
                    );
                    assert!((side.bottom() - status.top()).abs() <= 1.0);
                    assert!(!tabs.intersect(side).is_positive());
                } else {
                    assert_eq!(tabs.left(), panel("activity-bar").right());
                }
            }
        }
    }

    #[test]
    fn folder_sidebar_toggles_independently_and_restores_with_multiple_roots() {
        let directory = tempfile::tempdir().unwrap();
        let roots: Vec<_> = ["client", "server"]
            .iter()
            .map(|name| directory.path().join(name))
            .collect();
        for root in &roots {
            std::fs::create_dir(root).unwrap();
        }
        let (workspace, _) = Workspace::restore(directory.path().join("session")).unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], roots.clone());
        finish_app_job(&mut app, &ctx);
        assert_eq!(app.workspace.folders.len(), 2);
        app.open(&ctx, Some(roots[0].clone()));
        finish_app_job(&mut app, &ctx);
        assert_eq!(
            app.workspace.folders.len(),
            2,
            "reopening a root must not duplicate it"
        );
        let output = frame(&ctx, &mut app, vec![]);
        assert!(output
            .shapes
            .iter()
            .any(|s| text_rect(&s.shape, "client").is_some()));
        click_label(&ctx, &mut app, "client");
        assert!(app.workspace.folders[0].collapsed);
        frame(
            &ctx,
            &mut app,
            vec![key(
                Key::B,
                Modifiers {
                    alt: true,
                    ..Modifiers::COMMAND
                },
            )],
        );
        assert!(
            app.settings.show_sidebar,
            "hiding folders keeps the closed-files shortcut"
        );
        assert!(!app.settings.show_folders);
        let output = frame(&ctx, &mut app, vec![]);
        assert!(!output
            .shapes
            .iter()
            .any(|s| text_rect(&s.shape, "client").is_some()));
        assert!(output
            .shapes
            .iter()
            .any(|s| text_rect(&s.shape, "CLOSED FILES    0").is_some()));
        let started = Instant::now();
        while app.checkpoint_pending {
            app.receive(&ctx);
            assert!(started.elapsed() < Duration::from_secs(5));
            thread::sleep(Duration::from_millis(5));
        }
        app.workspace.checkpoint().unwrap();
        let mut storage = MemoryStorage::default();
        eframe::App::save(&mut app, &mut storage);
        drop(app);
        let (workspace, errors) = Workspace::restore(directory.path().join("session")).unwrap();
        assert!(errors.is_empty());
        let mut app = HeditApp::from_context(&ctx, Some(&storage), workspace, vec![], vec![]);
        assert!(!app.settings.show_folders);
        assert_eq!(app.workspace.folders.len(), 2);
        assert!(app.workspace.folders[0].collapsed);
        frame(
            &ctx,
            &mut app,
            vec![key(
                Key::B,
                Modifiers {
                    alt: true,
                    ..Modifiers::COMMAND
                },
            )],
        );
        assert!(app.settings.show_folders);
        // The sidebar toggle is Sublime's Ctrl+K, Ctrl+B; Ctrl+B builds.
        let release = |key| egui::Event::Key {
            key,
            physical_key: None,
            pressed: false,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        frame(&ctx, &mut app, vec![release(Key::B)]);
        frame(
            &ctx,
            &mut app,
            vec![key(Key::K, Modifiers::COMMAND), release(Key::K)],
        );
        frame(
            &ctx,
            &mut app,
            vec![key(Key::B, Modifiers::COMMAND), release(Key::B)],
        );
        assert!(!app.settings.show_sidebar);
        frame(
            &ctx,
            &mut app,
            vec![key(
                Key::B,
                Modifiers {
                    alt: true,
                    ..Modifiers::COMMAND
                },
            )],
        );
        assert!(
            app.settings.show_sidebar && app.settings.show_folders,
            "folder toggle can reveal a hidden sidebar"
        );
    }

    #[test]
    fn quick_open_searches_a_second_root_when_the_folder_sidebar_is_hidden() {
        let directory = tempfile::tempdir().unwrap();
        let roots: Vec<_> = ["client", "server"]
            .iter()
            .map(|name| directory.path().join(name))
            .collect();
        for root in &roots {
            std::fs::create_dir(root).unwrap();
            std::fs::write(
                root.join("main.rs"),
                root.file_name().unwrap().to_str().unwrap(),
            )
            .unwrap();
        }
        let (workspace, _) = Workspace::restore(directory.path().join("session")).unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], roots);
        finish_app_job(&mut app, &ctx);
        app.execute(&ctx, Command::FolderSidebar);
        app.execute(&ctx, Command::Switcher);
        app.palette_query = "server/main".into();
        let started = Instant::now();
        while app.project.search.is_none() {
            frame(&ctx, &mut app, vec![]);
            assert!(started.elapsed() < Duration::from_secs(5));
            thread::sleep(Duration::from_millis(10));
        }
        frame(&ctx, &mut app, vec![key(Key::Enter, Modifiers::NONE)]);
        finish_app_job(&mut app, &ctx);
        assert_eq!(app.active().page.text, "server");
        assert!(!app.settings.show_folders);
    }

    #[test]
    fn missing_restored_folder_renders_error_without_losing_unsaved_text() {
        let directory = tempfile::tempdir().unwrap();
        let (mut workspace, _) = Workspace::restore(directory.path().join("session")).unwrap();
        workspace.folders = vec![hedit::session::FolderView {
            path: directory
                .path()
                .join("missing")
                .to_string_lossy()
                .into_owned(),
            visible: true,
            expanded: vec![],
            collapsed: false,
        }];
        workspace.open[0].page.text = "keep me".into();
        workspace.edit(0, "").unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        frame_size(&ctx, &mut app, vec![], egui::vec2(720.0, 480.0));
        thread::sleep(Duration::from_millis(20));
        frame_size(&ctx, &mut app, vec![], egui::vec2(720.0, 480.0));
        app.execute(&ctx, Command::RefreshFolder);
        app.execute(&ctx, Command::CloseFolder);
        assert_eq!(app.active().page.text, "keep me");
    }
    #[test]
    fn native_ui_accepts_text_and_renders_search_palette_and_cuda_panels() {
        let directory = tempfile::tempdir().unwrap();
        let (workspace, _) = Workspace::restore(directory.path().into()).unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        frame(&ctx, &mut app, vec![]);
        frame(
            &ctx,
            &mut app,
            vec![egui::Event::Text("a persistent snippet λ".into())],
        );
        assert_eq!(app.active().page.text, "a persistent snippet λ");
        assert_eq!(
            app.workspace
                .editor
                .get(app.active().page.info.id)
                .unwrap()
                .lock()
                .unwrap()
                .page(0)
                .unwrap()
                .text,
            "a persistent snippet λ"
        );
        app.find_open = true;
        app.gpu_open = true;
        frame(&ctx, &mut app, vec![]);
        app.palette = true;
        frame(&ctx, &mut app, vec![]);
        app.workspace.checkpoint().unwrap();
        drop(app);
        let (restored, errors) = Workspace::restore(directory.path().into()).unwrap();
        assert!(errors.is_empty());
        assert_eq!(
            restored.open[restored.active].page.text,
            "a persistent snippet λ"
        );
    }

    #[test]
    fn native_shortcuts_cannot_reopen_discarded_notes() {
        let directory = tempfile::tempdir().unwrap();
        let (workspace, _) = Workspace::restore(directory.path().into()).unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        frame(&ctx, &mut app, vec![]);
        frame(&ctx, &mut app, vec![key(Key::N, Modifiers::COMMAND)]);
        assert_eq!(app.workspace.open.len(), 2);
        frame(&ctx, &mut app, vec![key(Key::W, Modifiers::COMMAND)]);
        assert!(app.workspace.closed.is_empty());
        frame(
            &ctx,
            &mut app,
            vec![key(Key::T, Modifiers::COMMAND | Modifiers::SHIFT)],
        );
        assert_eq!(app.workspace.open.len(), 1);
        frame(&ctx, &mut app, vec![key(Key::N, Modifiers::COMMAND)]);
        frame(
            &ctx,
            &mut app,
            vec![egui::Event::Text("keep this note".into())],
        );
        frame(&ctx, &mut app, vec![key(Key::W, Modifiers::COMMAND)]);
        app.choose_close(&ctx, close::Choice::Discard);
        finish_app_job(&mut app, &ctx);
        assert!(app.workspace.closed.is_empty() && app.workspace.recently_closed.is_empty());
        frame(
            &ctx,
            &mut app,
            vec![key(
                Key::T,
                Modifiers {
                    shift: true,
                    ..Modifiers::COMMAND
                },
            )],
        );
        finish_app_job(&mut app, &ctx);
        assert_eq!(app.workspace.open.len(), 1);
        assert!(app.workspace.closed.is_empty());
    }
    #[derive(Default)]
    pub(super) struct MemoryStorage(pub(super) std::collections::HashMap<String, String>);
    #[test]
    fn multiple_cursors_type_delete_undo_and_recover_as_one_document() {
        let directory = tempfile::tempdir().unwrap();
        let (mut workspace, _) = Workspace::restore(directory.path().into()).unwrap();
        workspace.open[0].page.text = "α foo β foo".into();
        workspace.edit(0, "").unwrap();
        workspace.open[0].view.anchor = 2;
        workspace.open[0].view.head = 5;
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        app.execute(&ctx, Command::AllOccurrences);
        assert_eq!(app.selections().len(), 2);
        frame(&ctx, &mut app, vec![]);
        frame(&ctx, &mut app, vec![egui::Event::Text("🦀".into())]);
        assert_eq!(app.active().page.text, "α 🦀 β 🦀");
        assert_eq!(app.selections().len(), 2);
        app.workspace.checkpoint().unwrap();
        app.execute(&ctx, Command::Undo);
        finish_app_job(&mut app, &ctx);
        assert_eq!(app.active().page.text, "α foo β foo");
        app.execute(&ctx, Command::Redo);
        finish_app_job(&mut app, &ctx);
        assert_eq!(app.active().page.text, "α 🦀 β 🦀");
        assert_eq!(app.selections().len(), 2);
        app.set_selections(vec![
            hedit::advanced::Selection::caret(3),
            hedit::advanced::Selection::caret(7),
        ]);
        app.workspace.checkpoint().unwrap();
        drop(app);
        let (workspace, errors) = Workspace::restore(directory.path().into()).unwrap();
        assert!(errors.is_empty());
        assert_eq!(workspace.open[workspace.active].view.selections.len(), 1);
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        frame(&ctx, &mut app, vec![]);
        frame(&ctx, &mut app, vec![key(Key::Backspace, Modifiers::NONE)]);
        assert_eq!(app.active().page.text, "α  β ");
    }

    #[test]
    fn move_group_shortcut_exchanges_the_displayed_files() {
        let directory = tempfile::tempdir().unwrap();
        let (mut workspace, _) = Workspace::restore(directory.path().into()).unwrap();
        workspace.open[0].page.text = "A".into();
        workspace.edit(0, "").unwrap();
        workspace.new_buffer().unwrap();
        workspace.open[1].page.text = "B".into();
        workspace.edit(1, "").unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        app.execute(&ctx, Command::SplitColumns);
        frame(&ctx, &mut app, vec![]);
        app.workspace.active = 0;
        frame(&ctx, &mut app, vec![]);
        frame(
            &ctx,
            &mut app,
            vec![key(
                Key::ArrowRight,
                Modifiers {
                    shift: true,
                    alt: true,
                    ..Modifiers::COMMAND
                },
            )],
        );
        assert_eq!(app.panes.focused, 1);
        assert_eq!(app.active().page.text, "A");
        app.execute(&ctx, Command::FocusPane);
        frame(&ctx, &mut app, vec![]);
        assert_eq!(app.active().page.text, "B");
    }

    #[test]
    fn minimap_click_scrolls_and_shift_duplicate_keeps_its_shortcut() {
        let directory = tempfile::tempdir().unwrap();
        let (mut workspace, _) = Workspace::restore(directory.path().into()).unwrap();
        workspace.open[0].page.text = "alpha\n".repeat(600);
        workspace.edit(0, "").unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        app.execute(&ctx, Command::Minimap);
        frame(&ctx, &mut app, vec![]);
        frame(&ctx, &mut app, vec![]);
        let response = ctx
            .read_response(egui::Id::unique(("minimap", 0usize)))
            .unwrap();
        let position = egui::pos2(response.rect.center().x, response.rect.bottom() - 8.0);
        frame(
            &ctx,
            &mut app,
            vec![
                egui::Event::PointerMoved(position),
                egui::Event::PointerButton {
                    pos: position,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: Modifiers::NONE,
                },
            ],
        );
        frame(
            &ctx,
            &mut app,
            vec![egui::Event::PointerButton {
                pos: position,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            }],
        );
        assert!(app.active().view.scroll_top > 1000.0);
        frame(&ctx, &mut app, vec![]);
        assert!(app.active().view.scroll_top > 1000.0);
        app.execute(&ctx, Command::Minimap);
        app.focus_editor = true;
        frame(&ctx, &mut app, vec![]);
        let before = app.active().page.text.clone();
        frame(
            &ctx,
            &mut app,
            vec![key(
                Key::D,
                Modifiers {
                    shift: true,
                    ..Modifiers::COMMAND
                },
            )],
        );
        assert_eq!(app.active().page.text.len(), before.len() + 6);
    }

    #[test]
    fn alt_shift_drag_creates_a_rectangle_in_the_native_editor() {
        let directory = tempfile::tempdir().unwrap();
        let (mut workspace, _) = Workspace::restore(directory.path().into()).unwrap();
        workspace.open[0].page.text = "abcde\nfghij\nklmno\n".into();
        workspace.edit(0, "").unwrap();
        workspace.open[0].view.anchor = 1;
        workspace.open[0].view.head = 1;
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        frame(&ctx, &mut app, vec![]);
        let id = egui::Id::unique(("editor", app.active().page.info.id, 0u64));
        let rect = ctx.read_response(id).unwrap().rect;
        let start = rect.min + egui::vec2(10.0, 8.0);
        let end = rect.min + egui::vec2(26.0, 40.0);
        let modifiers = Modifiers {
            alt: true,
            shift: true,
            ..Modifiers::NONE
        };
        let run = |app: &mut HeditApp, events| {
            crate::app::tests::run_pass(
                &ctx,
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1280.0, 820.0),
                    )),
                    events: std::iter::once(egui::Event::ModifiersChanged(modifiers))
                        .chain(events)
                        .collect(),
                    focused: true,
                    ..Default::default()
                },
                |ctx| {
                    app.shortcuts(ctx);
                    ctx.root_ui(|root| app.chrome(root));
                    ctx.root_ui(|root| app.editor(root));
                },
            )
        };
        run(
            &mut app,
            vec![
                egui::Event::PointerMoved(start),
                egui::Event::PointerButton {
                    pos: start,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers,
                },
            ],
        );
        run(&mut app, vec![egui::Event::PointerMoved(end)]);
        assert_eq!(app.selections().len(), 3);
        assert_eq!(app.active().page.text, "abcde\nfghij\nklmno\n");
    }

    #[test]
    fn split_views_share_edits_and_undo_but_keep_separate_cursors() {
        let directory = tempfile::tempdir().unwrap();
        let (mut workspace, _) = Workspace::restore(directory.path().into()).unwrap();
        workspace.open[0].page.text = "one\ntwo\nthree\n".into();
        workspace.edit(0, "").unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        app.execute(&ctx, Command::SplitColumns);
        frame(&ctx, &mut app, vec![]);
        app.workspace.open[0].view.anchor = 4;
        app.workspace.open[0].view.head = 4;
        app.execute(&ctx, Command::FocusPane);
        assert_eq!(app.active().view.head, 0);
        frame(&ctx, &mut app, vec![]);
        frame(&ctx, &mut app, vec![egui::Event::Text("α".into())]);
        assert_eq!(app.active().page.text, "αone\ntwo\nthree\n");
        assert_eq!(app.workspace.open.len(), 1);
        app.execute(&ctx, Command::FocusPane);
        frame(&ctx, &mut app, vec![]);
        assert_eq!(app.active().view.head, 5);
        app.execute(&ctx, Command::Undo);
        finish_app_job(&mut app, &ctx);
        assert_eq!(app.active().page.text, "one\ntwo\nthree\n");
        app.execute(&ctx, Command::SplitRows);
        frame(&ctx, &mut app, vec![]);
        app.request_quit();
        crate::app::close_tests::finish_quit(&mut app, &ctx);
        let mut storage = MemoryStorage::default();
        eframe::App::save(&mut app, &mut storage);
        drop(app);
        let (workspace, errors) = Workspace::restore(directory.path().into()).unwrap();
        assert!(errors.is_empty());
        let mut app = HeditApp::from_context(&ctx, Some(&storage), workspace, vec![], vec![]);
        assert_eq!(app.panes.mode, 2);
        frame(&ctx, &mut app, vec![]);
        app.execute(&ctx, Command::SinglePane);
        frame(&ctx, &mut app, vec![]);
        assert_eq!(app.workspace.open.len(), 1);
    }

    #[test]
    fn smart_indentation_tab_stops_and_folds_never_expand_saved_tabs() {
        let directory = tempfile::tempdir().unwrap();
        let (mut workspace, _) = Workspace::restore(directory.path().into()).unwrap();
        workspace.open[0].page.text = "\tα();\n".into();
        workspace.edit(0, "").unwrap();
        workspace.open[0].view.tab_size = Some(8);
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        frame(&ctx, &mut app, vec![]);
        frame(&ctx, &mut app, vec![key(Key::ArrowRight, Modifiers::NONE)]);
        assert_eq!(app.active().view.head, 1);
        frame(&ctx, &mut app, vec![egui::Event::Text("β".into())]);
        assert_eq!(app.active().page.text, "\tβα();\n");
        app.workspace.open[0].page.text = "fn f() {\n    α();\n}\n".into();
        let old = "\tβα();\n";
        app.workspace.edit(0, old).unwrap();
        app.workspace.open[0].view.anchor = 0;
        app.workspace.open[0].view.head = 0;
        let source = app.active().page.text.clone();
        app.execute(&ctx, Command::FoldAll);
        frame(&ctx, &mut app, vec![]);
        assert!(!app.active().view.folds.is_empty());
        assert_eq!(app.active().page.text, source);
        app.execute(&ctx, Command::Minimap);
        frame(&ctx, &mut app, vec![]);
        assert_eq!(app.active().page.text, source);
        app.execute(&ctx, Command::SelectAll);
        frame(&ctx, &mut app, vec![]);
        let output = frame(&ctx, &mut app, vec![egui::Event::Copy]);
        assert!(output
            .platform_output
            .commands
            .iter()
            .any(|c| matches!(c,egui::OutputCommand::CopyText(text) if text==&source)));
        app.execute(&ctx, Command::UnfoldAll);
        frame(&ctx, &mut app, vec![]);
        assert!(app.active().view.folds.is_empty());
    }
    impl eframe::Storage for MemoryStorage {
        fn get_string(&self, key: &str) -> Option<String> {
            self.0.get(key).cloned()
        }
        fn set_string(&mut self, key: &str, value: String) {
            self.0.insert(key.into(), value);
        }
        fn remove_string(&mut self, key: &str) {
            self.0.remove(key);
        }
        fn flush(&mut self) {}
    }
    #[test]
    fn edit_actions_use_backend_undo_and_respect_read_only_and_paged_buffers() {
        let directory = tempfile::tempdir().unwrap();
        let (mut workspace, _) = Workspace::restore(directory.path().into()).unwrap();
        workspace.open[0].page.text = "α();\nβ();\n".into();
        workspace.edit(0, "").unwrap();
        workspace.open[0].set_language(Some(syntax::Language::Rust));
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        app.execute(&ctx, Command::Duplicate);
        assert_eq!(app.active().page.text, "α();\nα();\nβ();\n");
        assert!(app.active().page.info.dirty);
        app.execute(&ctx, Command::Undo);
        finish_app_job(&mut app, &ctx);
        assert_eq!(app.active().page.text, "α();\nβ();\n");
        app.execute(&ctx, Command::Redo);
        finish_app_job(&mut app, &ctx);
        assert_eq!(app.active().page.text, "α();\nα();\nβ();\n");
        let original = app.active().page.text.clone();
        for paged in [false, true] {
            app.workspace.open[0].follow = !paged;
            app.workspace.open[0].page.info.paged = paged;
            for command in [
                Command::DeleteLine,
                Command::Indent,
                Command::ToggleComment,
                Command::TrimWhitespace,
                Command::ToLf,
                Command::ToCrlf,
            ] {
                assert!(!app.command_enabled(command));
                app.execute(&ctx, command);
                assert_eq!(app.active().page.text, original);
            }
        }
    }

    #[test]
    fn line_ending_conversion_undo_typing_save_and_recovery_keep_bytes_and_policy_together() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("text.txt");
        std::fs::write(&file, "\u{feff}α\nβ\n").unwrap();
        let session = directory.path().join("session");
        let (workspace, _) = Workspace::restore(session.clone()).unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        app.open(&ctx, Some(file.clone()));
        finish_app_job(&mut app, &ctx);
        app.workspace.open[app.workspace.active].view.anchor = 3;
        app.workspace.open[app.workspace.active].view.head = 2;
        app.execute(&ctx, Command::ToCrlf);
        assert_eq!(app.active().page.text, "α\r\nβ\r\n");
        assert_eq!(app.active().page.info.eol, "CRLF");
        assert_eq!((app.active().view.anchor, app.active().view.head), (4, 3));
        app.execute(&ctx, Command::Undo);
        finish_app_job(&mut app, &ctx);
        assert_eq!(app.active().page.text, "α\nβ\n");
        assert_eq!(app.active().page.info.eol, "LF");
        app.execute(&ctx, Command::Redo);
        finish_app_job(&mut app, &ctx);
        assert_eq!(app.active().page.info.eol, "CRLF");
        let index = app.workspace.active;
        let length = app.active().page.text.chars().count();
        app.workspace.open[index].view.anchor = length;
        app.workspace.open[index].view.head = length;
        app.workspace.open[index].restore_cursor = true;
        app.focus_editor = true;
        frame(&ctx, &mut app, vec![]);
        frame(&ctx, &mut app, vec![key(Key::Enter, Modifiers::NONE)]);
        assert_eq!(app.active().page.text, "α\r\nβ\r\n\r\n");
        app.execute(&ctx, Command::Save);
        finish_app_job(&mut app, &ctx);
        assert_eq!(
            std::fs::read_to_string(file).unwrap(),
            "\u{feff}α\r\nβ\r\n\r\n"
        );
        app.workspace.checkpoint().unwrap();
        drop(app);
        let (restored, errors) = Workspace::restore(session).unwrap();
        assert!(errors.is_empty());
        assert_eq!(restored.open[restored.active].page.info.eol, "CRLF");
        assert_eq!(restored.open[restored.active].page.text, "α\r\nβ\r\n\r\n");
    }

    #[test]
    fn saving_across_a_busy_frame_keeps_editor_focus_without_stealing_it() {
        for split in [false, true] {
            for redirect in [false, true] {
                let directory = tempfile::tempdir().unwrap();
                let file = directory.path().join("file.txt");
                std::fs::write(&file, "").unwrap();
                let (workspace, _) = Workspace::restore(directory.path().join("session")).unwrap();
                let ctx = egui::Context::default();
                let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
                app.open(&ctx, Some(file.clone()));
                finish_app_job(&mut app, &ctx);
                if split {
                    app.execute(&ctx, Command::SplitColumns);
                    app.execute(&ctx, Command::FocusGroup2);
                }
                frame(&ctx, &mut app, vec![]);
                frame(&ctx, &mut app, vec![egui::Event::Text("before".into())]);
                assert_eq!(app.active().page.text, "before");
                let editor_id = app.editor_id();
                assert!(ctx.memory(|m| m.has_focus(editor_id)));
                let document = app.workspace.editor.get(app.active().view.id).unwrap();
                let guard = document.lock().unwrap();
                app.execute(&ctx, Command::Save);
                // Hold a real save across a frame to exercise slow writes.
                frame(&ctx, &mut app, vec![]);
                assert!(app.jobs.is_running());
                assert!(ctx.memory(|m| m.has_focus(editor_id)));
                if redirect {
                    app.goto_open = true;
                    app.goto_focus = true;
                    app.focus_editor = false;
                    frame(&ctx, &mut app, vec![]);
                    assert!(app.goto_open);
                    assert!(!ctx.memory(|m| m.has_focus(editor_id)));
                }
                let other_focus = ctx.memory(|m| m.focused());
                if redirect {
                    assert!(other_focus.is_some());
                }
                drop(guard);
                finish_app_job(&mut app, &ctx);
                assert_eq!(std::fs::read_to_string(&file).unwrap(), "before");
                frame(&ctx, &mut app, vec![]);
                if redirect {
                    assert_eq!(ctx.memory(|m| m.focused()), other_focus);
                } else {
                    frame(&ctx, &mut app, vec![egui::Event::Text("after".into())]);
                    assert_eq!(app.active().page.text, "beforeafter", "split={split}");
                }
            }
        }
    }

    #[test]
    fn column_wrapping_changes_layout_without_changing_text() {
        let directory = tempfile::tempdir().unwrap();
        let (mut workspace, _) = Workspace::restore(directory.path().into()).unwrap();
        let source = "x".repeat(200);
        workspace.open[0].page.text = source.clone();
        workspace.edit(0, "").unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        let rows = |output: &egui::FullOutput| {
            output
                .shapes
                .iter()
                .find_map(|s| {
                    if let egui::Shape::Text(text) = &s.shape {
                        if text.galley.job.text == source {
                            return Some(text.galley.rows.len());
                        }
                    }
                    None
                })
                .unwrap()
        };
        app.execute(&ctx, Command::WrapWindow);
        let window = rows(&frame(&ctx, &mut app, vec![]));
        app.execute(&ctx, Command::Wrap80);
        app.execute(&ctx, Command::Ruler80);
        let column = rows(&frame(&ctx, &mut app, vec![]));
        assert!(column > window);
        assert_eq!(app.active().page.text, source);
        assert!(app.command_selected(Command::Ruler80));
        app.execute(&ctx, Command::Wrap);
        assert_eq!(rows(&frame(&ctx, &mut app, vec![])), 1);
    }

    #[test]
    fn editor_shortcuts_indent_by_policy_and_leave_search_inputs_alone() {
        let directory = tempfile::tempdir().unwrap();
        let (workspace, _) = Workspace::restore(directory.path().into()).unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        app.execute(&ctx, Command::Indent2);
        // The editor keeps Tab for itself once it has held focus for a frame.
        frame(&ctx, &mut app, vec![]);
        frame(&ctx, &mut app, vec![]);
        frame(&ctx, &mut app, vec![key(Key::Tab, Modifiers::NONE)]);
        assert_eq!(app.active().page.text, "  ");
        app.execute(&ctx, Command::IndentTabs);
        frame(&ctx, &mut app, vec![key(Key::Tab, Modifiers::NONE)]);
        assert_eq!(app.active().page.text, "  \t");
        frame(&ctx, &mut app, vec![key(Key::Enter, Modifiers::COMMAND)]);
        assert_eq!(app.active().page.text, "  \t\n  \t");
        app.execute(&ctx, Command::Find);
        frame(&ctx, &mut app, vec![]);
        let original = app.active().page.text.clone();
        frame(
            &ctx,
            &mut app,
            vec![key(
                Key::D,
                Modifiers {
                    shift: true,
                    ..Modifiers::COMMAND
                },
            )],
        );
        assert_eq!(app.active().page.text, original);
    }

    #[test]
    fn view_preferences_survive_restart_and_distraction_free_restores_layout() {
        let directory = tempfile::tempdir().unwrap();
        // View settings now live in settings.json in the configuration folder.
        settings_store::TEST_CONFIG_DIR
            .with(|dir| *dir.borrow_mut() = Some(directory.path().join("config")));
        let (workspace, _) = Workspace::restore(directory.path().into()).unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        app.execute(&ctx, Command::Tabs);
        app.execute(&ctx, Command::CurrentLine);
        app.execute(&ctx, Command::Whitespace);
        app.execute(&ctx, Command::Ruler100);
        app.execute(&ctx, Command::Wrap80);
        let flags = (
            app.settings.show_sidebar,
            app.settings.show_tab_bar,
            app.settings.show_status_bar,
        );
        app.execute(&ctx, Command::DistractionFree);
        let output = frame(&ctx, &mut app, vec![]);
        assert!(!output
            .shapes
            .iter()
            .any(|s| text_rect(&s.shape, "CLOSED FILES    0").is_some()));
        assert_eq!(
            (
                app.settings.show_sidebar,
                app.settings.show_tab_bar,
                app.settings.show_status_bar
            ),
            flags
        );
        app.execute(&ctx, Command::DistractionFree);
        let output = frame(&ctx, &mut app, vec![]);
        assert!(output
            .shapes
            .iter()
            .any(|s| text_rect(&s.shape, "CLOSED FILES    0").is_some()));
        let mut storage = MemoryStorage::default();
        eframe::App::save(&mut app, &mut storage);
        drop(app);
        let (workspace, _) = Workspace::restore(directory.path().into()).unwrap();
        let restored = HeditApp::from_context(&ctx, Some(&storage), workspace, vec![], vec![]);
        assert!(!restored.settings.show_tab_bar);
        assert!(!restored.settings.highlight_line);
        assert!(restored.settings.show_status_bar && restored.settings.draw_white_space);
        assert_eq!(restored.settings.rulers, [100]);
        assert_eq!(restored.settings.wrap_width, 80);
        assert!(restored.settings.word_wrap);
        assert!(!restored.distraction_free);
        let file = std::fs::read_to_string(directory.path().join("config/settings.json")).unwrap();
        assert!(file.contains("\"rulers\": [\n    100\n  ]"), "{file}");
        settings_store::TEST_CONFIG_DIR.with(|dir| *dir.borrow_mut() = None);
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn unsupported_platforms_hide_cuda_tools_but_keep_cuda_editing() {
        let directory = tempfile::tempdir().unwrap();
        let (workspace, _) = Workspace::restore(directory.path().into()).unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        assert!(!app.command_enabled(Command::Gpu));
        assert!(!app.command_enabled(Command::ToolSettings));
        app.execute(&ctx, Command::Gpu);
        assert!(!app.gpu_open);
        app.open_preferences(PreferencesPage::Tools);
        assert_eq!(app.preferences_page, PreferencesPage::General);
        app.workspace.open[0].set_language(Some(syntax::Language::Cuda));
        assert_eq!(app.active().language(), syntax::Language::Cuda);
        assert_eq!(
            Command::Open.shortcut(),
            if cfg!(target_os = "macos") {
                "Cmd+O"
            } else {
                "Ctrl+O"
            }
        );
    }
    #[test]
    fn appearance_follows_system_and_saves_custom_themes() {
        let directory = tempfile::tempdir().unwrap();
        let (workspace, _) = Workspace::restore(directory.path().into()).unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        let dark = hedit::theme::builtin("Dracula").unwrap();
        let light = hedit::theme::builtin("GitHub Light").unwrap();
        app.choose_theme(&ctx, dark.clone());
        app.set_follow_system(&ctx, true);
        app.appearance.light = light.clone();
        let system = |app: &mut HeditApp, theme| {
            let input = egui::RawInput {
                system_theme: Some(theme),
                ..Default::default()
            };
            let _ = crate::app::tests::run_pass(&ctx, input, |ctx| app.sync_appearance(ctx));
        };
        system(&mut app, egui::Theme::Light);
        assert_eq!(app.theme, light);
        assert!(!ctx.global_style().visuals.dark_mode);
        system(&mut app, egui::Theme::Dark);
        assert_eq!(app.theme, dark);
        // Editing a built-in marks it modified and updates the displayed slot.
        let before = app.theme.clone();
        app.theme.accent = Rgb::new(1, 2, 3);
        app.theme_edited(&ctx, &before);
        assert_eq!(app.theme.name, "Dracula (modified)");
        assert_eq!(app.appearance.dark, app.theme);
        let library = directory.path().join("themes");
        app.appearance.dir = Some(library.clone());
        app.save_theme(&ctx, "Midnight".into(), None);
        assert_eq!(app.error, None);
        assert_eq!(app.appearance.library.len(), 1);
        assert_eq!(app.theme.name, "Midnight");
        assert!(library.join("midnight.json").is_file());
        // Reusing a saved name is refused rather than overwriting.
        app.save_theme(&ctx, "midnight".into(), None);
        assert!(app.error.take().unwrap().contains("already named"));
        let mut storage = MemoryStorage::default();
        eframe::App::save(&mut app, &mut storage);
        let saved = app.theme.clone();
        drop(app);
        let (workspace, _) = Workspace::restore(directory.path().into()).unwrap();
        let app = HeditApp::from_context(&ctx, Some(&storage), workspace, vec![], vec![]);
        assert!(app.appearance.follow_system);
        assert_eq!(app.appearance.dark, saved);
        assert_eq!(app.appearance.light, light);
    }
    #[test]
    fn custom_appearance_survives_preferences_restart() {
        let directory = tempfile::tempdir().unwrap();
        let (workspace, _) = Workspace::restore(directory.path().into()).unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        let mut custom = Theme::paper();
        custom.name = "My paper".into();
        custom.accent = Rgb::new(109, 65, 180);
        app.set_theme(&ctx, custom.clone());
        app.open_appearance();
        frame(&ctx, &mut app, vec![]);
        let mut storage = MemoryStorage::default();
        eframe::App::save(&mut app, &mut storage);
        drop(app);
        let (workspace, _) = Workspace::restore(directory.path().into()).unwrap();
        let app = HeditApp::from_context(&ctx, Some(&storage), workspace, vec![], vec![]);
        assert_eq!(app.theme, custom);
        assert_eq!(
            ctx.global_style().visuals.text_cursor.stroke.color,
            custom.accent.color()
        );
        assert!(!ctx.global_style().visuals.dark_mode);
    }
    #[test]
    fn invalid_saved_theme_keeps_editor_usable_and_reports_warning() {
        let directory = tempfile::tempdir().unwrap();
        let (workspace, _) = Workspace::restore(directory.path().into()).unwrap();
        let ctx = egui::Context::default();
        let mut storage = MemoryStorage::default();
        eframe::Storage::set_string(&mut storage, "theme", "broken JSON".into());
        let mut app = HeditApp::from_context(&ctx, Some(&storage), workspace, vec![], vec![]);
        assert_eq!(app.theme, Theme::default());
        assert!(app.error.is_none());
        assert!(app.notice.contains("Saved appearance"));
        frame(&ctx, &mut app, vec![]);
    }

    pub(super) fn text_rect(shape: &egui::Shape, label: &str) -> Option<egui::Rect> {
        match shape {
            egui::Shape::Text(text) if text.galley.job.text == label => {
                Some(text.galley.rect.translate(text.pos.to_vec2()))
            }
            egui::Shape::Vec(shapes) => shapes.iter().find_map(|shape| text_rect(shape, label)),
            _ => None,
        }
    }
    fn filled_rect_at(shape: &egui::Shape, point: egui::Pos2, fill: egui::Color32) -> bool {
        match shape {
            egui::Shape::Rect(rect) => rect.fill == fill && rect.rect.contains(point),
            egui::Shape::Vec(shapes) => shapes.iter().any(|s| filled_rect_at(s, point, fill)),
            _ => false,
        }
    }
    #[test]
    fn hovered_menu_titles_and_entries_are_highlighted() {
        let directory = tempfile::tempdir().unwrap();
        let (workspace, _) = Workspace::restore(directory.path().into()).unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        let size = egui::vec2(1280.0, 820.0);
        for theme in hedit::theme::builtins() {
            app.set_theme(&ctx, theme.clone());
            // Menus fade in; skip the animation so fills are fully opaque.
            ctx.all_styles_mut(|style| style.animation_time = 0.0);
            let hover = theme.hover().color();
            let find = |output: &egui::FullOutput, label: &str| {
                output
                    .shapes
                    .iter()
                    .find_map(|s| text_rect(&s.shape, label))
                    .unwrap()
                    .center()
            };
            let highlighted = |output: &egui::FullOutput, point| {
                output
                    .shapes
                    .iter()
                    .any(|s| filled_rect_at(&s.shape, point, hover))
            };
            let output = frame_size(&ctx, &mut app, vec![], size);
            let tools = find(&output, "Tools");
            frame_size(&ctx, &mut app, vec![egui::Event::PointerMoved(tools)], size);
            let output = frame_size(&ctx, &mut app, vec![], size);
            assert!(highlighted(&output, tools), "{} menu title", theme.name);
            click_label(&ctx, &mut app, "File");
            let output = frame_size(&ctx, &mut app, vec![], size);
            let item = find(&output, "New file");
            frame_size(&ctx, &mut app, vec![egui::Event::PointerMoved(item)], size);
            let output = frame_size(&ctx, &mut app, vec![], size);
            if let Some(dir) = std::env::var_os("HEDIT_PREVIEW_DIR") {
                let svg = crate::preview::export(
                    &output.shapes,
                    [size.x, size.y],
                    theme.background.color(),
                );
                let slug = hedit::theme::slug(&theme.name);
                std::fs::write(
                    PathBuf::from(dir).join(format!("{slug}-menu-hover.svg")),
                    svg,
                )
                .unwrap();
            }
            assert!(highlighted(&output, item), "{} menu entry", theme.name);
            let file = find(&output, "File");
            assert!(highlighted(&output, file), "{} open menu title", theme.name);
            // Unavailable entries, such as Undo with nothing to undo, still
            // show which row the pointer is on, with a fainter box.
            let reopen = find(&output, "Reopen closed tab");
            frame_size(
                &ctx,
                &mut app,
                vec![egui::Event::PointerMoved(reopen)],
                size,
            );
            let output = frame_size(&ctx, &mut app, vec![], size);
            let faint = theme.hover().color().gamma_multiply(0.6);
            assert!(
                output
                    .shapes
                    .iter()
                    .any(|s| filled_rect_at(&s.shape, reopen, faint)),
                "{} disabled menu entry",
                theme.name
            );
            if let Some(dir) = std::env::var_os("HEDIT_PREVIEW_DIR") {
                let svg = crate::preview::export(
                    &output.shapes,
                    [size.x, size.y],
                    theme.background.color(),
                );
                let slug = hedit::theme::slug(&theme.name);
                std::fs::write(
                    PathBuf::from(dir).join(format!("{slug}-menu-hover-disabled.svg")),
                    svg,
                )
                .unwrap();
            }
            frame_size(
                &ctx,
                &mut app,
                vec![key(Key::Escape, Modifiers::NONE)],
                size,
            );
        }
    }
    pub(super) fn click_label(ctx: &egui::Context, app: &mut HeditApp, label: &str) {
        click_label_sized(ctx, app, label, egui::vec2(1280.0, 820.0));
    }
    pub(super) fn approve_local_run(ctx: &egui::Context, app: &mut HeditApp, label: &str) {
        finish_app_job(app, ctx);
        assert!(app.quality.local_run_review.is_some());
        assert!(!app.build.running());
        frame(ctx, app, vec![]);
        click_label(ctx, app, label);
        finish_app_job(app, ctx);
        assert!(app.build.running());
    }

    pub(super) fn sidebar_options_rect(
        ctx: &egui::Context,
        output: &egui::FullOutput,
        panel: &str,
    ) -> egui::Rect {
        let bounds = egui::containers::panel::PanelState::load(
            ctx,
            ctx.viewport_id().root_ui_id().with(panel),
        )
        .unwrap_or_else(|| panic!("missing sidebar {panel}"))
        .outer_rect;
        output
            .shapes
            .iter()
            .filter_map(|s| {
                let egui::Shape::Mesh(mesh) = &s.shape else {
                    return None;
                };
                let rect = mesh.calc_bounds();
                (hedit::icons::Icon::More.matches_texture(ctx, mesh.texture_id)
                    && s.clip_rect.contains_rect(rect)
                    && bounds.contains_rect(rect))
                .then_some(rect)
            })
            .min_by(|a, b| a.top().total_cmp(&b.top()))
            .unwrap_or_else(|| panic!("missing visible options button in {panel}"))
    }

    fn click_label_sized(ctx: &egui::Context, app: &mut HeditApp, label: &str, size: egui::Vec2) {
        let output = frame_size(ctx, app, vec![], size);
        let rect = output
            .shapes
            .iter()
            .find_map(|shape| text_rect(&shape.shape, label))
            .unwrap_or_else(|| panic!("Missing visible label: {label}"));
        click_at(ctx, app, rect.center(), size);
    }
    /// Press and release the primary button at `position` over two frames.
    pub(super) fn click_at(
        ctx: &egui::Context,
        app: &mut HeditApp,
        position: egui::Pos2,
        size: egui::Vec2,
    ) {
        frame_size(
            ctx,
            app,
            vec![
                egui::Event::PointerMoved(position),
                egui::Event::PointerButton {
                    pos: position,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: Modifiers::NONE,
                },
            ],
            size,
        );
        frame_size(
            ctx,
            app,
            vec![egui::Event::PointerButton {
                pos: position,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            }],
            size,
        );
    }
    #[test]
    fn status_bar_selects_syntax_and_returns_to_automatic_without_editing_text() {
        for size in [egui::vec2(1280.0, 820.0), egui::vec2(720.0, 480.0)] {
            let directory = tempfile::tempdir().unwrap();
            let (workspace, _) = Workspace::restore(directory.path().into()).unwrap();
            let ctx = egui::Context::default();
            let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
            frame_size(&ctx, &mut app, vec![], size);
            frame_size(
                &ctx,
                &mut app,
                vec![egui::Event::Text("print('keep λ')".into())],
                size,
            );
            let generation = app.generation;
            click_label_sized(&ctx, &mut app, "Plain text", size);
            let dismissed = frame_size(
                &ctx,
                &mut app,
                vec![key(Key::Escape, Modifiers::NONE)],
                size,
            );
            assert!(!dismissed.shapes.iter().any(|shape| text_rect(
                &shape.shape,
                "Syntax for this file"
            )
            .is_some()));
            assert_eq!(app.generation, generation);
            assert!(app.active().view.language_override.is_none());
            click_label_sized(&ctx, &mut app, "Plain text", size);
            let output = frame_size(
                &ctx,
                &mut app,
                vec![egui::Event::Text("python".into())],
                size,
            );
            assert_eq!(app.syntax_query, "python");
            assert_eq!(app.active().page.text, "print('keep λ')");
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
            for label in ["Syntax for this file", "Automatic (Plain text)", "Python"] {
                let rect = output
                    .shapes
                    .iter()
                    .find_map(|shape| text_rect(&shape.shape, label))
                    .unwrap_or_else(|| panic!("Missing syntax menu label: {label}"));
                assert!(
                    screen.contains_rect(rect),
                    "Clipped syntax menu label: {label}"
                );
            }
            click_label_sized(&ctx, &mut app, "Python", size);
            assert_eq!(app.active().language(), syntax::Language::Python);
            assert_eq!(
                app.active().view.language_override.as_deref(),
                Some("python")
            );
            assert!(app.generation > generation);
            assert_eq!(app.active().page.text, "print('keep λ')");
            let output = frame_size(&ctx, &mut app, vec![], size);
            assert!(
                output.shapes.iter().any(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.job.text == "print('keep λ')" => {
                        text.galley
                            .job
                            .sections
                            .iter()
                            .any(|section| section.format.color == app.theme.string.color())
                    }
                    _ => false,
                }),
                "Editor did not apply the selected syntax"
            );
            // Syntax selection restores typing focus without modifying text.
            frame_size(
                &ctx,
                &mut app,
                vec![egui::Event::Text(" # more".into())],
                size,
            );
            assert_eq!(app.active().page.text, "print('keep λ') # more");
            click_label_sized(&ctx, &mut app, "Python", size);
            click_label_sized(&ctx, &mut app, "Automatic (Plain text)", size);
            assert_eq!(app.active().language(), syntax::Language::PlainText);
            assert!(app.active().view.language_override.is_none());
            assert_eq!(app.active().page.text, "print('keep λ') # more");
            click_label_sized(&ctx, &mut app, "Plain text", size);
            let output = frame_size(
                &ctx,
                &mut app,
                vec![egui::Event::Text("no-such-syntax".into())],
                size,
            );
            assert!(output.shapes.iter().any(|shape| text_rect(
                &shape.shape,
                "No matching syntax"
            )
            .is_some()));
            frame_size(&ctx, &mut app, vec![key(Key::Enter, Modifiers::NONE)], size);
            assert_eq!(app.active().page.text, "print('keep λ') # more");
            assert!(app.active().view.language_override.is_none());
            frame_size(
                &ctx,
                &mut app,
                vec![key(Key::Escape, Modifiers::NONE)],
                size,
            );
            click_label_sized(&ctx, &mut app, "Plain text", size);
            frame_size(&ctx, &mut app, vec![egui::Event::Text(".hpp".into())], size);
            frame_size(&ctx, &mut app, vec![key(Key::Enter, Modifiers::NONE)], size);
            assert_eq!(app.active().language(), syntax::Language::Cpp);
            assert_eq!(app.active().page.text, "print('keep λ') # more");
        }
    }
    #[test]
    fn syntax_picker_hover_and_filter_reuse_editor_layout_and_keep_popup_geometry() {
        fn editor_galley(shape: &egui::Shape, source: &str) -> Option<Arc<egui::Galley>> {
            match shape {
                egui::Shape::Text(text) if text.galley.job.text == source => {
                    Some(Arc::clone(&text.galley))
                }
                egui::Shape::Vec(shapes) => {
                    shapes.iter().find_map(|shape| editor_galley(shape, source))
                }
                _ => None,
            }
        }
        let directory = tempfile::tempdir().unwrap();
        let (mut workspace, _) = Workspace::restore(directory.path().into()).unwrap();
        let source = "__global__ void kernel() { int n = 42; } // λ\n".repeat(4000);
        workspace.open[0].page.text.clone_from(&source);
        workspace.edit(0, "").unwrap();
        workspace.open[0].set_language(Some(syntax::Language::Cuda));
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        let size = egui::vec2(720.0, 480.0);
        frame_size(&ctx, &mut app, vec![], size);
        let first = frame_size(&ctx, &mut app, vec![], size);
        let galley = first
            .shapes
            .iter()
            .find_map(|shape| editor_galley(&shape.shape, &source))
            .unwrap();
        click_label_sized(&ctx, &mut app, "CUDA", size);
        for _ in 0..3 {
            frame_size(&ctx, &mut app, vec![], size);
        }
        let popup_id = egui::Id::unique("syntax-popup");
        let rect = ctx.memory(|memory| memory.area_rect(popup_id)).unwrap();
        assert!(egui::Rect::from_min_size(egui::Pos2::ZERO, size).contains_rect(rect));
        for event in [
            egui::Event::PointerMoved(rect.center()),
            egui::Event::Text("python".into()),
        ] {
            let frame = frame_size(&ctx, &mut app, vec![event], size);
            let current = frame
                .shapes
                .iter()
                .find_map(|shape| editor_galley(&shape.shape, &source))
                .unwrap();
            assert!(
                Arc::ptr_eq(&galley, &current),
                "Menu interaction rebuilt unchanged editor layout"
            );
            let current_rect = ctx.memory(|memory| memory.area_rect(popup_id)).unwrap();
            assert!((current_rect.min - rect.min).length() < 0.5);
            assert!((current_rect.size() - rect.size()).length() < 0.5);
        }
        assert_eq!(app.syntax_matches, [syntax::Language::Python]);
        let selected = frame_size(&ctx, &mut app, vec![key(Key::Enter, Modifiers::NONE)], size);
        let changed = selected
            .shapes
            .iter()
            .find_map(|shape| editor_galley(&shape.shape, &source))
            .unwrap();
        assert!(
            !Arc::ptr_eq(&galley, &changed),
            "Changing syntax did not invalidate the editor layout"
        );
        assert_eq!(app.active().language(), syntax::Language::Python);
        assert_eq!(app.active().page.text, source);
    }
    #[test]
    fn menus_open_unified_preferences_and_keep_text_safe() {
        let directory = tempfile::tempdir().unwrap();
        let (workspace, _) = Workspace::restore(directory.path().into()).unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        frame(&ctx, &mut app, vec![]);
        frame(
            &ctx,
            &mut app,
            vec![egui::Event::Text("keep these notes".into())],
        );
        click_label(&ctx, &mut app, "Preferences");
        click_label(&ctx, &mut app, "Settings…");
        assert!(app.preferences_open);
        click_label(&ctx, &mut app, "Editor");
        click_label(&ctx, &mut app, "Search settings by name or key…");
        frame(&ctx, &mut app, vec![egui::Event::Text("word_wrap".into())]);
        click_label(&ctx, &mut app, "Enabled");
        assert!(app.settings.word_wrap);
        click_label(&ctx, &mut app, "Clear");
        click_label(&ctx, &mut app, "Appearance");
        app.appearance.query = "paper".into();
        click_label(&ctx, &mut app, "Hedit Paper");
        assert_eq!(app.theme, Theme::paper());
        if hedit::debugger::LOCAL_TOOLS_SUPPORTED {
            click_label(&ctx, &mut app, "CUDA Tools");
        }
        click_label(&ctx, &mut app, "Recovery");
        assert_eq!(app.active().page.text, "keep these notes");
        frame(&ctx, &mut app, vec![key(Key::Escape, Modifiers::NONE)]);
        assert!(!app.preferences_open);
    }
    #[test]
    fn preferences_restore_layout_and_debugger_path() {
        let directory = tempfile::tempdir().unwrap();
        settings_store::TEST_CONFIG_DIR
            .with(|dir| *dir.borrow_mut() = Some(directory.path().join("config")));
        let (workspace, _) = Workspace::restore(directory.path().into()).unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        app.settings.word_wrap = true;
        app.settings.show_sidebar = false;
        app.settings.line_numbers = false;
        app.settings.font_size = 19.0;
        app.settings.cuda_gdb_path = "/opt/cuda/bin/cuda-gdb".into();
        let mut storage = MemoryStorage::default();
        eframe::App::save(&mut app, &mut storage);
        drop(app);
        let (workspace, _) = Workspace::restore(directory.path().into()).unwrap();
        let app = HeditApp::from_context(&ctx, Some(&storage), workspace, vec![], vec![]);
        assert!(app.settings.word_wrap);
        assert!(!app.settings.show_sidebar);
        assert!(!app.settings.line_numbers);
        assert_eq!(app.settings.font_size, 19.0);
        assert_eq!(app.settings.cuda_gdb_path, "/opt/cuda/bin/cuda-gdb");
        settings_store::TEST_CONFIG_DIR.with(|dir| *dir.borrow_mut() = None);
    }
    #[test]
    fn command_palette_accepts_typed_command_with_enter() {
        let directory = tempfile::tempdir().unwrap();
        let (workspace, _) = Workspace::restore(directory.path().into()).unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        frame(&ctx, &mut app, vec![]);
        frame(
            &ctx,
            &mut app,
            vec![key(
                Key::P,
                Modifiers {
                    shift: true,
                    ..Modifiers::COMMAND
                },
            )],
        );
        frame(
            &ctx,
            &mut app,
            vec![
                egui::Event::Text("color theme".into()),
                key(Key::Enter, Modifiers::NONE),
            ],
        );
        // The command opens the quick theme switcher, which previews as you move.
        assert!(app.palette);
        let original = app.theme.clone();
        frame(&ctx, &mut app, vec![]);
        frame(&ctx, &mut app, vec![key(Key::ArrowDown, Modifiers::NONE)]);
        let previewed = app.theme.clone();
        assert_ne!(previewed, original);
        assert_eq!(&previewed, &hedit::theme::builtins()[1]);
        frame(&ctx, &mut app, vec![key(Key::Escape, Modifiers::NONE)]);
        assert!(!app.palette);
        assert_eq!(app.theme, original);
        // Typing filters, and Enter keeps the highlighted theme.
        app.execute(&ctx, Command::Appearance);
        frame(&ctx, &mut app, vec![]);
        frame(
            &ctx,
            &mut app,
            vec![egui::Event::Text("solarized light".into())],
        );
        frame(&ctx, &mut app, vec![key(Key::Enter, Modifiers::NONE)]);
        assert!(!app.palette);
        assert_eq!(app.theme.name, "Solarized Light");
        assert!(!app.theme.dark);
        assert_eq!(app.active().page.text, "");
    }
    #[test]
    fn menu_cut_keeps_unicode_and_backend_consistent_and_guards_follow() {
        let directory = tempfile::tempdir().unwrap();
        let (mut workspace, _) = Workspace::restore(directory.path().into()).unwrap();
        workspace.open[0].page.text = "Aλ🦀Z".into();
        workspace.edit(0, "").unwrap();
        workspace.open[0].view.anchor = 1;
        workspace.open[0].view.head = 3;
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        app.execute(&ctx, Command::Cut);
        assert_eq!(app.active().page.text, "AZ");
        let id = app.active().page.info.id;
        assert_eq!(
            app.workspace
                .editor
                .get(id)
                .unwrap()
                .lock()
                .unwrap()
                .page(0)
                .unwrap()
                .text,
            "AZ"
        );
        app.workspace.open[0].follow = true;
        app.execute(&ctx, Command::Cut);
        assert!(!app.command_enabled(Command::Paste));
        assert!(!app.command_enabled(Command::Undo));
        assert_eq!(app.active().page.text, "AZ");
    }

    #[test]
    fn find_and_goto_submit_with_enter_without_editing_the_document() {
        fn finish_job(app: &mut HeditApp, ctx: &egui::Context) {
            for _ in 0..200 {
                app.receive(ctx);
                if !app.jobs.is_running() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            panic!("Navigation job did not complete");
        }
        let directory = tempfile::tempdir().unwrap();
        let (mut workspace, _) = Workspace::restore(directory.path().into()).unwrap();
        let text = "first λ\nsecond\nthird";
        workspace.open[0].page.text = text.into();
        workspace.edit(0, "").unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        frame(&ctx, &mut app, vec![]);
        frame(&ctx, &mut app, vec![key(Key::F, Modifiers::COMMAND)]);
        frame(
            &ctx,
            &mut app,
            vec![
                egui::Event::Text("second".into()),
                key(Key::Enter, Modifiers::NONE),
            ],
        );
        assert!(
            !app.jobs.is_running(),
            "Find navigation must keep the editor available"
        );
        finish_job(&mut app, &ctx);
        assert_eq!(
            app.active()
                .page
                .text
                .chars()
                .skip(app.active().view.anchor)
                .take(app.active().view.head - app.active().view.anchor)
                .collect::<String>(),
            "second"
        );
        frame(&ctx, &mut app, vec![key(Key::Escape, Modifiers::NONE)]);
        frame(&ctx, &mut app, vec![key(Key::G, Modifiers::COMMAND)]);
        frame(
            &ctx,
            &mut app,
            vec![
                egui::Event::Text("3".into()),
                key(Key::Enter, Modifiers::NONE),
            ],
        );
        assert!(app.jobs.is_running(), "Go to line should submit on Enter");
        assert!(!app.goto_open);
        finish_job(&mut app, &ctx);
        assert_eq!(
            app.active()
                .page
                .text
                .chars()
                .take(app.active().view.head)
                .filter(|&c| c == '\n')
                .count(),
            2
        );
        assert_eq!(app.active().page.text, text);
    }

    #[test]
    fn compact_preferences_keep_title_and_footer_visible() {
        let directory = tempfile::tempdir().unwrap();
        let (workspace, _) = Workspace::restore(directory.path().into()).unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        let size = egui::vec2(720.0, 480.0);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
        for preset in hedit::theme::builtins() {
            app.set_theme(&ctx, preset.clone());
            for page in [
                PreferencesPage::Editor,
                PreferencesPage::Appearance,
                PreferencesPage::Tools,
                PreferencesPage::Recovery,
            ] {
                app.open_preferences(page);
                for _ in 0..3 {
                    frame_size(&ctx, &mut app, vec![], size);
                }
                let output = frame_size(&ctx, &mut app, vec![], size);
                for label in ["Preferences", "Open settings.json"] {
                    let rects: Vec<_> = output
                        .shapes
                        .iter()
                        .filter_map(|shape| text_rect(&shape.shape, label))
                        .collect();
                    assert!(!rects.is_empty());
                    assert!(
                        rects.iter().all(|rect| screen.contains_rect(*rect)),
                        "Clipped {label}: {page:?}"
                    );
                }
            }
        }
    }
    #[test]
    fn gutter_skips_wrap_continuations_and_stays_fixed_on_horizontal_scroll() {
        let directory = tempfile::tempdir().unwrap();
        let (mut workspace, _) = Workspace::restore(directory.path().into()).unwrap();
        workspace.open[0].page.text = format!("{}\nsecond line\nthird line", "x".repeat(350));
        workspace.edit(0, "").unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        app.settings.word_wrap = true;
        let mut output = frame(&ctx, &mut app, vec![]);
        for _ in 0..3 {
            output = frame(&ctx, &mut app, vec![]);
        }
        let position = |output: &egui::FullOutput, label| {
            output
                .shapes
                .iter()
                .find_map(|shape| text_rect(&shape.shape, label))
                .unwrap()
        };
        assert!(
            position(&output, "2").top() - position(&output, "1").top()
                > app.settings.font_size * 2.0
        );
        app.settings.word_wrap = false;
        frame(&ctx, &mut app, vec![]);
        let unscrolled = frame(&ctx, &mut app, vec![]);
        app.workspace.open[0].view.scroll_left = 120.0;
        app.workspace.open[0].restore_cursor = true;
        let scrolled = frame(&ctx, &mut app, vec![]);
        assert!((position(&unscrolled, "1").left() - position(&scrolled, "1").left()).abs() < 1.0);
    }

    #[test]
    fn expanded_edit_and_view_submenus_are_usable_at_compact_sizes() {
        let directory = tempfile::tempdir().unwrap();
        let (workspace, _) = Workspace::restore(directory.path().into()).unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        let size = egui::vec2(720.0, 480.0);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
        for (menu, submenu, command) in [
            ("Edit", "Line", Command::Duplicate),
            ("Edit", "Text", Command::TrimWhitespace),
            ("Edit", "Indentation", Command::Indent2),
            ("View", "Editor", Command::Whitespace),
            ("View", "Side bar", Command::Sidebar),
            ("View", "Font size", Command::ResetZoom),
            ("View", "Ruler", Command::Ruler80),
            ("View", "Word wrap column", Command::Wrap100),
            ("Edit", "Line endings", Command::ToCrlf),
        ] {
            frame_size(
                &ctx,
                &mut app,
                vec![key(Key::Escape, Modifiers::NONE)],
                size,
            );
            click_label_sized(&ctx, &mut app, menu, size);
            click_label_sized(&ctx, &mut app, submenu, size);
            let output = frame_size(&ctx, &mut app, vec![], size);
            let rect = output
                .shapes
                .iter()
                .find_map(|s| text_rect(&s.shape, command.label()))
                .unwrap();
            assert!(screen.contains_rect(rect), "Clipped {}", command.label());
            click_label_sized(&ctx, &mut app, command.label(), size);
        }
        assert_eq!(app.active().view.tab_size, Some(2));
        assert!(app.settings.draw_white_space);
        assert!(!app.settings.show_sidebar);
        assert_eq!(app.active().page.info.eol, "CRLF");
        assert_eq!(app.settings.rulers, [80]);
        assert_eq!(app.settings.wrap_width, 100);
    }

    #[test]
    #[ignore = "writes Edit/View SVG previews to HEDIT_PREVIEW_DIR"]
    fn export_menu_previews() {
        let output =
            PathBuf::from(std::env::var_os("HEDIT_PREVIEW_DIR").expect("set HEDIT_PREVIEW_DIR"));
        std::fs::create_dir_all(&output).unwrap();
        for (slug, preset) in [("ink", Theme::default()), ("paper", Theme::paper())] {
            for (name, menu, submenu) in [
                ("line", "Edit", "Line"),
                ("indentation", "Edit", "Indentation"),
                ("view", "View", "Editor"),
                ("ruler", "View", "Ruler"),
                ("wrap-column", "View", "Word wrap column"),
                ("line-endings", "Edit", "Line endings"),
                ("columns", "", ""),
                ("distraction", "", ""),
                ("split", "", ""),
                ("grid", "", ""),
                ("folded", "", ""),
                ("multiple", "", ""),
            ] {
                let directory = tempfile::tempdir().unwrap();
                let (mut workspace, _) =
                    Workspace::restore(directory.path().join("session")).unwrap();
                workspace.open[0].page.text = "fn main() {\n    let message = \"Hello, hedit\";\n\tprintln!(\"{message}\");\n}\n".into();
                workspace.edit(0, "").unwrap();
                workspace.open[0].set_language(Some(syntax::Language::Rust));
                let ctx = egui::Context::default();
                let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
                app.set_theme(&ctx, preset.clone());
                app.settings.draw_white_space = true;
                if name == "split" {
                    app.execute(&ctx, Command::SplitColumns);
                    app.execute(&ctx, Command::Minimap);
                }
                if name == "grid" {
                    app.execute(&ctx, Command::Grid);
                }
                if name == "folded" {
                    app.execute(&ctx, Command::FoldAll);
                    app.execute(&ctx, Command::Minimap);
                }
                if name == "multiple" {
                    let old = app.active().page.text.clone();
                    app.workspace.open[0].page.text =
                        "let value = α;\nprintln!(\"{value}\");\nvalue += 1;".into();
                    app.workspace.edit(0, &old).unwrap();
                    app.workspace.open[0].view.anchor = 4;
                    app.workspace.open[0].view.head = 9;
                    app.execute(&ctx, Command::AllOccurrences);
                }
                if name == "columns" {
                    app.execute(&ctx, Command::Sidebar);
                    app.execute(&ctx, Command::Ruler80);
                    app.execute(&ctx, Command::Wrap80);
                    let old = app.active().page.text.clone();
                    app.workspace.open[0].page.text = format!(
                        "{}\n// {}",
                        old,
                        "long text to check wrapping at the chosen column. ".repeat(6)
                    );
                    app.workspace.edit(0, &old).unwrap();
                }
                let size = if matches!(name, "columns" | "split" | "grid") {
                    egui::vec2(1280.0, 820.0)
                } else {
                    egui::vec2(720.0, 480.0)
                };
                frame_size(&ctx, &mut app, vec![], size);
                if name == "distraction" {
                    app.execute(&ctx, Command::DistractionFree);
                } else if !menu.is_empty() {
                    click_label_sized(&ctx, &mut app, menu, size);
                    click_label_sized(&ctx, &mut app, submenu, size);
                }
                let mut last = frame_size(&ctx, &mut app, vec![], size);
                for _ in 0..3 {
                    last = frame_size(&ctx, &mut app, vec![], size);
                }
                std::fs::write(
                    output.join(format!("menus-{slug}-{name}.svg")),
                    crate::preview::export(
                        &last.shapes,
                        [size.x, size.y],
                        app.theme.background.color(),
                    ),
                )
                .unwrap();
            }
        }
    }

    #[test]
    #[ignore = "writes folder SVG previews to HEDIT_PREVIEW_DIR"]
    fn export_folder_previews() {
        let output =
            PathBuf::from(std::env::var_os("HEDIT_PREVIEW_DIR").expect("set HEDIT_PREVIEW_DIR"));
        std::fs::create_dir_all(&output).unwrap();
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        for (slug, preset) in [("ink", Theme::default()), ("paper", Theme::paper())] {
            let directory = tempfile::tempdir().unwrap();
            let (workspace, _) = Workspace::restore(directory.path().join("session")).unwrap();
            let ctx = egui::Context::default();
            let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
            app.set_theme(&ctx, preset.clone());
            app.open(&ctx, Some(root.clone()));
            finish_app_job(&mut app, &ctx);
            app.open(&ctx, Some(root.join("examples/cuda/vector_add.cu")));
            finish_app_job(&mut app, &ctx);
            for path in ["src", "src/app", "examples", "examples/cuda"] {
                app.project
                    .expanded
                    .insert(root.join(path).to_string_lossy().into_owned());
            }
            for (name, size) in [
                ("tree", [1280.0, 820.0]),
                ("compact", [720.0, 480.0]),
                ("quick-open", [1280.0, 820.0]),
                ("multiple-roots", [1280.0, 820.0]),
                ("hidden-folders", [720.0, 480.0]),
            ] {
                if name == "quick-open" {
                    app.execute(&ctx, Command::Switcher);
                    app.palette_query = "app".into();
                }
                if name == "multiple-roots" {
                    app.palette = false;
                    let other = directory.path().join("another-project");
                    std::fs::create_dir_all(other.join("src")).unwrap();
                    std::fs::write(other.join("src/main.rs"), "fn main() {}\n").unwrap();
                    app.open(&ctx, Some(other.clone()));
                    finish_app_job(&mut app, &ctx);
                    app.workspace.folders[0].collapsed = true;
                    app.project
                        .expanded
                        .insert(other.join("src").to_string_lossy().into_owned());
                }
                if name == "hidden-folders" {
                    app.execute(&ctx, Command::FolderSidebar);
                }
                let mut last = None;
                for _ in 0..40 {
                    last = Some(frame_size(
                        &ctx,
                        &mut app,
                        vec![],
                        egui::vec2(size[0], size[1]),
                    ));
                    thread::sleep(Duration::from_millis(10));
                }
                std::fs::write(
                    output.join(format!("folder-{slug}-{name}.svg")),
                    crate::preview::export(
                        &last.unwrap().shapes,
                        size,
                        app.theme.background.color(),
                    ),
                )
                .unwrap();
            }
        }
    }

    #[test]
    #[ignore = "manual headless CPU timing for syntax picker with a large file"]
    fn profile_syntax_picker() {
        let directory = tempfile::tempdir().unwrap();
        let (mut workspace, _) = Workspace::restore(directory.path().into()).unwrap();
        let source =
            "__global__ void kernel(float* out) { out[threadIdx.x] = 42.0f; } // notes λ\n"
                .repeat(3000);
        workspace.open[0].page.text.clone_from(&source);
        workspace.edit(0, "").unwrap();
        workspace.open[0].set_language(Some(syntax::Language::Cuda));
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        for _ in 0..3 {
            frame(&ctx, &mut app, vec![]);
        }
        click_label(&ctx, &mut app, "CUDA");
        let start = Instant::now();
        for _ in 0..20 {
            frame(
                &ctx,
                &mut app,
                vec![egui::Event::PointerMoved(egui::pos2(1100.0, 600.0))],
            );
        }
        eprintln!(
            "Syntax picker with {} bytes: {:.2} ms/frame (20 hover frames)",
            source.len(),
            start.elapsed().as_secs_f64() * 1000.0 / 20.0
        );
    }
    #[test]
    #[ignore = "writes SVG layout previews to HEDIT_PREVIEW_DIR"]
    fn export_theme_previews() {
        let output =
            PathBuf::from(std::env::var_os("HEDIT_PREVIEW_DIR").expect("set HEDIT_PREVIEW_DIR"));
        std::fs::create_dir_all(&output).unwrap();
        for preset in hedit::theme::builtins() {
            let directory = tempfile::tempdir().unwrap();
            let (mut workspace, _) = Workspace::restore(directory.path().into()).unwrap();
            let mut doc = Document::open(
                workspace.editor.id(),
                &PathBuf::from("examples/cuda/vector_add.cu"),
            )
            .unwrap();
            let page = doc.page(0).unwrap();
            workspace.add(doc, page).unwrap();
            let ctx = egui::Context::default();
            let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
            app.set_theme(&ctx, preset.clone());
            let slug = preset.name.to_lowercase().replace(' ', "-");
            let mut render_time = 0.0;
            for (name, size, page) in [
                ("editor", [1280.0, 820.0], None),
                ("syntax", [1280.0, 820.0], None),
                ("compact-syntax", [720.0, 480.0], None),
                (
                    "appearance",
                    [1280.0, 820.0],
                    Some(PreferencesPage::Appearance),
                ),
                ("compact", [720.0, 480.0], None),
                (
                    "compact-appearance",
                    [720.0, 480.0],
                    Some(PreferencesPage::Appearance),
                ),
                (
                    "customize",
                    [1280.0, 820.0],
                    Some(PreferencesPage::Appearance),
                ),
                ("switcher", [1280.0, 820.0], None),
                (
                    "preferences-editor",
                    [1280.0, 820.0],
                    Some(PreferencesPage::Editor),
                ),
                (
                    "preferences-general",
                    [1280.0, 820.0],
                    Some(PreferencesPage::General),
                ),
                (
                    "preferences-formatting",
                    [1280.0, 820.0],
                    Some(PreferencesPage::Formatting),
                ),
                (
                    "preferences-keys",
                    [1280.0, 820.0],
                    Some(PreferencesPage::Keys),
                ),
                (
                    "preferences-snippets",
                    [1280.0, 820.0],
                    Some(PreferencesPage::Snippets),
                ),
                (
                    "preferences-folders",
                    [720.0, 480.0],
                    Some(PreferencesPage::Folders),
                ),
                (
                    "preferences-tools",
                    [720.0, 480.0],
                    Some(PreferencesPage::Tools),
                ),
                (
                    "preferences-recovery",
                    [720.0, 480.0],
                    Some(PreferencesPage::Recovery),
                ),
                ("search", [1280.0, 820.0], None),
                ("build", [1280.0, 820.0], None),
                ("cuda", [1280.0, 820.0], None),
                ("dialog", [1280.0, 820.0], None),
            ] {
                frame(&ctx, &mut app, vec![key(Key::Escape, Modifiers::NONE)]);
                app.preferences_open = page.is_some();
                app.preferences_page = page.unwrap_or(PreferencesPage::Editor);
                app.find_open = name == "search";
                app.query = if name == "search" {
                    "count".into()
                } else {
                    String::new()
                };
                app.replace_open = name == "search";
                app.gpu_open = name == "cuda";
                app.appearance.customizing = name == "customize";
                if name == "build" {
                    app.show_build_output();
                } else {
                    app.hide_panel();
                }
                app.goto_open = name == "dialog";
                app.goto = if name == "dialog" {
                    "42".into()
                } else {
                    String::new()
                };
                app.error = (name == "dialog")
                    .then(|| "Could not save vector_add.cu: permission denied.".into());
                if name == "build" {
                    app.build.name = "CUDA (nvcc)".into();
                    app.build.status =
                        "[Finished in 1.4s with exit code 1] · 2 locations; F4 jumps to the next"
                            .into();
                    app.build.output = "vector_add.cu(6): error: identifier \"i2\" is undefined\nvector_add.cu(17): warning: variable \"x\" was declared but never referenced\n2 errors detected in the compilation of \"vector_add.cu\".\n[Finished in 1.4s with exit code 1]".into();
                    app.build.locations = hedit::build::locations(
                        &app.build.output,
                        &hedit::build::defaults()[0].file_regex,
                        std::path::Path::new("examples/cuda"),
                        0,
                    );
                    app.build.current = Some(0);
                }
                if name == "switcher" {
                    app.open_theme_palette();
                }
                if name.ends_with("syntax") {
                    click_label_sized(&ctx, &mut app, "CUDA", egui::vec2(size[0], size[1]));
                }
                // Multiple frames let egui settle sizing/scrollbar geometry.
                let mut last = None;
                for _ in 0..3 {
                    render_time += 0.25;
                    let result = crate::app::tests::run_pass(
                        &ctx,
                        egui::RawInput {
                            time: Some(render_time),
                            screen_rect: Some(egui::Rect::from_min_size(
                                egui::Pos2::ZERO,
                                egui::vec2(size[0], size[1]),
                            )),
                            ..Default::default()
                        },
                        |ctx| {
                            ctx.root_ui(|root| app.chrome(root));
                            ctx.root_ui(|root| app.gpu(root));
                            ctx.root_ui(|root| app.search_panel(root));
                            ctx.root_ui(|root| app.workbench_panel(root));
                            ctx.root_ui(|root| app.editor(root));
                            app.command_palette(ctx);
                            app.preferences(ctx);
                        },
                    );
                    last = Some(result);
                }
                let svg = crate::preview::export(
                    &last.unwrap().shapes,
                    size,
                    app.theme.background.color(),
                );
                std::fs::write(output.join(format!("{slug}-{name}.svg")), svg).unwrap();
            }
            app.theme
                .export(&output.join(format!("{slug}.json")))
                .unwrap();
        }
    }
    #[test]
    fn buffer_tools_render_and_shortcuts_keep_metadata() {
        let directory = tempfile::tempdir().unwrap();
        let (mut workspace, _) = Workspace::restore(directory.path().into()).unwrap();
        workspace.open[0].page.text = "notes to keep".into();
        workspace.edit(0, "").unwrap();
        workspace.name_scratchpad(0, "Named notes").unwrap();
        workspace.toggle_bookmark(0).unwrap();
        let mut legacy = workspace.view();
        legacy.closed.push(legacy.open.remove(0));
        workspace.store.save(&workspace.editor, legacy).unwrap();
        drop(workspace);
        let (workspace, errors) = Workspace::restore(directory.path().into()).unwrap();
        assert!(errors.is_empty());
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        app.shelf_open = true;
        frame(&ctx, &mut app, vec![]);
        app.shelf_open = false;
        assert!(app.workspace.closed.is_empty());
        app.bookmarks_open = true;
        frame(&ctx, &mut app, vec![]);
        app.bookmarks_open = false;
        app.open_unsaved_file_name();
        frame(&ctx, &mut app, vec![]);
        assert_eq!(app.unsaved_file_name, "Named notes");
        assert_eq!(app.active().view.bookmarks.len(), 1);
    }
}
