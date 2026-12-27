use super::quality::{Config, FileOperation};
use super::*;
use std::path::{Path, PathBuf};

const SYMBOLS_FIELD: &str = "symbols-query";
const SNIPPETS_FIELD: &str = "snippets-query";

pub(super) fn shortcut(value: &str) -> Result<Option<egui::KeyboardShortcut>, String> {
    if value.trim().is_empty() {
        return Ok(None);
    }
    let mut modifiers = Modifiers::NONE;
    let mut key = None;
    for part in value.split('+').map(str::trim) {
        match part.to_ascii_lowercase().as_str() {
            "primary" => modifiers.command = true,
            "ctrl" | "control" => {
                modifiers.ctrl = true;
                if !cfg!(target_os = "macos") {
                    modifiers.command = true;
                }
            }
            "cmd" | "command" => {
                modifiers.mac_cmd = true;
                if cfg!(target_os = "macos") {
                    modifiers.command = true;
                }
            }
            "shift" => modifiers.shift = true,
            "alt" | "option" => modifiers.alt = true,
            _ => {
                if key.is_some() {
                    return Err(format!("Invalid shortcut: {value}"));
                }
                key = Key::from_name(part).or_else(|| Key::from_name(&part.to_uppercase()));
                if key.is_none() {
                    return Err(format!("Unknown key in shortcut: {value}"));
                }
            }
        }
    }
    Ok(Some(egui::KeyboardShortcut::new(
        modifiers,
        key.ok_or("Shortcut needs a key.")?,
    )))
}
impl HeditApp {
    pub(super) fn filter_overridden_clipboard(&mut self, ctx: &egui::Context) {
        let editor_id = self.editor_id();
        if !ctx.memory(|m| m.has_focus(editor_id)) {
            return;
        }
        let copy = self.overridden(Command::Copy);
        let cut = self.overridden(Command::Cut);
        let paste = self.overridden(Command::Paste);
        let has_paste = ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Paste(_))));
        let requested = if has_paste {
            std::mem::take(&mut self.quality.paste_requested)
        } else {
            false
        };
        ctx.input_mut(|i| {
            i.events.retain(|event| match event {
                egui::Event::Copy => !copy,
                egui::Event::Cut => !cut,
                egui::Event::Paste(_) => !paste || requested,
                _ => true,
            })
        });
    }
    pub(super) fn quality_shortcuts(&mut self, ctx: &egui::Context) {
        // Enter belongs to a window only while its own field has focus, so it
        // still types a newline in the editor beside an open window.
        let focused = ctx.memory(|m| m.focused());
        let field = |name: &str| focused == Some(egui::Id::unique(name));
        if self.quality.snippets_open
            && field(SNIPPETS_FIELD)
            && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter))
        {
            let query = self.quality.snippet_query.to_lowercase();
            let language = self.active().language().id();
            if let Some(snippet) = self
                .quality
                .config
                .snippets
                .iter()
                .find(|s| {
                    s.is_ready()
                        && s.language.as_deref().is_none_or(|l| l == language)
                        && format!("{} {}", s.trigger, s.description)
                            .to_lowercase()
                            .contains(&query)
                })
                .cloned()
            {
                self.insert_snippet(snippet, 0);
                self.quality.snippets_open = false;
            }
        } else if self.quality.symbols_open
            && field(SYMBOLS_FIELD)
            && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter))
        {
            if !self.jobs.is_running() && !self.closing && self.symbols_current() {
                let query = self.quality.symbol_query.to_lowercase();
                if let Some(symbol) = self
                    .quality
                    .symbols
                    .as_ref()
                    .and_then(|lookup| lookup.results.as_ref())
                    .and_then(|symbols| {
                        symbols
                            .iter()
                            .find(|s| s.name.to_lowercase().contains(&query))
                    })
                {
                    self.open_symbol(ctx, symbol.path.clone(), symbol.line);
                }
            }
        } else if (self.quality.folders_open
            || self.sidebar_visible(workbench_navigation::Sidebar::Search))
            && folder_search::FIELDS.into_iter().any(field)
            && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter))
        {
            self.folder_search(ctx, self.quality.folder_replace);
        }

        let id = self.editor_id();
        let focused = ctx.memory(|m| m.has_focus(id));
        self.dispatch_configured_keys(ctx, focused, false);
        self.dispatch_all_defaults(
            ctx,
            &[
                Command::FindFiles,
                Command::FindPrevious,
                Command::Symbols,
                Command::NavBack,
                Command::NavForward,
                Command::Complete,
            ],
        );
    }
    pub(super) fn close_tab_group(&mut self, right: bool) {
        self.sync_groups();
        if !right || !self.source_control.review_selected {
            self.close_unpinned_git_diffs(true);
        }
        let current = self.active().view.id;
        let ids = self.group_tab_ids(self.panes.focused);
        let active = ids.iter().position(|id| *id == current).unwrap_or(0);
        let tabs = ids
            .into_iter()
            .enumerate()
            .rev()
            .filter(|(position, id)| {
                *id != current
                    && (!right || *position > active)
                    && self
                        .workspace
                        .open
                        .iter()
                        .any(|b| b.view.id == *id && !b.view.pinned)
            })
            .map(|(_, id)| id)
            .collect();
        self.request_close(tabs);
    }
    pub(super) fn finish_preview(&mut self) {
        if !self.quality.preview_request {
            return;
        }
        self.quality.preview_request = false;
        let current = self.active().view.id;
        let owner = self
            .quality
            .preview_group
            .take()
            .unwrap_or(self.panes.focused_id());
        if let Some(previous) = self.quality.preview.take() {
            if previous != current {
                if let Some(index) = self.workspace.open.iter().position(|b| {
                    b.view.id == previous
                        && !b.page.info.dirty
                        && !b.view.pinned
                        && !self.notebooks.dirty(previous)
                }) {
                    if !self.detach_shared_preview(owner, previous) {
                        let result = if self.workspace.remote.is_some() {
                            self.workspace.close(index)
                        } else {
                            self.workspace.forget(index)
                        };
                        self.report(result);
                    }
                }
            }
        }
        if !self.active().view.pinned
            && !self.active().page.info.dirty
            && !self.notebooks.dirty(current)
        {
            self.quality.preview = Some(current);
            self.quality.preview_group = Some(self.panes.focused_id());
        }
    }
    pub(super) fn quality_windows(&mut self, ctx: &egui::Context) {
        self.review_local_run(ctx);
        self.review_markdown_link(ctx);
        if self.quality.file_history.is_some() {
            self.file_history_window(ctx);
        }
        if self.quality.folders_open {
            self.folder_search_window(ctx);
        }
        if self.quality.symbols_open {
            self.symbols_window(ctx);
        }
        if self.quality.diff_open {
            self.diff_window(ctx);
        }
        self.conflict_blocks_window(ctx);
        if self.quality.file_action.is_some() {
            self.file_action_window(ctx);
        }
        if self.quality.settings_open {
            self.advanced_settings_window(ctx);
        }
        if self.quality.encoding_open {
            self.encoding_window(ctx);
        }
        self.completion_popup(ctx);
        self.signature_popup(ctx);
        self.workspace_undo_window(ctx);
        self.hover_definitions(ctx);
        self.macro_name_window(ctx);
        if self.quality.snippets_open {
            self.snippets_window(ctx);
        }
        if self.quality.recent_open {
            let mut open = true;
            let mut selected = None;
            egui::Window::new("Recent projects")
                .open(&mut open)
                .collapsible(false)
                .max_width((ctx.viewport_rect().width() - 32.0).max(300.0))
                .max_height((ctx.viewport_rect().height() - 32.0).max(220.0))
                .vscroll(true)
                .default_width(480.0)
                .show(ctx, |ui| {
                    for path in &self.quality.recent {
                        if controls::secondary_button(ui, &path.display().to_string(), true)
                            .clicked()
                        {
                            selected = Some(path.clone());
                        }
                    }
                });
            self.quality.recent_open = open;
            if let Some(path) = selected {
                self.quality.recent_open = false;
                self.load_project(ctx, Some(path));
            }
        }
    }
    fn open_symbol(&mut self, ctx: &egui::Context, path: PathBuf, line: usize) {
        self.close_overlay(ctx, overlays::Overlay::Symbols);
        if path == Path::new(self.active().page.info.path.as_deref().unwrap_or_default()) {
            self.navigation_mark();
            self.jump_to_picker_line(ctx, goto_anything::PickerLine::Page(line));
            self.focus_editor = true;
        } else {
            self.open_existing_location(ctx, path, line as u64, 1);
        }
    }

    fn symbols_window(&mut self, ctx: &egui::Context) {
        let mut open = true;
        let mut reload = false;
        let mut selected = None;
        let busy = self.jobs.is_running() || self.closing;
        let project_available = self.project_symbols_available();
        let current = self.symbols_current();
        egui::Window::new("Go to symbol")
            .open(&mut open)
            .max_width((ctx.viewport_rect().width() - 32.0).max(300.0))
            .max_height((ctx.viewport_rect().height() - 32.0).max(220.0))
            .vscroll(true)
            .collapsible(false)
            .default_width(620.0)
            .show(ctx, |ui| {
                let response =
                    crate::app::bidi_view::field(ui, &mut self.quality.symbol_query, |edit| {
                        edit.id(egui::Id::unique(SYMBOLS_FIELD))
                            .return_key(None)
                            .hint_text("Filter symbols")
                    })
                    .accessible_name("Filter symbols");
                if self.quality.symbol_focus {
                    response.request_focus();
                    self.quality.symbol_focus = false;
                }
                ui.add_enabled_ui(!busy, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        let scope = ui.add_enabled(
                            project_available,
                            egui::Checkbox::new(
                                &mut self.quality.symbols_project,
                                "All project folders",
                            ),
                        );
                        reload = scope.changed();
                        if project_available {
                            scope.on_hover_text("Generated and ignored folders are skipped.");
                        } else {
                            scope.on_disabled_hover_text(
                                "Open a local folder to search its symbols.",
                            );
                        }
                        reload |= controls::secondary_button(ui, "Refresh symbols", true).clicked();
                    });
                });
                let lookup = self.quality.symbols.as_ref();
                if reload || lookup.is_some_and(|lookup| self.jobs.owns(lookup.job)) {
                    ui.weak("Loading symbols...");
                    return;
                }
                if !current {
                    ui.weak("The document or project changed. Refresh symbols.");
                    return;
                }
                let Some(results) = lookup.and_then(|lookup| lookup.results.as_ref()) else {
                    ui.weak("Couldn't load symbols. Refresh to try again.");
                    return;
                };
                let query = self.quality.symbol_query.to_lowercase();
                let mut symbols = results
                    .iter()
                    .filter(|symbol| symbol.name.to_lowercase().contains(&query))
                    .peekable();
                if symbols.peek().is_none() {
                    ui.weak(if query.is_empty() {
                        "No symbols found."
                    } else {
                        "No symbols match the filter."
                    });
                    return;
                }
                ui.add_enabled_ui(!busy, |ui| {
                    egui::ScrollArea::vertical()
                        .max_height(360.0)
                        .show(ui, |ui| {
                            for symbol in symbols {
                                let location = if symbol.path.as_os_str().is_empty() {
                                    format!("line {}", symbol.line)
                                } else {
                                    format!("{}:{}", symbol.path.display(), symbol.line)
                                };
                                let label = format!("{} — {location}", symbol.name);
                                if ui.selectable_label(false, label).clicked() {
                                    selected = Some((symbol.path.clone(), symbol.line));
                                }
                            }
                        });
                });
            });
        if !open {
            self.close_overlay(ctx, overlays::Overlay::Symbols);
            self.focus_editor = true;
        } else if reload {
            self.list_symbols(ctx);
        } else if let Some((path, line)) = selected {
            self.open_symbol(ctx, path, line);
        }
    }
    fn diff_window(&mut self, ctx: &egui::Context) {
        let mut open = true;
        let mut disk = false;
        let mut mine = false;
        let files = self.quality.comparison_paths.as_ref();
        let title = if files.is_some() {
            "Compare files"
        } else if self.quality.git_diff {
            "Git changes compared with HEAD"
        } else if self
            .quality
            .diff_target
            .as_ref()
            .is_some_and(|(_, _, disk)| matches!(disk, quality::DiskVersion::Host { .. }))
        {
            "Compare with Host Disk"
        } else {
            "Disk and editor comparison"
        };
        egui::Window::new(title).open(&mut open).max_width((ctx.viewport_rect().width()-32.0).max(300.0)).max_height((ctx.viewport_rect().height()-32.0).max(220.0)).vscroll(true).collapsible(false).default_width(760.0).show(ctx,|ui|{
            if let Some((left, right)) = files {
                ui.label(format!("{} → {}", left.display(), right.display()));
            }
            if self.quality.diff.is_empty() {
                ui.label("No changes.");
            }
            let compare_disk = !self.quality.git_diff && files.is_none();
            let height = if compare_disk {
                // Leave the overwrite warning and both choices outside the scrolling diff.
                (ctx.viewport_rect().height() * 0.4).min(460.0)
            } else {
                460.0
            };
            egui::ScrollArea::both().max_height(height).show(ui, |ui| {
                let mut text = self.quality.diff.as_str();
                ui.add(egui::TextEdit::multiline(&mut text).code_editor().desired_width(f32::INFINITY));
            });
            if compare_disk {
                let target = self.quality.diff_target.as_ref().map(|(id, revision, _)| (*id, *revision));
                let valid = !self.jobs.is_running() && !self.active().page.info.paged
                    && target == Some((self.active().view.id, self.active().page.info.revision));
                ui.label("Taking the disk version keeps your previous text in Undo. Keeping the editor version overwrites the compared disk version.");
                ui.push_id(target, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        disk = controls::secondary_button(ui, "Take disk version", valid).clicked();
                        mine = controls::destructive_button(ui, &self.theme, "Keep editor version and save", valid).clicked();
                    });
                });
            }
        });
        self.quality.diff_open = open;
        if disk || mine {
            self.resolve_disk_comparison(ctx, disk);
        }
    }
    fn file_action_window(&mut self, ctx: &egui::Context) {
        let Some(action) = &mut self.quality.file_action else {
            return;
        };
        let mut open = true;
        let mut choice = controls::Choice::None;
        let title = match action.operation {
            FileOperation::Rename => "Rename",
            FileOperation::Move => "Move",
            FileOperation::Duplicate => "Duplicate",
            FileOperation::Trash => "Move to Trash",
            FileOperation::Delete => "Delete permanently",
        };
        egui::Window::new(title)
            .open(&mut open)
            .max_width((ctx.viewport_rect().width() - 32.0).max(300.0))
            .max_height((ctx.viewport_rect().height() - 32.0).max(220.0))
            .vscroll(true)
            .collapsible(false)
            .show(ctx, |ui| {
                let first = !ctx.memory(|m| m.areas().visible_last_frame(&ui.layer_id()));
                egui::ScrollArea::vertical()
                    .max_height(ctx.content_rect().height() * 0.3)
                    .show(ui, |ui| {
                        ui.add(egui::Label::new(action.path.display().to_string()).wrap());
                    });
                let mut enter = false;
                match action.operation {
                    FileOperation::Rename | FileOperation::Duplicate => {
                        let response = ui.text_edit_singleline(&mut self.quality.file_name);
                        if first {
                            response.request_focus();
                            self.focus_editor = false;
                        }
                        enter = response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    }
                    FileOperation::Trash => {
                        ui.label(if self.workspace.remote.is_some() {
                            "This moves the item to the SSH host's trash. Open buffers stay recoverable."
                        } else {
                            "You can restore the item from your system trash. Open buffers stay recoverable."
                        });
                        ui.checkbox(&mut action.skip_trash_confirmation, "Don't show again");
                    }
                    FileOperation::Delete => {
                        ui.label("This permanently deletes the item and any files it contains. Open buffers stay recoverable.");
                    }
                    FileOperation::Move => {}
                }
                let confirm = if action.operation == FileOperation::Delete {
                    "Delete"
                } else {
                    title
                };
                let enabled = !self.jobs.is_running() && !self.closing;
                choice = ui.push_id(&action.path, |ui| match action.operation {
                    FileOperation::Trash | FileOperation::Delete => {
                        controls::review_buttons(ui, first, false, |ui| {
                            controls::destructive_button(ui, &self.theme, confirm, enabled)
                        })
                    }
                    _ => controls::dialog_buttons(ui, &self.theme, confirm, enabled, enter),
                }).inner;
            });
        if !open || choice == controls::Choice::Cancel {
            self.quality.file_action = None;
            self.restore_transient_focus(ctx, overlays::Overlay::FileAction);
        } else if choice == controls::Choice::Confirm {
            self.perform_file_action(ctx);
        }
    }
    fn advanced_settings_window(&mut self, ctx: &egui::Context) {
        if self.quality.settings_project {
            self.project_settings_window(ctx);
            return;
        }
        let mut open = true;
        let mut save = false;
        egui::Window::new("Key bindings and snippets").open(&mut open).max_width((ctx.viewport_rect().width()-32.0).max(300.0)).max_height((ctx.viewport_rect().height()-32.0).max(220.0)).vscroll(true).collapsible(false).default_width(740.0).show(ctx,|ui|{
            ui.label("Keybindings override defaults. Use Primary for Ctrl/Cmd, e.g. Primary+Shift+F. An empty shortcut unbinds a command.");
            ui.label("Snippets support ${SELECTION}, fields ($1, ${1:text}) visited with Tab, and $0 for the final cursor. Type a trigger then Tab, or use Tools → Insert snippet.");
            ui.collapsing("Command identifiers",|ui|{egui::ScrollArea::vertical().max_height(120.0).show(ui,|ui|{for command in Command::ALL{ui.label(format!("{} — {}",serde_json::to_value(command).unwrap().as_str().unwrap(),command.label()));}});});
            ui.label("Formatting defaults are under Settings → Formatting.");
            egui::ScrollArea::vertical().max_height((ctx.viewport_rect().height()-260.0).clamp(100.0,380.0)).show(ui,|ui|{super::bidi_view::code_field(ui, &mut self.quality.settings_json, egui::Id::unique("advanced-settings-json"), |edit| edit.desired_rows(18).desired_width(f32::INFINITY));});
            save = controls::primary_button(ui, &self.theme, "Save settings", !self.jobs.is_running()).clicked();
        });
        self.quality.settings_open = open;
        if save {
            let result = (|| {
                let config: Config =
                    serde_json::from_str(&self.quality.settings_json).map_err(|e| e.to_string())?;
                let mut commands = std::collections::HashSet::new();
                let mut shortcuts: Vec<&str> = Vec::new();
                for binding in &config.keybindings {
                    if !commands.insert(&binding.command) {
                        return Err("A command has more than one keyboard override.".into());
                    }
                    let keys = chords::parse(&binding.shortcut)?;
                    if shortcuts
                        .iter()
                        .any(|text| shortcut_preset::bindings_collide(&keys, text))
                    {
                        return Err("Two commands use the same shortcut.".into());
                    }
                    shortcuts.push(&binding.shortcut);
                }
                if config.snippets.len() > 1000
                    || config
                        .snippets
                        .iter()
                        .any(|s| s.trigger.len() > 256 || s.body.len() > 64 * 1024)
                {
                    return Err("Snippet collection exceeds supported limits.".into());
                }
                self.save_config(config)?;
                Ok(())
            })();
            self.report(result);
            self.apply_format_preferences();
        }
    }
    fn encoding_window(&mut self, ctx: &egui::Context) {
        let mut open = true;
        let mut convert = false;
        let mut reopen = false;
        let mut choose = false;
        egui::Window::new("File encoding").open(&mut open).max_width((ctx.viewport_rect().width()-32.0).max(300.0)).max_height((ctx.viewport_rect().height()-32.0).max(220.0)).vscroll(true).collapsible(false).show(ctx,|ui|{
            ui.label(format!("Current: {}",self.active().page.info.encoding));
            egui::ComboBox::from_label("Encoding").selected_text(&self.quality.encoding).show_ui(ui,|ui|{for &label in hedit::text_encoding::LABELS{ui.selectable_value(&mut self.quality.encoding,label.to_owned(),label);}});
            ui.label("Conversion rejects characters the target encoding cannot represent. UTF-16 BOMs are detected automatically; legacy encodings must be selected explicitly.");
            ui.add_enabled_ui(!self.jobs.is_running()&&!self.active().follow,|ui|{
                convert = controls::primary_button(ui, &self.theme, "Use encoding for next save", true).clicked();
                reopen = controls::secondary_button(ui, "Reopen current file with encoding", !self.active().page.info.dirty && self.active().page.info.path.is_some()).clicked();
                choose = controls::secondary_button(ui, "Open file with encoding…", true).clicked();
            });
        });
        self.quality.encoding_open = open;
        let label = self.quality.encoding.clone();
        if convert {
            let id = self.active().view.id;
            let editor = Arc::clone(&self.workspace.editor);
            self.job(ctx, move || {
                let shared = editor.get(id)?;
                let mut doc = shared.lock().map_err(|e| e.to_string())?;
                doc.set_encoding(&label)?;
                Ok(Action::Page(id, doc.page(0)?, None))
            });
        } else if reopen || choose {
            let old = (!choose)
                .then(|| self.active().page.info.path.clone().map(PathBuf::from))
                .flatten();
            let id = self.active().view.id;
            let editor = Arc::clone(&self.workspace.editor);
            self.job(ctx, move || {
                let path = match old.or_else(|| {
                    rfd::FileDialog::new()
                        .set_title("Open with encoding")
                        .pick_file()
                }) {
                    Some(p) => p,
                    None => return Ok(Action::Nothing),
                };
                let mut doc = Document::open_with_encoding(
                    if choose { editor.id() } else { id },
                    &path,
                    &label,
                )?;
                let page = doc.page(0)?;
                if choose {
                    Ok(Action::Add(Box::new(doc), page, None))
                } else {
                    *editor.get(id)?.lock().map_err(|e| e.to_string())? = doc;
                    Ok(Action::Page(id, page, None))
                }
            });
        }
    }
    fn snippets_window(&mut self, ctx: &egui::Context) {
        let mut open = true;
        let mut selected = None;
        egui::Window::new("Insert snippet")
            .open(&mut open)
            .collapsible(false)
            .max_width((ctx.viewport_rect().width() - 32.0).max(300.0))
            .max_height((ctx.viewport_rect().height() - 32.0).max(220.0))
            .vscroll(true)
            .default_width(480.0)
            .show(ctx, |ui| {
                let response = crate::app::bidi_view::prose_field(
                    ui,
                    &mut self.quality.snippet_query,
                    |edit| edit.id(egui::Id::unique(SNIPPETS_FIELD)),
                )
                .accessible_name("Filter snippets");
                if self.quality.snippet_focus {
                    response.request_focus();
                    self.quality.snippet_focus = false;
                }
                let query = self.quality.snippet_query.to_lowercase();
                for snippet in self.quality.config.snippets.iter().filter(|s| s.is_ready()) {
                    if snippet
                        .language
                        .as_deref()
                        .is_some_and(|l| l != self.active().language().id())
                    {
                        continue;
                    }
                    if format!("{} {}", snippet.trigger, snippet.description)
                        .to_lowercase()
                        .contains(&query)
                        && controls::secondary_button(
                            ui,
                            &format!("{} — {}", snippet.trigger, snippet.description),
                            !self.jobs.is_running(),
                        )
                        .clicked()
                    {
                        selected = Some(snippet.clone());
                    }
                }
            });
        self.quality.snippets_open = open;
        if let Some(snippet) = selected {
            if !self.jobs.is_running() {
                self.insert_snippet(snippet, 0);
            }
            self.quality.snippets_open = false;
        }
    }
}
