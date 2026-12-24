//! One bounded, cached diagnostic catalogue shared by Problems and Explorer.
use super::*;
const LIMIT: usize = 10_000;
const BYTE_LIMIT: usize = 8 * 1024 * 1024;
#[derive(Clone, Copy, PartialEq, Eq)]
enum Position {
    Language(Encoding, text::Position, u64),
    Build(usize, Option<usize>),
}
#[derive(Clone)]
pub(super) struct ProblemRow {
    path: PathBuf,
    source: String,
    severity: u8,
    message: String,
    line: u64,
    column: usize,
    position: Position,
}
#[derive(Clone, Default, PartialEq, Eq)]
struct Filter {
    text: String,
    severity: u8,
    source: String,
    current: bool,
    path: Option<PathBuf>,
}

pub(super) struct State {
    filter: Filter,
    grouped: bool,
    rows: Option<Arc<Vec<ProblemRow>>>,
    filtered_by: Filter,
    indices: Vec<usize>,
    sources: Vec<String>,
    display: Vec<(usize, bool)>,
    display_grouped: bool,
    counts: [usize; 4],
    current: Option<usize>,
    reveal_current: bool,
    scroll_y: f32,
    limited: bool,
}
impl Default for State {
    fn default() -> Self {
        Self {
            filter: Filter::default(),
            grouped: true,
            rows: None,
            filtered_by: Filter::default(),
            indices: vec![],
            sources: vec![],
            display: vec![],
            display_grouped: true,
            counts: [0; 4],
            current: None,
            reveal_current: false,
            scroll_y: 0.0,
            limited: false,
        }
    }
}
impl ProblemRow {
    fn same_diagnostic(&self, other: &Self) -> bool {
        self.position == other.position
            && self.severity == other.severity
            && self.path == other.path
            && self.source == other.source
            && self.message == other.message
    }

    fn label(&self, ui: &egui::Ui, theme: &Theme, grouped: bool) -> egui::text::LayoutJob {
        let filename = self.path.file_name().unwrap_or_default().to_string_lossy();
        let location = if grouped {
            format!("{}:{}", self.line, self.column)
        } else {
            format!("{filename}:{}:{}", self.line, self.column)
        };
        let message = self
            .message
            .split_once(':')
            .and_then(|(prefix, rest)| {
                let prefix = prefix.trim();
                let matches = prefix.eq_ignore_ascii_case(severity_name(self.severity))
                    || (self.severity == 1 && prefix.eq_ignore_ascii_case("fatal error"))
                    || (self.severity == 2 && prefix.eq_ignore_ascii_case("warn"));
                (matches && !rest.trim().is_empty()).then_some(rest.trim_start())
            })
            .unwrap_or(&self.message);
        let mut job = egui::text::LayoutJob::default();
        for text in [
            RichText::new(format!("{}   ", severity_name(self.severity)))
                .strong()
                .color(notifications::Kind::diagnostic(self.severity).color(theme)),
            RichText::new(message).color(theme.text.color()),
            RichText::new(format!("   {location} · {}", self.source)).color(theme.muted.color()),
        ] {
            text.append_to(
                &mut job,
                ui.style(),
                egui::FontSelection::Default,
                egui::Align::Center,
            );
        }
        job
    }
}
fn severity_name(value: u8) -> &'static str {
    match value {
        1 => "Error",
        2 => "Warning",
        4 => "Hint",
        _ => "Information",
    }
}

fn severity_count(severity: u8, count: usize) -> String {
    let label = match (severity, count) {
        (1, 1) => "error",
        (1, _) => "errors",
        (2, 1) => "warning",
        (2, _) => "warnings",
        (4, 1) => "hint",
        (4, _) => "hints",
        _ => "informational",
    };
    format!("{count} {label}")
}
fn message(value: &str) -> String {
    value
        .chars()
        .take(500)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}
impl HeditApp {
    fn cached_problems(&mut self) -> Arc<Vec<ProblemRow>> {
        self.prune_stale_diagnostics();
        let build_key = (self.build.problems_revision, self.build.locations.len());
        if self.languages.problem_rows.is_none() || self.languages.problem_build_key != build_key {
            let mut rows = Vec::new();
            let mut bytes = 0usize;
            let mut limited = false;
            let mut push = |row: ProblemRow| {
                let size = row.path.as_os_str().len() + row.source.len() + row.message.len();
                if rows.len() >= LIMIT || bytes.saturating_add(size) > BYTE_LIMIT {
                    limited = true;
                    return;
                }
                bytes += size;
                rows.push(row);
            };
            for (path, sources) in &self.languages.diagnostics {
                let Some(buffer) = self.workspace.open.iter().find(|buffer| {
                    buffer
                        .page
                        .info
                        .path
                        .as_deref()
                        .is_some_and(|name| Path::new(name) == path)
                }) else {
                    continue;
                };
                let text = buffer.page.text.as_str();
                let lines: Vec<_> = std::iter::once(0)
                    .chain(memchr::memchr_iter(b'\n', text.as_bytes()).map(|offset| offset + 1))
                    .collect();
                for diagnostics in sources {
                    for item in &diagnostics.items {
                        let Ok(range) =
                            serde_json::from_value::<text::Range>(item["range"].clone())
                        else {
                            continue;
                        };
                        if (range.end.line, range.end.character)
                            < (range.start.line, range.start.character)
                        {
                            continue;
                        }
                        let Some(details) = item["message"]
                            .as_str()
                            .filter(|message| !message.trim().is_empty())
                        else {
                            continue;
                        };
                        let column = lines
                            .get(range.start.line as usize)
                            .and_then(|&start| {
                                let end = lines
                                    .get(range.start.line as usize + 1)
                                    .copied()
                                    .unwrap_or(text.len());
                                let source = &text[start..end];
                                diagnostics
                                    .encoding
                                    .byte(
                                        source,
                                        text::Position {
                                            line: 0,
                                            character: range.start.character,
                                        },
                                    )
                                    .ok()
                                    .map(|byte| source[..byte].chars().count())
                            })
                            .unwrap_or(range.start.character as usize)
                            + 1;
                        push(ProblemRow {
                            path: path.clone(),
                            source: diagnostics.server.clone(),
                            severity: item["severity"]
                                .as_u64()
                                .filter(|v| (1..=4).contains(v))
                                .unwrap_or(3) as u8,
                            message: message(details),
                            line: u64::from(range.start.line) + 1,
                            column,
                            position: Position::Language(
                                diagnostics.encoding,
                                range.start,
                                diagnostics.revision,
                            ),
                        });
                    }
                }
            }
            for location in &self.build.locations {
                push(ProblemRow {
                    path: location.file.clone(),
                    source: "Build".into(),
                    severity: build_panel::location_severity(&location.message),
                    message: message(&location.message),
                    line: location.line as u64,
                    column: location.column.unwrap_or(1),
                    position: Position::Build(location.line, location.column),
                });
            }
            rows.sort_by(|a, b| {
                (&a.path, a.line, a.column, a.severity, &a.source, &a.message)
                    .cmp(&(&b.path, b.line, b.column, b.severity, &b.source, &b.message))
            });
            let mut counts = [0; 4];
            for row in &rows {
                counts[usize::from(row.severity - 1)] += 1;
            }
            self.languages.problems_ui.counts = counts;
            self.languages.problem_rows = Some(Arc::new(rows));
            self.languages.problem_build_key = build_key;
            self.languages.explorer_badges = None;
            self.languages.problems_ui.limited = limited;
        }
        self.languages.problem_rows.as_ref().unwrap().clone()
    }
    fn filtered_problems(&mut self) -> Arc<Vec<ProblemRow>> {
        let rows = self.cached_problems();
        let path = if self.showing_pdf()
            || self.showing_pinned_search()
            || self.review_in_group(self.panes.focused)
        {
            None
        } else {
            self.active().page.info.path.as_ref().map(PathBuf::from)
        };
        let state = &mut self.languages.problems_ui;
        state.filter.path = if state.filter.current { path } else { None };
        let changed = state.rows.as_ref().is_none_or(|r| !Arc::ptr_eq(r, &rows));
        if changed {
            state.current = state.current.and_then(|index| {
                let previous = state.rows.as_ref()?.get(index)?;
                if rows
                    .get(index)
                    .is_some_and(|row| row.same_diagnostic(previous))
                {
                    Some(index)
                } else {
                    rows.iter().position(|row| row.same_diagnostic(previous))
                }
            });
            state.sources = rows.iter().map(|r| r.source.clone()).collect();
            state.sources.sort();
            state.sources.dedup();
        }
        if changed || state.filter != state.filtered_by {
            let query = state.filter.text.trim().to_lowercase();
            state.indices = rows
                .iter()
                .enumerate()
                .filter(|(_, r)| {
                    (state.filter.severity == 0 || r.severity == state.filter.severity)
                        && (state.filter.source.is_empty() || r.source == state.filter.source)
                        && (!state.filter.current || state.filter.path.as_ref() == Some(&r.path))
                        && (query.is_empty()
                            || r.message.to_lowercase().contains(&query)
                            || r.path.to_string_lossy().to_lowercase().contains(&query)
                            || r.source.to_lowercase().contains(&query))
                })
                .map(|(i, _)| i)
                .collect();
            state.filtered_by = state.filter.clone();
            state.rows = Some(rows.clone());
            state.display_grouped = !state.grouped;
        }
        if state.display_grouped != state.grouped {
            state.display.clear();
            let mut previous = None;
            for &index in &state.indices {
                let row = &rows[index];
                if state.grouped && previous != Some(&row.path) {
                    state.display.push((index, true));
                    previous = Some(&row.path);
                }
                state.display.push((index, false));
            }
            state.display_grouped = state.grouped;
        }
        rows
    }

    pub(in crate::app) fn problem_status(&mut self, ui: &mut egui::Ui) {
        self.cached_problems();
        let [errors, warnings, _, _] = self.languages.problems_ui.counts;
        if errors == 0 && warnings == 0 {
            return;
        }
        let label = match (errors, warnings) {
            (0, n) => severity_count(2, n),
            (n, 0) => severity_count(1, n),
            (e, w) => format!("{} · {}", severity_count(1, e), severity_count(2, w)),
        };
        let kind = if errors > 0 {
            notifications::Kind::Error
        } else {
            notifications::Kind::Warning
        };
        if ui
            .add(
                egui::Button::selectable(
                    self.active_panel() == Some(workbench_panel::Panel::Problems),
                    RichText::new(label).color(kind.color(&self.theme)),
                )
                .small(),
            )
            .on_hover_text("Toggle Problems")
            .clicked()
        {
            self.toggle_panel(workbench_panel::Panel::Problems);
        }
    }
    pub(in crate::app) fn explorer_diagnostic_badges(
        &mut self,
    ) -> Arc<BTreeMap<PathBuf, (usize, u8)>> {
        let rows = self.cached_problems();
        if self.languages.explorer_badges.is_none() {
            let mut badges = BTreeMap::<PathBuf, (usize, u8)>::new();
            let mut bytes = 0usize;
            for row in rows.iter() {
                for path in row.path.ancestors().take(32) {
                    if let Some(value) = badges.get_mut(path) {
                        value.0 = value.0.saturating_add(1);
                        value.1 = value.1.min(row.severity);
                    } else {
                        let size = path.as_os_str().len().saturating_add(64);
                        if badges.len() >= 20_000 || bytes.saturating_add(size) > BYTE_LIMIT {
                            self.languages.problems_ui.limited = true;
                            continue;
                        }
                        bytes += size;
                        badges.insert(path.to_owned(), (1, row.severity));
                    }
                }
            }
            self.languages.explorer_badges = Some(Arc::new(badges));
        }
        self.languages.explorer_badges.as_ref().unwrap().clone()
    }
    pub(in crate::app) fn next_problem(&mut self, ctx: &egui::Context, forward: bool) {
        let rows = self.filtered_problems();
        let state = &self.languages.problems_ui;
        if state.indices.is_empty() {
            self.notice = "No diagnostics match the Problems filters.".into();
            return;
        }
        let index = state.indices.iter().position(|&i| state.current == Some(i));
        let count = state.indices.len();
        let next = match (index, forward) {
            (None, true) => 0,
            (None, false) => count - 1,
            (Some(i), true) => (i + 1) % count,
            (Some(i), false) => (i + count - 1) % count,
        };
        let index = state.indices[next];
        self.languages.problems_ui.reveal_current = true;
        ctx.request_repaint();
        self.jump_problem(ctx, index, &rows[index]);
    }
    fn jump_problem(&mut self, ctx: &egui::Context, index: usize, row: &ProblemRow) {
        // Keep navigation moving even if a diagnostic's position is invalid.
        self.languages.problems_ui.current = Some(index);
        match row.position {
            Position::Build(line, column) => {
                self.open_existing_location(
                    ctx,
                    row.path.clone(),
                    line as u64,
                    column.unwrap_or(1) as u64,
                );
            }
            Position::Language(encoding, position, revision) => {
                let Some(index) = self.workspace.open.iter().position(|b| {
                    b.page
                        .info
                        .path
                        .as_ref()
                        .is_some_and(|p| Path::new(p) == row.path)
                        && b.page.info.revision == revision
                }) else {
                    self.languages.problem_rows = None;
                    self.notice = "This diagnostic is out of date.".into();
                    return;
                };
                let text = &self.workspace.open[index].page.text;
                let Ok(byte) = encoding.byte(text, position) else {
                    self.notice = "The diagnostic position is invalid.".into();
                    return;
                };
                let scalar = text[..byte].chars().count();
                self.select_tab(index);
                self.set_selections(vec![hedit::advanced::Selection::caret(scalar)]);
            }
        }
        self.set_panel(workbench_panel::Panel::Problems);
        self.focus_editor = true;
    }
    pub(in crate::app) fn problems_contents(&mut self, ui: &mut egui::Ui) {
        let _ = self.filtered_problems();
        let state = &mut self.languages.problems_ui;
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut state.filter.text)
                    .id_salt("problems-filter")
                    .hint_text("Filter message, file or source")
                    .desired_width(200.0)
                    .char_limit(256),
            );
            egui::ComboBox::from_id_salt("problem-severity")
                .selected_text(if state.filter.severity == 0 {
                    "All severities"
                } else {
                    severity_name(state.filter.severity)
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut state.filter.severity, 0, "All severities");
                    for value in 1..=4 {
                        ui.selectable_value(
                            &mut state.filter.severity,
                            value,
                            severity_name(value),
                        );
                    }
                });
            egui::ComboBox::from_id_salt("problem-source")
                .selected_text(if state.filter.source.is_empty() {
                    "All sources"
                } else {
                    &state.filter.source
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut state.filter.source, String::new(), "All sources");
                    for source in &state.sources {
                        ui.selectable_value(&mut state.filter.source, source.clone(), source);
                    }
                });
            ui.checkbox(&mut state.filter.current, "Current file");
            ui.checkbox(&mut state.grouped, "Group by file");
        });
        let rows = self.filtered_problems();
        let reveal_current = std::mem::take(&mut self.languages.problems_ui.reveal_current);
        let state = &self.languages.problems_ui;
        let mut navigate = None;
        ui.horizontal_wrapped(|ui| {
            ui.weak(format!("{} of {}", state.indices.len(), rows.len()));
            for (index, &count) in state.counts.iter().enumerate() {
                if count > 0 {
                    let severity = index as u8 + 1;
                    let kind = notifications::Kind::diagnostic(severity);
                    ui.colored_label(kind.color(&self.theme), severity_count(severity, count));
                }
            }
            let has_results = !state.indices.is_empty();
            if ui
                .add_enabled(
                    has_results,
                    egui::Button::new("Previous diagnostic").small(),
                )
                .clicked()
            {
                navigate = Some(false)
            }
            if ui
                .add_enabled(has_results, egui::Button::new("Next diagnostic").small())
                .clicked()
            {
                navigate = Some(true)
            }
            if state.limited {
                ui.colored_label(self.theme.warning.color(), "Diagnostic limit reached");
            }
        });
        let mut jump = None;
        if state.display.is_empty() {
            ui.weak(if rows.is_empty() {
                "No diagnostics."
            } else {
                "No diagnostics match these filters."
            });
        }
        let height = ui.spacing().interact_size.y.max(
            ui.text_style_height(&egui::TextStyle::Button) + 2.0 * ui.spacing().button_padding.y,
        );
        let mut scroll = egui::ScrollArea::vertical().id_salt("unified-problems");
        if reveal_current {
            if let Some(row) = state
                .display
                .iter()
                .position(|&(index, header)| !header && state.current == Some(index))
            {
                let start = row as f32 * (height + ui.spacing().item_spacing.y);
                let end = start + height;
                let viewport = ui.available_height().max(height);
                if start < state.scroll_y {
                    scroll = scroll.vertical_scroll_offset(start);
                } else if end > state.scroll_y + viewport {
                    scroll = scroll.vertical_scroll_offset(end - viewport);
                }
            }
        }
        let output = scroll.show_rows(ui, height, state.display.len(), |ui, range| {
            for i in range {
                let (index, header) = state.display[i];
                let row = &rows[index];
                let size = egui::vec2(ui.available_width(), height);
                if header {
                    let relative = self
                        .workspace
                        .folders
                        .iter()
                        .filter_map(|folder| {
                            row.path
                                .strip_prefix(&folder.path)
                                .ok()
                                .map(|path| (folder.path.len(), path))
                        })
                        .max_by_key(|(length, _)| *length)
                        .map_or(row.path.as_path(), |(_, path)| path);
                    ui.allocate_ui_with_layout(
                        size,
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(relative.to_string_lossy()).strong(),
                                )
                                .truncate(),
                            )
                            .on_hover_text(row.path.display().to_string());
                        },
                    );
                } else if ui
                    .push_id(i, |ui| {
                        ui.add_sized(
                            size,
                            egui::Button::selectable(
                                state.current == Some(index),
                                (
                                    row.label(ui, &self.theme, state.grouped),
                                    egui::Atom::grow(),
                                ),
                            )
                            .truncate(),
                        )
                    })
                    .inner
                    .on_hover_text(format!(
                        "{} · {}\n{}:{}:{}\n{}",
                        severity_name(row.severity),
                        row.source,
                        row.path.display(),
                        row.line,
                        row.column,
                        row.message
                    ))
                    .clicked()
                {
                    jump = Some(index);
                }
            }
        });
        self.languages.problems_ui.scroll_y = output.state.clamped_offset().y;
        if let Some(index) = jump {
            self.jump_problem(ui.ctx(), index, &rows[index]);
        } else if let Some(forward) = navigate {
            self.next_problem(ui.ctx(), forward);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    pub(super) fn fixture() -> (tempfile::TempDir, egui::Context, HeditApp, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        settings_store::TEST_CONFIG_DIR.with(|d| *d.borrow_mut() = Some(root.join("config")));
        let file = root.join("main.rs");
        std::fs::write(&file, "a😀b\nsecond\n").unwrap();
        let (workspace, _) = Workspace::restore(root.join("session")).unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        app.choose_terminal(false);
        app.open(&ctx, Some(file.clone()));
        crate::app::tests::finish_app_job(&mut app, &ctx);
        let revision = app.active().page.info.revision;
        app.languages.diagnostics.insert(file.clone(),vec![Diagnostics{server:"fixture".into(),root:root.clone(),revision,encoding:Encoding::Utf16,items:vec![
            json!({"range":{"start":{"line":0,"character":1},"end":{"line":0,"character":3}},"severity":1,"message":"first issue"}),
            json!({"range":{"start":{"line":1,"character":0},"end":{"line":1,"character":1}},"severity":2,"message":"second issue"})]}]);
        app.build.locations.push(hedit::build::Location {
            output_line: 0,
            file: root.join("other.rs"),
            line: 3,
            column: Some(2),
            message: "warning: build issue".into(),
        });
        (dir, ctx, app, file)
    }
    #[test]
    fn edited_files_lose_stale_diagnostics_in_the_panel_and_explorer_immediately() {
        let (_dir, _ctx, mut app, file) = fixture();
        assert_eq!(app.cached_problems().len(), 3);
        assert!(app.explorer_diagnostic_badges().contains_key(&file));
        let i = app.workspace.active;
        let old = app.workspace.open[i].page.text.clone();
        app.workspace.open[i].page.text.push('!');
        app.workspace.edit(i, &old).unwrap();

        assert_eq!(app.cached_problems().len(), 1);
        assert!(!app.explorer_diagnostic_badges().contains_key(&file));
    }

    #[test]
    fn problems_display_editor_columns_for_utf8_and_utf16_diagnostics() {
        let (_dir, ctx, mut app, file) = fixture();
        let original = &mut app.languages.diagnostics.get_mut(&file).unwrap()[0];
        original.items = vec![
            json!({"range":{"start":{"line":0,"character":3},"end":{"line":0,"character":4}},"message":"utf16"}),
        ];
        let revision = app.active().page.info.revision;
        app.languages.diagnostics.get_mut(&file).unwrap().push(Diagnostics {
            server: "utf8".into(),
            root: file.parent().unwrap().to_path_buf(),
            revision,
            encoding: Encoding::Utf8,
            items: vec![json!({"range":{"start":{"line":0,"character":5},"end":{"line":0,"character":6}},"message":"utf8"})],
        });
        let rows = app.cached_problems();
        for (index, row) in rows.iter().enumerate().filter(|(_, row)| row.path == file) {
            assert_eq!(row.column, 3, "{}", row.message);
            app.jump_problem(&ctx, index, row);
            assert_eq!(app.active().view.head, 2);
        }
    }

    #[test]
    fn diagnostics_missing_a_message_do_not_create_empty_problems_or_badges() {
        let (_dir, _ctx, mut app, file) = fixture();
        app.languages.diagnostics.get_mut(&file).unwrap()[0].items = vec![
            json!({"range":{"start":{"line":0,"character":1},"end":{"line":0,"character":1}},"severity":1}),
            json!({"range":{"start":{"line":0,"character":1},"end":{"line":0,"character":1}},"severity":1,"message":"\n\t "}),
        ];
        assert_eq!(app.cached_problems().len(), 1);
        assert!(!app.explorer_diagnostic_badges().contains_key(&file));
    }

    #[test]
    fn filters_counts_and_grouping_share_build_and_language_rows_without_starting_services() {
        let (_dir, _ctx, mut app, file) = fixture();
        let rows = app.filtered_problems();
        assert_eq!(rows.len(), 3);
        assert!(app.languages.service.is_none());
        assert_eq!(app.languages.problems_ui.counts, [1, 2, 0, 0]);
        assert_eq!(app.languages.problems_ui.display.len(), 5);
        let same = app.filtered_problems();
        assert!(Arc::ptr_eq(&rows, &same));
        app.languages.problems_ui.filter.severity = 2;
        app.filtered_problems();
        assert_eq!(app.languages.problems_ui.indices.len(), 2);
        app.languages.problems_ui.filter.source = "Build".into();
        app.filtered_problems();
        assert_eq!(app.languages.problems_ui.indices.len(), 1);
        app.languages.problems_ui.filter.current = true;
        app.filtered_problems();
        assert!(app.languages.problems_ui.indices.is_empty());
        app.languages.problems_ui.filter = Filter {
            text: "FIRST".into(),
            ..Default::default()
        };
        app.filtered_problems();
        assert_eq!(app.languages.problems_ui.indices.len(), 1);
        let badges = app.explorer_diagnostic_badges();
        assert_eq!(badges[&file], (2, 1));
        assert_eq!(badges[&file.parent().unwrap().join("other.rs")], (1, 2));
        app.languages.problems_ui.grouped = false;
        app.filtered_problems();
        assert_eq!(app.languages.problems_ui.display.len(), 1);
    }
    #[test]
    fn diagnostic_navigation_wraps_decodes_unicode_and_refuses_stale_positions() {
        let (_dir, ctx, mut app, _file) = fixture();
        app.languages.problems_ui.filter.source = "fixture".into();
        app.next_problem(&ctx, true);
        assert_eq!(app.active().view.head, 1);
        app.next_problem(&ctx, true);
        assert_eq!(app.active().view.head, 4);
        app.next_problem(&ctx, true);
        assert_eq!(app.active().view.head, 1);
        app.next_problem(&ctx, false);
        assert_eq!(app.active().view.head, 4);
        let row = app.cached_problems()[0].clone();
        let old = app.active().page.text.clone();
        let i = app.workspace.active;
        app.workspace.open[i].page.text.push('!');
        app.workspace.edit(i, &old).unwrap();
        let head = app.active().view.head;
        app.jump_problem(&ctx, 0, &row);
        assert_eq!(app.active().view.head, head);
        assert!(app.notice.contains("out of date"));
    }

    #[test]
    fn navigation_passes_duplicate_and_invalid_diagnostics() {
        let (_dir, ctx, mut app, file) = fixture();
        app.languages.problems_ui.filter.source = "fixture".into();
        let items = &mut app.languages.diagnostics.get_mut(&file).unwrap()[0].items;
        items.insert(1, items[0].clone());
        items.push(json!({"range":{"start":{"line":1,"character":900},"end":{"line":1,"character":900}},"severity":1,"message":"invalid column"}));
        for expected in [1, 1, 4, 4, 1] {
            app.next_problem(&ctx, true);
            assert_eq!(app.active().view.head, expected);
        }
    }

    #[test]
    fn keyboard_navigation_reveals_the_selected_problem() {
        use crate::app::tests::{frame, text_rect};
        let (_dir, ctx, mut app, file) = fixture();
        app.languages.problems_ui.filter.source = "fixture".into();
        let items = &mut app.languages.diagnostics.get_mut(&file).unwrap()[0].items;
        for n in 0..100 {
            items.push(json!({"range":{"start":{"line":1,"character":0},"end":{"line":1,"character":1}},"severity":2,"message": format!("test diagnostic {n:02}")}));
        }
        app.next_problem(&ctx, false);
        frame(&ctx, &mut app, vec![]);
        let output = frame(&ctx, &mut app, vec![]);
        let label = "Warning   test diagnostic 99   2:1 · fixture";
        assert!(output.shapes.iter().any(|entry| {
            text_rect(&entry.shape, label)
                .is_some_and(|rect| entry.clip_rect.contains(rect.center()))
        }));
    }

    #[test]
    fn current_file_filter_excludes_the_buffer_behind_git_review() {
        let (_dir, _ctx, mut app, file) = fixture();
        app.languages.problems_ui.filter.current = true;
        app.filtered_problems();
        assert_eq!(app.languages.problems_ui.indices.len(), 2);
        app.source_control.review_tab = true;
        app.activate_review();
        app.filtered_problems();
        assert!(app.languages.problems_ui.indices.is_empty());
        assert_eq!(
            app.active().page.info.path.as_deref().map(Path::new),
            Some(file.as_path())
        );
    }
    #[test]
    fn build_replacement_and_malformed_diagnostics_invalidate_cached_rows() {
        let (_dir, _ctx, mut app, file) = fixture();
        let original = app.cached_problems();
        app.build.locations[0].message = "error: replacement".into();
        app.build.problems_revision += 1;
        let changed = app.cached_problems();
        assert!(!Arc::ptr_eq(&original, &changed));
        assert_eq!(changed[2].severity, 1);
        app.languages.diagnostics.get_mut(&file).unwrap()[0].items.push(json!({"range":{"start":{"line":2,"character":0},"end":{"line":0,"character":0}},"message":"invalid"}));
        app.languages.problem_rows = None;
        assert_eq!(app.cached_problems().len(), 3);
    }
}
#[cfg(test)]
mod limit_tests {
    use super::tests::fixture;
    use super::*;
    #[test]
    fn catalogue_stays_bounded_and_build_badges_clear_after_replacement() {
        let (_dir, _ctx, mut app, _) = fixture();
        let base = app.build.locations[0].clone();
        app.build.locations = vec![base.clone(); LIMIT + 10];
        app.build.problems_revision += 1;
        assert_eq!(app.cached_problems().len(), LIMIT);
        assert!(app.languages.problems_ui.limited);
        app.build.locations.clear();
        app.build.problems_revision += 1;
        assert_eq!(app.cached_problems().len(), 2);
        assert!(!app.languages.problems_ui.limited);
        assert!(!app.explorer_diagnostic_badges().contains_key(&base.file));
    }
    #[test]
    fn current_file_filter_tracks_switches_and_reset_filters_restore_all_rows() {
        let (_dir, ctx, mut app, file) = fixture();
        app.languages.problems_ui.filter.current = true;
        app.filtered_problems();
        assert_eq!(app.languages.problems_ui.indices.len(), 2);
        app.execute(&ctx, Command::New);
        crate::app::tests::finish_app_job(&mut app, &ctx);
        app.filtered_problems();
        assert!(app.languages.problems_ui.indices.is_empty());
        assert_eq!(app.languages.problems_ui.filter.path, None);
        app.languages.problems_ui.filter = Filter::default();
        app.filtered_problems();
        assert_eq!(app.languages.problems_ui.indices.len(), 3);
        assert!(app.cached_problems().iter().any(|r| r.path == file));
    }
}
