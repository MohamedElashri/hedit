//! Native cell editing over the same document, history and SSH queue as JSON Source.
use super::*;
use hedit::notebook::{self, Edit, Kind, Notebook};
use std::collections::HashMap;
use std::path::Path;
mod preview;

// Every visible split needs a projection. Reserve one more for a pending
// edit when its tab is outside the visible groups.
const CACHE_ENTRIES: usize = panes::MAX_GROUPS + 1;
const MAX_DEFERRED_COMMANDS: usize = 8;

#[derive(Clone, Copy, PartialEq, Eq)]
struct DocumentRevision(u64, u64);

struct Reading {
    key: DocumentRevision,
    source: bool,
    cancel: Arc<AtomicBool>,
    reply: Receiver<Result<Projection, String>>,
}

impl Drop for Reading {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

struct Projection {
    model: Option<Result<Arc<Notebook>, String>>,
    hydrated: Option<Page>,
}

struct Loaded {
    revision: u64,
    result: Result<Arc<Notebook>, String>,
}

#[derive(Default)]
struct CellLayout {
    editor: Option<egui::Id>,
    visible: bool,
    cache: editor_layout::LayoutCache,
    bidi: Option<bidi_view::FieldLayout>,
}

struct Draft {
    key: DocumentRevision,
    cell: usize,
    pane: usize,
    text: String,
    dirty: bool,
    error: Option<String>,
}

struct Writing {
    key: DocumentRevision,
    source: bool,
}

enum Mutation {
    Source { cell: usize, source: String },
    Splice(Edit),
}

pub(super) struct Completion {
    key: DocumentRevision,
    result: Result<Applied, String>,
}

struct Applied {
    info: Info,
    page: Result<Page, String>,
    splice: hedit::document::HistorySplice,
    source: Option<(usize, String, Edit)>,
}

#[derive(Default)]
pub(super) struct Workbench {
    loaded: HashMap<u64, Loaded>,
    recent: VecDeque<u64>,
    reading: Option<Reading>,
    source_error: Option<(DocumentRevision, String)>,
    writing: Option<Writing>,
    reveal_source: Option<u64>,
    draft: Option<Draft>,
    deferred: VecDeque<(u64, Command)>,
    editors: [Option<(u64, egui::Id)>; panes::MAX_GROUPS],
    layouts: [CellLayout; panes::MAX_GROUPS],
    preview: preview::State,
    find: Option<(u64, String, bool)>,
}

impl Workbench {
    fn put(&mut self, key: DocumentRevision, result: Result<Arc<Notebook>, String>) {
        self.recent.retain(|id| *id != key.0);
        self.recent.push_back(key.0);
        self.loaded.insert(
            key.0,
            Loaded {
                revision: key.1,
                result,
            },
        );
        if self.recent.len() > CACHE_ENTRIES {
            if let Some(index) = self.recent.iter().position(|id| !self.dirty(*id)) {
                if let Some(id) = self.recent.remove(index) {
                    self.loaded.remove(&id);
                }
            }
        }
    }

    fn get(&self, key: DocumentRevision) -> Option<&Result<Arc<Notebook>, String>> {
        self.loaded
            .get(&key.0)
            .filter(|loaded| loaded.revision == key.1)
            .map(|loaded| &loaded.result)
    }

    pub(super) fn dirty(&self, id: u64) -> bool {
        self.draft
            .as_ref()
            .is_some_and(|draft| draft.key.0 == id && draft.dirty)
    }

    pub(super) fn has_draft(&self) -> bool {
        self.draft.as_ref().is_some_and(|draft| draft.dirty)
    }

    pub(super) fn draft_failed(&self) -> bool {
        self.draft
            .as_ref()
            .is_some_and(|draft| draft.dirty && draft.error.is_some())
    }

    pub(super) fn forget_draft(&mut self, id: u64) {
        if self.draft.as_ref().is_some_and(|draft| draft.key.0 == id) {
            self.draft = None;
        }
        self.deferred.retain(|(target, _)| *target != id);
    }

    pub(super) fn worker_failed(&mut self, error: &str) {
        if let Some(Writing { key, .. }) = self.writing.take() {
            if let Some(draft) = self.draft.as_mut().filter(|draft| draft.key == key) {
                draft.error = Some(error.into());
            }
            self.deferred.retain(|(target, _)| *target != key.0);
        }
    }

    fn writing_source(&self, key: DocumentRevision) -> bool {
        self.writing
            .as_ref()
            .is_some_and(|job| job.key == key && job.source)
    }
}

pub(super) fn is_notebook(info: &Info) -> bool {
    info.path
        .as_deref()
        .is_some_and(|path| notebook::is_notebook(Path::new(path)))
}

fn cell_widget_key(cell: &notebook::Cell, index: usize) -> (Option<&str>, usize) {
    (
        cell.id.as_deref(),
        if cell.id.is_some() { 0 } else { index },
    )
}

fn apply_edit(
    editor: &hedit::Editor,
    key: DocumentRevision,
    start: u64,
    model: Option<Arc<Notebook>>,
    change: Mutation,
) -> Result<Applied, String> {
    let shared = editor.get(key.0)?;
    let mut document = shared.lock().map_err(|error| error.to_string())?;
    let (edit, source) = match change {
        Mutation::Source { cell, source } => {
            let model = model.ok_or("The notebook must finish loading before editing.")?;
            let range = model
                .source_range(cell)
                .ok_or("The cell no longer exists.")?;
            let original = match model.projected_source(cell) {
                Some(raw) => std::borrow::Cow::Borrowed(raw),
                None => std::borrow::Cow::Owned(document.projection_text(
                    range.start as u64..range.end as u64,
                    notebook::MAX_BYTES,
                    key.1,
                )?),
            };
            (
                model.edit_source(cell, &original, &source)?,
                Some((cell, source)),
            )
        }
        Mutation::Splice(edit) => (edit, None),
    };
    let splice = hedit::document::HistorySplice {
        start: edit.range.start as u64,
        removed: edit.range.len() as u64,
        inserted: edit.text.len() as u64,
    };
    let info = if edit.range.is_empty() && edit.text.is_empty() {
        document.info()
    } else {
        document.replace_projected_notebook(&edit, key.1)?
    };
    let page = document
        .unloaded_page()
        .map_or_else(|| document.page(start), Ok);
    Ok(Applied {
        info,
        page,
        splice,
        source: source.map(|(cell, source)| (cell, source, edit)),
    })
}

impl HeditApp {
    pub(super) fn finish_notebook_frame(&mut self) {
        self.notebooks.preview.finish_frame();
        for layout in &mut self.notebooks.layouts {
            if !std::mem::take(&mut layout.visible) && layout.editor.is_some() {
                *layout = CellLayout::default();
            }
        }
    }

    pub(super) fn reveal_source_location(&mut self, ctx: &egui::Context) {
        self.reveal_markdown_source(ctx);
        if self.notebook_visible() && !self.notebooks.dirty(self.active().view.id) {
            self.workspace.open[self.workspace.active]
                .view
                .notebook_source = true;
            self.changed();
        }
    }

    pub(super) fn notebook_visible(&self) -> bool {
        is_notebook(&self.active().page.info) && !self.active().view.notebook_source
    }

    pub(super) fn notebook_has_focus(&self) -> bool {
        self.notebook_visible() && !self.source_control.open && !self.showing_pinned_search()
    }

    pub(super) fn unloaded_remote_buffer(&self) -> bool {
        self.workspace.remote.is_some() && self.active().source_pending()
    }

    pub(super) fn show_unloaded_source(&mut self, ui: &mut egui::Ui, index: usize) {
        let info = &self.workspace.open[index].page.info;
        let key = DocumentRevision(info.id, info.revision);
        if let Some((_, error)) = self
            .notebooks
            .source_error
            .as_ref()
            .filter(|(prior, _)| *prior == key)
        {
            ui.label(error);
            if controls::secondary_button(ui, "Retry loading source", true).clicked() {
                self.notebooks.source_error = None;
            }
        } else {
            self.notebook_load(ui.ctx(), index, true, true);
            ui.spinner();
            ui.label("Loading source…");
        }
    }

    pub(super) fn defer_notebook_command(&mut self, ctx: &egui::Context, command: Command) -> bool {
        if !self.notebook_visible()
            || !matches!(
                command,
                Command::Save
                    | Command::SaveAs
                    | Command::Undo
                    | Command::Redo
                    | Command::Close
                    | Command::Quit
            )
        {
            return false;
        }
        let target = (self.active().view.id, command);
        if matches!(command, Command::Undo | Command::Redo)
            || self.notebooks.deferred.back() != Some(&target)
        {
            if self.notebooks.deferred.len() == MAX_DEFERRED_COMMANDS {
                self.notice = "Wait for the pending notebook commands to finish.".into();
            } else {
                self.notebooks.deferred.push_back(target);
            }
        }
        ctx.request_repaint();
        true
    }

    pub(super) fn notebook_shortcuts(&mut self, ctx: &egui::Context) -> bool {
        if !self.notebook_has_focus() || self.closing {
            return false;
        }
        let id = self.active().view.id;
        let editor_focused = ctx.memory(|memory| memory.focused()).is_none_or(|focus| {
            self.notebooks
                .editors
                .iter()
                .flatten()
                .any(|(target, editor)| *target == id && *editor == focus)
        });
        let primary = Modifiers::COMMAND;
        let shifted = primary | Modifiers::SHIFT;
        let shortcuts = [
            (Command::SaveAs, shifted, Key::S),
            (Command::Save, primary, Key::S),
            (Command::Close, primary, Key::W),
            (Command::Quit, primary, Key::Q),
            (Command::Redo, shifted, Key::Z),
            (Command::Redo, primary, Key::Y),
            (Command::Undo, primary, Key::Z),
        ]
        .map(|(command, modifiers, key)| {
            let enabled = (!matches!(command, Command::Undo | Command::Redo) || editor_focused)
                && !self.overridden(command);
            (command, modifiers, key, enabled)
        });
        let mut commands = Vec::new();
        let mut overflow = false;
        ctx.input_mut(|input| {
            input.events.retain(|event| {
                let egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } = event
                else {
                    return true;
                };
                let command =
                    shortcuts
                        .iter()
                        .find_map(|&(command, expected, binding, enabled)| {
                            (enabled && *key == binding && modifiers.matches_exact(expected))
                                .then_some(command)
                        });
                if let Some(command) = command {
                    if commands.len() < MAX_DEFERRED_COMMANDS {
                        commands.push(command);
                    } else {
                        overflow = true;
                    }
                    return false;
                }
                true
            });
        });
        let handled = !commands.is_empty();
        for command in commands {
            self.defer_notebook_command(ctx, command);
        }
        if overflow {
            self.notice = "Wait for the pending notebook commands to finish.".into();
        }
        handled
    }

    pub(super) fn open_notebook_find(&mut self, ctx: &egui::Context) {
        let id = self.active().view.id;
        match &mut self.notebooks.find {
            Some((prior, _, focus)) if *prior == id => *focus = true,
            _ => self.notebooks.find = Some((id, String::new(), true)),
        }
        self.focus_editor = false;
        ctx.request_repaint();
    }

    fn notebook_load(&mut self, ctx: &egui::Context, index: usize, hydrating: bool, source: bool) {
        let buffer = &self.workspace.open[index];
        let info = &buffer.page.info;
        let key = DocumentRevision(info.id, info.revision);
        if (!source && self.notebooks.get(key).is_some()) || self.notebooks.reading.is_some() {
            return;
        }
        let supported = info.size <= notebook::MAX_BYTES as u64 && info.encoding == "UTF-8";
        if !hydrating && !supported {
            self.notebooks.put(
                key,
                Err("The cell view supports UTF-8 notebooks up to 8 MiB.".into()),
            );
            return;
        }
        let editor = self.workspace.editor.clone();
        let size = info.size;
        let offset = buffer.view.page_start;
        let wake = ctx.clone();
        let (sender, reply) = mpsc::sync_channel(1);
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        match thread::Builder::new()
            .name("hedit-notebook-read".into())
            .spawn(move || {
                let result = jobs::run(|| {
                    let shared = editor.get(key.0)?;
                    let (unloaded, task) = {
                        let document = shared.lock().map_err(|error| error.to_string())?;
                        if document.info().revision != key.1 {
                            return Err("The notebook changed before loading.".into());
                        }
                        (
                            document.unloaded_page().map(|_| document.clone()),
                            document
                                .notebook_projection_task()
                                .filter(|_| supported && !source),
                        )
                    };
                    if let Some(task) = task {
                        if let Some(Ok(model)) = hedit_core::backend::route(task, &stop) {
                            model.validate_projection(size)?;
                            return Ok(Projection {
                                model: Some(Ok(Arc::from(model))),
                                hydrated: None,
                            });
                        }
                    }
                    if stop.load(Ordering::Relaxed) {
                        return Err("Notebook loading cancelled.".into());
                    }
                    let hydrated = if let Some(mut loaded) = unloaded {
                        loaded.load_remote_content()?;
                        let page = loaded.page(offset)?;
                        if stop.load(Ordering::Relaxed) {
                            return Err("Notebook loading cancelled.".into());
                        }
                        shared
                            .lock()
                            .map_err(|error| error.to_string())?
                            .finish_hydration(loaded)?;
                        Some(page)
                    } else if hydrating {
                        Some(
                            shared
                                .lock()
                                .map_err(|error| error.to_string())?
                                .page(offset)?,
                        )
                    } else {
                        None
                    };
                    let model = if source {
                        None
                    } else if supported {
                        let text = shared
                            .lock()
                            .map_err(|error| error.to_string())?
                            .projection_text(0..size, notebook::MAX_BYTES, key.1);
                        Some(text.and_then(|text| Notebook::parse(&text).map(Arc::new)))
                    } else {
                        Some(Err(
                            "The cell view supports UTF-8 notebooks up to 8 MiB.".into()
                        ))
                    };
                    Ok(Projection { model, hydrated })
                });
                let _ = sender.send(result);
                wake.request_repaint();
            }) {
            Ok(_) => {
                self.notebooks.reading = Some(Reading {
                    key,
                    source,
                    cancel,
                    reply,
                })
            }
            Err(error) if source => self.notebooks.source_error = Some((key, error.to_string())),
            Err(error) => self.notebooks.put(key, Err(error.to_string())),
        }
    }

    pub(super) fn pump_notebooks(&mut self, ctx: &egui::Context) {
        self.notebooks.preview.retain(&self.workspace.open);
        if let Some(read) = &self.notebooks.reading {
            let key = read.key;
            let source = read.source;
            let buffer =
                self.workspace.open.iter_mut().find(|buffer| {
                    DocumentRevision(buffer.view.id, buffer.page.info.revision) == key
                });
            if buffer.is_none() {
                read.cancel.store(true, Ordering::Relaxed);
            }
            let result = match read.reply.try_recv() {
                Ok(result) => Some(result),
                Err(mpsc::TryRecvError::Disconnected) => {
                    Some(Err("The notebook reader stopped.".into()))
                }
                Err(mpsc::TryRecvError::Empty) => None,
            };
            if let Some(result) = result {
                self.notebooks.reading = None;
                if let Some(buffer) = buffer {
                    match result {
                        Ok(Projection { model, hydrated }) => {
                            if let Some(page) = hydrated.filter(|_| buffer.source_pending()) {
                                buffer.install_loaded_source(page);
                            }
                            if let Some(model) = model {
                                self.notebooks.put(key, model);
                            }
                        }
                        Err(error) if source => self.notebooks.source_error = Some((key, error)),
                        Err(error) => self.notebooks.put(key, Err(error)),
                    }
                }
            }
        }
        if self.jobs.is_running() {
            return;
        }
        if let Some(draft) = self
            .notebooks
            .draft
            .as_ref()
            .filter(|draft| draft.dirty && draft.error.is_none())
        {
            let key = draft.key;
            if self.notebooks.get(key).is_some_and(Result::is_ok) {
                let edit = Mutation::Source {
                    cell: draft.cell,
                    source: draft.text.clone(),
                };
                self.start_notebook_edit(ctx, key, edit);
            } else if let Some(draft) = self.notebooks.draft.as_mut() {
                draft.error = Some(
                    "The notebook changed. Copy pending cell text before reopening it.".into(),
                );
                self.notebooks.deferred.retain(|(id, _)| *id != key.0);
            }
            return;
        }
        while let Some((id, command)) = self.notebooks.deferred.pop_front() {
            if self.notebooks.dirty(id) {
                self.notice = "Apply or copy the pending notebook cell edit first.".into();
                continue;
            }
            match command {
                Command::Save if self.active().view.id != id => self.save_to_path(ctx, id, None),
                Command::Save => self.save_file(ctx, false),
                Command::SaveAs if self.active().view.id == id => self.save_file(ctx, true),
                Command::Undo | Command::Redo if self.active().view.id == id => {
                    self.history(ctx, command == Command::Redo)
                }
                Command::Close => self.request_close(vec![id]),
                Command::Quit => self.request_quit(),
                _ => self.notice = "Return to the notebook to finish the requested command.".into(),
            }
            if self.jobs.is_running() || self.closing {
                break;
            }
        }
        if !self.jobs.is_running() && !self.closing {
            if let Some(id) = self.notebooks.reveal_source.take() {
                if self.active().view.id == id && !self.notebooks.dirty(id) {
                    self.workspace.open[self.workspace.active]
                        .view
                        .notebook_source = true;
                    self.focus_editor = true;
                    self.changed();
                }
            }
        }
    }

    fn start_notebook_edit(
        &mut self,
        ctx: &egui::Context,
        key: DocumentRevision,
        change: Mutation,
    ) {
        if self.jobs.is_running() {
            return;
        }
        let Some(buffer) = self
            .workspace
            .open
            .iter()
            .find(|buffer| buffer.view.id == key.0)
        else {
            return;
        };
        let page_start = buffer.page.start;
        let model = self
            .notebooks
            .get(key)
            .and_then(|result| result.as_ref().ok())
            .cloned();
        let editor = self.workspace.editor.clone();
        self.notebooks.writing = Some(Writing {
            key,
            source: matches!(change, Mutation::Source { .. }),
        });
        self.job(ctx, move || {
            let result = apply_edit(&editor, key, page_start, model, change);
            Ok(Action::NotebookEdit(Box::new(Completion { key, result })))
        });
    }

    pub(super) fn finish_notebook_edit(&mut self, completion: Completion) {
        let key = completion.key;
        match completion.result {
            Ok(applied) => {
                self.notebooks.writing = None;
                let new_revision = applied.info.revision;
                if let Some((cell, source, edit)) = applied.source {
                    if let Some(loaded) = self
                        .notebooks
                        .loaded
                        .get_mut(&key.0)
                        .filter(|loaded| loaded.revision == key.1)
                    {
                        if let Ok(model) = &mut loaded.result {
                            let edited_markdown =
                                (model.cells[cell].kind == Kind::Markdown).then_some(cell);
                            self.notebooks.preview.source_edited(
                                key,
                                new_revision,
                                edited_markdown,
                            );
                            Arc::make_mut(model).apply_source(cell, &edit, source.clone());
                            loaded.revision = new_revision;
                        }
                    }
                    if let Some(draft) = self
                        .notebooks
                        .draft
                        .as_mut()
                        .filter(|draft| draft.key == key && draft.cell == cell)
                    {
                        draft.key.1 = new_revision;
                        draft.dirty = draft.text != source;
                    }
                }
                if let Some(buffer) =
                    self.workspace.open.iter_mut().find(|buffer| {
                        buffer.view.id == key.0 && buffer.page.info.revision == key.1
                    })
                {
                    buffer.remap_bookmarks(applied.splice);
                    match applied.page {
                        Ok(page) => buffer.set_page(page),
                        Err(error) => {
                            buffer.page.info = applied.info;
                            buffer.external = true;
                            self.error = Some(error);
                        }
                    }
                    self.changed();
                }
            }
            Err(error) => {
                self.notebooks.worker_failed(&error);
                self.error = Some(error);
                self.cancel_close();
            }
        }
    }

    pub(super) fn notebook_pane(&mut self, ui: &mut egui::Ui, pane: usize, index: usize) -> bool {
        let buffer = &self.workspace.open[index];
        if !is_notebook(&buffer.page.info) {
            return false;
        }
        let focused = pane == self.panes.focused;
        let info = buffer.page.info.clone();
        let ctx = ui.ctx().clone();
        let key = DocumentRevision(info.id, info.revision);
        let hydrating = self.workspace.remote.is_some() && buffer.source_pending();
        let mut source = buffer.view.notebook_source;
        ui.horizontal_wrapped(|ui| {
            if ui.selectable_label(!source, "Notebook").clicked() {
                source = false;
            }
            if ui
                .add_enabled(
                    !self.notebooks.dirty(info.id) && self.notebooks.writing.is_none(),
                    egui::Button::selectable(source, "JSON Source"),
                )
                .clicked()
            {
                source = true;
            }
            if let Some(draft) = self
                .notebooks
                .draft
                .as_ref()
                .filter(|draft| draft.key.0 == info.id && draft.dirty)
            {
                ui.label(if draft.error.is_some() {
                    "Pending cell edit"
                } else {
                    "Applying cell edit…"
                });
            }
            if !source && controls::compact_button(ui, "Find in cells").clicked() && focused {
                self.open_notebook_find(&ctx);
            }
        });
        if source && !self.workspace.open[index].view.notebook_source {
            self.notebooks.reveal_source = Some(info.id);
            source = false;
            ctx.request_repaint();
        } else if !source && self.workspace.open[index].view.notebook_source {
            self.workspace.open[index].view.notebook_source = source;
            self.changed();
            self.focus_editor = true;
        }
        self.pending_notebook_draft(ui, key);
        if source {
            if !hydrating {
                self.editor_source_for(ui, pane, index);
            } else {
                self.show_unloaded_source(ui, index);
            }
            return true;
        }
        self.external_file_banner_for(ui, index);
        if !hydrating
            && info.encoding == "UTF-8"
            && info.size <= 1024
            && self.workspace.open[index].page.text.trim().is_empty()
        {
            if controls::primary_button(
                ui,
                &self.theme,
                "Create notebook",
                !self.jobs.is_running()
                    && self.editor_input_enabled()
                    && !self.workspace.open[index].external,
            )
            .clicked()
            {
                self.start_notebook_edit(
                    &ctx,
                    key,
                    Mutation::Splice(Edit {
                        range: 0..info.size as usize,
                        text: notebook::EMPTY.into(),
                    }),
                );
            }
            return true;
        }
        let Some(result) = self.notebooks.get(key).cloned() else {
            self.notebook_load(&ctx, index, hydrating, false);
            ui.spinner();
            return true;
        };
        let model = match result {
            Ok(model) => model,
            Err(error) => {
                ui.label(error);
                if hydrating {
                    if controls::secondary_button(ui, "Retry loading notebook", true).clicked() {
                        self.notebooks.loaded.remove(&key.0);
                    }
                } else {
                    ui.label("Open JSON Source to inspect or repair the notebook.");
                }
                return true;
            }
        };
        let view = &self.workspace.open[index].view;
        let (selected, cell_id) = if focused {
            (view.notebook_cell, view.notebook_cell_id.as_deref())
        } else {
            self.panes.background_notebook_selection(pane)
        };
        let mut cell = cell_id
            .and_then(|id| model.cell_index(id))
            .unwrap_or_else(|| selected.min(model.cells.len().saturating_sub(1)));
        let draft_cell = self
            .notebooks
            .draft
            .as_ref()
            .filter(|draft| draft.key == key && draft.pane == pane && draft.dirty)
            .map(|draft| draft.cell);
        if let Some(index) = draft_cell {
            cell = index;
        }
        let editing_structure = self
            .notebooks
            .writing
            .as_ref()
            .is_some_and(|job| job.key == key && !job.source);
        let can_select = !self.notebooks.dirty(info.id) && !editing_structure && !self.closing;
        let can_change = !self.jobs.is_running()
            && !self.notebooks.has_draft()
            && self.editor_input_enabled()
            && !self.workspace.open[index].external;
        let original_cell = cell;
        let mut mutation = None;
        let mut added_cell = None;
        let mut hide_find = false;
        if let Some((_, query, focus)) = self
            .notebooks
            .find
            .as_mut()
            .filter(|(id, _, _)| *id == key.0)
        {
            ui.horizontal_wrapped(|ui| {
                let actions = controls::action_width(ui, "Next match")
                    + controls::action_width(ui, "Close find")
                    + 2.0 * ui.spacing().item_spacing.x;
                let width = (ui.available_width() - actions)
                    .clamp(72.0, ui.spacing().text_edit_width.max(72.0));
                let response = bidi_view::prose_field(ui, query, |edit| {
                    edit.hint_text("Find cell source").desired_width(width)
                });
                if focused && std::mem::take(focus) {
                    self.focus_editor = false;
                    response.request_focus();
                }
                let next =
                    controls::secondary_button(ui, "Next match", can_select && !query.is_empty())
                        .clicked()
                        || (can_select
                            && !query.is_empty()
                            && response.lost_focus()
                            && ui.input(|input| input.key_pressed(egui::Key::Enter)));
                if next {
                    let len = model.cells.len();
                    if let Some(index) = (1..=len)
                        .map(|offset| (cell + offset) % len)
                        .find(|index| model.cells[*index].source.contains(query.as_str()))
                    {
                        cell = index;
                    } else {
                        self.notice = "No matching notebook cells.".into();
                    }
                }
                hide_find = controls::compact_button(ui, "Close find").clicked();
            });
        }
        ui.horizontal_wrapped(|ui| {
            ui.add_enabled_ui(can_change, |ui| {
                ui.menu_button("Add cell", |ui| {
                    for kind in [Kind::Code, Kind::Markdown, Kind::Raw] {
                        if ui.button(kind.label()).clicked() {
                            let mut bytes = [0; 8];
                            let result = getrandom::fill(&mut bytes)
                                .map_err(|error| error.to_string())
                                .and_then(|()| {
                                    let id = format!("{:016x}", u64::from_ne_bytes(bytes));
                                    let after = (!model.cells.is_empty()).then_some(cell);
                                    model.add_cell(after, kind, &id).map(|edit| (edit, id))
                                });
                            match result {
                                Ok((edit, id)) => {
                                    mutation = Some(edit);
                                    added_cell = Some((
                                        if model.cells.is_empty() { 0 } else { cell + 1 },
                                        (model.minor >= 5).then_some(id),
                                    ));
                                }
                                Err(error) => self.error = Some(error),
                            }
                            ui.close();
                        }
                    }
                });
                if controls::destructive_button(
                    ui,
                    &self.theme,
                    "Delete cell",
                    !model.cells.is_empty(),
                )
                .clicked()
                {
                    if let Ok(edit) = model.delete_cell(cell) {
                        mutation = Some(edit);
                    }
                }
            });
            let navigation_width = controls::action_width(ui, "Previous cell")
                + controls::action_width(ui, "Next cell")
                + ui.spacing().item_spacing.x;
            if ui.available_size_before_wrap().x < navigation_width
                && ui.available_width() >= navigation_width
            {
                ui.end_row();
            }
            if controls::secondary_button(ui, "Previous cell", can_select && cell > 0).clicked() {
                cell -= 1;
            }
            if controls::secondary_button(
                ui,
                "Next cell",
                can_select && cell + 1 < model.cells.len(),
            )
            .clicked()
            {
                cell += 1;
            }
        });
        if !model.cells.is_empty() {
            let h = ui.text_style_height(&egui::TextStyle::Body) + 10.0;
            egui::ScrollArea::vertical()
                .id_salt(("notebook-outline", info.id, pane))
                .max_height(5.5 * h)
                .auto_shrink([false, true])
                .show_rows(ui, h, model.cells.len(), |ui, rows| {
                    for index in rows {
                        let item = &model.cells[index];
                        let end = item.source.floor_char_boundary(item.source.len().min(160));
                        let line = item.source[..end].lines().next().unwrap_or("");
                        let label = format!("{}  {}  {}", index + 1, item.kind.label(), line);
                        if ui
                            .add_enabled(can_select, egui::Button::selectable(index == cell, label))
                            .clicked()
                        {
                            cell = index;
                        }
                    }
                });
        }
        if let Some(item) = model.cells.get(original_cell) {
            ui.separator();
            self.notebook_cell(ui, &model, key, pane, original_cell, item);
        }
        // Restore focus after the click has passed through the cell editor.
        if hide_find {
            self.notebooks.find = None;
            if focused {
                self.focus_editor = true;
                ctx.request_repaint();
            }
        }
        if let Some(edit) = mutation {
            if self.notebooks.has_draft() {
                self.notice = "Apply the pending cell edit before changing the cell list.".into();
            } else {
                self.start_notebook_edit(&ctx, key, Mutation::Splice(edit));
                if let Some((index, id)) = added_cell {
                    self.remember_notebook_cell(index, id.as_deref());
                    return true;
                }
            }
        }
        if focused && !editing_structure && draft_cell.is_none() {
            self.remember_notebook_cell(
                cell,
                model.cells.get(cell).and_then(|item| item.id.as_deref()),
            );
            if cell != original_cell {
                ctx.request_repaint();
            }
        }
        true
    }

    fn remember_notebook_cell(&mut self, index: usize, id: Option<&str>) {
        let view = &mut self.workspace.open[self.workspace.active].view;
        if view.notebook_cell != index || view.notebook_cell_id.as_deref() != id {
            view.notebook_cell = index;
            view.notebook_cell_id = id.map(str::to_owned);
            self.changed();
        }
    }

    fn notebook_cell(
        &mut self,
        ui: &mut egui::Ui,
        model: &Notebook,
        key: DocumentRevision,
        pane: usize,
        index: usize,
        cell: &notebook::Cell,
    ) {
        let editor =
            ui.make_persistent_id(("notebook-editor", key.0, pane, cell_widget_key(cell, index)));
        if cell.kind == Kind::Unknown || cell.source.len() > notebook::MAX_SOURCE_BYTES {
            self.notebooks.editors[pane] = None;
            ui.label("Open JSON Source to inspect this cell.");
            self.notebook_preview(ui, key, pane, index, cell);
            return;
        }
        self.notebooks.editors[pane] = Some((key.0, editor));
        let locked =
            self.notebooks.has_draft()
                && !self.notebooks.draft.as_ref().is_some_and(|draft| {
                    draft.key == key && draft.cell == index && draft.pane == pane
                });
        let focused = pane == self.panes.focused;
        let editable = focused
            && !locked
            && self.editor_input_enabled()
            && !self.active().external
            && (!self.jobs.is_running() || self.notebooks.writing_source(key));
        let active = self
            .notebooks
            .draft
            .as_ref()
            .is_some_and(|draft| draft.key == key && draft.cell == index);
        let mut copy = std::borrow::Cow::Borrowed(cell.source.as_str());
        let mut passive;
        let text: &mut dyn egui::TextBuffer = if !focused {
            passive = if active {
                self.notebooks.draft.as_ref().unwrap().text.as_str()
            } else {
                cell.source.as_str()
            };
            &mut passive
        } else if active {
            &mut self.notebooks.draft.as_mut().unwrap().text
        } else {
            &mut copy
        };
        let theme = self.theme.clone();
        let size = self.settings.font_size;
        let language = match cell.kind {
            Kind::Code => model
                .language
                .as_deref()
                .and_then(syntax::Language::from_id)
                .unwrap_or(syntax::Language::PlainText),
            Kind::Markdown => syntax::Language::Markdown,
            _ => syntax::Language::PlainText,
        };
        let cached = &mut self.notebooks.layouts[pane];
        if cached.editor != Some(editor) {
            *cached = CellLayout {
                editor: Some(editor),
                ..Default::default()
            };
        }
        cached.visible = true;
        let mut layout = |ui: &egui::Ui, text: &dyn egui::TextBuffer, width| {
            let text = text.as_str();
            if text.len() <= 32 * 1024 {
                let job = syntax::highlight_language(text, size, width, language, &theme);
                return ui.fonts_mut(|fonts| fonts.layout_job(job));
            }
            // The input applies bidi after layout. Keep this galley in logical
            // order so it is only reordered once.
            if !text.is_ascii() && hedit::bidi::has_rtl(text) {
                let job = egui::text::LayoutJob::simple(
                    text.to_owned(),
                    FontId::monospace(size),
                    theme.text.color(),
                    width,
                );
                return ui.fonts_mut(|fonts| fonts.layout_job(job));
            }
            cached.cache.layout(
                ui,
                text,
                syntax::Language::PlainText,
                editor_layout::Font {
                    size,
                    line_height: None,
                },
                width,
                &theme,
            )
        };
        if self.focus_editor && editable {
            if !ui.memory(|memory| memory.has_focus(editor)) {
                ui.memory_mut(|memory| memory.request_focus(editor));
            }
            self.focus_editor = false;
        }
        let changed = egui::ScrollArea::vertical()
            .id_salt((editor, "scroll"))
            .max_height((ui.available_height() * 0.62).max(100.0))
            .auto_shrink([false, true])
            .show(ui, |ui| {
                let mut output = bidi_view::multiline_with_layout(
                    ui,
                    text,
                    editor,
                    bidi_view::Base::for_language(language),
                    &mut cached.bidi,
                    &mut layout,
                    |edit| {
                        edit.code_editor()
                            .font(FontId::monospace(size))
                            .desired_width(f32::INFINITY)
                            .desired_rows(5)
                            .interactive(editable || !focused)
                    },
                );
                // The document owns history. A hidden cell's widget should
                // retain its cursor without retaining copies of its source.
                output.state.clear_undoer();
                output.response.changed()
            })
            .inner;
        if editable && changed {
            if active {
                let writing = self.notebooks.writing_source(key);
                let draft = self.notebooks.draft.as_mut().unwrap();
                draft.pane = pane;
                draft.dirty = draft.text != cell.source || writing;
                if draft.text.len() > notebook::MAX_SOURCE_BYTES {
                    draft.error = Some("This cell exceeds the source edit limit.".into());
                } else if !draft.dirty {
                    draft.error = None;
                }
            } else {
                let error = (copy.len() > notebook::MAX_SOURCE_BYTES)
                    .then(|| "This cell exceeds the source edit limit.".into());
                self.notebooks.draft = Some(Draft {
                    key,
                    cell: index,
                    pane,
                    text: copy.into_owned(),
                    dirty: true,
                    error,
                });
            }
            ui.ctx().request_repaint();
        }
        self.notebook_preview(ui, key, pane, index, cell);
    }

    fn pending_notebook_draft(&mut self, ui: &mut egui::Ui, key: DocumentRevision) {
        if let Some(draft) = self
            .notebooks
            .draft
            .as_mut()
            .filter(|draft| draft.key.0 == key.0 && draft.error.is_some())
        {
            ui.label(draft.error.as_deref().unwrap_or_default());
            ui.horizontal_wrapped(|ui| {
                if controls::secondary_button(ui, "Copy pending text", true).clicked() {
                    ui.ctx().copy_text(draft.text.clone());
                }
                if controls::primary_button(
                    ui,
                    &self.theme,
                    "Retry cell edit",
                    draft.key == key && draft.text.len() <= notebook::MAX_SOURCE_BYTES,
                )
                .clicked()
                {
                    draft.error = None;
                }
                if controls::destructive_button(ui, &self.theme, "Discard pending edit", true)
                    .clicked()
                {
                    draft.dirty = false;
                }
            });
            if !draft.dirty {
                self.notebooks.forget_draft(key.0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const INITIAL: &str = r#"{"nbformat":4,"nbformat_minor":5,"metadata":{},"cells":[{"id":"code","cell_type":"code","metadata":{},"source":["before\n"],"outputs":[],"execution_count":null}]}"#;

    fn open_text(
        initial: &str,
    ) -> (
        tempfile::TempDir,
        egui::Context,
        HeditApp,
        PathBuf,
        DocumentRevision,
    ) {
        let session = tempfile::tempdir().unwrap();
        let path = session.path().join("test.ipynb");
        std::fs::write(&path, initial).unwrap();
        let (mut workspace, _) = Workspace::restore(session.path().join("session")).unwrap();
        let id = workspace.editor.id();
        let mut document = Document::open(id, &path).unwrap();
        let page = document.page(0).unwrap();
        let key = DocumentRevision(id, page.info.revision);
        workspace.add(document, page).unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        app.notebooks
            .put(key, Ok(Arc::new(Notebook::parse(initial).unwrap())));
        (session, ctx, app, path, key)
    }

    fn draft(app: &mut HeditApp, key: DocumentRevision) {
        app.notebooks.draft = Some(Draft {
            key,
            cell: 0,
            pane: 0,
            text: "after\n".into(),
            dirty: true,
            error: None,
        });
    }

    fn finish(app: &mut HeditApp, ctx: &egui::Context) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            app.receive(ctx);
            if !app.jobs.is_running() {
                break;
            }
            assert!(Instant::now() < deadline, "notebook operation timed out");
            thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn a_late_source_load_preserves_the_saved_path_and_clean_state() {
        let (_session, ctx, mut app, _, key) = open_text(INITIAL);
        let (sender, reply) = mpsc::sync_channel(1);
        let mut loaded = app.active().page.clone();
        loaded.info.dirty = true;
        app.workspace.open[app.workspace.active].page.text.clear();
        app.workspace.open[app.workspace.active].page.end = 0;
        app.workspace.open[app.workspace.active].page.info.path = Some("saved.ipynb".into());
        app.workspace.open[app.workspace.active].page.info.name = "saved.ipynb".into();

        app.notebooks.reading = Some(Reading {
            key,
            source: true,
            cancel: Arc::new(AtomicBool::new(false)),
            reply,
        });
        sender
            .send(Ok(Projection {
                model: None,
                hydrated: Some(loaded),
            }))
            .unwrap();
        app.pump_notebooks(&ctx);

        assert_eq!(app.active().page.text, INITIAL);
        assert_eq!(app.active().page.info.path.as_deref(), Some("saved.ipynb"));
        assert_eq!(app.active().view.name, "saved.ipynb");
        assert!(!app.active().page.info.dirty);
    }

    #[test]
    #[ignore = "requires the disposable SSH fixture from make test-remote-live"]
    fn ssh_restores_json_source_lazily_at_the_saved_page() {
        use super::super::tests::finish_app_job;

        let session = tempfile::tempdir().unwrap();
        let mut workspace = remote::live_test_workspace(session.path());
        let connection = workspace.remote.clone().unwrap();
        let path = connection.path("plot.ipynb").unwrap();
        let document = connection
            .open_notebook(workspace.editor.id(), &path)
            .unwrap();
        let page = document.unloaded_page().unwrap();
        workspace.add(document, page).unwrap();
        let offset = hedit::document::PAGE_SIZE * 3;
        let view = &mut workspace.open[workspace.active].view;
        view.notebook_source = true;
        view.page_start = offset;
        view.anchor = 14;
        view.head = 18;
        view.selections.push(hedit::advanced::Selection::caret(27));
        workspace.checkpoint().unwrap();
        connection.disconnect().unwrap();
        drop(workspace);
        drop(connection);

        let workspace = remote::live_test_workspace(session.path());
        let connection = workspace.remote.clone().unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        assert!(app.active().view.notebook_source);
        assert!(
            app.active().page.text.is_empty(),
            "restore must defer the JSON transfer"
        );
        let id = app.active().view.id;
        app.request_close(vec![id]);
        app.open(&ctx, Some(path));
        finish_app_job(&mut app, &ctx);
        assert!(
            app.active().page.text.is_empty(),
            "opening from the shelf must defer the JSON transfer"
        );
        assert_eq!(app.active().view.page_start, offset);

        app.notebook_load(&ctx, app.workspace.active, true, true);
        let deadline = Instant::now() + Duration::from_secs(8);
        while app.active().page.text.is_empty() {
            app.receive(&ctx);
            assert!(Instant::now() < deadline, "{:?}", app.error);
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(app.active().page.start, offset);
        assert_eq!((app.active().view.anchor, app.active().view.head), (14, 18));
        assert_eq!(
            app.active().view.selections,
            vec![hedit::advanced::Selection::caret(27)]
        );
        assert!(!app.active().page.info.dirty);
        connection.disconnect().unwrap();
    }

    #[test]
    #[ignore = "requires the disposable SSH fixture from make test-remote-live"]
    fn ssh_cells_edit_save_and_undo_before_opening_json() {
        use super::super::tests::{click_label, finish_app_job, frame};

        let session = tempfile::tempdir().unwrap();
        let workspace = remote::live_test_workspace(session.path());
        let connection = workspace.remote.clone().unwrap();
        let path = PathBuf::from(&connection.config.root).join("plot.ipynb");
        let initial = std::fs::read_to_string(&path).unwrap();
        let expected = initial.replace("before", "after");
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        app.open(&ctx, Some(connection.path("plot.ipynb").unwrap()));
        finish_app_job(&mut app, &ctx);
        let id = app.active().view.id;
        let wait = |app: &mut HeditApp, ready: fn(&HeditApp) -> bool| {
            let deadline = Instant::now() + Duration::from_secs(8);
            while !ready(app) {
                frame(&ctx, app, vec![]);
                app.receive(&ctx);
                assert!(Instant::now() < deadline, "{:?}", app.error);
                thread::sleep(Duration::from_millis(5));
            }
        };
        wait(&mut app, |app| app.notebooks.editors[0].is_some());
        assert!(app.active().page.text.is_empty());
        let key = DocumentRevision(id, app.active().page.info.revision);
        let shared = app.workspace.editor.get(id).unwrap();
        let stale_range = shared
            .lock()
            .unwrap()
            .notebook_range_task(0..32, 32, key.1)
            .unwrap()
            .unwrap();
        draft(&mut app, key);
        app.save_file(&ctx, false);
        finish(&mut app, &ctx);
        assert!(!app.active().page.info.dirty);
        assert!(app.active().page.text.is_empty());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), expected);
        assert!(hedit_core::backend::file(stale_range).unwrap().is_err());
        let current_range = shared
            .lock()
            .unwrap()
            .notebook_range_task(0..32, 32, app.active().page.info.revision)
            .unwrap()
            .unwrap();
        assert_eq!(
            hedit_core::backend::file(current_range).unwrap().unwrap(),
            expected[..32]
        );

        app.history(&ctx, false);
        finish(&mut app, &ctx);
        assert!(app.active().page.info.dirty);
        assert!(app.active().page.text.is_empty());
        wait(&mut app, |app| {
            let info = &app.active().page.info;
            app.notebooks
                .get(DocumentRevision(info.id, info.revision))
                .is_some()
        });
        let info = &app.active().page.info;
        let model = app
            .notebooks
            .get(DocumentRevision(info.id, info.revision))
            .unwrap()
            .as_ref()
            .unwrap();
        assert_eq!(model.cells[0].source, "before\n");
        app.history(&ctx, true);
        finish(&mut app, &ctx);
        assert!(!app.active().page.info.dirty);
        assert!(app.active().page.text.is_empty());

        let reloaded = expected.replace("after", "reloaded");
        std::fs::write(&path, &reloaded).unwrap();
        app.load_page(&ctx, 0, true);
        finish(&mut app, &ctx);
        assert!(app.active().page.text.is_empty());
        click_label(&ctx, &mut app, "JSON Source");
        app.receive(&ctx);
        assert!(app.active().view.notebook_source);
        app.save_file(&ctx, false);
        assert!(!app.jobs.is_running());
        assert!(app.notice.contains("source to load"));
        wait(&mut app, |app| !app.active().page.text.is_empty());
        assert!(app.active().view.notebook_source);
        assert!(app.active().page.text.contains("reloaded"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), reloaded);

        let convertible = path.with_file_name("convert.ipynb");
        std::fs::write(&convertible, &initial).unwrap();
        app.open(&ctx, Some(connection.path("convert.ipynb").unwrap()));
        finish_app_job(&mut app, &ctx);
        assert!(app.active().page.text.is_empty());
        app.save_to_path(
            &ctx,
            app.active().view.id,
            Some(connection.path("convert.txt").unwrap()),
        );
        finish(&mut app, &ctx);
        assert!(app.active().page.text.is_empty());
        wait(&mut app, |app| !app.active().page.text.is_empty());
        assert_eq!(app.active().page.info.name, "convert.txt");
        assert!(app.active().page.text.contains("before"));
        connection.disconnect().unwrap();
    }

    #[test]
    fn notebook_save_waits_for_the_focused_cell_draft() {
        let (_session, ctx, mut app, path, key) = open_text(INITIAL);
        draft(&mut app, key);
        app.save_file(&ctx, false);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), INITIAL);
        finish(&mut app, &ctx);
        assert_eq!(
            std::fs::read_to_string(path).unwrap(),
            INITIAL.replace("before", "after")
        );
        assert!(!app.notebooks.has_draft());
        assert!(!app.active().page.info.dirty);
    }

    #[test]
    fn notebook_rejected_cell_edit_preserves_the_draft_and_stops_close() {
        let (_session, ctx, mut app, path, key) = open_text(INITIAL);
        draft(&mut app, key);
        let external = INITIAL.replace("before", "changed outside the editor");
        std::fs::write(&path, &external).unwrap();
        app.workspace
            .editor
            .get(key.0)
            .unwrap()
            .lock()
            .unwrap()
            .reload(0)
            .unwrap();
        app.request_close(vec![key.0]);
        finish(&mut app, &ctx);
        assert_eq!(std::fs::read_to_string(path).unwrap(), external);
        assert!(app.notebooks.draft_failed());
        assert_eq!(app.notebooks.draft.as_ref().unwrap().text, "after\n");
        assert!(!app.closing);
    }

    #[test]
    fn notebook_cells_shape_arabic_and_save_in_logical_order() {
        use super::super::tests::{frame, key};
        let (_session, ctx, mut app, path, _) = open_text(INITIAL);
        settings_store::set_editor_font(&ctx, None);
        frame(&ctx, &mut app, vec![]);
        let (_, editor) = app.notebooks.editors[0].unwrap();
        ctx.memory_mut(|memory| memory.request_focus(editor));
        let arabic = "\u{0628}\u{064e}\u{062a}";
        let output = frame(&ctx, &mut app, vec![egui::Event::Paste(arabic.into())]);
        let draft = app.notebooks.draft.as_ref().unwrap().text.clone();
        let galley = output
            .shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) if text.galley.text() == draft => Some(&text.galley),
                _ => None,
            })
            .expect("rendered notebook cell");
        let row = galley
            .rows
            .iter()
            .find(|row| row.text().contains(arabic))
            .unwrap();
        let start = row
            .glyphs
            .iter()
            .position(|glyph| glyph.chr == '\u{0628}')
            .unwrap();
        assert_eq!(row.glyphs[start].pos.x, row.glyphs[start + 1].pos.x);
        assert!(row.glyphs[start].pos.x > row.glyphs[start + 2].pos.x);
        frame(&ctx, &mut app, vec![key(Key::S, Modifiers::COMMAND)]);
        finish(&mut app, &ctx);
        let notebook = Notebook::parse(&std::fs::read_to_string(path).unwrap()).unwrap();
        assert_eq!(notebook.cells[0].source, draft);
    }

    #[test]
    fn notebook_typing_and_save_in_one_frame_saves_the_typed_text() {
        use super::super::tests::{frame, key};
        let (_session, ctx, mut app, path, _) = open_text(INITIAL);
        frame(&ctx, &mut app, vec![]);
        let (_, editor) = app.notebooks.editors[0].unwrap();
        ctx.memory_mut(|memory| memory.request_focus(editor));
        frame(
            &ctx,
            &mut app,
            vec![
                egui::Event::Text("typed".into()),
                key(Key::S, Modifiers::COMMAND),
            ],
        );
        assert!(app.notebooks.has_draft());
        let state = egui::TextEdit::load_state(&ctx, editor).unwrap();
        let current = (
            state.cursor.char_range().unwrap(),
            app.notebooks.draft.as_ref().unwrap().text.clone(),
        );
        assert!(!state.undoer().has_undo(&current));
        finish(&mut app, &ctx);
        let notebook = Notebook::parse(&std::fs::read_to_string(path).unwrap()).unwrap();
        assert!(notebook.cells[0].source.contains("typed"));
    }

    #[test]
    fn notebook_undo_during_typing_waits_for_the_document_history() {
        use super::super::tests::{frame, key};
        let (_session, ctx, mut app, _, revision) = open_text(INITIAL);
        frame(&ctx, &mut app, vec![]);
        let (_, editor) = app.notebooks.editors[0].unwrap();
        ctx.memory_mut(|memory| memory.request_focus(editor));
        frame(
            &ctx,
            &mut app,
            vec![
                egui::Event::Text("typed".into()),
                key(Key::Z, Modifiers::COMMAND),
            ],
        );
        assert!(app.notebooks.has_draft());
        finish(&mut app, &ctx);
        let shared = app.workspace.editor.get(revision.0).unwrap();
        assert_eq!(
            shared
                .lock()
                .unwrap()
                .text(notebook::MAX_BYTES as u64)
                .unwrap(),
            INITIAL
        );
        assert_eq!(app.active().page.text, INITIAL);
    }

    #[test]
    fn notebook_shortcuts_run_in_input_order() {
        use super::super::tests::{frame, key};
        let (_session, ctx, mut app, path, _) = open_text(INITIAL);
        frame(&ctx, &mut app, vec![]);
        let (_, editor) = app.notebooks.editors[0].unwrap();
        ctx.memory_mut(|memory| memory.request_focus(editor));
        frame(
            &ctx,
            &mut app,
            vec![
                egui::Event::Text("typed".into()),
                key(Key::Z, Modifiers::COMMAND),
                key(Key::S, Modifiers::COMMAND),
            ],
        );
        finish(&mut app, &ctx);
        assert_eq!(std::fs::read_to_string(path).unwrap(), INITIAL);
        assert_eq!(app.active().page.text, INITIAL);
    }

    #[test]
    fn notebook_shortcuts_do_not_close_the_document_under_git_review() {
        use super::super::tests::{frame, key};
        let (_session, ctx, mut app, _, revision) = open_text(INITIAL);
        app.source_control.open = true;
        app.source_control.review_tab = true;
        frame(&ctx, &mut app, vec![key(Key::W, Modifiers::COMMAND)]);
        assert!(!app.source_control.open);
        assert_eq!(app.active().view.id, revision.0);
        assert!(app.notebooks.deferred.is_empty());
    }

    #[test]
    fn notebook_focus_editor_targets_the_cell_and_find_keeps_its_own_focus() {
        use super::super::tests::frame;
        let (_session, ctx, mut app, _, _) = open_text(INITIAL);
        app.focus_editor_command(&ctx);
        frame(&ctx, &mut app, vec![]);
        let (_, editor) = app.notebooks.editors[0].unwrap();
        assert!(ctx.memory(|memory| memory.has_focus(editor)));
        app.open_notebook_find(&ctx);
        frame(&ctx, &mut app, vec![]);
        let query = ctx.memory(|memory| memory.focused()).unwrap();
        assert_ne!(query, editor);
        frame(&ctx, &mut app, vec![]);
        assert!(ctx.memory(|memory| memory.has_focus(query)));
    }

    #[test]
    fn narrow_notebook_find_keeps_cell_actions_visible_and_restores_focus() {
        use super::super::tests::{click_at, frame_size, text_rect};
        let (_session, ctx, mut app, _, _) = open_text(INITIAL);
        app.settings.ui_font_size = 20.0;
        app.settings.ui_density = hedit::ui_style::Density::Comfortable;
        app.settings.show_sidebar = false;
        app.open_notebook_find(&ctx);
        let size = egui::vec2(440.0, 640.0);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
        for _ in 0..3 {
            frame_size(&ctx, &mut app, vec![], size);
        }
        let out = frame_size(&ctx, &mut app, vec![], size);
        let bounds = |label| {
            out.shapes
                .iter()
                .find_map(|s| {
                    text_rect(&s.shape, label)
                        .filter(|r| screen.contains_rect(*r) && s.clip_rect.contains_rect(*r))
                })
                .unwrap_or_else(|| panic!("{label} is clipped"))
        };
        let close = bounds("Close find");
        assert!(!bounds("Next match").intersects(close));
        assert!(!bounds("Delete cell").intersects(bounds("Previous cell")));
        assert!(!bounds("Next cell").intersects(bounds("Previous cell")));
        click_at(&ctx, &mut app, close.center(), size);
        frame_size(&ctx, &mut app, vec![], size);
        let (_, editor) = app.notebooks.editors[0].unwrap();
        assert!(app.notebooks.find.is_none());
        assert_eq!(ctx.memory(|m| m.focused()), Some(editor));
        assert_eq!(app.active().page.text, INITIAL);
    }

    #[test]
    fn notebook_waits_for_cell_input_before_showing_json_source() {
        use super::super::tests::frame;
        let (_session, ctx, mut app, _, revision) = open_text(INITIAL);
        frame(&ctx, &mut app, vec![]);
        let (_, editor) = app.notebooks.editors[0].unwrap();
        ctx.memory_mut(|memory| memory.request_focus(editor));
        frame(&ctx, &mut app, vec![egui::Event::Text("typed".into())]);
        app.notebooks.reveal_source = Some(revision.0);
        assert!(app.notebooks.has_draft());
        finish(&mut app, &ctx);
        assert!(app.active().view.notebook_source);
        assert!(app.active().page.text.contains("typed"));
    }

    #[test]
    fn notebook_cell_editor_respects_the_workspace_commit_freeze() {
        use super::super::tests::frame;
        let (_session, ctx, mut app, _, key) = open_text(INITIAL);
        app.focus_editor_command(&ctx);
        frame(&ctx, &mut app, vec![]);
        let (generation, _) = app.workspace.editor.document_set().unwrap();
        let lock = app
            .workspace
            .editor
            .freeze_workspace(generation, 1, &[(key.0, key.1)])
            .unwrap();
        frame(&ctx, &mut app, vec![egui::Event::Text("blocked".into())]);
        assert!(!app.notebooks.has_draft());
        assert_eq!(app.active().page.text, INITIAL);
        drop(lock);
        app.focus_editor_command(&ctx);
        frame(&ctx, &mut app, vec![egui::Event::Text("allowed".into())]);
        assert!(app.notebooks.has_draft());
        finish(&mut app, &ctx);
        assert!(app.active().page.text.contains("allowed"));
    }

    #[test]
    fn background_notebook_keeps_its_cell_without_restoring_the_shared_buffer() {
        use super::super::tests::frame;
        let initial = INITIAL.replace(
            r#""execution_count":null}]"#,
            r#""execution_count":null},{"id":"last","cell_type":"raw","source":"last","metadata":{}}]"#,
        );
        let (_session, ctx, mut app, _, _) = open_text(&initial);
        frame(&ctx, &mut app, vec![]);
        app.split(1);
        app.focus_group(1, false);
        app.remember_notebook_cell(1, Some("last"));
        app.focus_group(0, false);
        app.workspace.open[app.workspace.active].restore_cursor = false;
        let output = frame(&ctx, &mut app, vec![]);
        assert!(!app.active().restore_cursor);
        assert_eq!(app.active().view.notebook_cell, 0);
        assert!(output
            .shapes
            .iter()
            .any(|shape| { super::super::tests::text_rect(&shape.shape, "last").is_some() }));
        app.focus_group(1, false);
        assert_eq!(app.active().view.notebook_cell, 1);
    }

    #[test]
    fn notebook_split_keeps_its_selected_cell_after_an_insertion() {
        use super::super::tests::frame;
        let initial = INITIAL.replace(
            r#""execution_count":null}]"#,
            r#""execution_count":null},{"id":"last","cell_type":"raw","source":"last","metadata":{}}]"#,
        );
        let (_session, ctx, mut app, _, key) = open_text(&initial);
        frame(&ctx, &mut app, vec![]);
        app.split(1);
        app.focus_group(1, false);
        app.remember_notebook_cell(1, Some("last"));
        frame(&ctx, &mut app, vec![]);
        app.focus_group(0, false);
        let model = app.notebooks.get(key).unwrap().as_ref().unwrap();
        let edit = model.add_cell(Some(0), Kind::Raw, "inserted").unwrap();
        app.start_notebook_edit(&ctx, key, Mutation::Splice(edit));
        finish(&mut app, &ctx);
        let current = DocumentRevision(key.0, app.active().page.info.revision);
        app.notebooks.put(
            current,
            Notebook::parse(&app.active().page.text).map(Arc::new),
        );
        app.focus_group(1, false);
        frame(&ctx, &mut app, vec![]);
        let view = &app.active().view;
        assert_eq!(view.notebook_cell, 2);
        assert_eq!(view.notebook_cell_id.as_deref(), Some("last"));
    }

    #[test]
    fn notebook_explicit_location_opens_json_even_at_the_first_character() {
        let (session, ctx, mut app, _, _) = open_text(INITIAL);
        let path = session.path().join("location.ipynb");
        std::fs::write(&path, INITIAL).unwrap();
        let canonical = path.canonicalize().unwrap();
        app.open(&ctx, Some(PathBuf::from(format!("{}:1:1", path.display()))));
        let deadline = Instant::now() + Duration::from_secs(5);
        while !app.active().view.notebook_source {
            app.receive(&ctx);
            assert!(
                Instant::now() < deadline,
                "opening a notebook location timed out"
            );
            thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(app.active().page.info.path.as_deref(), canonical.to_str());
        assert_eq!(app.active().view.head, 0);
    }

    #[test]
    fn notebook_cache_keeps_four_split_projections_and_an_offscreen_draft() {
        let (_session, _, mut app, _, draft_key) = open_text(INITIAL);
        draft(&mut app, draft_key);
        for id in 20..(20 + panes::MAX_GROUPS as u64) {
            app.notebooks.put(
                DocumentRevision(id, 0),
                Ok(Arc::new(Notebook::parse(INITIAL).unwrap())),
            );
        }
        assert!(app.notebooks.get(draft_key).is_some());
        for id in 20..(20 + panes::MAX_GROUPS as u64) {
            assert!(app.notebooks.get(DocumentRevision(id, 0)).is_some());
        }
        app.notebooks
            .put(DocumentRevision(99, 0), Err("invalid notebook".into()));
        assert!(app.notebooks.get(draft_key).is_some());
        assert_eq!(app.notebooks.loaded.len(), CACHE_ENTRIES);
    }

    #[test]
    #[ignore = "manual notebook viewport CPU profile"]
    fn profile_notebook_viewport() {
        use super::super::tests::frame_size;
        let short = "values = [1, 2, 3]\nprint(sum(values))\n";
        let long = short.repeat(6_000);
        for (count, cell_source) in [(1_000, short), (10_000, short), (1, long.as_str())] {
            let cells: Vec<_> = (0..count)
                .map(|id| {
                    serde_json::json!({"id":id.to_string(), "cell_type":"code",
                "source":cell_source, "outputs":[], "execution_count":null, "metadata":{}})
                })
                .collect();
            let source =
                serde_json::json!({"nbformat":4,"nbformat_minor":5,"metadata":{},"cells":cells})
                    .to_string();
            let (_session, ctx, mut app, _, _) = open_text(&source);
            app.settings.show_sidebar = false;
            ctx.global_style_mut(|style| {
                style.scroll_animation = egui::style::ScrollAnimation::none()
            });
            let size = egui::vec2(1280.0, 820.0);
            for _ in 0..5 {
                frame_size(&ctx, &mut app, vec![], size);
            }
            let mut timings = Vec::new();
            for _ in 0..50 {
                let now = Instant::now();
                frame_size(
                    &ctx,
                    &mut app,
                    vec![
                        egui::Event::PointerMoved(egui::pos2(350.0, 190.0)),
                        egui::Event::MouseWheel {
                            phase: egui::TouchPhase::Move,
                            source: egui::MouseWheelSource::Unknown,
                            unit: egui::MouseWheelUnit::Point,
                            delta: egui::vec2(0.0, -44.0),
                            modifiers: Modifiers::NONE,
                        },
                    ],
                    size,
                );
                timings.push(now.elapsed().as_secs_f64() * 1000.0);
            }
            timings.sort_by(f64::total_cmp);
            eprintln!(
                "Notebook {count} cells ({} bytes per source), CPU scroll frames: p50={:.3} ms p95={:.3} ms",
                cell_source.len(),
                timings[24], timings[47]
            );
            if count == 1 {
                app.focus_editor_command(&ctx);
                frame_size(&ctx, &mut app, vec![], size);
                let mut typing = Vec::new();
                for _ in 0..20 {
                    let now = Instant::now();
                    frame_size(&ctx, &mut app, vec![egui::Event::Text("x".into())], size);
                    typing.push(now.elapsed().as_secs_f64() * 1000.0);
                    assert!(app.notebooks.has_draft());
                    finish(&mut app, &ctx);
                }
                typing.sort_by(f64::total_cmp);
                eprintln!(
                    "Long notebook cell CPU typing frames: p50={:.3} ms p95={:.3} ms",
                    typing[9], typing[18]
                );
            }
        }
    }
}
