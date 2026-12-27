//! Compact workbench navigation using the same commands and document state.
use super::*;
use hedit::icons::{self, Icon};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Sidebar {
    #[default]
    Files,
    Search,
    SourceControl,
    Remote,
}

fn focus_request_id() -> egui::Id {
    egui::Id::unique("focus-sidebar-control")
}

fn sidebar_control_id() -> egui::Id {
    egui::Id::unique("sidebar-primary-control")
}

pub(super) fn sidebar_control(ctx: &egui::Context, sidebar: Sidebar) -> Option<egui::Id> {
    ctx.data(|data| data.get_temp::<(Sidebar, egui::Id)>(sidebar_control_id()))
        .and_then(|(view, id)| (view == sidebar).then_some(id))
}

pub(in crate::app) fn focus_sidebar_control(sidebar: Sidebar, response: &egui::Response) {
    let frame = response.ctx.cumulative_frame_nr();
    let requested = response.enabled()
        && response.ctx.data_mut(|data| {
            data.insert_temp(sidebar_control_id(), (sidebar, response.id));
            let id = focus_request_id();
            data.remove_temp::<(Sidebar, u64)>(id)
                .is_some_and(|(requested, at)| {
                    requested == sidebar && frame.saturating_sub(at) <= 1
                })
        });
    if requested {
        response.request_focus();
    }
}

impl HeditApp {
    pub(super) fn sidebar_visible(&self, sidebar: Sidebar) -> bool {
        self.command_selected(Command::Sidebar) && self.sidebar == sidebar
    }

    pub(super) fn show_git_sidebar(&mut self, ctx: &egui::Context) {
        self.sidebar = Sidebar::SourceControl;
        self.settings.show_sidebar = true;
        self.distraction_free = false;
        self.prepare_source_control(ctx);
    }
    pub(super) fn show_search_sidebar(&mut self) {
        if !self.quality.folder_initialized {
            if self.quality.folder_query.is_empty() {
                self.quality.folder_query.clone_from(&self.query);
            }
            self.quality.folder_initialized = true;
        }
        self.sidebar = Sidebar::Search;
        self.settings.show_sidebar = true;
        self.distraction_free = false;
        self.quality.folders_open = false;
        self.quality.folder_focus = true;
        self.focus_editor = false;
    }

    pub(super) fn focus_sidebar(&mut self, ctx: &egui::Context) {
        self.terminal.release_input();
        match self.sidebar {
            Sidebar::Files => {
                self.focus_explorer(ctx);
                return;
            }
            Sidebar::Search => {
                self.show_search_sidebar();
                return;
            }
            Sidebar::SourceControl => self.show_git_sidebar(ctx),
            Sidebar::Remote => self.show_remote_explorer(ctx),
        }
        self.focus_editor = false;
        let frame = ctx.cumulative_frame_nr();
        ctx.data_mut(|data| data.insert_temp(focus_request_id(), (self.sidebar, frame)));
    }

    pub(super) fn activity_bar(&mut self, root: &mut egui::Ui) {
        let context = root.ctx().clone();
        let ctx = &context;
        if !self.settings.show_activity_bar || self.distraction_free {
            return;
        }
        enum Action {
            Sidebar(Sidebar),
            Command(Command),
        }
        let mut action = None;
        let width = (self.settings.ui_font_size + 23.0).max(48.0);
        let side = icons::navigation_size(root);
        // Give up gaps before shrinking a hit target. Scroll if all five cannot fit.
        let gap = ((root.available_height() - 5.0 * side) / 6.0)
            .max(0.0)
            .floor();
        egui::Panel::left("activity-bar")
            .show_separator_line(false)
            .exact_size(width)
            .resizable(false)
            .frame(
                egui::Frame::new()
                    .fill(self.theme.panel.color())
                    .inner_margin(egui::Margin::symmetric(6, gap.min(6.0) as i8)),
            )
            .show(root, |ui| {
                ui.spacing_mut().item_spacing.y = ui.spacing().item_spacing.y.min(gap);
                let height = ui.available_height();
                let actions = |ui: &mut egui::Ui| {
                    let start = ui.cursor().top();
                    if icons::navigation(
                        ui,
                        Icon::Files,
                        "Files",
                        self.sidebar_visible(Sidebar::Files),
                    )
                    .clicked()
                    {
                        action = Some(Action::Sidebar(Sidebar::Files));
                    }
                    let git = ui
                        .add_enabled_ui(self.command_enabled(Command::SourceControl), |ui| {
                            icons::navigation(
                                ui,
                                Icon::SourceControl,
                                "Source Control",
                                self.sidebar_visible(Sidebar::SourceControl),
                            )
                        })
                        .inner;
                    let count = self.source_control.change_count();
                    if count > 0 {
                        let label = if count > 99 {
                            "99+".into()
                        } else {
                            count.to_string()
                        };
                        let painter = ui.painter();
                        let foreground = self.theme.accent_text().color();
                        let text = painter.layout_no_wrap(
                            label,
                            egui::FontId::proportional(10.0),
                            foreground,
                        );
                        let size = text.size() + egui::vec2(7.0, 2.0);
                        let badge = egui::Rect::from_min_size(git.rect.right_bottom() - size, size);
                        painter.rect_filled(badge, 7.0, self.theme.accent.color());
                        painter.galley(badge.center() - text.size() / 2.0, text, foreground);
                    }
                    if git.clicked() {
                        action = Some(Action::Sidebar(Sidebar::SourceControl));
                    }
                    if ui
                        .add_enabled_ui(self.command_enabled(Command::FindFiles), |ui| {
                            icons::navigation(
                                ui,
                                Icon::Search,
                                "Find in files",
                                self.sidebar_visible(Sidebar::Search),
                            )
                        })
                        .inner
                        .clicked()
                    {
                        action = Some(Action::Sidebar(Sidebar::Search));
                    }
                    if icons::navigation(
                        ui,
                        Icon::Remote,
                        "Remote Explorer",
                        self.sidebar_visible(Sidebar::Remote),
                    )
                    .clicked()
                    {
                        action = Some(Action::Sidebar(Sidebar::Remote));
                    }
                    ui.add_space((height - side - (ui.cursor().top() - start)).max(0.0));
                    let settings = ui
                        .add_enabled_ui(self.command_enabled(Command::Settings), |ui| {
                            icons::navigation(ui, Icon::Settings, "Settings", false)
                        })
                        .inner;
                    if settings.clicked() {
                        overlays::record_opener(&settings, overlays::Overlay::Preferences);
                        action = Some(Action::Command(Command::Settings));
                    }
                };
                egui::ScrollArea::vertical()
                    .id_salt("activity-actions")
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                    .show(ui, |ui| ui.vertical_centered(actions));
            });
        match action {
            Some(Action::Sidebar(sidebar)) => {
                if self.sidebar_visible(sidebar) {
                    self.execute(ctx, Command::Sidebar);
                    return;
                }
                match sidebar {
                    Sidebar::Files => {
                        self.sidebar = sidebar;
                        self.settings.show_sidebar = true;
                        self.focus_editor = true;
                    }
                    Sidebar::Search => self.execute(ctx, Command::FindFiles),
                    Sidebar::SourceControl => self.show_git_sidebar(ctx),
                    Sidebar::Remote => self.show_remote_explorer(ctx),
                }
            }
            Some(Action::Command(command)) => self.execute(ctx, command),
            None => {}
        }
    }
    pub(super) fn workspace_header(&mut self, ui: &mut egui::Ui, git: bool) -> Option<bool> {
        if !self.settings.show_activity_bar {
            let mut remote = false;
            let active = (self.sidebar != Sidebar::Remote).then_some(git);
            let selected = ui
                .horizontal(|ui| {
                    let metrics = hedit::ui_style::Metrics::for_ui(ui);
                    let width =
                        (ui.available_width() - metrics.control - ui.spacing().item_spacing.x)
                            .max(1.0);
                    let selected = ui
                        .allocate_ui_with_layout(
                            egui::vec2(width, metrics.toolbar),
                            egui::Layout::left_to_right(egui::Align::Center),
                            |ui| {
                                controls::workspace_switcher(
                                    ui,
                                    &self.theme,
                                    active,
                                    self.command_enabled(Command::SourceControl),
                                    &self.shortcut_text(Command::SourceControl),
                                )
                            },
                        )
                        .inner;
                    remote = icons::toggle(
                        ui,
                        Icon::Remote,
                        "Remote Explorer",
                        self.sidebar == Sidebar::Remote,
                    )
                    .clicked();
                    selected
                })
                .inner;
            if remote {
                self.show_remote_explorer(ui.ctx());
            }
            if selected == Some(false) {
                self.sidebar = Sidebar::Files;
            }
            return selected;
        }
        controls::sidebar_header(
            ui,
            Some(if git { "Source Control" } else { "Files" }),
            |_| {},
        );
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tests::{click_at, frame_size, text_rect};
    fn app() -> (tempfile::TempDir, egui::Context, HeditApp) {
        let dir = tempfile::tempdir().unwrap();
        let (workspace, _) = Workspace::restore(dir.path().join("session")).unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        app.settings.auto_complete = false;
        (dir, ctx, app)
    }
    fn icon(output: &egui::FullOutput, ctx: &egui::Context, icon: Icon) -> egui::Rect {
        output
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Mesh(m) if icon.matches_texture(ctx, m.texture_id) => {
                    let bounds = m.calc_bounds();
                    (bounds.center().x < 48.0 && s.clip_rect.contains_rect(bounds))
                        .then_some(bounds)
                }
                _ => None,
            })
            .expect("visible activity action")
    }
    #[test]
    fn short_activity_bar_preserves_separate_targets_at_large_ui_sizes() {
        let (_dir, ctx, mut app) = app();
        app.settings.ui_font_size = 20.0;
        app.settings.ui_density = hedit::ui_style::Density::Comfortable;
        let size = egui::vec2(440.0, 360.0);
        for _ in 0..3 {
            frame_size(&ctx, &mut app, vec![], size);
        }
        let out = frame_size(&ctx, &mut app, vec![], size);
        let centers = [
            Icon::Files,
            Icon::SourceControl,
            Icon::Search,
            Icon::Remote,
            Icon::Settings,
        ]
        .map(|symbol| icon(&out, &ctx, symbol).center());
        for pair in centers.windows(2) {
            assert!(pair[1].y - pair[0].y >= 36.0, "{centers:?}");
        }
        click_at(&ctx, &mut app, centers[4], size);
        assert!(app.preferences_open);
        assert_ne!(app.sidebar, Sidebar::Remote);
    }

    #[test]
    fn activity_navigation_preserves_documents_and_sidebar_state() {
        let (_dir, ctx, mut app) = app();
        let size = egui::vec2(720.0, 480.0);
        app.workspace.open[0].page.text = "Keep this unsaved note".into();
        app.workspace.edit(0, "").unwrap();
        for _ in 0..3 {
            frame_size(&ctx, &mut app, vec![], size);
        }
        let out = frame_size(&ctx, &mut app, vec![], size);
        assert!(!out
            .shapes
            .iter()
            .any(|s| text_rect(&s.shape, "Remote Explorer").is_some()));
        let files = icon(&out, &ctx, Icon::Files);
        click_at(&ctx, &mut app, files.center(), size);
        assert!(!app.settings.show_sidebar);
        let out = frame_size(&ctx, &mut app, vec![], size);
        click_at(&ctx, &mut app, icon(&out, &ctx, Icon::Files).center(), size);
        assert!(app.settings.show_sidebar);
        let out = frame_size(&ctx, &mut app, vec![], size);
        click_at(
            &ctx,
            &mut app,
            icon(&out, &ctx, Icon::SourceControl).center(),
            size,
        );
        assert_eq!(app.sidebar, Sidebar::SourceControl);
        assert!(!app.source_control.open);
        let out = frame_size(&ctx, &mut app, vec![], size);
        assert!(!out
            .shapes
            .iter()
            .any(|s| text_rect(&s.shape, "Remote Explorer").is_some()));
        click_at(&ctx, &mut app, icon(&out, &ctx, Icon::Files).center(), size);
        assert!(!app.source_control.open);
        assert_eq!(app.active().page.text, "Keep this unsaved note");
    }
    #[test]
    fn active_search_button_hides_and_restores_the_search_sidebar() {
        let (_dir, ctx, mut app) = app();
        let size = egui::vec2(720.0, 480.0);
        app.show_search_sidebar();
        app.quality.folder_query = "saved query".into();
        for expected in [false, true] {
            let out = frame_size(&ctx, &mut app, vec![], size);
            click_at(
                &ctx,
                &mut app,
                icon(&out, &ctx, Icon::Search).center(),
                size,
            );
            assert_eq!(app.sidebar_visible(Sidebar::Search), expected);
            assert_eq!(app.quality.folder_query, "saved query");
        }
    }

    #[test]
    fn focus_sidebar_reopens_the_selected_view_and_focuses_its_filter() {
        let (_dir, ctx, mut app) = app();
        let size = egui::vec2(720.0, 480.0);
        app.show_search_sidebar();
        app.execute(&ctx, Command::Sidebar);
        assert!(!app.sidebar_visible(Sidebar::Search));
        app.execute(&ctx, Command::FocusSidebar);
        frame_size(&ctx, &mut app, vec![], size);
        assert!(app.sidebar_visible(Sidebar::Search));
        assert!(ctx.memory(|memory| memory.has_focus(egui::Id::unique(folder_search::FIELDS[0]))));
    }

    #[test]
    fn activity_bar_can_be_hidden_and_distraction_free_keeps_the_preference() {
        let (_dir, ctx, mut app) = app();
        let size = egui::vec2(720.0, 480.0);
        app.settings.show_activity_bar = false;
        let out = frame_size(&ctx, &mut app, vec![], size);
        assert!(!out.shapes.iter().any(|s|matches!(&s.shape,egui::Shape::Mesh(m) if Icon::Search.matches_texture(&ctx,m.texture_id))));
        app.settings.show_activity_bar = true;
        app.execute(&ctx, Command::DistractionFree);
        let out = frame_size(&ctx, &mut app, vec![], size);
        assert!(!out.shapes.iter().any(|s|matches!(&s.shape,egui::Shape::Mesh(m) if Icon::Search.matches_texture(&ctx,m.texture_id))));
        assert!(app.settings.show_activity_bar);
    }
}
