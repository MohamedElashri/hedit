//! Shared behavior for transient windows: one at a time, Escape closes the
//! topmost, and quick pickers close when the user clicks elsewhere.
use super::*;

/// Overlays from topmost to bottom, the order Escape closes them in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Overlay {
    PluginResults,
    Remote,
    LocalRunReview,
    MarkdownLink,
    GitPrompt,
    UserGuide,
    Palette,
    Goto,
    Rename,
    Create,
    FileAction,
    Completion,
    MacroName,
    Snippets,
    Symbols,
    Encoding,
    Recent,
    Shelf,
    Bookmarks,
    ConflictBlocks,
    Diff,
    FileHistory,
    Folders,
    Settings,
    About,
    Updates,
    Preferences,
    Notifications,
    LanguageInfo,
    Find,
    Build,
}
impl Overlay {
    const ALL: [Self; 31] = [
        Self::PluginResults,
        Self::Remote,
        Self::LocalRunReview,
        Self::MarkdownLink,
        Self::GitPrompt,
        Self::UserGuide,
        Self::Palette,
        Self::Goto,
        Self::Rename,
        Self::Create,
        Self::FileAction,
        Self::Completion,
        Self::MacroName,
        Self::Snippets,
        Self::Symbols,
        Self::Encoding,
        Self::Recent,
        Self::Shelf,
        Self::Bookmarks,
        Self::ConflictBlocks,
        Self::Diff,
        Self::FileHistory,
        Self::Folders,
        Self::Settings,
        Self::About,
        Self::Updates,
        Self::Notifications,
        Self::LanguageInfo,
        Self::Preferences,
        Self::Find,
        Self::Build,
    ];
}

#[derive(Clone, Default)]
struct TransientFocus {
    stack: Vec<(Overlay, Option<egui::Id>)>,
    previous_focus: Option<egui::Id>,
    requested: Option<(Overlay, egui::Id)>,
}

fn transient_focus_id() -> egui::Id {
    egui::Id::unique("transient-focus")
}

pub(super) fn record_opener(response: &egui::Response, overlay: Overlay) {
    remember_opener(&response.ctx, response.id, overlay);
}

fn remember_opener(ctx: &egui::Context, opener: egui::Id, overlay: Overlay) {
    ctx.data_mut(|data| {
        let state = data.get_temp_mut_or_default::<TransientFocus>(transient_focus_id());
        state.requested = Some((overlay, opener));
    });
}

/// True when a click landed outside an overlay window that was already on
/// screen last frame, so the click that opened it does not close it again.
pub(super) fn clicked_away<R>(ctx: &egui::Context, shown: &Option<egui::InnerResponse<R>>) -> bool {
    shown.as_ref().is_some_and(|shown| {
        shown.response.clicked_elsewhere()
            && ctx.memory(|m| m.areas().visible_last_frame(&shown.response.layer_id))
    })
}

impl HeditApp {
    fn open_transients(&self) -> impl Iterator<Item = Overlay> + '_ {
        Overlay::ALL
            .into_iter()
            .filter(|overlay| !matches!(overlay, Overlay::Find | Overlay::Build))
            .filter(|&overlay| self.overlay_open(overlay))
    }

    pub(super) fn execute_from_menu(
        &mut self,
        ctx: &egui::Context,
        command: Command,
        opener: egui::Id,
    ) {
        let open: Vec<_> = self.open_transients().collect();
        self.execute(ctx, command);
        if let Some(overlay) = self
            .open_transients()
            .find(|overlay| !open.contains(overlay))
        {
            remember_opener(ctx, opener, overlay);
        }
    }

    pub(super) fn observe_transient_focus(&self, ctx: &egui::Context) {
        let open: Vec<_> = self.open_transients().collect();
        let focused = ctx.memory(|memory| memory.focused());
        ctx.data_mut(|data| {
            let state = data.get_temp_mut_or_default::<TransientFocus>(transient_focus_id());
            // A nested tool returns to the last focused control in its parent.
            // A replacement inherits the opener of the tool it displaced.
            let mut fallback = state.previous_focus;
            for &(overlay, opener) in state.stack.iter().rev() {
                if open.contains(&overlay) {
                    break;
                }
                fallback = opener;
            }
            state.previous_focus = focused;
            state.stack.retain(|(overlay, _)| open.contains(overlay));
            let explicit = state.requested.take();
            for overlay in open.into_iter().rev() {
                let opener = explicit
                    .filter(|(target, _)| *target == overlay)
                    .map(|(_, id)| id);
                if let Some(position) = state.stack.iter().position(|(open, _)| *open == overlay) {
                    if let Some(opener) = opener {
                        state.stack.remove(position);
                        state.stack.push((overlay, Some(opener)));
                    }
                } else {
                    state.stack.push((overlay, opener.or(fallback)));
                }
            }
        });
    }

    pub(super) fn restore_transient_focus(&mut self, ctx: &egui::Context, overlay: Overlay) {
        let opener = ctx
            .data(|data| {
                data.get_temp::<TransientFocus>(transient_focus_id())
                    .and_then(|state| {
                        state
                            .stack
                            .iter()
                            .find(|(open, _)| *open == overlay)
                            .and_then(|(_, opener)| *opener)
                    })
            })
            .filter(|&id| {
                ctx.read_response(id)
                    .is_some_and(|response| response.enabled())
            });
        self.focus_editor = opener.is_none();
        if let Some(opener) = opener {
            ctx.memory_mut(|memory| memory.request_focus(opener));
        }
    }

    pub(super) fn find_input_focused(&self, ctx: &egui::Context) -> bool {
        self.find_open
            && ctx.memory(|m| {
                m.has_focus(egui::Id::unique(chrome::FIND_INPUT))
                    || self.replace_open && m.has_focus(egui::Id::unique(chrome::REPLACE_INPUT))
            })
    }
    pub(super) fn overlay_open(&self, overlay: Overlay) -> bool {
        match overlay {
            Overlay::PluginResults => self.plugin_services.open,
            Overlay::Remote => self.remote_ui.overlay_open(),
            Overlay::LocalRunReview => self.quality.local_run_review.is_some(),
            Overlay::MarkdownLink => self.markdown.link_review.is_some(),
            Overlay::GitPrompt => self.source_control.prompt.is_some(),
            Overlay::UserGuide => self.guide.open,
            Overlay::Palette => self.palette,
            Overlay::Goto => self.goto_open,
            Overlay::Rename => self.rename_target.is_some(),
            Overlay::Create => self.project.create.is_some(),
            Overlay::FileAction => self.quality.file_action.is_some(),
            Overlay::Completion => self.auto.active(),
            Overlay::MacroName => self.macros.naming.is_some(),
            Overlay::Snippets => self.quality.snippets_open,
            Overlay::Symbols => self.quality.symbols_open,
            Overlay::Encoding => self.quality.encoding_open,
            Overlay::Recent => self.quality.recent_open,
            Overlay::Shelf => self.shelf_open,
            Overlay::Bookmarks => self.bookmarks_open,
            Overlay::ConflictBlocks => self.quality.conflict_draft.is_some(),
            Overlay::Diff => self.quality.diff_open,
            Overlay::FileHistory => self.quality.file_history.is_some(),
            Overlay::Folders => self.quality.folders_open,
            Overlay::Settings => self.quality.settings_open,
            Overlay::About => self.about_open,
            Overlay::Updates => self.updates.open,
            Overlay::Preferences => self.preferences_open,
            Overlay::Notifications => self.notifications.open,
            Overlay::LanguageInfo => {
                self.languages.info.is_some() || self.languages.refactor.visible()
            }
            Overlay::Find => self.find_open,
            Overlay::Build => self
                .visible_panel()
                .is_some_and(|panel| panel != workbench_panel::Panel::Terminal),
        }
    }
    pub(super) fn close_overlay(&mut self, ctx: &egui::Context, overlay: Overlay) {
        match overlay {
            Overlay::PluginResults => self.plugin_services.open = false,
            Overlay::Remote => self.remote_ui.close_overlay(),
            Overlay::LocalRunReview => self.quality.local_run_review = None,
            Overlay::MarkdownLink => self.markdown.link_review = None,
            Overlay::GitPrompt => self.source_control.prompt = None,
            Overlay::UserGuide => self.guide.open = false,
            Overlay::Palette => {
                self.cancel_theme_palette(ctx);
                self.cancel_goto_preview();
                self.palette = false;
            }
            Overlay::Goto => self.goto_open = false,
            Overlay::Rename => self.rename_target = None,
            Overlay::Create => self.project.create = None,
            Overlay::FileAction => self.quality.file_action = None,
            Overlay::Completion => self.auto.dismiss(),
            Overlay::MacroName => self.macros.naming = None,
            Overlay::Snippets => self.quality.snippets_open = false,
            Overlay::Symbols => {
                self.quality.symbols_open = false;
                self.quality.symbols = None;
            }
            Overlay::Encoding => self.quality.encoding_open = false,
            Overlay::Recent => self.quality.recent_open = false,
            Overlay::Shelf => self.shelf_open = false,
            Overlay::Bookmarks => self.bookmarks_open = false,
            Overlay::ConflictBlocks => self.quality.conflict_draft = None,
            Overlay::Diff => self.quality.diff_open = false,
            Overlay::FileHistory => self.quality.file_history = None,
            Overlay::Folders => self.quality.folders_open = false,
            Overlay::Settings => self.quality.settings_open = false,
            Overlay::About => self.about_open = false,
            Overlay::Updates => self.updates.open = false,
            Overlay::Notifications => self.notifications.open = false,
            Overlay::LanguageInfo => {
                self.languages.info = None;
                self.languages.refactor = Default::default();
            }
            Overlay::Preferences => {
                self.preferences_open = false;
                self.key_capture = None;
                self.appearance.save_name = None;
            }
            Overlay::Find => {
                self.find_open = false;
                self.replace_open = false;
                self.find_focus = false;
                self.quality.clear_paged_find();
                self.focus_editor = true;
            }
            Overlay::Build => self.hide_panel(),
        }
    }
    pub(super) fn transient_overlay_open(&self) -> bool {
        self.open_transients().next().is_some()
    }
    /// Close every transient window before opening another. The Find bar is a
    /// panel, not a window, so it stays.
    pub(super) fn close_transient(&mut self, ctx: &egui::Context) {
        for overlay in Overlay::ALL {
            if !matches!(overlay, Overlay::Find | Overlay::Build) {
                self.close_overlay(ctx, overlay);
            }
        }
    }
    fn sidebar_control_focused(&self, ctx: &egui::Context) -> bool {
        use workbench_navigation::Sidebar;

        let primary = workbench_navigation::sidebar_control(ctx, self.sidebar);
        ctx.memory(|memory| {
            let focused = |id| {
                memory
                    .focused()
                    .map_or_else(|| memory.had_focus_last_frame(id), |current| current == id)
            };
            let sidebar = self.sidebar_visible(self.sidebar)
                && match self.sidebar {
                    Sidebar::Files => focused(egui::Id::unique("explorer-tree")),
                    Sidebar::Search => folder_search::FIELDS
                        .into_iter()
                        .map(egui::Id::unique)
                        .any(focused),
                    Sidebar::SourceControl | Sidebar::Remote => primary.is_some_and(focused),
                };
            sidebar
                || (self.command_selected(Command::Outline)
                    && focused(egui::Id::unique("outline-filter")))
        })
    }

    /// Escape closes egui's own popups first, then the topmost overlay, then
    /// the error banner, and finally collapses extra cursors in the editor.
    pub(super) fn escape(&mut self, ctx: &egui::Context) {
        if !ctx.input(|i| i.key_pressed(Key::Escape)) {
            return;
        }
        self.cancel_language_requests();
        // Menus, combo boxes, and context menus dismiss themselves.
        if self.open_menu.is_some() || egui::Popup::is_any_open(ctx) {
            return;
        }
        let previous_top = ctx
            .data(|data| data.get_temp::<TransientFocus>(transient_focus_id()))
            .and_then(|state| {
                state
                    .stack
                    .iter()
                    .rev()
                    .map(|(overlay, _)| *overlay)
                    .find(|&overlay| self.overlay_open(overlay))
            });
        let overlay =
            previous_top.or_else(|| Overlay::ALL.into_iter().find(|&o| self.overlay_open(o)));
        if matches!(overlay, None | Some(Overlay::Find | Overlay::Build))
            && self.sidebar_control_focused(ctx)
        {
            ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
            self.focus_editor = true;
            return;
        }
        if let Some(overlay) = overlay {
            self.close_overlay(ctx, overlay);
            ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
            self.restore_transient_focus(ctx, overlay);
            return;
        }
        if self.dismiss_error() {
            ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
            return;
        }
        if self.snippet.take().is_some() {
            ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
            self.focus_editor = true;
            return;
        }
        if self.opens.pending() {
            self.cancel_opens();
            ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
            self.focus_editor = true;
            return;
        }
        // egui drops focus on Escape before this runs; give it back to the
        // editor so typing continues.
        ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
        if ctx.memory(|m| m.focused().is_none()) {
            self.focus_editor = true;
        }
        let b = &mut self.workspace.open[self.workspace.active];
        if !b.view.selections.is_empty() {
            b.view.selections.clear();
            b.restore_cursor = true;
            self.focus_editor = true;
        }
    }
}
