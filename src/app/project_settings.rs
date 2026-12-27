//! Two views of one project-settings draft. Nothing applies until Save.
use super::*;
use hedit::projects::{self, Defaults, Formatting};
use serde_json::{Map, Value};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum View {
    #[default]
    Gui,
    Json,
}

#[derive(Default)]
pub(super) struct Editor {
    pub view: View,
    pub draft: Defaults,
    pub scope: Option<String>,
    pub error: Option<String>,
    pub dirty: bool,
    pub saved: bool,
    pub loading: bool,
    baseline: Option<Value>,
    origin: Option<PathBuf>,
}

pub(super) struct SettingsSave {
    origin: Option<PathBuf>,
    submitted: String,
    draft: Defaults,
    settings: Value,
    expected: Option<Value>,
    dirty_paths: Vec<PathBuf>,
}

pub(super) type IndentationUpdates = std::collections::HashMap<
    u64,
    (
        quality::FormattingInput,
        Result<projects::ResolvedFormatting, String>,
    ),
>;

impl SettingsSave {
    fn persist(&self) -> Result<(), String> {
        if let Some(path) = &self.origin {
            let path = path.canonicalize().map_err(|error| error.to_string())?;
            if self
                .dirty_paths
                .iter()
                .any(|dirty| dirty == &path || dirty.canonicalize().ok().as_ref() == Some(&path))
            {
                return Err(
                    "Save or discard edits in the project file before applying this draft.".into(),
                );
            }
            projects::save_settings(
                &path,
                self.expected.as_ref().unwrap_or(&Value::Null),
                &self.settings,
            )?;
        }
        Ok(())
    }

    fn save_and_resolve_indentation(
        &self,
        inputs: Vec<(u64, quality::FormattingInput)>,
    ) -> Result<IndentationUpdates, String> {
        self.persist()?;
        Ok(inputs
            .into_iter()
            .map(|(id, input)| {
                let result = input.resolve();
                (id, (input, result))
            })
            .collect())
    }
}

fn parse(text: &str) -> Result<Defaults, String> {
    if text.len() > 1024 * 1024 {
        return Err("Project settings exceed 1 MiB.".into());
    }
    let draft: Defaults = serde_json::from_str(text).map_err(|e| e.to_string())?;
    draft.formatting.validate()?;
    for (language, formatting) in &draft.languages {
        formatting
            .validate()
            .map_err(|e| format!("{language}: {e}"))?;
    }
    Ok(draft)
}

/// Update supported fields while retaining extra JSON keys and custom syntax IDs.
fn merge_formatting(value: &mut Value, formatting: &Formatting) -> Result<(), String> {
    if !value.is_object() {
        *value = Value::Object(Map::new());
    }
    let fields = serde_json::to_value(formatting).map_err(|e| e.to_string())?;
    value
        .as_object_mut()
        .unwrap()
        .extend(fields.as_object().unwrap().clone());
    Ok(())
}

impl Editor {
    fn sync_json(&self, text: &mut String) -> Result<(), String> {
        let mut value: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
        let root = value
            .as_object_mut()
            .ok_or("Settings must be a JSON object.")?;
        merge_formatting(
            root.entry("formatting")
                .or_insert_with(|| Value::Object(Map::new())),
            &self.draft.formatting,
        )?;
        let languages = root
            .entry("languages")
            .or_insert_with(|| Value::Object(Map::new()));
        let languages = languages
            .as_object_mut()
            .ok_or("Languages must be a JSON object.")?;
        languages.retain(|language, _| self.draft.languages.contains_key(language));
        for (language, formatting) in &self.draft.languages {
            merge_formatting(
                languages
                    .entry(language.clone())
                    .or_insert_with(|| Value::Object(Map::new())),
                formatting,
            )?;
        }
        *text = serde_json::to_string_pretty(&value).map_err(|e| e.to_string())?;
        Ok(())
    }

    fn gui(&mut self, ui: &mut egui::Ui) -> bool {
        let mut changed = false;
        let mut add = None;
        let mut remove = false;
        ui.horizontal_wrapped(|ui| {
            ui.label("Scope");
            egui::ComboBox::from_id_salt("project-settings-scope")
                .selected_text(
                    self.scope
                        .as_deref()
                        .map_or("Project defaults", language_name),
                )
                .width(180.0)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.scope, None, "Project defaults");
                    for language in self.draft.languages.keys() {
                        ui.selectable_value(
                            &mut self.scope,
                            Some(language.clone()),
                            language_name(language),
                        );
                    }
                });
            egui::ComboBox::from_id_salt("project-settings-add-language")
                .selected_text("Add language…")
                .height(200.0)
                .show_ui(ui, |ui| {
                    for language in syntax::Language::ALL {
                        if !self.draft.languages.contains_key(language.id())
                            && ui.selectable_label(false, language.label()).clicked()
                        {
                            add = Some(language.id().to_owned());
                        }
                    }
                });
            if self.scope.is_some() {
                remove = controls::compact_button(ui, "Remove override").clicked();
            }
        });
        if let Some(language) = add {
            self.draft
                .languages
                .insert(language.clone(), Formatting::default());
            self.scope = Some(language);
            changed = true;
        }
        if remove {
            if let Some(language) = self.scope.take() {
                self.draft.languages.remove(&language);
            }
            changed = true;
        }
        ui.add_space(6.0);
        ui.add(
            egui::Label::new(
                RichText::new(if self.scope.is_some() {
                    "Inherited values use project defaults. .editorconfig takes precedence."
                } else {
                    "Inherited values use editor settings. .editorconfig takes precedence."
                })
                .small()
                .weak(),
            )
            .wrap(),
        );
        ui.add_space(12.0);
        let formatting = match self.scope.as_deref() {
            Some(language) => self.draft.languages.get_mut(language).unwrap(),
            None => &mut self.draft.formatting,
        };
        changed |= formatting_fields(ui, formatting);
        changed
    }
}

fn language_name(id: &str) -> &str {
    syntax::Language::from_id(id).map_or(id, |l| l.label())
}

fn string_field(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut Option<String>,
    choices: &[(&str, &str)],
) -> bool {
    let mut changed = false;
    preferences::row(ui, label, |ui| {
        let selected = value.as_deref().map_or("Inherit", |current| {
            choices
                .iter()
                .find(|(v, _)| *v == current)
                .map_or(current, |(_, label)| *label)
        });
        egui::ComboBox::from_id_salt(label)
            .width(220.0)
            .selected_text(selected)
            .show_ui(ui, |ui| {
                changed |= ui.selectable_value(value, None, "Inherit").changed();
                for (v, label) in choices {
                    changed |= ui
                        .selectable_value(value, Some((*v).into()), *label)
                        .changed();
                }
            });
    });
    changed
}

fn bool_field(ui: &mut egui::Ui, label: &str, value: &mut Option<bool>) -> bool {
    let mut changed = false;
    preferences::row(ui, label, |ui| {
        egui::ComboBox::from_id_salt(label)
            .width(220.0)
            .selected_text(match value {
                None => "Inherit",
                Some(true) => "Enabled",
                Some(false) => "Disabled",
            })
            .show_ui(ui, |ui| {
                for (choice, label) in [
                    (None, "Inherit"),
                    (Some(true), "Enabled"),
                    (Some(false), "Disabled"),
                ] {
                    changed |= ui.selectable_value(value, choice, label).changed();
                }
            });
    });
    changed
}

fn formatting_fields(ui: &mut egui::Ui, f: &mut Formatting) -> bool {
    let mut changed = string_field(
        ui,
        "Indentation",
        &mut f.indent_style,
        &[("spaces", "Spaces"), ("tabs", "Tabs")],
    );
    ui.add_space(6.0);
    preferences::row(ui, "Tab width", |ui| {
        egui::ComboBox::from_id_salt("project-tab-width")
            .width(220.0)
            .selected_text(f.indent_size.map_or("Inherit".into(), |n| n.to_string()))
            .show_ui(ui, |ui| {
                changed |= ui
                    .selectable_value(&mut f.indent_size, None, "Inherit")
                    .changed();
                for n in 1..=8 {
                    changed |= ui
                        .selectable_value(&mut f.indent_size, Some(n), n.to_string())
                        .changed();
                }
            });
    });
    ui.add_space(6.0);
    changed |= string_field(
        ui,
        "Line endings",
        &mut f.end_of_line,
        &[("lf", "LF (Unix / macOS)"), ("crlf", "CRLF (Windows)")],
    );
    ui.add_space(6.0);
    changed |= string_field(
        ui,
        "Encoding on save",
        &mut f.charset,
        &[
            ("utf-8", "UTF-8"),
            ("utf-8-bom", "UTF-8 with BOM"),
            ("UTF-16LE", "UTF-16 LE"),
            ("UTF-16BE", "UTF-16 BE"),
            ("windows-1252", "Windows-1252"),
            ("ISO-8859-1", "Latin-1"),
            ("Shift_JIS", "Shift JIS"),
            ("GBK", "GBK"),
        ],
    );
    ui.add_space(6.0);
    changed |= bool_field(ui, "Final newline on save", &mut f.insert_final_newline);
    ui.add_space(6.0);
    changed |= bool_field(ui, "Trim trailing spaces", &mut f.trim_trailing_whitespace);
    changed
}

impl HeditApp {
    pub(super) fn open_project_settings(&mut self, ctx: &egui::Context) {
        self.quality.settings_project = true;
        self.quality.settings_open = true;
        self.focus_editor = false;
        let origin = self.quality.project_path.clone();
        let Some(path) = origin.as_ref() else {
            self.finish_project_settings_load(origin, Ok(Value::Null));
            return;
        };
        let path = path.clone();
        self.quality.project_editor.loading = true;
        self.job(ctx, move || {
            let result = projects::read_project_settings(&path);
            Ok(Action::Quality(Box::new(
                quality::Event::ProjectSettingsLoaded(origin, result),
            )))
        });
    }

    pub(super) fn finish_project_settings_load(
        &mut self,
        origin: Option<PathBuf>,
        result: Result<Value, String>,
    ) {
        self.quality.project_editor.loading = false;
        if self.quality.project_path != origin {
            return;
        }
        let (settings, error) = match result {
            Ok(settings) => (Some(settings), None),
            Err(error) => (None, Some(error)),
        };
        let baseline = origin.as_ref().and(settings.clone());
        let value = settings
            .filter(|value| !value.is_null())
            .unwrap_or_else(|| serde_json::to_value(&self.quality.project_settings).unwrap());
        self.quality.settings_json = serde_json::to_string_pretty(&value).unwrap();
        self.quality.project_editor = match parse(&self.quality.settings_json) {
            Ok(draft) => Editor {
                draft,
                error,
                ..Default::default()
            },
            Err(e) => Editor {
                view: View::Json,
                error: Some(e),
                ..Default::default()
            },
        };
        self.quality.project_editor.baseline = baseline;
        self.quality.project_editor.origin = origin;
    }

    pub(super) fn switch_project_settings_view(&mut self, view: View) -> bool {
        if view == View::Gui {
            match parse(&self.quality.settings_json) {
                Ok(draft) => {
                    let editor = &mut self.quality.project_editor;
                    if editor
                        .scope
                        .as_ref()
                        .is_some_and(|s| !draft.languages.contains_key(s))
                    {
                        editor.scope = None;
                    }
                    editor.draft = draft;
                }
                Err(error) => {
                    self.quality.project_editor.error = Some(error);
                    return false;
                }
            }
        }
        self.quality.project_editor.view = view;
        self.quality.project_editor.error = None;
        true
    }

    pub(super) fn sync_project_settings_gui(&mut self) {
        match self
            .quality
            .project_editor
            .sync_json(&mut self.quality.settings_json)
        {
            Ok(()) => {
                self.quality.project_editor.dirty = true;
                self.quality.project_editor.saved = false;
                self.quality.project_editor.error = None;
            }
            Err(error) => self.quality.project_editor.error = Some(error),
        }
    }

    fn prepare_project_settings_save(&self) -> Result<SettingsSave, String> {
        let submitted = self.quality.settings_json.clone();
        let draft = parse(&submitted)?;
        let origin = self.quality.project_path.clone();
        let editor = &self.quality.project_editor;
        if editor.origin != origin {
            return Err(
                "The active project changed. Reload its settings before saving this draft.".into(),
            );
        }
        if origin.is_some() && editor.baseline.is_none() {
            return Err("Reload the saved project settings before applying this draft.".into());
        }
        let settings = serde_json::from_str(&submitted).map_err(|error| error.to_string())?;
        let dirty_paths = self
            .workspace
            .open
            .iter()
            .filter(|buffer| buffer.page.info.dirty)
            .filter_map(|buffer| buffer.page.info.path.as_deref().map(PathBuf::from))
            .collect();
        Ok(SettingsSave {
            origin,
            submitted,
            draft,
            settings,
            expected: editor.baseline.clone(),
            dirty_paths,
        })
    }

    pub(super) fn start_project_settings_save(&mut self, ctx: &egui::Context) {
        let save = match self.prepare_project_settings_save() {
            Ok(save) => save,
            Err(error) => {
                self.quality.project_editor.error = Some(error);
                return;
            }
        };
        let inputs = self.project_indentation_inputs(&save.draft);
        self.job(ctx, move || {
            let result = save.save_and_resolve_indentation(inputs);
            Ok(Action::Quality(Box::new(
                quality::Event::ProjectSettingsSaved(save, result),
            )))
        });
    }

    fn project_indentation_inputs(&self, draft: &Defaults) -> Vec<(u64, quality::FormattingInput)> {
        self.workspace
            .open
            .iter()
            .filter(|b| !b.view.indent_overridden || !b.view.tab_size_overridden)
            .map(|b| (b.view.id, self.formatting_input_for(b, None, draft)))
            .collect()
    }

    pub(super) fn finish_project_settings_save(
        &mut self,
        save: SettingsSave,
        result: Result<IndentationUpdates, String>,
    ) {
        if self.quality.project_path != save.origin {
            return;
        }
        let editor = &mut self.quality.project_editor;
        let mut updates = match result {
            Ok(updates) => updates,
            Err(error) => {
                editor.error = Some(error);
                return;
            }
        };
        self.quality.project_settings = save.draft.clone();
        if editor.origin == save.origin {
            editor.baseline = save.origin.as_ref().map(|_| save.settings);
            if self.quality.settings_json == save.submitted {
                editor.draft = save.draft;
                editor.error = None;
                editor.dirty = false;
                editor.saved = true;
            }
        }
        for index in 0..self.workspace.open.len() {
            let b = &self.workspace.open[index];
            let Some((input, result)) = updates.remove(&b.view.id) else {
                continue;
            };
            if self.formatting_input_for(b, None, &self.quality.project_settings) != input {
                continue;
            }
            match result {
                Ok(formatting) => quality::apply_indentation(
                    &mut self.workspace.open[index],
                    formatting,
                    self.settings.detect_indentation,
                ),
                Err(error) if index == self.workspace.active => self.error = Some(error),
                Err(_) => (),
            }
        }
        self.changed();
        self.notice = "Project settings saved.".into();
    }

    #[cfg(test)]
    pub(super) fn save_project_settings_draft(&mut self) -> Result<(), String> {
        let save = self.prepare_project_settings_save()?;
        let updates =
            save.save_and_resolve_indentation(self.project_indentation_inputs(&save.draft))?;
        self.finish_project_settings_save(save, Ok(updates));
        Ok(())
    }

    pub(super) fn project_settings_window(&mut self, ctx: &egui::Context) {
        let mut open = true;
        let mut close = false;
        let size = egui::vec2(
            (ctx.viewport_rect().width() - 64.0).min(740.0),
            (ctx.viewport_rect().height() - 100.0).min(440.0),
        );
        egui::Window::new("Project settings")
            .id(egui::Id::unique("project-settings"))
            .open(&mut open)
            .collapsible(false)
            .default_size(size)
            .min_size([520.0, 300.0])
            .max_size(ctx.viewport_rect().size() - egui::vec2(40.0, 70.0))
            .default_pos(ctx.viewport_rect().center() - size * 0.5)
            .frame(
                egui::Frame::window(&ctx.global_style())
                    .inner_margin(12.0)
                    .corner_radius(8),
            )
            .show(ctx, |ui| {
                close = self.project_settings_contents(ui, false);
            });
        self.quality.settings_open = open && !close;
        if !self.quality.settings_open {
            self.restore_transient_focus(ctx, overlays::Overlay::Settings);
        }
    }
    pub(super) fn project_settings_contents(&mut self, ui: &mut egui::Ui, inline: bool) -> bool {
        if self.quality.project_editor.loading && self.jobs.is_running() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Loading project settings...");
            });
            return false;
        }
        let mut close = false;
        let mut save = false;
        ui.horizontal_wrapped(|ui| {
            for (view, label) in [(View::Gui, "GUI"), (View::Json, "JSON")] {
                if ui
                    .selectable_label(self.quality.project_editor.view == view, label)
                    .clicked()
                {
                    self.switch_project_settings_view(view);
                }
            }
            let enabled = !self.jobs.is_running();
            let reload = if self.quality.project_editor.dirty {
                controls::destructive_button(ui, &self.theme, "Discard draft and reload", enabled)
            } else {
                controls::secondary_button(ui, "Reload draft", enabled)
            };
            if reload
                .on_hover_text(
                    "Replace this draft with saved values. Choose Save settings to apply them.",
                )
                .clicked()
            {
                self.open_project_settings(ui.ctx());
                self.quality.settings_open = !inline;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if self.quality.project_editor.dirty {
                    ui.weak("Unsaved changes");
                } else if self.quality.project_editor.saved {
                    ui.weak("Saved");
                }
            });
        });
        ui.separator();
        let m = hedit::ui_style::Metrics::for_ui(ui);
        let error_limit = 2.0 * m.control;
        let error_height = if self.quality.project_editor.error.is_some() {
            error_limit + m.gap
        } else {
            0.0
        };
        let body_height =
            (ui.available_height() - preferences::footer_height(m) - error_height).max(m.control);
        let gui = self.quality.project_editor.view == View::Gui;
        let mut changed = false;
        egui::ScrollArea::both()
            .id_salt(("project-settings-body", gui))
            .min_scrolled_height(m.control)
            .max_height(body_height)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                // Expanding the inspector must not push the Save and Close
                // buttons outside the window.
                if inline {
                    self.project_scope_info(ui);
                }
                if gui {
                    changed = self.quality.project_editor.gui(ui);
                } else {
                    let response = super::bidi_view::code_field(
                        ui,
                        &mut self.quality.settings_json,
                        egui::Id::unique("project-settings-json"),
                        |edit| edit.desired_width(f32::INFINITY).desired_rows(14),
                    );
                    if response.changed() {
                        self.quality.project_editor.dirty = true;
                        self.quality.project_editor.saved = false;
                        self.quality.project_editor.error = None;
                    }
                }
            });
        if changed {
            self.sync_project_settings_gui();
        }
        if let Some(error) = &self.quality.project_editor.error {
            egui::ScrollArea::vertical()
                .id_salt("project-settings-error")
                .min_scrolled_height(m.control)
                .max_height(error_limit)
                .show(ui, |ui| {
                    ui.add(
                        egui::Label::new(RichText::new(error).color(self.theme.error.color()))
                            .wrap(),
                    );
                });
        }
        let project = self.quality.project_path.as_ref();
        let label = project
            .and_then(|p| p.file_name())
            .map(|name| name.to_string_lossy());
        let detail = project.map_or_else(
            || "Save a project to share these settings in a .hedit-project file.".into(),
            |p| p.display().to_string(),
        );
        preferences::footer(
            ui,
            label.as_deref().unwrap_or("Current workspace"),
            &detail,
            |ui| {
                save = controls::primary_button(
                    ui,
                    &self.theme,
                    "Save settings",
                    !self.jobs.is_running() && !self.closing,
                )
                .clicked();
                close = controls::secondary_button(ui, "Close", true).clicked();
            },
        );

        if save {
            self.start_project_settings_save(ui.ctx());
        }
        close
    }
}
