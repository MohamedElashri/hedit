//! Read-only delimited text tables. Rows retain their source line after sorting.
use super::*;
use egui_extras::{Column, TableBuilder};
use std::collections::HashMap;

const MAX_BYTES: usize = 2 * 1024 * 1024;
const MAX_ROWS: usize = 20_000;
const MAX_COLUMNS: usize = 128;
const MAX_CELLS: usize = 200_000;

struct Row {
    line: usize,
    cells: Vec<String>,
}

struct Table {
    rows: Vec<Row>,
    columns: usize,
    truncated: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Field {
    Start,
    Bare,
    Quoted,
    Closed,
}

fn parse(text: &str, delimiter: char) -> Result<Table, String> {
    let mut table = Table {
        rows: vec![],
        columns: 0,
        truncated: false,
    };
    let mut field = Field::Start;
    let mut value = String::new();
    let mut row = Row {
        line: 1,
        cells: vec![],
    };
    let mut line = 1;
    let mut cells = 0;
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if row.cells.len() >= MAX_COLUMNS {
            table.truncated = true;
            return Ok(table);
        }
        if ch == '"' {
            match field {
                Field::Start => {
                    field = Field::Quoted;
                    continue;
                }
                Field::Quoted => {
                    if chars.next_if_eq(&'"').is_some() {
                        value.push('"');
                    } else {
                        field = Field::Closed;
                    }
                    continue;
                }
                _ => return Err(format!("Unexpected quote on line {line}.")),
            }
        }
        let crlf = ch == '\r' && chars.next_if_eq(&'\n').is_some();
        let newline = ch == '\n' || crlf;
        if newline {
            line += 1;
        }
        if field == Field::Quoted {
            value.push(ch);
            if crlf {
                value.push('\n');
            }
        } else if ch == delimiter || newline {
            row.cells.push(std::mem::take(&mut value));
            field = Field::Start;
            if newline {
                cells += row.cells.len();
                if table.rows.len() >= MAX_ROWS || cells > MAX_CELLS {
                    table.truncated = true;
                    return Ok(table);
                }
                table.columns = table.columns.max(row.cells.len());
                table.rows.push(row);
                row = Row {
                    line,
                    cells: vec![],
                };
            }
        } else if field == Field::Closed {
            return Err(format!(
                "Expected a delimiter after the quoted field on line {line}."
            ));
        } else {
            field = Field::Bare;
            value.push(ch);
        }
    }
    if field == Field::Quoted {
        return Err(format!(
            "Unclosed quoted field in the record starting on line {}.",
            row.line
        ));
    }
    if field != Field::Start || !row.cells.is_empty() {
        row.cells.push(value);
        if table.rows.len() >= MAX_ROWS
            || row.cells.len() > MAX_COLUMNS
            || cells + row.cells.len() > MAX_CELLS
        {
            table.truncated = true;
            return Ok(table);
        }
        table.columns = table.columns.max(row.cells.len());
        table.rows.push(row);
    }
    Ok(table)
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Source {
    view: u64,
    revision: u64,
    delimiter: char,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Sort {
    column: Option<(usize, bool)>,
    no_headers: bool,
}

impl Sort {
    fn rows(self, table: &Table) -> Vec<usize> {
        let mut order: Vec<_> = (usize::from(!self.no_headers)..table.rows.len()).collect();
        if let Some((column, descending)) = self.column {
            let cell = |row: usize| table.rows[row].cells.get(column).map_or("", String::as_str);
            order.sort_by(|&a, &b| {
                let order = cell(a).cmp(cell(b));
                if descending {
                    order.reverse()
                } else {
                    order
                }
            });
        }
        order
    }
}

struct Preview {
    table: Arc<Table>,
    rows: Vec<usize>,
}

enum Input {
    Text(String),
    Table(Arc<Table>),
}

struct Pending {
    source: Source,
    sort: Sort,
    result: mpsc::Receiver<Result<Preview, String>>,
}

#[derive(Default)]
pub(super) struct Previews {
    views: HashMap<u64, View>,
    // One running job for the workbench, including jobs from a closed view.
    pending: Option<Pending>,
}

impl Previews {
    fn poll(&mut self, current: impl FnOnce(Source) -> bool) {
        let Some(pending) = &self.pending else {
            return;
        };
        let result = match pending.result.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Disconnected) => Err("Table preview stopped.".into()),
            Err(mpsc::TryRecvError::Empty) => return,
        };
        let source = pending.source;
        let sort = pending.sort;
        self.pending = None;
        if let Some(view) = self
            .views
            .get_mut(&source.view)
            .filter(|view| view.shown && view.source == Some(source) && current(source))
        {
            view.table = Some(result.map(|preview| {
                if view.sort == sort {
                    view.order = Some(preview.rows);
                }
                preview.table
            }));
        }
    }

    fn start(&mut self, ctx: &egui::Context, source: Source, text: &str) {
        if self.pending.is_some() {
            return;
        }
        let view = self.views.get_mut(&source.view).unwrap();
        if view.order.is_some() || matches!(view.table, Some(Err(_))) {
            return;
        }
        let input = match &view.table {
            Some(Ok(table)) => Input::Table(Arc::clone(table)),
            _ => Input::Text(text.to_owned()),
        };
        let sort = view.sort;
        let (send, result) = mpsc::sync_channel(1);
        let repaint = ctx.clone();
        let worker = thread::Builder::new()
            .name("hedit-table-preview".into())
            .spawn(move || {
                let table = match input {
                    Input::Text(text) => parse(&text, source.delimiter).map(Arc::new),
                    Input::Table(table) => Ok(table),
                };
                let _ = send.send(table.map(|table| Preview {
                    rows: sort.rows(&table),
                    table,
                }));
                repaint.request_repaint();
            });
        if let Err(error) = worker {
            view.table = Some(Err(format!("Table preview could not start: {error}")));
        } else {
            self.pending = Some(Pending {
                source,
                sort,
                result,
            });
        }
    }
}

#[derive(Default)]
struct View {
    shown: bool,
    source: Option<Source>,
    table: Option<Result<Arc<Table>, String>>,
    order: Option<Vec<usize>>,
    sort: Sort,
}

impl View {
    fn set_source(&mut self, source: Source) {
        if self.source != Some(source) {
            self.source = Some(source);
            self.table = None;
            self.order = None;
        }
    }

    fn show(&mut self, ui: &mut egui::Ui, pane: usize) -> Option<usize> {
        ui.horizontal_wrapped(|ui| {
            let mut headers = !self.sort.no_headers;
            if ui.checkbox(&mut headers, "First row is header").changed() {
                self.sort.no_headers = !headers;
                self.order = None;
            }
        });
        let Some(result) = &self.table else {
            ui.spinner();
            ui.weak("Preparing table preview...");
            return None;
        };
        let table = match result {
            Ok(table) => table,
            Err(error) => {
                ui.label(error);
                return None;
            }
        };
        if table.truncated {
            ui.weak("Table preview limit reached.");
        }
        if table.rows.is_empty() {
            if !table.truncated {
                ui.weak("No rows.");
            }
            return None;
        }
        let mut clicked_column = None;
        let mut jump = None;
        egui::ScrollArea::horizontal()
            .id_salt(("table-width", pane))
            .show(ui, |ui| {
                ui.set_min_width(66.0 + 148.0 * table.columns as f32);
                let height = ui.text_style_height(&egui::TextStyle::Body).max(18.0) + 4.0;
                TableBuilder::new(ui)
                    .id_salt(("table-rows", pane))
                    .striped(true)
                    .column(Column::exact(60.0))
                    .columns(Column::exact(140.0).clip(true), table.columns)
                    .header(height, |mut header| {
                        header.col(|ui| {
                            ui.strong("Line");
                        });
                        for column in 0..table.columns {
                            header.col(|ui| {
                                let label = if !self.sort.no_headers {
                                    table.rows[0]
                                        .cells
                                        .get(column)
                                        .filter(|value| !value.is_empty())
                                        .map(|value| value.chars().take(120).collect::<String>())
                                } else {
                                    None
                                };
                                let mut label =
                                    label.unwrap_or_else(|| format!("Column {}", column + 1));
                                if let Some((_, descending)) =
                                    self.sort.column.filter(|(index, _)| *index == column)
                                {
                                    label.push_str(if descending { " ↓" } else { " ↑" });
                                }
                                let sort = ui.add(egui::Button::new(&label).truncate());
                                controls::focus_outline(ui, &sort);
                                if sort.on_hover_text(label).clicked() {
                                    clicked_column = Some(column);
                                }
                            });
                        }
                    })
                    .body(|body| {
                        let order = self.order.as_deref().unwrap_or_default();
                        body.rows(height, order.len(), |mut row| {
                            let source = &table.rows[order[row.index()]];
                            row.col(|ui| {
                                if controls::compact_button(ui, source.line.to_string())
                                    .on_hover_text("Go to source line")
                                    .clicked()
                                {
                                    jump = Some(source.line);
                                }
                            });
                            for column in 0..table.columns {
                                row.col(|ui| {
                                    if let Some(cell) = source.cells.get(column) {
                                        let preview: String = cell.chars().take(160).collect();
                                        ui.add(egui::Label::new(preview).truncate()).on_hover_ui(
                                            |ui| {
                                                ui.label(
                                                    cell.chars().take(600).collect::<String>(),
                                                );
                                            },
                                        );
                                    }
                                });
                            }
                        });
                    });
            });
        if let Some(column) = clicked_column {
            let descending = self
                .sort
                .column
                .is_some_and(|(index, descending)| index == column && !descending);
            self.sort.column = Some((column, descending));
            self.order = None;
        }
        jump
    }
}

impl HeditApp {
    pub(super) fn table_delimiter(&self) -> Option<char> {
        Self::table_delimiter_for(self.active())
    }

    fn table_delimiter_for(buffer: &Buffer) -> Option<char> {
        if buffer.page.info.paged || buffer.page.text.len() > MAX_BYTES {
            return None;
        }
        let extension = std::path::Path::new(buffer.page.info.path.as_ref()?)
            .extension()?
            .to_str()?;
        if extension.eq_ignore_ascii_case("csv") {
            Some(',')
        } else if extension.eq_ignore_ascii_case("tsv") {
            Some('\t')
        } else {
            None
        }
    }

    pub(super) fn toggle_table_preview(&mut self) {
        let id = self.active().view.id;
        let view = self.tables.views.entry(id).or_default();
        view.shown = !view.shown;
    }

    pub(super) fn retain_table_previews(&mut self) {
        self.tables.poll(|source| {
            self.workspace.open.iter().any(|buffer| {
                buffer.view.id == source.view
                    && buffer.page.info.revision == source.revision
                    && Self::table_delimiter_for(buffer) == Some(source.delimiter)
            })
        });
        self.tables.views.retain(|id, _| {
            self.workspace
                .open
                .iter()
                .any(|buffer| buffer.view.id == *id)
        });
    }

    pub(super) fn table_pane(&mut self, ui: &mut egui::Ui, pane: usize, index: usize) -> bool {
        let Some(delimiter) = Self::table_delimiter_for(&self.workspace.open[index]) else {
            return false;
        };
        let id = self.workspace.open[index].view.id;
        let view = self.tables.views.entry(id).or_default();
        if ui.selectable_label(view.shown, "Table Preview").clicked() {
            view.shown = !view.shown;
        }
        if !view.shown {
            return false;
        }
        let area = ui.available_rect_before_wrap();
        let mut source = area;
        let mut table = area;
        if area.width() < 640.0 {
            source.max.y = area.center().y - 4.0;
            table.min.y = area.center().y + 4.0;
        } else {
            source.max.x = area.center().x - 4.0;
            table.min.x = area.center().x + 4.0;
        }
        ui.scope_builder(egui::UiBuilder::new().max_rect(source), |ui| {
            ui.set_clip_rect(ui.clip_rect().intersect(source));
            self.editor_source_for(ui, pane, index);
        });
        let buffer = &self.workspace.open[index];
        let source = Source {
            view: id,
            revision: buffer.page.info.revision,
            delimiter,
        };
        let view = self.tables.views.get_mut(&id).unwrap();
        view.set_source(source);
        let jump = ui
            .scope_builder(egui::UiBuilder::new().max_rect(table), |ui| {
                ui.set_clip_rect(ui.clip_rect().intersect(table));
                view.show(ui, pane)
            })
            .inner;
        self.tables.start(ui.ctx(), source, &buffer.page.text);
        if let Some(line) = jump.filter(|_| pane == self.panes.focused) {
            let ctx = ui.ctx().clone();
            self.jump_to_line(&ctx, line, None);
        }
        true
    }
}

#[cfg(test)]
#[test]
fn delimited_records_keep_source_lines_and_escaped_fields() {
    let table = parse(
        "Name,Note\r\nAda,\"small,\"\"quoted\"\"\r\nsecond line\"\r\nLinus,\r\n",
        ',',
    )
    .unwrap();
    assert_eq!(table.rows.len(), 3);
    assert_eq!(table.rows[1].line, 2);
    assert_eq!(table.rows[1].cells[1], "small,\"quoted\"\r\nsecond line");
    assert_eq!(table.rows[2].line, 4);
    assert_eq!(table.rows[2].cells[1], "");
    assert!(parse("invalid\t\"unclosed", '\t').is_err());
}

#[cfg(test)]
#[test]
fn table_jobs_discard_stale_sources_and_only_publish_the_requested_order() {
    let source = Source {
        view: 7,
        revision: 1,
        delimiter: ',',
    };
    let next = Source {
        revision: 2,
        ..source
    };
    let selected = Sort {
        column: Some((0, false)),
        no_headers: false,
    };
    let table = Arc::new(parse("Header\nz\na\n", ',').unwrap());
    let completed = |source, sort: Sort| {
        let (send, result) = mpsc::sync_channel(1);
        assert!(send
            .send(Ok(Preview {
                table: Arc::clone(&table),
                rows: sort.rows(&table)
            }))
            .is_ok());
        Pending {
            source,
            sort,
            result,
        }
    };

    let mut previews = Previews::default();
    previews.views.insert(
        source.view,
        View {
            shown: true,
            source: Some(source),
            sort: selected,
            ..View::default()
        },
    );
    previews.pending = Some(completed(source, selected));
    previews.poll(|key| key == next);
    assert!(previews.views[&source.view].table.is_none());
    assert!(previews.pending.is_none());

    previews
        .views
        .get_mut(&source.view)
        .unwrap()
        .set_source(next);
    previews.pending = Some(completed(next, Sort::default()));
    previews.poll(|key| key == next);
    assert!(previews.views[&source.view].table.is_some());
    assert!(previews.views[&source.view].order.is_none());

    previews.pending = Some(completed(next, selected));
    previews.poll(|key| key == next);
    let order = previews.views[&source.view].order.as_ref().unwrap();
    assert_eq!(order, &[2, 1]);
    assert_eq!(table.rows[order[0]].line, 3);
}
