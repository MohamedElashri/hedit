//! Folder search: fixed controls and footer, with one bounded results area.
use super::*;
use hedit::search;

pub(super) const FIELDS: [&str; 3] = ["folders-find", "folders-replace", "folders-filter"];
const ROW_HEIGHT: f32 = 26.0;

fn match_options(ui: &mut egui::Ui, options: &mut search::Options) {
    ui.checkbox(&mut options.regex, "Regex");
    ui.checkbox(&mut options.case_sensitive, "Match case");
    ui.checkbox(&mut options.whole_word, "Whole words");
}

#[derive(Default)]
pub(super) enum State {
    #[default]
    Idle,
    Searching,
    Ready,
    Cancelled,
    Failed(String),
    Applied(String),
}

mod saved;
pub(super) use saved::Saved;

fn field(
    ui: &mut egui::Ui,
    label: &str,
    id: &str,
    text: &mut String,
    hint: &str,
) -> egui::Response {
    let m = hedit::ui_style::Metrics::for_ui(ui);
    ui.horizontal(|ui| {
        ui.add_sized(
            [4.5 * m.font, m.control],
            egui::Label::new(label).halign(egui::Align::LEFT),
        );
        sized_field(ui, [ui.available_width(), m.control], id, text, hint)
    })
    .inner
}

fn sized_field(
    ui: &mut egui::Ui,
    size: [f32; 2],
    id: &str,
    text: &mut String,
    hint: &str,
) -> egui::Response {
    let layout = egui::Layout::centered_and_justified(ui.layout().main_dir());
    ui.allocate_ui_with_layout(egui::Vec2::from(size), layout, |ui| {
        bidi_view::field(ui, text, |edit| {
            edit.id(egui::Id::unique(id)).hint_text(hint)
        })
    })
    .inner
}

fn file_row(
    ui: &mut egui::Ui,
    theme: &Theme,
    label: &str,
    matches: Option<usize>,
    selected: bool,
    icon: Option<hedit::icons::Icon>,
) -> egui::Response {
    let metrics = hedit::ui_style::Metrics::for_ui(ui);
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), ROW_HEIGHT.max(metrics.row)),
        egui::Sense::click(),
    );
    response.widget_info(|| {
        let name = matches.map_or_else(
            || label.to_owned(),
            |count| {
                format!(
                    "{label}, {count} {}",
                    if count == 1 { "match" } else { "matches" }
                )
            },
        );
        egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), selected, name)
    });
    let fill = if selected {
        theme.selection
    } else if response.hovered() {
        theme.hover()
    } else {
        theme.panel
    };
    ui.painter().rect_filled(
        rect,
        ui.visuals().widgets.inactive.corner_radius,
        fill.color(),
    );
    if let Some(icon) = icon {
        icon.paint(
            ui,
            egui::Rect::from_center_size(
                rect.left_center() + egui::vec2(12.0, 0.0),
                egui::vec2(12.0, 12.0),
            ),
            theme.muted.color(),
        );
    }
    let left = rect.left() + if icon.is_some() { 26.0 } else { 8.0 };
    let foreground = if selected {
        theme.selection_text
    } else {
        theme.text
    };
    let mut right = rect.right() - 6.0;
    if let Some(count) = matches {
        let count = ui.painter().layout_no_wrap(
            count.to_string(),
            FontId::monospace(metrics.small),
            controls::readable_text(theme, theme.muted, fill),
        );
        right -= count.size().x;
        ui.painter().galley(
            egui::pos2(right, rect.center().y - count.size().y / 2.0),
            count,
            controls::readable_text(theme, theme.muted, fill),
        );
        right -= metrics.gap;
    }
    let width = (right - left).max(0.0);
    let mut galley = bidi_view::prose_galley(
        ui,
        RichText::new(label).size(metrics.small),
        egui::TextWrapMode::Truncate,
        width,
    );
    if galley.elided {
        if let Some((_, name)) = label.rsplit_once(['/', '\\']) {
            galley = bidi_view::prose_galley(
                ui,
                RichText::new(format!("…/{name}")).size(metrics.small),
                egui::TextWrapMode::Truncate,
                width,
            );
        }
    }
    let position = egui::pos2(left, rect.center().y - galley.size().y / 2.0);
    ui.painter()
        .with_clip_rect(rect.intersect(ui.clip_rect()))
        .galley(
            position,
            galley,
            controls::readable_text(theme, foreground, fill),
        );
    controls::focus_outline(ui, &response);
    response
}

fn row_context(response: egui::Response, detail: &str) -> egui::Response {
    if response.has_focus() && !response.hovered() {
        egui::Tooltip::for_widget(&response).show(|ui| ui.add(egui::Label::new(detail).wrap()));
        response
    } else {
        response.on_hover_text(detail)
    }
}
#[derive(Clone, Copy)]
enum Row {
    File(usize),
    Line(usize, usize),
}
#[derive(Default)]
pub(super) struct Rows {
    generation: u64,
    context: bool,
    collapsed: std::collections::HashSet<PathBuf>,
    rows: Vec<Row>,
    height: f32,
    row_height: f32,
    #[cfg(test)]
    pub builds: usize,
}

pub(super) struct Task {
    pub cancel: Arc<AtomicBool>,
    pub rx: mpsc::Receiver<Result<hedit::search::Results, String>>,
}
impl Drop for Task {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl HeditApp {
    pub(super) fn folder_search_notification(
        &mut self,
        kind: notifications::Kind,
        message: String,
    ) {
        let run = self.quality.folder_generation;
        let roots = self.folder_search_roots();
        let context = match roots.as_slice() {
            [root] => Some(root.display().to_string()),
            [] => None,
            _ => Some(format!("{} folders", roots.len())),
        };
        self.publish_notification(
            notifications::Event {
                scope: notifications::Scope::Search(run),
                kind,
                message,
                context: context.map(Into::into),
                action: Some(notifications::Action::SearchRun { run }),
            },
            None,
        );
    }

    pub(super) fn folder_search_roots(&self) -> Vec<PathBuf> {
        if let Some(scope) = &self.quality.folder_scope {
            if self
                .workspace
                .folders
                .iter()
                .any(|root| scope.starts_with(&root.path))
            {
                return vec![scope.clone()];
            }
            return Vec::new();
        }
        self.workspace
            .folders
            .iter()
            .map(|root| PathBuf::from(&root.path))
            .collect()
    }

    pub(super) fn set_folder_search_scope(&mut self, scope: Option<PathBuf>) {
        if self.quality.folder_scope != scope {
            self.quality.folder_scope = scope;
            self.reset_folder_search_results();
        }
        self.quality.folder_focus = true;
    }

    fn folder_search_scope(&mut self, ui: &mut egui::Ui) {
        if let Some(scope) = &self.quality.folder_scope {
            let path = scope.display().to_string();
            let name = scope
                .file_name()
                .unwrap_or(scope.as_os_str())
                .to_string_lossy();
            let clear = ui
                .with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let clear = controls::secondary_button(
                        ui,
                        "Clear scope",
                        !self.jobs.is_running() && !self.closing,
                    )
                    .clicked();
                    ui.add(egui::Label::new(format!("In {name}")).truncate())
                        .on_hover_text(path);
                    clear
                })
                .inner;
            if clear {
                self.set_folder_search_scope(None);
            }
        }
    }

    fn search_action_label(&self) -> &'static str {
        if self.quality.folder_task.is_some() {
            "Cancel search"
        } else if self.quality.folder_replace {
            "Preview"
        } else {
            "Find all"
        }
    }

    fn search_action(&self, ui: &mut egui::Ui, has_roots: bool) -> bool {
        let label = self.search_action_label();
        // A release over a completed search must not start another search.
        ui.push_id(label, |ui| {
            if let Some(task) = &self.quality.folder_task {
                if controls::secondary_button(ui, label, !task.cancel.load(Ordering::Relaxed))
                    .clicked()
                {
                    task.cancel.store(true, Ordering::Relaxed);
                }
                return false;
            }
            controls::primary_button(
                ui,
                &self.theme,
                label,
                !self.jobs.is_running()
                    && !self.closing
                    && !self.quality.folder_query.is_empty()
                    && has_roots,
            )
            .clicked()
        })
        .inner
    }

    fn apply_replacements_button(&self, ui: &mut egui::Ui) -> bool {
        let results = &self.quality.results;
        if !self.quality.folder_replace || results.plans.is_empty() {
            return false;
        }
        let count = results.plans.iter().filter(|p| p.selected).count();
        let noun = if count == 1 { "file" } else { "files" };
        controls::primary_button(
            ui,
            &self.theme,
            &format!("Apply to {count} {noun}"),
            count > 0
                && !results.truncated
                && !self.jobs.is_running()
                && !self.closing
                && self.folder_preview_valid(),
        )
        .clicked()
    }

    pub(super) fn folder_search_sidebar(&mut self, root: &mut egui::Ui) {
        let context = root.ctx().clone();
        let ctx = &context;
        egui::Panel::left("search-sidebar")
            .show_separator_line(false)
            .default_size(310.0)
            .min_size(230.0)
            .max_size((ctx.viewport_rect().width() * 0.45).max(230.0))
            .frame(controls::sidebar_frame(&self.theme))
            .show(root, |ui| self.folder_sidebar_content(ui, ctx));
    }

    fn folder_sidebar_content(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let metrics = hedit::ui_style::Metrics::for_ui(ui);
        let compact = ui.available_width() < 17.0 * metrics.font;
        let roots = self.folder_search_roots();
        let mut run = false;
        let mut apply = false;
        controls::sidebar_header(ui, Some("Search"), |ui| {
            let menu = hedit::icons::button(ui, hedit::icons::Icon::More, "Search options");
            egui::Popup::menu(&menu).show(|ui| {
                if compact {
                    match_options(ui, &mut self.quality.folder_options);
                    ui.separator();
                }
                run |= self.saved_search_menu(ui);
                if ui.button("Files").clicked() {
                    self.sidebar = workbench_navigation::Sidebar::Files;
                    ui.close();
                }
                if ui
                    .add_enabled(
                        self.command_enabled(Command::SourceControl),
                        egui::Button::new("Source Control"),
                    )
                    .clicked()
                {
                    self.show_git_sidebar(ctx);
                    ui.close();
                }
                if ui
                    .checkbox(&mut self.quality.folder_context, "Context")
                    .changed()
                {
                    self.quality.result_shown = None;
                }
                if ui
                    .add_enabled(
                        self.command_enabled(Command::PinSearchResults),
                        egui::Button::new("Pin search results"),
                    )
                    .clicked()
                {
                    self.pin_search(ctx);
                    ui.close();
                }
                if ui.button("Open search window").clicked() {
                    overlays::record_opener(&menu, overlays::Overlay::Folders);
                    self.sidebar = workbench_navigation::Sidebar::Files;
                    self.quality.folders_open = true;
                    self.quality.folder_focus = true;
                    ui.close();
                }
            });
        });
        // Large UI fonts must leave results reachable in a small window.
        egui::ScrollArea::vertical()
            .id_salt("search-sidebar-controls")
            .max_height((ui.available_height() * 0.65).max(40.0))
            .auto_shrink([false, true])
            .show(ui, |ui| {
                self.folder_search_scope(ui);
                let response = bidi_view::field(ui, &mut self.quality.folder_query, |edit| {
                    edit.id(egui::Id::unique(FIELDS[0]))
                        .hint_text("Search folders")
                        .desired_width(f32::INFINITY)
                });
                if std::mem::take(&mut self.quality.folder_focus) {
                    response.request_focus();
                }
                ui.checkbox(&mut self.quality.folder_replace, "Replace");
                if self.quality.folder_replace {
                    bidi_view::field(ui, &mut self.quality.folder_replacement, |edit| {
                        edit.id(egui::Id::unique(FIELDS[1]))
                            .hint_text("Replacement text")
                            .desired_width(f32::INFINITY)
                    });
                }
                bidi_view::field(ui, &mut self.quality.filter, |edit| {
                    edit.id(egui::Id::unique(FIELDS[2]))
                        .hint_text("Files, e.g. *.rs, *.cu")
                        .desired_width(f32::INFINITY)
                });
                if !compact {
                    ui.horizontal_wrapped(|ui| match_options(ui, &mut self.quality.folder_options));
                }
                run |= self.search_action(ui, !roots.is_empty());
                apply = self.apply_replacements_button(ui);
                if self.can_undo_workspace_edit()
                    && controls::secondary_button(
                        ui,
                        "Undo replacements",
                        !self.jobs.is_running() && !self.closing,
                    )
                    .clicked()
                {
                    self.review_workspace_undo(ctx);
                }
                if roots.is_empty()
                    && controls::secondary_button(ui, "Open folder…", true).clicked()
                {
                    self.open_folder(ctx);
                }
                match &self.quality.folder_state {
                    State::Failed(error) => {
                        notifications::Kind::Error.inline(ui, &self.theme, error);
                    }
                    State::Cancelled => {
                        ui.weak("Search cancelled");
                    }
                    _ => {}
                }
                if self
                    .quality
                    .folder_snapshot
                    .as_ref()
                    .is_some_and(|(q, f, o)| {
                        q != &self.quality.folder_query
                            || f != &self.quality.filter
                            || o != &self.quality.folder_options
                    })
                {
                    ui.weak("Search changed. Find all to refresh.");
                }
            });
        ui.separator();
        ui.label(format!(
            "{} matches · {} files",
            self.quality.results.hits.len(),
            self.quality.results.files.len()
        ));
        if self.quality.results.truncated {
            notifications::Kind::Warning.inline(ui, &self.theme, "Result limit reached");
        }
        let height = (ui.available_height() - metrics.small * 1.6 - metrics.gap).max(0.0);
        if self.quality.folder_replace && !self.quality.results.plans.is_empty() {
            self.replacement_review(ui, &roots, height);
        } else {
            self.folder_result_rows(ui, &roots, height);
        }
        ui.add(
            egui::Label::new(
                RichText::new(format!(
                    "{} folders · {} skipped",
                    roots.len(),
                    self.quality.results.skipped
                ))
                .small(),
            )
            .truncate(),
        );
        if run {
            self.folder_search(ctx, self.quality.folder_replace);
        }
        if apply {
            self.apply_folder_replacements(ctx);
        }
    }

    pub(super) fn receive_folder_search(&mut self, ctx: &egui::Context) {
        if self.quality.folder_task.is_some()
            && self.quality.folder_roots != self.folder_search_roots()
        {
            self.reset_folder_search_results();
            return;
        }
        let result = self
            .quality
            .folder_task
            .as_ref()
            .and_then(|task| match task.rx.try_recv() {
                Ok(result) => Some(result),
                Err(mpsc::TryRecvError::Empty) => None,
                Err(mpsc::TryRecvError::Disconnected) => {
                    Some(Err("Folder search stopped unexpectedly.".into()))
                }
            });
        if let Some(result) = result {
            let cancelled = self
                .quality
                .folder_task
                .as_ref()
                .unwrap()
                .cancel
                .load(Ordering::Relaxed);
            self.quality.folder_task = None;
            if cancelled {
                self.quality.folder_state = State::Cancelled;
                self.folder_search_notification(
                    notifications::Kind::Info,
                    "Search cancelled.".into(),
                );
            } else {
                match result {
                    Ok(results) => self.quality_event(ctx, quality::Event::Results(results)),
                    Err(error) => {
                        self.folder_search_notification(
                            notifications::Kind::Error,
                            format!("Search failed: {error}"),
                        );
                        self.quality.folder_state = State::Failed(error);
                    }
                }
            }
        }
    }
    pub(super) fn folder_preview_valid(&self) -> bool {
        self.quality.folder_task.is_none()
            && self
                .quality
                .folder_revisions
                .iter()
                .map(|(id, revision, path)| (*id, *revision, path.as_deref()))
                .eq(self
                    .workspace
                    .open
                    .iter()
                    .map(|b| (b.view.id, b.page.info.revision, b.page.info.path.as_deref())))
            && self.quality.folder_roots == self.folder_search_roots()
            && self
                .quality
                .preview_query
                .as_ref()
                .is_some_and(|(q, r, f, o)| {
                    q == &self.quality.folder_query
                        && r == &self.quality.folder_replacement
                        && f == &self.quality.filter
                        && o == &self.quality.folder_options
                })
    }

    pub(super) fn folder_search_window(&mut self, ctx: &egui::Context) {
        let mut pinned = false;
        let mut open = true;
        let mut run = false;
        let mut apply = false;
        let mut undo = false;
        let mut navigate = None;
        let mut choose_folder = false;
        let searching = matches!(self.quality.folder_state, State::Searching);
        let roots = self.folder_search_roots();
        let size = egui::vec2(
            (ctx.viewport_rect().width() - 64.0).min(900.0),
            (ctx.viewport_rect().height() - 100.0).min(620.0),
        );
        egui::Window::new("Find in folders")
            .id(egui::Id::unique("folder-search"))
            .open(&mut open).collapsible(false)
            .default_size(size).min_size([560.0, 300.0])
            .max_size(ctx.viewport_rect().size() - egui::vec2(40.0, 70.0))
            .default_pos(ctx.viewport_rect().center() - size * 0.5)
            .frame(egui::Frame::window(&ctx.global_style()).inner_margin(12.0).corner_radius(8))
            .show(ctx, |ui| {
                let m = hedit::ui_style::Metrics::for_ui(ui);
                ui.horizontal(|ui| {
                    let width = controls::action_width(ui, self.search_action_label());
                    ui.add_sized([4.5 * m.font, m.control], egui::Label::new("Find").halign(egui::Align::LEFT));
                    let field_width = (ui.available_width() - width - ui.spacing().item_spacing.x).max(m.control);
                    let response = sized_field(ui, [field_width, m.control], FIELDS[0], &mut self.quality.folder_query, "Search text or regular expression");
                    if std::mem::take(&mut self.quality.folder_focus) {
                        response.request_focus();
                    }
                    run |= self.search_action(ui, !roots.is_empty());
                });
                // Leave room for navigation, a preview and the action row even
                // when the user has large workbench text and a short window.
                let reserve = (m.control + m.gap) * if self.quality.folder_replace { 6.0 } else { 4.0 };
                egui::ScrollArea::vertical().id_salt("folder-fields")
                    .min_scrolled_height(m.control)
                    .max_height((ui.available_height() - reserve).max(m.control + m.gap))
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        if self.quality.folder_replace {
                            field(ui, "Replace", FIELDS[1], &mut self.quality.folder_replacement, "Replacement text (empty deletes matches)");
                        }
                        field(ui, "Files", FIELDS[2], &mut self.quality.filter, "All files, or patterns such as *.rs, *.cu");
                        ui.horizontal_wrapped(|ui| {
                            match_options(ui, &mut self.quality.folder_options);
                            ui.toggle_value(&mut self.quality.folder_replace, "Replace");
                        });
                        run |= self.saved_search_menu(ui);
                        self.folder_search_scope(ui);
                    });
                ui.add_space(4.0);
                ui.separator();
                ui.horizontal(|ui| {
                    if searching {
                        ui.spinner();
                        ui.strong("Searching…");
                    } else if matches!(self.quality.folder_state, State::Ready) {
                        let results = &self.quality.results;
                        ui.strong(format!("{} {} in {} {}", results.hits.len(),
                            if results.hits.len() == 1 { "match" } else { "matches" }, results.files.len(),
                            if results.files.len() == 1 { "file" } else { "files" }));
                        if results.truncated {
                            ui.colored_label(self.theme.warning.color(), "Result limit reached");
                        }
                    } else {
                        ui.strong("Results");
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if controls::secondary_button(ui, "Pin results", self.command_enabled(Command::PinSearchResults)).clicked() {
                            self.pin_search(ctx);
                            pinned = true;
                        }
                        let has_hits = !self.quality.results.hits.is_empty() && !self.jobs.is_running();
                        if controls::secondary_button(ui, "Next", has_hits).on_hover_text("F4").clicked() {
                            navigate = Some(true);
                        }
                        if controls::secondary_button(ui, "Previous", has_hits).on_hover_text("Shift+F4").clicked() {
                            navigate = Some(false);
                        }
                        if !self.quality.folder_replace
                            && ui.checkbox(&mut self.quality.folder_context, "Context").changed() {
                            self.quality.result_shown = None;
                        }
                    });
                });
                if !self.quality.folder_replace && matches!(self.quality.folder_state, State::Ready)
                    && self.quality.folder_snapshot.as_ref().is_some_and(|(q, f, o)| q != &self.quality.folder_query || f != &self.quality.filter || o != &self.quality.folder_options) {
                    ui.colored_label(self.theme.warning.color(), "Search changed. Find all to refresh results.");
                }
                // The footer never scrolls out of view, even with long results.
                let height = (ui.available_height() - m.control - 2.0 * m.gap - 6.0).max(2.0 * m.row);
                egui::Frame::new().fill(self.theme.background.color())
                    .stroke(egui::Stroke::new(1.0_f32, self.theme.border.color()))
                    .corner_radius(4).inner_margin(6.0).show(ui, |ui| {
                        ui.set_min_height((height - 12.0).max(60.0));
                        let body_height = (height - 12.0).max(60.0);
                        if self.quality.folder_replace && !self.quality.results.plans.is_empty() {
                            self.replacement_review(ui, &roots, body_height);
                        } else if !self.quality.results.files.is_empty() {
                            self.folder_result_rows(ui, &roots, body_height);
                        } else {
                            egui::ScrollArea::vertical().id_salt("folder-empty").max_height(body_height).show(ui, |ui| {
                                ui.add_space(18.0);
                                let (title, detail) = match &self.quality.folder_state {
                                    State::Searching => ("Searching folders…", "Results will appear here."),
                                    State::Failed(error) => ("Search failed", error.as_str()),
                                    State::Cancelled => ("Search cancelled", "Change the query or search again."),
                                    State::Applied(message) => ("Files updated", message.as_str()),
                                    State::Ready => ("No matches found", "Try a different query or file filter."),
                                    State::Idle if roots.is_empty() => ("No folders open", "Open a folder to search its files."),
                                    State::Idle => ("Find across your folders", "Enter a query and choose Find all."),
                                };
                                ui.label(RichText::new(title).strong());
                                ui.add(egui::Label::new(RichText::new(detail).color(self.theme.muted.color())).wrap());
                                if roots.is_empty() && !searching {
                                    ui.add_space(8.0);
                                    choose_folder = controls::secondary_button(ui, "Open folder…", true).clicked();
                                }
                            });
                        }
                    });
                ui.add_space(4.0);
                egui::containers::Sides::new().shrink_left().truncate().show(ui, |ui| {
                    let scope = match roots.as_slice() {
                        [] => "No folders open".into(),
                        [root] => root.file_name().unwrap_or(root.as_os_str()).to_string_lossy().into_owned(),
                        roots => format!("{} folders", roots.len()),
                    };
                    let scope = format!("{scope} · {} skipped", self.quality.results.skipped);
                    ui.add(egui::Label::new(RichText::new(scope).small().color(self.theme.muted.color())).truncate())
                        .on_hover_text(format!("{}\n\nRespects .gitignore. Includes unsaved text in open files. Binary files and files over 16 MiB are skipped.",
                            roots.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join("\n")));
                }, |ui| {
                    apply = self.apply_replacements_button(ui);
                    if self.can_undo_workspace_edit() {
                        undo = controls::secondary_button(ui, "Undo replacements", !self.jobs.is_running() && !self.closing).clicked();
                    }
                });
            });
        self.quality.folders_open = open && !pinned;
        if !open {
            self.restore_transient_focus(ctx, overlays::Overlay::Folders);
        }
        if run {
            self.folder_search(ctx, self.quality.folder_replace);
        }
        if apply {
            self.apply_folder_replacements(ctx);
        }
        if undo {
            self.review_workspace_undo(ctx);
        }
        if let Some(forward) = navigate {
            self.quality.results_newer = true;
            self.next_result(ctx, forward);
        }
        if choose_folder {
            self.open_folder(ctx);
        }
    }

    fn folder_result_rows(&mut self, ui: &mut egui::Ui, roots: &[PathBuf], height: f32) {
        let current = self
            .quality
            .result_current
            .and_then(|i| self.quality.results.hits.get(i))
            .map(|h| (h.path.clone(), h.line));
        let metrics = hedit::ui_style::Metrics::for_ui(ui);
        let row_height = ROW_HEIGHT.max(metrics.row);
        let cache = &mut self.quality.folder_rows;
        let scroll = self.quality.result_current != self.quality.result_shown
            || cache.row_height != row_height
            || cache.height != height;
        cache.row_height = row_height;
        cache.height = height;
        self.quality.result_shown = self.quality.result_current;
        if scroll {
            if let Some((path, _)) = &current {
                self.quality.folder_collapsed.remove(path);
            }
        }
        let files = &self.quality.results.files;
        let rebuild = cache.generation != self.quality.folder_generation
            || cache.context != self.quality.folder_context
            || cache.collapsed != self.quality.folder_collapsed;
        if rebuild {
            cache.rows.clear();
            for (f, file) in files.iter().enumerate() {
                cache.rows.push(Row::File(f));
                if self.quality.folder_collapsed.contains(&file.path) {
                    continue;
                }
                for (l, line) in file.lines.iter().enumerate() {
                    if self.quality.folder_context || line.column.is_some() {
                        cache.rows.push(Row::Line(f, l));
                    }
                }
            }
            cache.generation = self.quality.folder_generation;
            cache.context = self.quality.folder_context;
            cache.collapsed.clone_from(&self.quality.folder_collapsed);
            #[cfg(test)]
            {
                cache.builds += 1;
            }
        }
        let rows = &cache.rows;
        let target = scroll
            .then(|| {
                rows.iter().position(|row| match row {
                    Row::Line(f, l) => current.as_ref().is_some_and(|(path, line)| {
                        path == &files[*f].path && *line == files[*f].lines[*l].line
                    }),
                    _ => false,
                })
            })
            .flatten();
        let regex = self.quality.folder_regex.as_ref();
        let mut area = egui::ScrollArea::vertical()
            .id_salt("folder-hits")
            .max_height(height)
            .auto_shrink([false, false]);
        if scroll {
            if let Some(row) = target {
                area =
                    area.vertical_scroll_offset((row as f32 * row_height - height * 0.35).max(0.0));
            }
        }
        let mut clicked = None;
        ui.spacing_mut().item_spacing.y = 0.0;
        area.show_rows(ui, row_height, rows.len(), |ui, visible| {
            for row in &rows[visible] {
                match *row {
                    Row::File(f) => {
                        let file = &files[f];
                        let collapsed = self.quality.folder_collapsed.contains(&file.path);
                        let name = hedit::folder::display_path(roots, &file.path);
                        let response = file_row(
                            ui,
                            &self.theme,
                            &name,
                            Some(file.count),
                            false,
                            Some(if collapsed {
                                hedit::icons::Icon::ChevronRight
                            } else {
                                hedit::icons::Icon::ChevronDown
                            }),
                        );
                        if response.clicked() {
                            if collapsed {
                                self.quality.folder_collapsed.remove(&file.path);
                            } else {
                                self.quality.folder_collapsed.insert(file.path.clone());
                            }
                        }
                        row_context(response, &file.path.to_string_lossy());
                    }
                    Row::Line(f, l) => {
                        let file = &files[f];
                        let line = &file.lines[l];
                        let selected = current
                            .as_ref()
                            .is_some_and(|(p, n)| p == &file.path && *n == line.line);
                        let (rect, response) = ui.allocate_exact_size(
                            egui::vec2(ui.available_width(), row_height),
                            egui::Sense::click(),
                        );
                        response.widget_info(|| {
                            egui::WidgetInfo::selected(
                                egui::Role::Button,
                                true,
                                selected,
                                format!(
                                    "{} line {}, {}",
                                    file.path.display(),
                                    line.line,
                                    line.text
                                ),
                            )
                        });
                        let background = if selected {
                            self.theme.selection
                        } else if response.hovered() {
                            self.theme.hover()
                        } else {
                            self.theme.panel
                        };
                        ui.painter().rect_filled(
                            rect,
                            ui.visuals().widgets.inactive.corner_radius,
                            background.color(),
                        );
                        let number = egui::Rect::from_min_max(
                            rect.min,
                            egui::pos2(rect.left() + 4.0 * metrics.small, rect.bottom()),
                        );
                        ui.painter().text(
                            number.right_center() - egui::vec2(8.0, 0.0),
                            egui::Align2::RIGHT_CENTER,
                            line.line.to_string(),
                            FontId::monospace(metrics.small),
                            controls::readable_text(&self.theme, self.theme.muted, background),
                        );
                        let text_rect = egui::Rect::from_min_max(
                            egui::pos2(number.right(), rect.top()),
                            rect.max,
                        );
                        let color = if selected {
                            self.theme.selection_text
                        } else if line.column.is_none() {
                            self.theme.muted
                        } else {
                            self.theme.text
                        };
                        let color = controls::readable_text(&self.theme, color, background);
                        let match_regex = regex.filter(|_| line.column.is_some());
                        let context = match_regex
                            .and_then(|regex| regex.find(&line.text))
                            .map_or_else(
                                || std::borrow::Cow::Borrowed(line.text.as_str()),
                                |found| {
                                    let before = &line.text[..found.start()];
                                    let keep = (text_rect.width() / (metrics.small * 1.8)) as usize;
                                    before.char_indices().rev().nth(keep).map_or_else(
                                        || std::borrow::Cow::Borrowed(line.text.as_str()),
                                        |(start, ch)| {
                                            std::borrow::Cow::Owned(format!(
                                                "…{}",
                                                &line.text[start + ch.len_utf8()..]
                                            ))
                                        },
                                    )
                                },
                            );
                        let (galley, highlights) = result_text(
                            ui,
                            &context,
                            match_regex,
                            FontId::monospace(metrics.small),
                            color,
                            self.theme.accent.color().gamma_multiply(0.22),
                            (text_rect.width() - 6.0).max(0.0),
                        );
                        let origin = egui::pos2(
                            text_rect.left(),
                            text_rect.center().y - galley.size().y * 0.5,
                        );
                        let painter = ui
                            .painter()
                            .with_clip_rect(text_rect.intersect(ui.clip_rect()));
                        for rect in highlights {
                            painter.rect_filled(
                                rect.translate(origin.to_vec2()),
                                0.0,
                                self.theme.accent.color().gamma_multiply(0.22),
                            );
                        }
                        painter.galley(origin, galley, color);
                        if response.clicked() {
                            clicked = Some((file.path.clone(), line.line, line.column));
                        }
                        controls::focus_outline(ui, &response);
                        row_context(response, &line.text);
                    }
                }
            }
        });
        if let Some((path, line, column)) = clicked {
            let hit = self
                .quality
                .results
                .hits
                .iter()
                .position(|h| h.path == path && h.line == line);
            self.quality.result_current = hit;
            self.quality.result_shown = hit;
            self.quality.results_newer = true;
            self.open_existing_location(ui.ctx(), path, line as u64, column.unwrap_or(1) as u64);
        }
    }

    fn replacement_review(&mut self, ui: &mut egui::Ui, roots: &[PathBuf], height: f32) {
        if self.quality.result_current != self.quality.result_shown {
            if let Some(hit) = self
                .quality
                .result_current
                .and_then(|i| self.quality.results.hits.get(i))
            {
                self.quality.preview_diff = self
                    .quality
                    .results
                    .plans
                    .iter()
                    .position(|p| p.path == hit.path);
            }
            self.quality.result_shown = self.quality.result_current;
        }
        let valid = self.folder_preview_valid();
        let top = ui.cursor().top();
        if !valid || self.quality.results.truncated {
            ui.colored_label(
                self.theme.warning.color(),
                if !valid {
                    "Files, folders, or settings changed. Preview again before applying."
                } else {
                    "Preview is incomplete. Narrow the search before applying."
                },
            );
        }
        ui.horizontal(|ui| {
            let mut all = self.quality.results.plans.iter().all(|p| p.selected);
            if ui.checkbox(&mut all, "Select all files").changed() {
                for plan in &mut self.quality.results.plans {
                    plan.selected = all;
                }
            }
            ui.weak("Open files stay unsaved.").on_hover_text(
                "Other files are updated on disk. Undo replacements reviews both kinds of change.",
            );
        });
        let height = (height - (ui.cursor().top() - top)).max(ui.spacing().interact_size.y);
        let width = ui.available_width();
        let left = (width * 0.34).clamp(170.0, 280.0);
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(
                egui::vec2(left, height),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.set_width(left);
                    egui::ScrollArea::vertical()
                        .id_salt("replacement-files")
                        .min_scrolled_height(0.0)
                        .max_height(height)
                        .max_width(left)
                        .auto_shrink([false, false])
                        .show_rows(
                            ui,
                            ROW_HEIGHT,
                            self.quality.results.plans.len(),
                            |ui, rows| {
                                for i in rows {
                                    let plan = &mut self.quality.results.plans[i];
                                    ui.horizontal(|ui| {
                                        ui.checkbox(&mut plan.selected, "");
                                        let label = hedit::folder::display_path(roots, &plan.path);
                                        let response = file_row(
                                            ui,
                                            &self.theme,
                                            &label,
                                            None,
                                            self.quality.preview_diff == Some(i),
                                            None,
                                        );
                                        if row_context(response, &plan.path.to_string_lossy())
                                            .clicked()
                                        {
                                            self.quality.preview_diff = Some(i);
                                        }
                                    });
                                }
                            },
                        );
                },
            );
            let (divider, _) =
                ui.allocate_exact_size(egui::vec2(1.0, height), egui::Sense::hover());
            ui.painter().line_segment(
                [divider.center_top(), divider.center_bottom()],
                egui::Stroke::new(1.0_f32, self.theme.border.color()),
            );
            ui.vertical(|ui| {
                ui.set_width((width - left - 20.0).max(100.0));
                let index = *self.quality.preview_diff.get_or_insert(0);
                if let Some(plan) = self.quality.results.plans.get(index) {
                    let top = ui.cursor().top();
                    ui.add(
                        egui::Label::new(
                            RichText::new(hedit::folder::display_path(roots, &plan.path)).strong(),
                        )
                        .truncate(),
                    );
                    if self
                        .quality
                        .preview_rendered
                        .as_ref()
                        .is_none_or(|(i, _)| *i != index)
                    {
                        let display = PathBuf::from(hedit::folder::display_path(roots, &plan.path));
                        self.quality.preview_rendered =
                            Some((index, search::diff(&plan.before, &plan.after, &display)));
                    }
                    let diff = &self.quality.preview_rendered.as_ref().unwrap().1;
                    egui::ScrollArea::both()
                        .id_salt("replacement-diff")
                        .max_width((width - left - 20.0).max(100.0))
                        .min_scrolled_height(0.0)
                        .max_height((height - (ui.cursor().top() - top)).max(0.0))
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.add(
                                egui::Label::new(diff_job(diff, &self.theme))
                                    .extend()
                                    .selectable(true),
                            );
                        });
                }
            });
        });
    }
}

fn result_text(
    ui: &egui::Ui,
    text: &str,
    regex: Option<&regex::Regex>,
    font: FontId,
    color: egui::Color32,
    highlight: egui::Color32,
    width: f32,
) -> (Arc<egui::Galley>, Vec<egui::Rect>) {
    let rtl = hedit::bidi::has_rtl(text);
    let mut job = egui::text::LayoutJob {
        break_on_newline: false,
        ..Default::default()
    };
    let normal = egui::TextFormat {
        font_id: font,
        color,
        ..Default::default()
    };
    let mut start = 0;
    if let Some(regex) = regex.filter(|_| !rtl) {
        for found in regex.find_iter(text) {
            job.append(&text[start..found.start()], 0.0, normal.clone());
            job.append(
                found.as_str(),
                0.0,
                egui::TextFormat {
                    background: highlight,
                    ..normal.clone()
                },
            );
            start = found.end();
        }
    }
    job.append(&text[start..], 0.0, normal);
    job.wrap.max_width = width;
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let (galley, bidi) = ui.fonts_mut(|fonts| {
        let galley = fonts.layout_job(job);
        bidi_view::reorder_galley(fonts, galley, bidi_view::Base::Auto)
    });
    let mut highlights = Vec::new();
    if let (Some(regex), Some(row)) = (regex.filter(|_| rtl), galley.rows.first()) {
        let visible_bytes = row.glyphs.iter().map(|glyph| glyph.chr.len_utf8()).sum();
        let mut bytes = 0;
        let mut chars = 0;
        for found in regex
            .find_iter(text)
            .take_while(|found| found.start() < visible_bytes)
        {
            chars += text[bytes..found.start()].chars().count();
            let end = chars + found.as_str().chars().count();
            for (left, right) in bidi_view::spans(row, bidi.row(0), chars, end) {
                highlights.push(egui::Rect::from_min_max(
                    egui::pos2(left, row.min_y()),
                    egui::pos2(right, row.max_y()),
                ));
            }
            bytes = found.end();
            chars = end;
        }
    }
    (galley, highlights)
}

fn diff_job(diff: &str, theme: &Theme) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    for line in diff.split_inclusive('\n') {
        let color = if line.starts_with('+') && !line.starts_with("+++") {
            theme.accent.color()
        } else if line.starts_with('-') && !line.starts_with("---") {
            theme.error.color()
        } else if line.starts_with("@@") {
            theme.muted.color()
        } else {
            theme.text.color()
        };
        job.append(
            line,
            0.0,
            egui::TextFormat {
                font_id: FontId::monospace(12.0),
                color,
                ..Default::default()
            },
        );
    }
    job
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tests::{run_pass, text_rect};

    #[test]
    fn search_results_highlight_logical_arabic_matches_at_their_visual_position() {
        let ctx = egui::Context::default();
        settings_store::set_editor_font(&ctx, None);
        let text = "left \u{0628}\u{064e}\u{062a} right";
        let regex = regex::Regex::new("\u{0628}\u{064e}").unwrap();
        run_pass(&ctx, egui::RawInput::default(), |ctx| {
            ctx.root_ui(|ui| {
                let (galley, highlights) = result_text(
                    ui,
                    text,
                    Some(&regex),
                    FontId::monospace(14.0),
                    egui::Color32::WHITE,
                    egui::Color32::YELLOW,
                    800.0,
                );
                let row = &galley.rows[0];
                assert_eq!(galley.text(), text);
                assert!(row.glyphs[5].pos.x > row.glyphs[7].pos.x);
                assert_eq!(highlights.len(), 1);
                assert_eq!(highlights[0].left(), row.pos.x + row.glyphs[5].pos.x);
                assert!((highlights[0].width() - row.glyphs[5].advance_width).abs() < 0.01);
            })
        });
    }

    #[test]
    fn a_focused_search_row_shows_the_full_path_without_a_pointer() {
        let ctx = egui::Context::default();
        let detail = "source tree/find/results.txt";
        let render = || {
            run_pass(
                &ctx,
                egui::RawInput {
                    focused: true,
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(400.0, 300.0),
                    )),
                    ..Default::default()
                },
                |ctx| {
                    ctx.root_ui(|ui| {
                        let response =
                            file_row(ui, &Theme::default(), "results.txt", Some(12), false, None);
                        response.request_focus();
                        assert!(response.has_focus());
                        assert!(!response.hovered());
                        row_context(response, detail);
                    });
                },
            )
        };
        // A newly opened egui popup measures itself before painting.
        render();
        render();
        let output = render();
        assert!(output.shapes.iter().any(|shape| {
            text_rect(&shape.shape, detail).is_some_and(|rect| shape.clip_rect.contains_rect(rect))
        }));
    }
}
