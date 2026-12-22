use super::*;

/// The Find bar's query field, which keeps focus while stepping through matches.
pub(super) const FIND_INPUT: &str = "find-input";
pub(super) const REPLACE_INPUT: &str = "replace-input";

fn find_field_step(ctx: &egui::Context, id: egui::Id) -> Option<bool> {
    if !ctx.memory(|memory| memory.has_focus(id)) {
        return None;
    }
    [Modifiers::SHIFT, Modifiers::NONE]
        .into_iter()
        .find(|&modifiers| tab_switch::take_exact(ctx, modifiers, Key::Enter))
        .map(|modifiers| modifiers.shift)
}

fn menu_item(ui: &mut egui::Ui, app: &HeditApp, command: Command) -> bool {
    if matches!(command, Command::Gpu | Command::ToolSettings)
        && !hedit::debugger::LOCAL_TOOLS_SUPPORTED
    {
        return false;
    }
    let enabled = app.command_enabled(command);
    // Reserve a layer under the entry so unavailable entries can still show
    // which row the pointer is on; egui gives disabled widgets no hover state.
    let backdrop = ui.painter().add(egui::Shape::Noop);
    let response = ui.add_enabled(
        enabled,
        egui::Button::new(command.label())
            .selected(app.command_selected(command))
            .shortcut_text(app.shortcut_text(command)),
    );
    if !enabled && response.contains_pointer() {
        let hovered = &ui.visuals().widgets.hovered;
        ui.painter().set(
            backdrop,
            egui::Shape::rect_filled(
                response.rect.expand(hovered.expansion),
                hovered.corner_radius,
                app.theme.hover().color().gamma_multiply(0.6),
            ),
        );
    }
    response.clicked()
}
impl HeditApp {
    pub(super) fn chrome(&mut self, root: &mut egui::Ui) {
        let context = root.ctx().clone();
        let ctx = &context;
        self.observe_notifications();
        self.sync_groups();
        self.sync_review_group();
        self.apply_workbench_style(ctx);
        root.reset_style();
        let remote = self.workspace.remote.clone();
        let status = remote.as_deref().map(super::remote::MenuStatus::from);
        self.top_menu_bar(root, status.as_ref());
        self.status_bar(root);
        self.activity_bar(root);
        self.buffer_sidebar(root);
        self.tabs(root);
        self.document_outline(root);
    }
    pub(super) fn top_menu_bar(
        &mut self,
        root: &mut egui::Ui,
        ssh: Option<&super::remote::MenuStatus<'_>>,
    ) {
        let ctx = root.ctx().clone();
        let mut action = None;
        let mut open_menu = None;
        let mut menu_opener = None;
        egui::Panel::top("menu-bar")
            .frame(
                egui::Frame::new()
                    .fill(self.theme.panel.color())
                    .inner_margin(egui::Margin::symmetric(8, 1)),
            )
            .show(root, |ui| {
                self.menu_band(ui, ssh, |app, ui| {
                    if controls::sidebar_button(
                        ui,
                        &app.theme,
                        app.command_selected(Command::Sidebar),
                        &app.shortcut_text(Command::Sidebar),
                    )
                    .clicked()
                    {
                        action = Some(Command::Sidebar);
                    }
                    ui.separator();
                    for (title, groups) in [
                        (
                            "File",
                            vec![
                                vec![
                                    Command::New,
                                    Command::NewWindow,
                                    Command::Open,
                                    Command::OpenFolder,
                                ],
                                vec![Command::ConnectSsh],
                                vec![Command::RefreshFolder, Command::CloseFolder],
                                vec![
                                    Command::Save,
                                    Command::SaveAs,
                                    Command::FileHistory,
                                    Command::Rename,
                                    Command::Encoding,
                                ],
                                vec![Command::OpenRecent],
                                vec![
                                    Command::Close,
                                    Command::CloseAll,
                                    Command::CloseUnmodified,
                                    Command::Reopen,
                                    Command::Shelf,
                                ],
                                if cfg!(target_os = "macos") {
                                    vec![]
                                } else {
                                    vec![Command::Quit]
                                },
                            ],
                        ),
                        ("Edit", vec![]),
                        (
                            "Find",
                            vec![
                                vec![
                                    Command::Find,
                                    Command::Replace,
                                    Command::FindPrevious,
                                    Command::FindFiles,
                                ],
                                vec![
                                    Command::SelectAllMatches,
                                    Command::UseSelectionForFind,
                                    Command::UseSelectionForReplace,
                                    Command::QuickFindNext,
                                    Command::QuickFindPrevious,
                                ],
                            ],
                        ),
                        ("View", vec![]),
                        (
                            "Goto",
                            vec![
                                vec![
                                    Command::Switcher,
                                    Command::Goto,
                                    Command::Symbols,
                                    Command::WorkspaceSymbols,
                                    Command::GotoDefinition,
                                    Command::GotoReferences,
                                    Command::SwitchCounterpart,
                                    Command::OpenFileReference,
                                ],
                                vec![Command::NextTab, Command::PreviousTab, Command::RecentTab],
                                vec![Command::NextChange, Command::PreviousChange],
                                vec![Command::NavBack, Command::NavForward],
                                vec![
                                    Command::Bookmark,
                                    Command::NextBookmark,
                                    Command::PreviousBookmark,
                                    Command::SelectBookmarks,
                                    Command::ClearBookmarks,
                                    Command::Bookmarks,
                                ],
                            ],
                        ),
                        (
                            "Project",
                            vec![
                                vec![
                                    Command::OpenProject,
                                    Command::SaveProject,
                                    Command::SaveProjectAs,
                                    Command::RecentProjects,
                                ],
                                vec![Command::ProjectSettings],
                            ],
                        ),
                        (
                            "Tools",
                            vec![
                                vec![
                                    Command::Palette,
                                    Command::Gpu,
                                    Command::SourceControl,
                                    Command::Terminal,
                                    Command::NewTerminal,
                                    Command::TerminalSettings,
                                    Command::GitDiff,
                                    Command::RevertChange,
                                    Command::CompareDisk,
                                    Command::Complete,
                                    Command::Snippets,
                                ],
                                vec![
                                    Command::RecordMacro,
                                    Command::PlayMacro,
                                    Command::SaveMacro,
                                    Command::RunMacro,
                                ],
                                vec![
                                    Command::Build,
                                    Command::TestAtCursor,
                                    Command::TestFile,
                                    Command::BuildWith,
                                    Command::RunProjectTask,
                                    Command::RerunProjectTask,
                                    Command::CancelBuild,
                                    Command::BuildResults,
                                    Command::NextResult,
                                    Command::PreviousResult,
                                ],
                                vec![
                                    Command::LanguageHover,
                                    Command::LanguageFormat,
                                    Command::LanguageRename,
                                    Command::LanguageQuickFix,
                                    Command::LanguageProblems,
                                    Command::NextProblem,
                                    Command::PreviousProblem,
                                    Command::LanguageRestart,
                                ],
                                vec![Command::Checkpoint],
                            ],
                        ),
                        (
                            "Preferences",
                            vec![vec![
                                Command::Settings,
                                Command::Appearance,
                                Command::ChooseFont,
                                Command::ToolSettings,
                                Command::LanguageServers,
                                Command::KeyBindings,
                            ]],
                        ),
                        (
                            "Help",
                            vec![vec![Command::UserGuide, Command::Updates, Command::About]],
                        ),
                    ] {
                        // egui does not mark the open menu's title, so keep it filled
                        // like a hovered title while its menu is showing.
                        let mut button =
                            egui::Button::new(title).wrap_mode(egui::TextWrapMode::Extend);
                        if app.open_menu == Some(title) {
                            button = button.fill(app.theme.hover().color());
                        }
                        let before = action;
                        let (response, _) =
                            egui::menu::MenuButton::from_button(button).ui(ui, |ui| {
                                // Contents run only while this menu is open.
                                open_menu = Some(title);
                                ui.set_min_width(245.0);
                                if title == "Edit" {
                                    app.edit_menu(ui, &mut action);
                                    return;
                                }
                                if title == "View" {
                                    app.view_menu(ui, &mut action);
                                    return;
                                }
                                for (index, group) in
                                    groups.iter().filter(|g| !g.is_empty()).enumerate()
                                {
                                    if index > 0 {
                                        ui.separator();
                                    }
                                    if group.contains(&Command::LanguageHover) {
                                        ui.menu_button("Language server", |ui| {
                                            for &command in group {
                                                if menu_item(ui, app, command) {
                                                    action = Some(command);
                                                    ui.close();
                                                }
                                            }
                                        });
                                        continue;
                                    }
                                    for &command in group {
                                        if menu_item(ui, app, command) {
                                            action = Some(command);
                                            ui.close();
                                        }
                                    }
                                }
                                if title == "Help" {
                                    ui.separator();
                                    if ui
                                        .hyperlink_to(controls::TIP_LABEL, controls::TIP_URL)
                                        .clicked()
                                    {
                                        ui.close();
                                    }
                                }
                            });
                        if action != before {
                            menu_opener = Some(response.id);
                        }
                    }
                });
            });
        if self.open_menu != open_menu {
            self.open_menu = open_menu;
            ctx.request_repaint();
        }
        if let Some(command) = action {
            if let Some(opener) = menu_opener {
                self.execute_from_menu(&ctx, command, opener);
            } else {
                self.execute(&ctx, command);
            }
        }
    }

    fn menu_band(
        &mut self,
        ui: &mut egui::Ui,
        ssh: Option<&super::remote::MenuStatus<'_>>,
        titles: impl FnOnce(&mut Self, &mut egui::Ui),
    ) {
        egui::MenuBar::new().ui(ui, |ui| {
            if let Some(ssh) = ssh {
                // Reserve space for SSH status before laying out the ordinary menus.
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                    let row_height = ui.spacing().interact_size.y;
                    ui.allocate_ui_with_layout(
                        egui::vec2(ui.available_width(), row_height),
                        egui::Layout::right_to_left(egui::Align::Center),
                        |ui| self.remote_menu(ui, ssh),
                    );
                    ui.allocate_ui_with_layout(
                        egui::vec2(ui.available_width(), row_height),
                        egui::Layout::left_to_right(egui::Align::Center).with_main_wrap(true),
                        |ui| titles(self, ui),
                    );
                });
            } else {
                titles(self, ui);
            }
        });
    }

    fn tabs(&mut self, root: &mut egui::Ui) {
        let context = root.ctx().clone();
        let ctx = &context;
        if !self.settings.show_tab_bar || self.distraction_free || self.panes.mode != 0 {
            return;
        }
        let mut select = None;
        let mut close = None;
        let mut action = None;
        let mut reorder = None;
        let mut promote = None;
        egui::Panel::top("tabs")
            .frame(
                egui::Frame::new()
                    .fill(self.theme.panel.color())
                    .inner_margin(egui::Margin {
                        left: 6,
                        right: 6,
                        top: 2,
                        bottom: 0,
                    }),
            )
            .show(root, |ui| {
                egui::ScrollArea::horizontal()
                    .id_salt("tab-strip")
                    .show_viewport(ui, |ui, viewport| {
                        self.tab_strip.sync(ui, &self.workspace);
                        let visible = self.tab_strip.visible(viewport);
                        let total = self.tab_strip.width();
                        let active = self.workspace.active;
                        let origin = ui.cursor().min;
                        let pdf_selected = self.showing_pdf();
                        if !pdf_selected
                            && self.tab_strip.reveal(
                                self.active().view.id,
                                active,
                                viewport.width(),
                            )
                        {
                            ui.scroll_to_rect(
                                egui::Rect::from_min_max(
                                    origin + egui::vec2(self.tab_strip.offset(active), 0.0),
                                    origin
                                        + egui::vec2(
                                            self.tab_strip.offset(active + 1),
                                            self.tab_strip.height(),
                                        ),
                                ),
                                None,
                            );
                        }
                        ui.set_min_size(egui::vec2(
                            total
                                + 28.0
                                + if self.source_control.review_tab {
                                    160.0
                                } else {
                                    0.0
                                },
                            self.tab_strip.height(),
                        ));
                        ui.spacing_mut().item_spacing.x = 2.0;
                        ui.horizontal(|ui| {
                            ui.add_space(self.tab_strip.offset(visible.start));
                            for index in visible.clone() {
                                let buffer = &self.workspace.open[index];
                                let id = buffer.view.id;
                                let active = index == self.workspace.active
                                    && !self.source_control.open
                                    && !pdf_selected
                                    && !self.showing_pinned_search();
                                let shown = ui
                                    .push_id((id, buffer.page.info.id), |ui| {
                                        self.document_tab(
                                            ui,
                                            index,
                                            active,
                                            self.workspace.can_close(index),
                                            false,
                                        )
                                    })
                                    .inner;
                                if shown.dragged {
                                    self.quality.tab_drag = Some(id);
                                }
                                if shown.promoted {
                                    promote = Some(id);
                                }
                                if shown.selected {
                                    select = Some(index);
                                }
                                if shown.closed {
                                    close = Some(index);
                                }
                                if let Some(command) = shown.command {
                                    if command != Command::Shelf {
                                        select = Some(index);
                                    }
                                    action = Some(command);
                                }
                                if let Some((id, _)) = self.take_tab_drop_at(ui, shown.rect) {
                                    reorder = Some((id, index));
                                }
                                if self.tab_strip.measured(index, shown.rect.width()) {
                                    ui.ctx().request_repaint();
                                }
                            }
                            ui.add_space(total - self.tab_strip.offset(visible.end));
                            self.pdf_tabs(ui, self.panes.focused);
                            self.pinned_search_tab_strip(ui);
                            if self.source_control.review_tab {
                                ui.horizontal(|ui| {
                                    let review =
                                        ui.selectable_label(self.source_control.open, "Git review");
                                    if std::mem::take(&mut self.source_control.reveal_review) {
                                        review.scroll_to_me(Some(egui::Align::Max));
                                    }
                                    if review.clicked() {
                                        self.activate_review();
                                        self.focus_editor = false;
                                    }
                                    if controls::close_button(ui, "Close Git review").clicked() {
                                        self.leave_review();
                                        self.source_control.review_tab = false;
                                        self.focus_editor = true;
                                    }
                                });
                            }

                            if ui
                                .add_enabled_ui(!self.jobs.is_running() && !self.closing, |ui| {
                                    hedit::icons::button(ui, hedit::icons::Icon::Add, "New file")
                                })
                                .inner
                                .on_hover_text(format!(
                                    "New file · {}",
                                    self.shortcut_text(Command::New)
                                ))
                                .clicked()
                            {
                                action = Some(Command::New);
                            }
                        });
                    });
            });
        if !self.jobs.is_running() && !self.closing {
            if let Some(id) = promote {
                self.quality.promote_preview(id);
            }
            if let Some((id, target)) = reorder {
                let active = self.active().view.id;
                if let Some(source) = self.workspace.open.iter().position(|b| b.view.id == id) {
                    let buffer = self.workspace.open.remove(source);
                    self.workspace
                        .open
                        .insert(target.min(self.workspace.open.len()), buffer);
                    self.workspace.active = self
                        .workspace
                        .open
                        .iter()
                        .position(|b| b.view.id == active)
                        .unwrap_or(0);
                    self.changed();
                }
                self.quality.tab_drag = None;
            }
            if let Some(index) = select {
                self.select_tab(index);
                self.focus_editor = true;
            }
            if let Some(index) = close {
                self.request_tab_close(ctx, self.workspace.open[index].view.id);
            }
            if let Some(command) = action {
                self.execute(ctx, command);
            }
        }
    }
    fn status_bar(&mut self, root: &mut egui::Ui) {
        if !self.settings.show_status_bar || self.distraction_free {
            return;
        }
        let ctx = root.ctx().clone();
        let metrics = hedit::ui_style::Metrics::for_ui(root);
        let mut status_action = None;
        let notebook = self.notebook_visible();
        egui::Panel::bottom("status")
            .frame(
                egui::Frame::new()
                    .fill(self.theme.panel.color())
                    .inner_margin(egui::Margin::symmetric(10, 0)),
            )
            .show(root, |ui| {
                let compact = ui.available_width() < 65.0 * metrics.font;
                let icon_only = ui.available_width() < 46.0 * metrics.font;
                ui.spacing_mut().item_spacing.x = metrics.gap;
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    self.recovery_status(ui, icon_only);
                    if !notebook {
                        self.language_menu(ui);
                        self.status_menus(ui, &mut status_action);
                    }
                    if !compact {
                        self.status_services(ui, notebook);
                    }
                    let leading = ui.available_rect_before_wrap();
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        // Selection in a truncated label must stay within the
                        // space left by the encoding, indentation, and EOL controls.
                        ui.set_clip_rect(ui.clip_rect().intersect(leading));
                        ui.set_min_height(metrics.control);
                        self.notification_button(ui);
                        if self.jobs.is_running() {
                            ui.spinner();
                            if ui.small_button("Cancel").clicked() {
                                self.jobs.cancel();
                            }
                        }
                        if self.notice_shown.0 != self.notice {
                            self.notice_shown = (self.notice.clone(), Instant::now());
                        }
                        let age = self.notice_shown.1.elapsed();
                        let notice_visible = age < NOTICE_TIME && self.notice != "Ready.";
                        if notice_visible {
                            ctx.request_repaint_after(NOTICE_TIME - age);
                        }
                        if compact {
                            ui.menu_button("Status", |ui| {
                                self.git_status_controls(ui, &ctx);
                                self.problem_status(ui);
                                self.status_services(ui, notebook);
                                if notice_visible {
                                    ui.label(&self.notice);
                                }
                            });
                        } else {
                            self.git_status_controls(ui, &ctx);
                            self.problem_status(ui);
                        }
                        let buffer = &self.workspace.open[self.workspace.active];
                        let mut detail = format!(
                            "{} · {}",
                            buffer.view.name,
                            format_bytes(buffer.page.info.size)
                        );
                        let mut selection = String::new();
                        let position = if notebook {
                            "Notebook".to_owned()
                        } else {
                            let source = self.projections[self.panes.focused]
                                .source_index(&buffer.page.text);
                            let (line, col) = source.line_column(
                                &buffer.page.text,
                                buffer.view.head,
                                buffer.view.tab_size.unwrap_or(4) as usize,
                            );
                            if let Some((characters, lines)) = source.selection_counts(
                                hedit::advanced::Selection {
                                    anchor: buffer.view.anchor,
                                    head: buffer.view.head,
                                },
                                &buffer.view.selections,
                            ) {
                                detail.push_str(&format!(
                                    "\nSelected: {characters} characters, {lines} lines"
                                ));
                                if !compact {
                                    selection = format!(" · {characters} chars, {lines} lines");
                                }
                            }
                            if !buffer.view.selections.is_empty() {
                                detail.push_str(&format!(
                                    "\n{} cursors",
                                    buffer.view.selections.len() + 1
                                ));
                            }
                            let (line, col) = (line + 1, col + 1);
                            let prefix = if buffer.page.info.paged { "Page " } else { "" };
                            format!("{prefix}Ln {line}, Col {col}{selection}")
                        };
                        if buffer.follow {
                            ui.label(RichText::new("Read only").size(metrics.small))
                                .on_hover_text("Following updates from disk");
                        }
                        ui.add(
                            egui::Label::new(RichText::new(position).size(metrics.small))
                                .truncate(),
                        )
                        .on_hover_text(detail);
                        if notice_visible && !compact {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&self.notice).size(metrics.small).weak(),
                                )
                                .truncate(),
                            )
                            .on_hover_text(&self.notice);
                        }
                    });
                });
            });
        if let Some(command) = status_action {
            self.execute(&ctx, command);
        }
    }

    fn status_services(&mut self, ui: &mut egui::Ui, notebook: bool) {
        if let Some(count) = self.plugin_services.summary() {
            if ui.small_button(format!("Extensions · {count}")).clicked() {
                self.plugin_services.open = true;
            }
        }
        if !notebook {
            self.language_status_button(ui);
        }
    }

    fn recovery_status(&mut self, ui: &mut egui::Ui, icon_only: bool) {
        use hedit::icons::{self, Icon};
        let (label, warning) = match self.workspace.remote.as_ref().map(|remote| remote.status()) {
            Some((false, _, pending, _)) if pending > 0 => {
                ("SSH disconnected, pending edits remain in memory", true)
            }
            Some((false, _, _, _)) => ("SSH disconnected", true),
            Some((true, _, pending, _)) if pending > 0 => {
                ("Waiting for durable SSH host receipts", true)
            }
            Some(_) => ("Recovery durable on SSH host", false),
            None if self.checkpoint_error.is_some() => ("Recovery failed, retry needed", true),
            None if self.closing => ("Finishing recovery", true),
            None if self.checkpoint_pending => ("Checkpointing", true),
            None if self.persisted == self.generation => ("Recovery up to date", false),
            None => ("Recovery pending", true),
        };
        let icon = if warning { Icon::Warning } else { Icon::Check };
        let hint = format!("{label}. Open Recovery settings.");
        let response = if icon_only {
            icons::button(ui, icon, &hint)
        } else {
            let texture = icon.texture(ui.ctx(), 14.0);
            let image = egui::Image::new((texture.id(), egui::Vec2::splat(14.0)));
            ui.add(egui::Button::image_and_text(image, "Recovery").frame(false))
                .on_hover_text(&hint)
        };
        response
            .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), &hint));
        if response.has_focus() && !response.hovered() {
            egui::Tooltip::for_widget(&response).show(|ui| ui.label(&hint));
        }
        if response.clicked() {
            overlays::record_opener(&response, overlays::Overlay::Preferences);
            self.open_preferences(PreferencesPage::Recovery);
        }
    }
    /// Indentation, line ending, and encoding, each clickable, like Sublime.
    fn status_menus(&self, ui: &mut egui::Ui, action: &mut Option<Command>) {
        let muted = controls::readable_text(&self.theme, self.theme.muted, self.theme.panel);
        let small = |text: String| {
            egui::Button::new(
                RichText::new(text)
                    .size((self.settings.ui_font_size - 1.0).max(10.0))
                    .color(muted),
            )
            .frame(false)
        };
        let info = &self.active().page.info;
        if ui
            .add(small(format!(
                "{}{}",
                info.encoding,
                if info.bom { " BOM" } else { "" }
            )))
            .on_hover_text("Reopen or save with another encoding")
            .clicked()
        {
            *action = Some(Command::Encoding);
        }
        egui::menu::MenuButton::from_button(small(info.eol.to_owned()))
            .ui(ui, |ui| {
                for command in [Command::ToLf, Command::ToCrlf] {
                    if menu_item(ui, self, command) {
                        *action = Some(command);
                        ui.close();
                    }
                }
            })
            .0
            .on_hover_text("Line endings");
        let view = &self.active().view;
        let width = view.tab_size.unwrap_or(4);
        let indent = if view.indent.as_deref() == Some("tabs") {
            format!("Tab width: {width}")
        } else {
            format!("Spaces: {width}")
        };
        egui::menu::MenuButton::from_button(small(indent))
            .ui(ui, |ui| {
                ui.set_min_width(220.0);
                for command in [Command::IndentSpaces, Command::IndentTabs] {
                    if menu_item(ui, self, command) {
                        *action = Some(command);
                        ui.close();
                    }
                }
                ui.separator();
                for command in [Command::Indent2, Command::Indent4, Command::Indent8] {
                    if menu_item(ui, self, command) {
                        *action = Some(command);
                        ui.close();
                    }
                }
                ui.separator();
                for command in [Command::DetectIndent, Command::ToSpaces, Command::ToTabs] {
                    if menu_item(ui, self, command) {
                        *action = Some(command);
                        ui.close();
                    }
                }
            })
            .0
            .on_hover_text("Indentation");
    }
    /// Choose the active file's syntax (`None` detects it from the name) and
    /// apply that syntax's formatting rules.
    pub(super) fn set_syntax(&mut self, language: Option<syntax::Language>) {
        if self.workspace.open[self.workspace.active].set_language(language) {
            self.changed();
            self.apply_format_preferences();
        }
    }
    fn language_menu(&mut self, ui: &mut egui::Ui) {
        let buffer = self.active();
        let language = buffer.language();
        let detected = syntax::Language::detect(&buffer.page.info.name);
        let selected = buffer.view.language_override.clone();
        let name = extensions::language_pack_for(&self.extensions, buffer)
            .and_then(extensions::Contribution::language_definition)
            .map_or_else(|| language.label(), |pack| pack.name.as_str());
        let label = if name.chars().count() > 24 {
            format!("{}…", name.chars().take(23).collect::<String>())
        } else {
            name.to_owned()
        };
        enum Choice {
            Builtin(Option<syntax::Language>),
            Pack(String),
        }
        let popup_id = egui::Id::unique("syntax-popup");
        if ui.input(|input| input.key_pressed(Key::Escape)) {
            egui::Popup::close_id(ui.ctx(), popup_id);
        }
        let color = if selected.is_some() {
            self.theme.accent
        } else {
            self.theme.muted
        };
        let color = controls::readable_text(&self.theme, color, self.theme.panel);
        let icon = hedit::icons::Icon::ChevronDown.texture(ui.ctx(), 12.0);
        let chevron = egui::Image::new((icon.id(), egui::Vec2::splat(12.0))).tint(color);
        let response = ui.add(
            egui::Button::new(
                RichText::new(label)
                    .size((self.settings.ui_font_size - 1.0).max(10.0))
                    .color(color),
            )
            .right_text(chevron)
            .frame(false)
            .min_size(egui::vec2(90.0, 22.0))
            .selected(egui::Popup::is_id_open(ui.ctx(), popup_id)),
        );
        if response.clicked() {
            egui::Popup::toggle_id(ui.ctx(), popup_id);
        }
        let first_frame = self.syntax_focus;
        let mut choice = None;
        let height =
            (response.rect.top() - ui.ctx().viewport_rect().top() - 150.0).clamp(80.0, 480.0);
        egui::Popup::from_response(&response)
            .id(popup_id)
            .open_memory(None)
            .align(egui::emath::RectAlign::TOP_START)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                let width = (ui.ctx().viewport_rect().width() - 40.0).clamp(240.0, 380.0);
                ui.set_width(width);
                ui.spacing_mut().interact_size.y = hedit::ui_style::Metrics::for_ui(ui).row;
                ui.style_mut()
                    .text_styles
                    .insert(egui::TextStyle::Button, egui::FontId::proportional(15.0));
                ui.label(RichText::new("Syntax for this file").size(16.0).strong());
                let search_id = egui::Id::unique("syntax-filter");
                if first_frame {
                    ui.memory_mut(|memory| memory.request_focus(search_id));
                    if !ui.is_sizing_pass() {
                        self.syntax_focus = false;
                    }
                }
                let search = ui.add_sized(
                    [width, 30.0],
                    egui::TextEdit::singleline(&mut self.syntax_query)
                        .id(search_id)
                        .hint_text("Filter by language or extension…")
                        .font(egui::FontId::proportional(14.0)),
                );
                let query_changed = self.syntax_query != self.syntax_last_query;
                if query_changed {
                    self.syntax_matches = syntax::Language::ALL
                        .into_iter()
                        .filter(|language| language.matches_query(&self.syntax_query))
                        .collect();
                    self.syntax_last_query.clone_from(&self.syntax_query);
                }
                let matches = &self.syntax_matches;
                let pack_query = self.syntax_query.trim().to_ascii_lowercase();
                let pack_matches: Vec<_> = self
                    .extensions
                    .iter()
                    .filter_map(|pack| {
                        let definition = pack.language_definition()?;
                        (definition.matches_query(&pack_query) || pack.id.contains(&pack_query))
                            .then_some((pack, definition))
                    })
                    .collect();
                let count = matches.len() + pack_matches.len();
                if search.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter)) {
                    ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Enter));
                    match (matches.as_slice(), pack_matches.as_slice()) {
                        ([syntax], []) => choice = Some(Choice::Builtin(Some(*syntax))),
                        ([], [(pack, _)]) => choice = Some(Choice::Pack(pack.id.clone())),
                        _ => search.request_focus(),
                    }
                }
                let automatic = extensions::automatic_language_pack(
                    &self.extensions,
                    &self.active().page.info.name,
                )
                .and_then(extensions::Contribution::language_definition)
                .map_or_else(|| detected.label(), |pack| pack.name.as_str());
                if ui
                    .selectable_label(selected.is_none(), format!("Automatic ({automatic})"))
                    .clicked()
                {
                    choice = Some(Choice::Builtin(None));
                }
                ui.separator();
                let row_height = hedit::ui_style::Metrics::for_ui(ui).row;
                let mut scroll = egui::ScrollArea::vertical()
                    .id_salt("syntax-choices")
                    .max_height(height)
                    .auto_shrink([false, false]);
                if first_frame || query_changed {
                    let offset = if first_frame && self.syntax_query.is_empty() {
                        let id = selected.as_deref().unwrap_or(detected.id());
                        let index = matches
                            .iter()
                            .position(|language| language.id() == id)
                            .or_else(|| {
                                pack_matches
                                    .iter()
                                    .position(|(pack, _)| pack.id == id)
                                    .map(|index| matches.len() + index)
                            })
                            .unwrap_or(0);
                        (index as f32 * (row_height + ui.spacing().item_spacing.y) - height / 2.0)
                            .max(0.0)
                    } else {
                        0.0
                    };
                    scroll = scroll.vertical_scroll_offset(offset);
                }
                if count == 0 {
                    scroll.show(ui, |ui| {
                        ui.label("No matching syntax");
                    });
                } else {
                    scroll.show_rows(ui, row_height, count, |ui, visible| {
                        for index in visible {
                            if let Some(&language) = matches.get(index) {
                                let row = ui
                                    .push_id(language.id(), |ui| {
                                        ui.selectable_label(
                                            selected.as_deref() == Some(language.id()),
                                            language.label(),
                                        )
                                    })
                                    .inner;
                                if row.clicked() {
                                    choice = Some(Choice::Builtin(Some(language)));
                                }
                            } else {
                                let (pack, definition) = pack_matches[index - matches.len()];
                                let row = ui
                                    .push_id(&pack.id, |ui| {
                                        ui.selectable_label(
                                            selected.as_deref() == Some(pack.id.as_str()),
                                            &definition.name,
                                        )
                                        .on_hover_text(&pack.id)
                                    })
                                    .inner;
                                if row.clicked() {
                                    choice = Some(Choice::Pack(pack.id.clone()));
                                }
                            }
                        }
                    });
                }
            });
        if let Some(choice) = choice {
            egui::Popup::close_id(ui.ctx(), popup_id);
            match choice {
                Choice::Builtin(language) => self.set_syntax(language),
                Choice::Pack(id) => self.set_extension_syntax(&id),
            }
            self.focus_editor = true;
        }
        if !egui::Popup::is_id_open(ui.ctx(), popup_id) {
            self.syntax_query.clear();
            self.syntax_focus = true;
        }
        response.on_hover_text(format!(
            "Change syntax · {}\nApplies only to this file and is kept in recovery.",
            if selected.is_some() {
                "manually selected"
            } else {
                "detected from filename"
            },
        ));
    }
    fn buffer_sidebar(&mut self, root: &mut egui::Ui) {
        let context = root.ctx().clone();
        let ctx = &context;
        if !self.settings.show_sidebar || self.distraction_free {
            return;
        }
        if self.sidebar == workbench_navigation::Sidebar::Search {
            self.folder_search_sidebar(root);
            return;
        }
        if self.sidebar == workbench_navigation::Sidebar::SourceControl {
            self.source_control_sidebar(root);
            return;
        }
        let theme = self.theme.clone();
        egui::Panel::left("buffers")
            .default_size(220.0)
            .min_size(140.0)
            .max_size(360.0)
            .frame(controls::sidebar_frame(&theme))
            .show(root, |ui| {
                ui.set_min_width(ui.available_width());
                if self.sidebar == workbench_navigation::Sidebar::Remote {
                    self.ensure_remote_catalog(ctx);
                    if !self.settings.show_activity_bar
                        && self.workspace_header(ui, false) == Some(true)
                    {
                        self.show_git_sidebar(ctx);
                    }
                    self.remote_explorer(ui);
                    return;
                }
                if self.workspace_header(ui, false) == Some(true) {
                    self.show_git_sidebar(ctx);
                }
                ui.spacing_mut().item_spacing.y = 0.0;
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new(format!(
                                "CLOSED FILES    {}",
                                self.workspace.closed.len()
                            ))
                            .size(hedit::ui_style::Metrics::for_ui(ui).small)
                            .color(theme.muted.color()),
                        )
                        .frame(false),
                    )
                    .on_hover_text("Browse and reopen closed files")
                    .clicked()
                {
                    self.shelf_open = true;
                }
                ui.add_enabled_ui(!self.jobs.is_running() && !self.closing, |ui| {
                    self.folder_tree(ui)
                });
            });
    }

    fn step_find_from_panel(&mut self, ctx: &egui::Context, previous: bool) {
        if self.jobs.is_running() || self.closing {
            return;
        }
        if previous {
            self.find_advanced(ctx, true);
        } else {
            self.find(ctx);
        }
    }

    pub(super) fn search_panel(&mut self, root: &mut egui::Ui) {
        let context = root.ctx().clone();
        let ctx = &context;
        self.poll_live_find(ctx);
        if !self.find_open {
            return;
        }
        egui::Panel::bottom("find-panel")
            .frame(
                egui::Frame::new()
                    .fill(self.theme.surface.color())
                    .inner_margin(egui::Margin::symmetric(10, 6)),
            )
            .show(root, |ui| {
                // Wrap whole controls; wrapping checkbox text into the remaining
                // few pixels can grow a narrow panel beyond the viewport.
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                ui.horizontal_wrapped(|ui| {
                    ui.label("Find");
                    let width = (ui.available_width() - 225.0).max(100.0);
                    let input_id = egui::Id::unique(FIND_INPUT);
                    let step = find_field_step(ctx, input_id);
                    let response = bidi_view::field(ui, &mut self.query, |edit| {
                        edit.id(input_id)
                            .return_key(None)
                            .desired_width(width)
                            .hint_text("Search text or regular expression")
                    });
                    if response.changed() {
                        self.find_as_you_type(ctx);
                    }
                    if self.find_focus {
                        response.request_focus();
                        self.find_focus = false;
                    }
                    wrap_search_control(ui, "Find next", 0.0);
                    let clicked = ui
                        .add_enabled(
                            !self.jobs.is_running() && !self.closing,
                            egui::Button::new("Find next"),
                        )
                        .clicked();
                    if let Some(previous) = clicked.then_some(false).or(step) {
                        self.step_find_from_panel(ctx, previous);
                    }
                    ui.toggle_value(&mut self.replace_open, "Replace");
                    if controls::close_button(ui, "Close search · Esc").clicked() {
                        self.close_overlay(ctx, overlays::Overlay::Find);
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    let options = [
                        ui.checkbox(&mut self.quality.options.regex, "Regex"),
                        ui.checkbox(&mut self.quality.options.case_sensitive, "Case sensitive"),
                        ui.checkbox(&mut self.quality.options.whole_word, "Whole words"),
                    ];
                    if options.iter().any(|r| r.changed()) {
                        self.find_as_you_type(ctx);
                    }
                    wrap_search_control(
                        ui,
                        "Selection only",
                        ui.spacing().icon_width + ui.spacing().icon_spacing,
                    );
                    let selection_changed = ui.add_enabled_ui(self.quality.scope.is_some(), |ui| {
                        ui.checkbox(&mut self.quality.selection_only, "Selection only")
                            .changed()
                    });
                    if selection_changed.inner {
                        self.find_as_you_type(ctx);
                    }
                    wrap_search_control(ui, "Previous", 0.0);
                    if ui
                        .add_enabled(
                            !self.jobs.is_running() && !self.closing,
                            egui::Button::new("Previous"),
                        )
                        .clicked()
                    {
                        self.step_find_from_panel(ctx, true);
                    }
                    let status = ui.label(&self.quality.match_status);
                    if let Some(error) = &self.live_find.error {
                        status.on_hover_text(error);
                    }
                });
                if self.replace_open {
                    ui.horizontal_wrapped(|ui| {
                        ui.label("With");
                        let buttons = ["Replace selected", "Replace all"].map(|label| {
                            egui::WidgetText::from(label).into_galley(
                                ui,
                                Some(egui::TextWrapMode::Extend),
                                f32::INFINITY,
                                egui::TextStyle::Button,
                            )
                        });
                        let button_width: f32 = buttons
                            .iter()
                            .map(|text| text.size().x + 2.0 * ui.spacing().button_padding.x)
                            .sum();
                        let margin = egui::Margin::symmetric(4, 2);
                        let width = (ui.available_width()
                            - button_width
                            - 2.0 * ui.spacing().item_spacing.x
                            - margin.sum().x)
                            .max(100.0);
                        let input_id = egui::Id::unique(REPLACE_INPUT);
                        let step = find_field_step(ctx, input_id);
                        bidi_view::field(ui, &mut self.replacement, |edit| {
                            edit.id(input_id)
                                .return_key(None)
                                .desired_width(width)
                                .margin(margin)
                                .hint_text("Replacement text")
                        });
                        if let Some(previous) = step {
                            self.step_find_from_panel(ctx, previous);
                        }
                        wrap_search_control(ui, "Replace selected", 0.0);
                        if ui
                            .add_enabled(
                                self.command_enabled(Command::Replace),
                                egui::Button::new(buttons[0].clone()),
                            )
                            .clicked()
                        {
                            self.replace_selection();
                            self.focus_editor = false;
                        }
                        wrap_search_control(ui, "Replace all", 0.0);
                        if ui
                            .add_enabled(
                                self.command_enabled(Command::Replace),
                                egui::Button::new(buttons[1].clone()),
                            )
                            .clicked()
                        {
                            self.replace_advanced(true);
                            self.focus_editor = false;
                        }
                    });
                }
            });
    }
}

const NOTICE_TIME: std::time::Duration = std::time::Duration::from_secs(5);

fn command_group(
    ui: &mut egui::Ui,
    app: &HeditApp,
    title: &str,
    commands: &[Command],
    action: &mut Option<Command>,
) {
    ui.menu_button(title, |ui| {
        ui.set_min_width(250.0);
        for &command in commands {
            if menu_item(ui, app, command) {
                *action = Some(command);
                ui.close();
            }
        }
    });
}
impl HeditApp {
    fn edit_menu(&self, ui: &mut egui::Ui, action: &mut Option<Command>) {
        for command in [Command::Undo, Command::Redo, Command::WorkspaceUndo] {
            if menu_item(ui, self, command) {
                *action = Some(command);
                ui.close();
            }
        }
        ui.separator();
        for command in [
            Command::Cut,
            Command::Copy,
            Command::Paste,
            Command::PasteIndent,
            Command::PasteHistory,
        ] {
            if menu_item(ui, self, command) {
                *action = Some(command);
                ui.close();
            }
        }
        ui.separator();
        command_group(
            ui,
            self,
            "Selection",
            &[
                Command::SelectAll,
                Command::SelectLine,
                Command::NextOccurrence,
                Command::SkipOccurrence,
                Command::AllOccurrences,
                Command::SplitLines,
                Command::AddCursorAbove,
                Command::AddCursorBelow,
                Command::Rectangle,
                Command::SingleSelection,
                Command::ExpandSelection,
                Command::ExpandToBrackets,
                Command::ExpandToIndentation,
                Command::ExpandToTag,
                Command::JumpToBracket,
                Command::SoftUndo,
                Command::SoftRedo,
            ],
            action,
        );
        command_group(
            ui,
            self,
            "Line",
            &[
                Command::Duplicate,
                Command::DeleteLine,
                Command::InsertBefore,
                Command::InsertAfter,
                Command::MoveUp,
                Command::MoveDown,
                Command::JoinLines,
                Command::DeleteToLineStart,
                Command::DeleteToLineEnd,
                Command::SortLines,
                Command::SortLinesIgnoreCase,
                Command::ReverseLines,
                Command::UniqueLines,
            ],
            action,
        );
        command_group(
            ui,
            self,
            "Text",
            &[
                Command::Uppercase,
                Command::Lowercase,
                Command::TitleCase,
                Command::SwapCase,
                Command::Transpose,
                Command::WrapLines,
                Command::Reindent,
                Command::TrimWhitespace,
            ],
            action,
        );
        command_group(
            ui,
            self,
            "Line endings",
            &[Command::ToLf, Command::ToCrlf],
            action,
        );
        ui.menu_button("Indentation", |ui| {
            egui::ScrollArea::vertical()
                .id_salt("indent-menu-scroll")
                .max_height((ui.ctx().viewport_rect().height() - 70.0).max(140.0))
                .show(ui, |ui| {
                    for commands in [
                        &[Command::Indent, Command::Unindent][..],
                        &[Command::IndentSpaces, Command::IndentTabs][..],
                        &[Command::Indent2, Command::Indent4, Command::Indent8][..],
                        &[Command::ToSpaces, Command::ToTabs][..],
                        &[
                            Command::AutoIndent,
                            Command::SmartIndent,
                            Command::SoftTabs,
                            Command::DetectIndent,
                        ][..],
                    ] {
                        for &command in commands {
                            if menu_item(ui, self, command) {
                                *action = Some(command);
                                ui.close();
                            }
                        }
                        ui.separator();
                    }
                });
        });
        ui.separator();
        for command in [Command::ToggleComment, Command::ToggleBlockComment] {
            if menu_item(ui, self, command) {
                *action = Some(command);
                ui.close();
            }
        }
    }
    fn view_menu(&self, ui: &mut egui::Ui, action: &mut Option<Command>) {
        command_group(
            ui,
            self,
            "Markdown",
            &[
                Command::MarkdownSource,
                Command::MarkdownSplit,
                Command::MarkdownPreview,
                Command::MarkdownRefresh,
            ],
            action,
        );
        command_group(
            ui,
            self,
            "Layout",
            &[
                Command::SinglePane,
                Command::SplitColumns,
                Command::Columns3,
                Command::Columns4,
                Command::SplitRows,
                Command::Rows3,
                Command::Grid,
                Command::FocusPane,
                Command::MovePane,
            ],
            action,
        );
        command_group(
            ui,
            self,
            "Code folding",
            &[
                Command::Fold,
                Command::Unfold,
                Command::FoldAll,
                Command::FoldLevel1,
                Command::FoldLevel2,
                Command::FoldLevel3,
                Command::UnfoldAll,
            ],
            action,
        );
        command_group(
            ui,
            self,
            "Side bar",
            &[
                Command::FocusExplorer,
                Command::FocusSearch,
                Command::Sidebar,
                Command::FolderSidebar,
            ],
            action,
        );
        command_group(
            ui,
            self,
            "Panel",
            &[
                Command::Notifications,
                Command::TogglePanel,
                Command::MaximizePanel,
                Command::FocusEditor,
                Command::FocusTerminal,
                Command::LanguageProblems,
                Command::BuildResults,
                Command::Terminal,
            ],
            action,
        );
        command_group(
            ui,
            self,
            "Editor",
            &[
                Command::Tabs,
                Command::Breadcrumbs,
                Command::Outline,
                Command::StatusBar,
                Command::LineNumbers,
                Command::CurrentLine,
                Command::Whitespace,
                Command::IndentGuides,
                Command::Minimap,
                Command::StickyScope,
                Command::InlayHints,
                Command::Wrap,
                Command::ToggleSpellCheck,
                Command::NextMisspelling,
                Command::PreviousMisspelling,
            ],
            action,
        );
        command_group(
            ui,
            self,
            "Font size",
            &[Command::ZoomIn, Command::ZoomOut, Command::ResetZoom],
            action,
        );
        command_group(
            ui,
            self,
            "Ruler",
            &[
                Command::RulerNone,
                Command::Ruler80,
                Command::Ruler100,
                Command::Ruler120,
            ],
            action,
        );
        command_group(
            ui,
            self,
            "Word wrap column",
            &[
                Command::WrapWindow,
                Command::Wrap80,
                Command::Wrap100,
                Command::Wrap120,
            ],
            action,
        );
        ui.separator();
        for command in [
            Command::Fullscreen,
            Command::DistractionFree,
            Command::Follow,
        ] {
            if menu_item(ui, self, command) {
                *action = Some(command);
                ui.close();
            }
        }
    }
}

// Enabled scopes paint their child before the wrapping parent allocates it.
// Move the cursor first so compound controls never paint past the right edge.
fn wrap_search_control(ui: &mut egui::Ui, label: &str, extra: f32) {
    let width = egui::WidgetText::from(label)
        .into_galley(
            ui,
            Some(egui::TextWrapMode::Extend),
            f32::INFINITY,
            egui::TextStyle::Button,
        )
        .size()
        .x
        + 2.0 * ui.spacing().button_padding.x
        + extra;
    if ui.available_size_before_wrap().x < width {
        ui.end_row();
    }
}
