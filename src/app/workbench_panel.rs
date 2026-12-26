//! A single bottom region. Visibility never owns a shell, build, or diagnostic.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Panel {
    Problems,
    Output,
    Terminal,
}

impl Panel {
    const ALL: [Self; 3] = [Self::Problems, Self::Output, Self::Terminal];

    fn label(self) -> &'static str {
        match self {
            Self::Problems => "Problems",
            Self::Output => "Output",
            Self::Terminal => "Terminal",
        }
    }
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum OutputChannel {
    #[default]
    Build,
    Ssh,
}
impl OutputChannel {
    fn label(self) -> &'static str {
        match self {
            Self::Build => "Build",
            Self::Ssh => "SSH",
        }
    }
}

const PANEL_ID: &str = "workbench-panel";
const MAXIMIZED_PANEL_ID: &str = "workbench-panel-maximized";

pub(super) struct State {
    active: Option<Panel>,
    pub last: Panel,
    pub maximized: bool,
    output: OutputChannel,
}
impl Default for State {
    fn default() -> Self {
        Self {
            active: None,
            last: Panel::Problems,
            maximized: false,
            output: OutputChannel::Build,
        }
    }
}

impl HeditApp {
    pub(super) fn active_panel(&self) -> Option<Panel> {
        self.panel_state.active.filter(|&panel| {
            panel != Panel::Terminal
                || (cfg!(feature = "terminal") && self.settings.terminal_enabled)
        })
    }

    pub(super) fn visible_panel(&self) -> Option<Panel> {
        self.active_panel().filter(|_| !self.distraction_free)
    }

    pub(super) fn set_panel(&mut self, panel: Panel) {
        self.panel_state.active = Some(panel);
        self.panel_state.last = panel;
        if panel != Panel::Terminal {
            self.terminal.release_input();
            self.focus_editor = true;
        }
    }

    pub(super) fn toggle_panel(&mut self, panel: Panel) {
        if self.visible_panel() == Some(panel) {
            self.hide_panel();
        } else {
            self.distraction_free = false;
            self.set_panel(panel);
        }
    }

    pub(super) fn show_ssh_output(&mut self) {
        self.distraction_free = false;
        self.panel_state.output = OutputChannel::Ssh;
        self.set_panel(Panel::Output);
    }

    pub(super) fn show_build_output(&mut self) {
        self.panel_state.output = OutputChannel::Build;
        self.set_panel(Panel::Output);
    }

    pub(super) fn hide_panel(&mut self) {
        self.panel_state.active = None;
        self.terminal.release_input();
        self.focus_editor = true;
    }

    pub(super) fn close_terminal_panel(&mut self) {
        if self.panel_state.active == Some(Panel::Terminal) {
            self.hide_panel();
        }
    }

    pub(super) fn toggle_last_panel(&mut self, ctx: &egui::Context) {
        if self.visible_panel().is_some() {
            self.hide_panel();
            return;
        }
        self.distraction_free = false;
        if self.active_panel().is_some() {
            return;
        }
        match self.panel_state.last {
            Panel::Terminal if cfg!(feature = "terminal") && self.settings.terminal_enabled => {
                self.toggle_terminal(ctx)
            }
            Panel::Terminal => self.set_panel(Panel::Problems),
            panel => self.set_panel(panel),
        }
    }
    pub(super) fn maximize_panel(&mut self, ctx: &egui::Context) {
        self.distraction_free = false;
        if self.active_panel().is_none() {
            self.toggle_last_panel(ctx);
        }
        self.panel_state.maximized = !self.panel_state.maximized;
    }
    pub(super) fn focus_editor_command(&mut self, ctx: &egui::Context) {
        self.terminal.release_input();
        self.focus_editor = true;
        ctx.memory_mut(|m| m.request_focus(self.editor_id()));
    }
    pub(super) fn focus_terminal_command(&mut self, ctx: &egui::Context) {
        if !cfg!(feature = "terminal") || !self.settings.terminal_enabled {
            self.notice = "Enable the integrated terminal in Settings first.".into();
            return;
        }
        self.distraction_free = false;
        if self.active_panel() != Some(Panel::Terminal) {
            self.toggle_terminal(ctx);
        }
        #[cfg(feature = "terminal")]
        {
            self.terminal.focus = true;
            self.focus_editor = false;
            ctx.memory_mut(|m| m.request_focus(self.terminal.input_id()));
        }
    }
    pub(super) fn workbench_panel(&mut self, root: &mut egui::Ui) {
        let context = root.ctx().clone();
        let ctx = &context;
        let Some(panel) = self.visible_panel() else {
            self.terminal.release_input();
            let terminal = self.terminal.input_id();
            ctx.memory_mut(|memory| {
                if memory.has_focus(terminal) {
                    memory.surrender_focus(terminal);
                    self.focus_editor = true;
                }
            });
            return;
        };
        let mut select = None;
        let mut hide = false;
        let mut maximize = false;
        let mut output = self.panel_state.output;
        let maximized = self.panel_state.maximized;
        // Keep the user's resizable height in egui's normal panel. The fixed
        // size gets a separate ID, while the widgets share focus and scroll state.
        let contents = root.scope_id().with("workbench-panel-contents");
        let builder = if maximized {
            egui::Panel::bottom(MAXIMIZED_PANEL_ID)
                .resizable(false)
                .exact_size((root.available_rect_before_wrap().height() - 40.0).max(90.0))
        } else {
            egui::Panel::bottom(PANEL_ID)
                .resizable(true)
                .default_size(230.0)
                .size_range(90.0..=(ctx.viewport_rect().height() * 0.6).max(100.0))
        };
        builder
            .frame(
                egui::Frame::new()
                    .fill(self.theme.surface.color())
                    .inner_margin(egui::Margin::symmetric(10, 4)),
            )
            .show(root, |ui| {
                ui.set_min_height(ui.available_height());
                let ui = &mut ui.new_child(egui::UiBuilder::new().scope_id(contents));
                let metrics = hedit::ui_style::Metrics::for_ui(ui);
                let compact = ui.available_width() < 36.0 * metrics.font;
                let wrap_toolbar = compact
                    && ui.available_width()
                        < ui.spacing().combo_width
                            + 2.0 * (metrics.control + ui.spacing().item_spacing.x);
                let maximize_label = if maximized {
                    "Restore panel"
                } else {
                    "Maximize panel"
                };
                let terminal_available =
                    cfg!(feature = "terminal") && self.settings.terminal_enabled;
                let choose_tab = |ui: &mut egui::Ui| {
                    let mut selected = None;
                    for tab in Panel::ALL {
                        let response = ui.add_enabled(
                            tab != Panel::Terminal || terminal_available,
                            egui::Button::selectable(panel == tab, tab.label()),
                        );
                        controls::focus_outline(ui, &response);
                        if response.clicked() {
                            selected =
                                Some((tab, response.clicked_by(egui::PointerButton::Primary)));
                        }
                    }
                    selected
                };
                let choose_channel = |ui: &mut egui::Ui, output: &mut OutputChannel| {
                    for channel in [OutputChannel::Build, OutputChannel::Ssh] {
                        if ui
                            .selectable_value(output, channel, channel.label())
                            .clicked()
                        {
                            ui.close();
                        }
                    }
                };
                let show_tabs = |ui: &mut egui::Ui| {
                    if compact {
                        let choices = egui::ComboBox::from_id_salt("workbench-panel-tabs")
                            .selected_text(panel.label())
                            .width(ui.available_width().min(ui.spacing().combo_width))
                            .truncate()
                            .show_ui(ui, |ui| {
                                let selection = choose_tab(ui);
                                if selection.is_some() {
                                    ui.close();
                                }
                                selection
                            });
                        select = choices.inner.flatten();
                        if matches!(select, Some((_, false))) {
                            choices.response.request_focus();
                        }
                        ctx.accesskit_node_builder(choices.response.id, |node| {
                            node.set_label("Workbench panel");
                        });
                        choices.response.on_hover_text("Workbench panel");
                    } else {
                        select = choose_tab(ui);
                    }
                };
                let show_actions = |ui: &mut egui::Ui| {
                    hide = controls::close_button(ui, "Hide panel").clicked();
                    if compact {
                        let menu =
                            hedit::icons::button(ui, hedit::icons::Icon::More, "Panel options");
                        egui::Popup::menu(&menu).show(|ui| {
                            maximize = ui.button(maximize_label).clicked();
                            if maximize {
                                ui.close();
                            }
                            if panel == Panel::Output {
                                ui.separator();
                                ui.label("Output channel");
                                choose_channel(ui, &mut output);
                            }
                        });
                        return;
                    }
                    maximize = controls::secondary_button(ui, maximize_label, true).clicked();
                    if panel == Panel::Output {
                        let channel = egui::ComboBox::from_id_salt("output-channel")
                            .selected_text(output.label())
                            .show_ui(ui, |ui| choose_channel(ui, &mut output))
                            .response;
                        ctx.accesskit_node_builder(channel.id, |node| {
                            node.set_label("Output channel");
                        });
                        channel.on_hover_text("Output channel");
                    }
                };
                if wrap_toolbar {
                    ui.horizontal(show_tabs);
                    ui.allocate_ui_with_layout(
                        egui::vec2(ui.available_width(), metrics.control),
                        egui::Layout::right_to_left(egui::Align::Center).with_main_wrap(true),
                        show_actions,
                    );
                } else {
                    egui::containers::Sides::new()
                        .shrink_left()
                        .truncate()
                        .show(ui, show_tabs, show_actions);
                }
                ui.separator();
                match panel {
                    Panel::Output => {
                        self.panel_state.output = output;
                        match output {
                            OutputChannel::Build => self.build_contents(ui),
                            OutputChannel::Ssh => self.ssh_output_contents(ui),
                        }
                    }
                    Panel::Problems => {
                        self.problems_contents(ui);
                    }
                    Panel::Terminal => self.terminal_contents(ui),
                }
            });
        if maximize {
            self.maximize_panel(ctx);
        }
        if hide {
            self.hide_panel();
        } else if let Some((tab, clicked_with_pointer)) = select {
            if tab == Panel::Terminal {
                if panel != tab {
                    self.toggle_terminal(ctx);
                }
            } else {
                self.set_panel(tab);
                // Keyboard activation leaves focus on the toolbar tab.
                self.focus_editor = clicked_with_pointer;
            }
        }
        if self.visible_panel() != Some(Panel::Terminal) {
            ctx.memory_mut(|m| m.surrender_focus(self.terminal.input_id()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tests::{click_label, frame, key, text_rect};

    #[test]
    fn tab_switches_and_escape_keep_the_editor_and_output_intact() {
        let dir = tempfile::tempdir().unwrap();
        let (workspace, _) = Workspace::restore(dir.path().join("session")).unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        app.workspace.open[0].page.text = "Keep this editor draft".into();
        app.workspace.edit(0, "").unwrap();
        let id = app.active().view.id;
        app.build.output = "Only visible in Output\n".into();
        app.execute(&ctx, Command::BuildResults);
        for _ in 0..3 {
            frame(&ctx, &mut app, vec![]);
        }
        let out = frame(&ctx, &mut app, vec![]);
        assert!(out
            .shapes
            .iter()
            .any(|s| text_rect(&s.shape, "Only visible in Output").is_some()));
        click_label(&ctx, &mut app, "Problems");
        assert_eq!(app.active_panel(), Some(Panel::Problems));
        let out = frame(&ctx, &mut app, vec![]);
        assert!(!out
            .shapes
            .iter()
            .any(|s| text_rect(&s.shape, "Only visible in Output").is_some()));
        click_label(&ctx, &mut app, "Output");
        assert_eq!(app.active_panel(), Some(Panel::Output));
        assert_eq!(app.build.output, "Only visible in Output\n");
        let output_tab = ctx
            .interaction_snapshot(|snapshot| snapshot.clicked)
            .unwrap();
        app.execute(&ctx, Command::LanguageProblems);
        frame(&ctx, &mut app, vec![]);
        ctx.memory_mut(|memory| memory.request_focus(output_tab));
        frame(&ctx, &mut app, vec![key(Key::Enter, Modifiers::NONE)]);
        assert_eq!(app.active_panel(), Some(Panel::Output));
        assert!(ctx.memory(|memory| memory.has_focus(output_tab)));
        app.execute(&ctx, Command::LanguageProblems);
        frame(&ctx, &mut app, vec![key(Key::Escape, Modifiers::NONE)]);
        assert_eq!(app.active_panel(), None);
        assert_eq!(app.active().view.id, id);
        assert_eq!(app.active().page.text, "Keep this editor draft");
        #[cfg(feature = "terminal")]
        assert!(
            app.terminal.tabs.is_empty(),
            "Visiting Problems and Output never starts a shell"
        );
    }
}
#[cfg(test)]
mod interaction_tests {
    use super::*;
    use crate::app::tests::{click_at, frame, frame_size, key, text_rect};
    fn fixture() -> (tempfile::TempDir, egui::Context, HeditApp) {
        let dir = tempfile::tempdir().unwrap();
        settings_store::TEST_CONFIG_DIR.with(|d| *d.borrow_mut() = Some(dir.path().join("config")));
        let (workspace, _) = Workspace::restore(dir.path().join("session")).unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        app.choose_terminal(false);
        (dir, ctx, app)
    }
    fn panel_rect(ctx: &egui::Context, panel: &str) -> egui::Rect {
        egui::containers::panel::PanelState::load(ctx, ctx.viewport_id().root_ui_id().with(panel))
            .unwrap()
            .outer_rect
    }

    #[test]
    fn last_panel_toggle_preserves_output_and_uses_problems_when_terminal_is_disabled() {
        let (_dir, ctx, mut app) = fixture();
        app.build.output = "preserved".into();
        app.set_panel(Panel::Output);
        app.toggle_last_panel(&ctx);
        assert_eq!(app.active_panel(), None);
        app.toggle_last_panel(&ctx);
        assert_eq!(app.active_panel(), Some(Panel::Output));
        assert_eq!(app.build.output, "preserved");
        app.hide_panel();
        app.panel_state.last = Panel::Terminal;
        app.toggle_last_panel(&ctx);
        assert_eq!(app.active_panel(), Some(Panel::Problems));
        #[cfg(feature = "terminal")]
        assert!(app.terminal.tabs.is_empty());
    }
    #[test]
    fn distraction_free_hides_and_restores_output_without_discarding_it() {
        let (_dir, ctx, mut app) = fixture();
        app.build.output = "retained workbench output".into();
        app.show_build_output();
        let has_output = |output: &egui::FullOutput| {
            output
                .shapes
                .iter()
                .any(|shape| text_rect(&shape.shape, "retained workbench output").is_some())
        };
        assert!(has_output(&frame(&ctx, &mut app, vec![])));
        assert!(app.command_selected(Command::BuildResults));
        app.execute(&ctx, Command::DistractionFree);
        assert!(!has_output(&frame(&ctx, &mut app, vec![])));
        assert_eq!(app.active_panel(), Some(Panel::Output));
        assert!(!app.command_selected(Command::BuildResults));
        app.execute(&ctx, Command::DistractionFree);
        assert!(has_output(&frame(&ctx, &mut app, vec![])));

        for command in [
            Command::TogglePanel,
            Command::BuildResults,
            Command::MaximizePanel,
        ] {
            app.execute(&ctx, Command::DistractionFree);
            assert!(!has_output(&frame(&ctx, &mut app, vec![])));
            app.execute(&ctx, command);
            assert!(has_output(&frame(&ctx, &mut app, vec![])), "{command:?}");
            assert!(!app.distraction_free);
        }
        assert!(app.panel_state.maximized);
    }

    #[test]
    fn escape_from_settings_restores_search_field_focus() {
        let (_dir, ctx, mut app) = fixture();
        app.show_search_sidebar();
        frame(&ctx, &mut app, vec![]);
        let search = egui::Id::unique(folder_search::FIELDS[0]);
        assert!(ctx.memory(|memory| memory.has_focus(search)));
        app.open_preferences(PreferencesPage::General);
        frame(&ctx, &mut app, vec![]);
        assert!(!ctx.memory(|memory| memory.has_focus(search)));
        frame(&ctx, &mut app, vec![key(Key::Escape, Modifiers::NONE)]);
        assert!(!app.preferences_open);
        assert!(ctx.memory(|memory| memory.has_focus(search)));
    }

    #[test]
    fn panel_pickers_announce_their_purpose_and_current_value() {
        let (_dir, ctx, mut app) = fixture();
        ctx.enable_accesskit();
        app.settings.ui_font_size = 20.0;
        app.settings.show_sidebar = false;
        app.show_build_output();
        for (width, name, value) in [
            (1280.0, "Output channel", "Build"),
            (480.0, "Workbench panel", "Output"),
        ] {
            let size = egui::vec2(width, 540.0);
            frame_size(&ctx, &mut app, vec![], size);
            let output = frame_size(&ctx, &mut app, vec![], size);
            let tree = output.platform_output.accesskit_update.unwrap();
            assert!(
                tree.nodes.iter().any(|(_, node)| {
                    node.role() == egui::Role::ComboBox
                        && node.label() == Some(name)
                        && node.value() == Some(value)
                }),
                "{name} should expose {value}"
            );
        }
    }

    #[test]
    fn narrow_panel_keeps_options_visible_and_activatable_at_large_font_size() {
        let (_dir, ctx, mut app) = fixture();
        let size = egui::vec2(720.0, 480.0);
        app.settings.ui_font_size = 20.0;
        app.settings.show_outline = true;
        app.show_build_output();
        frame_size(&ctx, &mut app, vec![], size);
        let sidebar_id = ctx.viewport_id().root_ui_id().with("buffers");
        let mut sidebar = egui::containers::panel::PanelState::load(&ctx, sidebar_id).unwrap();
        sidebar.outer_rect.max.x = sidebar.outer_rect.min.x + 360.0;
        ctx.data_mut(|d| d.insert_persisted(sidebar_id, sidebar));
        let output = frame_size(&ctx, &mut app, vec![], size);
        let panel = panel_rect(&ctx, PANEL_ID);
        assert!(
            panel.width() <= 100.0,
            "expected a very narrow panel: {panel:?}"
        );
        let options = output
            .shapes
            .iter()
            .find_map(|shape| {
                let egui::Shape::Mesh(mesh) = &shape.shape else {
                    return None;
                };
                let bounds = mesh.calc_bounds();
                (hedit::icons::Icon::More.matches_texture(&ctx, mesh.texture_id)
                    && shape.clip_rect.contains_rect(bounds)
                    && panel.contains_rect(bounds))
                .then_some(bounds.center())
            })
            .expect("visible panel options");
        let picker = output
            .shapes
            .iter()
            .find_map(|shape| {
                text_rect(&shape.shape, "Output").filter(|&rect| {
                    panel.contains_rect(rect) && shape.clip_rect.contains_rect(rect)
                })
            })
            .expect("visible panel picker");
        assert!(picker.bottom() < options.y);
        click_at(&ctx, &mut app, picker.center(), size);
        let output = frame_size(&ctx, &mut app, vec![], size);
        let problems = output
            .shapes
            .iter()
            .find_map(|shape| {
                text_rect(&shape.shape, "Problems")
                    .filter(|&rect| shape.clip_rect.contains_rect(rect))
            })
            .expect("Problems choice fits in the panel picker");
        click_at(&ctx, &mut app, problems.center(), size);
        assert_eq!(app.visible_panel(), Some(Panel::Problems));
        app.execute(&ctx, Command::BuildResults);
        frame_size(&ctx, &mut app, vec![], size);
        click_at(&ctx, &mut app, options, size);
        let output = frame_size(&ctx, &mut app, vec![], size);
        let maximize = output
            .shapes
            .iter()
            .find_map(|shape| {
                text_rect(&shape.shape, "Maximize panel")
                    .filter(|&rect| shape.clip_rect.contains_rect(rect))
            })
            .expect("maximize action fits in the options menu");
        click_at(&ctx, &mut app, maximize.center(), size);
        assert!(app.panel_state.maximized);
        assert_eq!(app.visible_panel(), Some(Panel::Output));
    }

    #[test]
    fn maximize_restore_and_hide_keep_the_normal_height_and_active_document() {
        let (_dir, ctx, mut app) = fixture();
        let id = app.active().view.id;
        app.set_panel(Panel::Output);
        for _ in 0..3 {
            frame(&ctx, &mut app, vec![]);
        }
        let height = panel_rect(&ctx, PANEL_ID).height();
        app.maximize_panel(&ctx);
        frame(&ctx, &mut app, vec![]);
        assert!(app.panel_state.maximized);
        assert_eq!(panel_rect(&ctx, PANEL_ID).height(), height);
        let maximized = panel_rect(&ctx, MAXIMIZED_PANEL_ID).height();
        assert!(maximized > height);
        app.hide_panel();
        app.toggle_last_panel(&ctx);
        assert!(app.panel_state.maximized);
        app.maximize_panel(&ctx);
        for _ in 0..3 {
            frame(&ctx, &mut app, vec![]);
        }
        assert!(!app.panel_state.maximized);
        let restored = panel_rect(&ctx, PANEL_ID).height();
        assert!((restored - height).abs() < 3.0, "{restored} vs {height}");
        assert_eq!(app.active().view.id, id);
    }

    #[test]
    fn maximizing_before_first_show_preserves_the_saved_panel_height() {
        let (_dir, ctx, mut app) = fixture();
        // Simulate a previous session whose user resized the panel. This app
        // has not yet rendered the normal panel or measured its height.
        let _ = crate::app::tests::run_pass(&ctx, Default::default(), |ctx| {
            ctx.root_ui(|root| {
                egui::Panel::bottom(PANEL_ID)
                    .exact_size(315.0)
                    .show(root, |_| {});
            });
        });
        let saved = panel_rect(&ctx, PANEL_ID).height();
        assert!((saved - 315.0).abs() < 1.0);
        app.show_build_output();
        app.maximize_panel(&ctx);
        frame(&ctx, &mut app, vec![]);
        assert!(panel_rect(&ctx, MAXIMIZED_PANEL_ID).height() > saved);
        app.maximize_panel(&ctx);
        frame(&ctx, &mut app, vec![]);
        assert!((panel_rect(&ctx, PANEL_ID).height() - saved).abs() < 1.0);
    }

    #[test]
    fn maximize_and_restore_keep_the_problems_filter_focused() {
        let (_dir, ctx, mut app) = fixture();
        app.set_panel(Panel::Problems);
        frame(&ctx, &mut app, vec![]);
        crate::app::tests::click_label(&ctx, &mut app, "Filter message, file or source");
        let filter = ctx.memory(|m| m.focused()).expect("focused filter");
        assert_ne!(filter, app.editor_id());
        // TextEdit still paints its hint on the first keystroke. Start a query
        // before resizing and check both its contents and focus at each size.
        frame(&ctx, &mut app, vec![egui::Event::Text("nee".into())]);
        for _ in 0..2 {
            app.maximize_panel(&ctx);
            let output = frame(&ctx, &mut app, vec![]);
            assert!(ctx.memory(|m| m.has_focus(filter)));
            assert!(output
                .shapes
                .iter()
                .any(|s| text_rect(&s.shape, "nee").is_some()));
        }
        let output = frame(&ctx, &mut app, vec![egui::Event::Text("dle".into())]);
        assert!(output
            .shapes
            .iter()
            .any(|s| text_rect(&s.shape, "needle").is_some()));
        assert!(app.active().page.text.is_empty());
    }

    #[test]
    fn focus_commands_preserve_search_inputs_panel_and_editor_text() {
        let (_dir, ctx, mut app) = fixture();
        app.quality.folder_query = "keep query".into();
        app.quality.folder_initialized = true;
        app.set_panel(Panel::Output);
        app.execute(&ctx, Command::FocusExplorer);
        assert_eq!(
            ctx.memory(|m| m.focused()),
            Some(egui::Id::unique("explorer-tree"))
        );
        app.execute(&ctx, Command::FocusSearch);
        assert_eq!(app.sidebar, workbench_navigation::Sidebar::Search);
        assert_eq!(app.quality.folder_query, "keep query");
        app.execute(&ctx, Command::FocusEditor);
        assert!(app.focus_editor);
        assert_eq!(app.active_panel(), Some(Panel::Output));
        assert!(app.active().page.text.is_empty());
    }
}
