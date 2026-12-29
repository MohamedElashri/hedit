//! Theme gallery, quick theme switcher, user theme library, and system appearance.
use super::*;
use hedit::theme::{self as catalog, Group, UserTheme};

pub(super) const MATCH_SYSTEM_APPEARANCE_LABEL: &str = "Match the system light or dark appearance";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Slot {
    Dark,
    Light,
}

pub(super) struct Appearance {
    /// Switch between `dark` and `light` with the system appearance.
    pub(super) follow_system: bool,
    pub(super) dark: Theme,
    pub(super) light: Theme,
    /// The slot shown and edited while the Appearance page is open in follow-system mode.
    pub(super) slot: Slot,
    /// The single theme and system slots when Preferences opened, for Revert.
    original: Theme,
    original_dark: Theme,
    original_light: Theme,
    pub(super) hex: Vec<String>,
    pub(super) query: String,
    pub(super) dir: Option<PathBuf>,
    pub(super) library: Vec<UserTheme>,
    pub(super) library_errors: Vec<String>,
    /// The name field of an open “Save as new theme” form.
    pub(super) save_name: Option<String>,
    /// The theme to restore when the quick switcher is dismissed.
    pub(super) preview: Option<Theme>,
    /// Show the color editor instead of the theme gallery.
    pub(super) customizing: bool,
}

const SAMPLE: &str = "#include <cstdio>
// Scale a vector on the GPU
__global__ void scale(float* data, int n) {
    const int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i < n) data[i] *= SCALE_FACTOR + 0.5f;
}
struct Result { const char* label = \"done\"; };";

// Older versions persisted entire built-in palettes in window state. Refresh
// exact matches for older defaults so customized palettes keep their colors.
const LEGACY_INK: &str = "#10161F #161E29 #131A24 #202B39 #2B3949 #DCE6F0 #8DA0B4 #64D8CB #264E54 #EEFCFA
    #EDBE7B #F69797 #93D3A1 #859CA3 #BEA7F4 #B0D29A #EDBE7B #64D8CB #DCE6F0 #DCE6F0 #EDBE7B #DCE6F0 #BEA7F4 #BEA7F4";
const LEGACY_PAPER: &str = "#FAF8F3 #F0EEE8 #F4F2EC #E5E7DF #CCD2CB #243832 #556B62 #147568 #D1E8DE #163E33
    #8B5918 #AA3540 #287847 #59776B #7354A3 #426D26 #95552A #147568 #243832 #243832 #95552A #243832 #7354A3 #7354A3";

const PRE_WORKBENCH_INK: &str = "#303030 #383838 #262626 #424242 #454545 #D8DEE9 #A0A0A0 #E9B56B #4B5668 #F5F5F5 #E9B56B #EC7B85 #A6C88A #909090 #C5A5D9 #A6C88A #D6AA78 #78C4CC #83B6DE #E3C68F #D6AA78 #C5A5D9 #C5A5D9 #C5A5D9";
const PRE_WORKBENCH_PAPER: &str = "#FAFAFA #F2F2F2 #E8E8E8 #DDDDDD #CECECE #383838 #686868 #8B5C18 #D6E2F0 #273444 #8B5C18 #AA3540 #357544 #787878 #7952A3 #50782D #A05A2C #197885 #2868A5 #876320 #A05A2C #7952A3 #383838 #7952A3";

const V087_INK: &str = "#1F1F1F #202020 #181818 #2D2D30 #2B2B2B #D4D4D4 #9D9D9D #0078D4 #264F78 #FFFFFF
    #CCA700 #F14C4C #73C991 #909090 #C5A5D9 #A6C88A #D6AA78 #78C4CC #83B6DE #E3C68F #D6AA78 #C5A5D9 #C5A5D9 #C5A5D9";
const V087_PAPER: &str = "#FFFFFF #FFFFFF #F3F3F3 #ECECEC #E5E5E5 #1F1F1F #616161 #005FB8 #ADD6FF #000000
    #8B6900 #C42B1C #16825D #787878 #7952A3 #50782D #A05A2C #197885 #2868A5 #876320 #A05A2C #7952A3 #383838 #7952A3";

pub(super) fn refresh_saved_theme(theme: Theme) -> Theme {
    let legacy = match (theme.name.as_str(), theme.dark) {
        (catalog::INK, true) => [LEGACY_INK, PRE_WORKBENCH_INK, V087_INK],
        (catalog::PAPER, false) => [LEGACY_PAPER, PRE_WORKBENCH_PAPER, V087_PAPER],
        _ => return theme,
    };
    if legacy.iter().any(|legacy| {
        Role::ALL
            .into_iter()
            .zip(legacy.split_whitespace())
            .all(|(role, color)| theme.color(role).hex() == color)
    }) {
        catalog::builtin(&theme.name).expect("built-in default")
    } else {
        theme
    }
}

impl Appearance {
    pub(super) fn load(storage: Option<&dyn eframe::Storage>, theme: &Theme) -> Self {
        let stored = |key: &str, fallback: Theme| {
            storage
                .and_then(|s| s.get_string(key))
                .and_then(|json| Theme::from_json(&json).ok())
                .map(refresh_saved_theme)
                .unwrap_or(fallback)
        };
        let dir = if cfg!(test) {
            None
        } else {
            std::env::var_os("HEDIT_THEMES_DIR")
                .map(PathBuf::from)
                .or_else(|| hedit::settings::config_dir().map(|d| d.join("themes")))
        };
        let dark = stored("theme_dark", Theme::default());
        let light = stored("theme_light", Theme::paper());
        let mut appearance = Self {
            follow_system: storage
                .and_then(|s| eframe::get_value(s, "theme_follow_system"))
                .unwrap_or(false),
            original_dark: dark.clone(),
            original_light: light.clone(),
            dark,
            light,
            slot: if theme.dark { Slot::Dark } else { Slot::Light },
            original: theme.clone(),
            hex: hex(theme),
            query: String::new(),
            dir,
            library: Vec::new(),
            library_errors: Vec::new(),
            save_name: None,
            preview: None,
            customizing: false,
        };
        appearance.reload();
        appearance
    }
    pub(super) fn save(&self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(storage, "theme_follow_system", &self.follow_system);
        for (key, theme) in [("theme_dark", &self.dark), ("theme_light", &self.light)] {
            if let Ok(json) = theme.to_json() {
                storage.set_string(key, json);
            }
        }
    }
    pub(super) fn reload(&mut self) {
        (self.library, self.library_errors) = match &self.dir {
            Some(dir) => catalog::load_library(dir),
            None => (Vec::new(), Vec::new()),
        };
    }
    pub(super) fn remember_original(&mut self, theme: &Theme) {
        self.original = theme.clone();
        self.original_dark = self.dark.clone();
        self.original_light = self.light.clone();
    }
    /// A built-in or saved theme by name.
    pub(super) fn known(&self, name: &str) -> Option<Theme> {
        catalog::builtin(name).or_else(|| {
            self.library
                .iter()
                .find(|t| t.theme.name == name)
                .map(|t| t.theme.clone())
        })
    }
    fn slot_mut(&mut self, slot: Slot) -> &mut Theme {
        match slot {
            Slot::Dark => &mut self.dark,
            Slot::Light => &mut self.light,
        }
    }
    /// Every selectable theme: built-in dark, built-in light, then saved themes.
    fn all(&self) -> Vec<(Theme, Option<PathBuf>)> {
        catalog::builtins()
            .iter()
            .map(|t| (t.clone(), None))
            .chain(
                self.library
                    .iter()
                    .map(|t| (t.theme.clone(), Some(t.path.clone()))),
            )
            .collect()
    }
}

fn hex(theme: &Theme) -> Vec<String> {
    Role::ALL
        .into_iter()
        .map(|r| theme.color(r).hex())
        .collect()
}

fn matches(theme: &Theme, query: &str) -> bool {
    let query = query.trim().to_lowercase();
    query.is_empty()
        || theme.name.to_lowercase().contains(&query)
        || (if theme.dark { "dark" } else { "light" }).contains(&query)
}

impl HeditApp {
    /// Record the themes in use in settings.json by name.
    pub(super) fn sync_theme_settings(&mut self) {
        let a = &self.appearance;
        if a.preview.is_some() {
            return;
        }
        self.settings.follow_system_appearance = a.follow_system;
        self.settings.dark_color_theme = a.dark.name.clone();
        self.settings.light_color_theme = a.light.name.clone();
        if !a.follow_system {
            self.settings.color_theme = self.theme.name.clone();
        }
    }
    /// Use the themes settings.json names. Unknown names are reported and the
    /// current theme stays; a customized theme keeps its colors in app state.
    pub(super) fn apply_theme_settings(&mut self, ctx: &egui::Context) -> Vec<String> {
        let mut warnings = Vec::new();
        let mut resolve = |name: &str, current: &Theme| -> Option<Theme> {
            if current.name == name {
                return None;
            }
            let found = self.appearance.known(name);
            if found.is_none() {
                warnings.push(format!(
                    "Unknown theme “{name}” in settings; keeping “{}”.",
                    current.name
                ));
            }
            found
        };
        let dark = resolve(
            &self.settings.dark_color_theme.clone(),
            &self.appearance.dark.clone(),
        );
        let light = resolve(
            &self.settings.light_color_theme.clone(),
            &self.appearance.light.clone(),
        );
        let single = resolve(&self.settings.color_theme.clone(), &self.theme.clone());
        if let Some(theme) = dark {
            self.appearance.dark = theme;
        }
        if let Some(theme) = light {
            self.appearance.light = theme;
        }
        self.appearance.follow_system = self.settings.follow_system_appearance;
        if self.appearance.follow_system {
            self.sync_appearance(ctx);
        } else if let Some(theme) = single {
            self.set_theme(ctx, theme);
        }
        warnings
    }
    pub(super) fn set_theme(&mut self, ctx: &egui::Context, theme: Theme) {
        self.appearance.hex = hex(&theme);
        self.theme = theme;
        self.theme.apply(ctx);
    }
    /// The slot on screen: the one being edited in Preferences, otherwise the system's.
    fn displayed_slot(&self, ctx: &egui::Context) -> Slot {
        if self.preferences_open && self.preferences_page == PreferencesPage::Appearance {
            self.appearance.slot
        } else if ctx.system_theme() == Some(egui::Theme::Light) {
            Slot::Light
        } else {
            Slot::Dark
        }
    }
    /// Show the slot theme that matches the system appearance.
    pub(super) fn sync_appearance(&mut self, ctx: &egui::Context) {
        if !self.appearance.follow_system || self.appearance.preview.is_some() {
            return;
        }
        let slot = self.displayed_slot(ctx);
        if self.theme != *self.appearance.slot_mut(slot) {
            let wanted = self.appearance.slot_mut(slot).clone();
            self.set_theme(ctx, wanted);
        }
    }
    /// Record edits to the displayed theme in its follow-system slot.
    pub(super) fn store_displayed_theme(&mut self, ctx: &egui::Context) {
        if self.appearance.follow_system {
            let slot = self.displayed_slot(ctx);
            *self.appearance.slot_mut(slot) = self.theme.clone();
        }
    }
    pub(super) fn choose_theme(&mut self, ctx: &egui::Context, theme: Theme) {
        self.appearance.save_name = None;
        self.set_theme(ctx, theme);
        self.store_displayed_theme(ctx);
    }
    pub(super) fn set_follow_system(&mut self, ctx: &egui::Context, follow: bool) {
        self.appearance.follow_system = follow;
        if follow {
            let slot = if self.theme.dark {
                Slot::Dark
            } else {
                Slot::Light
            };
            *self.appearance.slot_mut(slot) = self.theme.clone();
            self.appearance.slot = slot;
            self.sync_appearance(ctx);
        }
    }
    /// After Preferences edits: mark modified built-ins and keep the slot current.
    pub(super) fn theme_edited(&mut self, ctx: &egui::Context, before: &Theme) {
        let recolored = self.theme.dark != before.dark
            || Role::ALL
                .into_iter()
                .any(|role| self.theme.color(role) != before.color(role));
        if recolored && self.theme.name == before.name {
            if let Some(builtin) = catalog::builtin(&self.theme.name) {
                if builtin != self.theme {
                    self.theme.name = format!("{} (modified)", builtin.name);
                }
            }
        }
        self.theme.apply(ctx);
        self.store_displayed_theme(ctx);
    }
    pub(super) fn add_imported_theme(&mut self, ctx: &egui::Context, mut theme: Theme) {
        let Some(dir) = self.appearance.dir.clone() else {
            self.choose_theme(ctx, theme);
            self.notice = "Theme imported.".into();
            return;
        };
        let taken: Vec<_> = self
            .appearance
            .all()
            .into_iter()
            .map(|(t, _)| t.name)
            .collect();
        theme.name = catalog::unique_name(&theme.name, taken.iter().map(String::as_str));
        match catalog::save_to_library(&dir, &theme, None) {
            Ok(_) => {
                self.appearance.reload();
                self.choose_theme(ctx, theme.clone());
                self.notice = format!("Theme “{}” added to your themes.", theme.name);
            }
            Err(error) => self.error = Some(format!("Cannot add the theme: {error}")),
        }
    }
    pub(super) fn save_theme(
        &mut self,
        ctx: &egui::Context,
        name: String,
        existing: Option<PathBuf>,
    ) {
        let Some(dir) = self.appearance.dir.clone() else {
            self.error = Some("No theme folder is available on this system.".into());
            return;
        };
        let theme = Theme {
            name: name.trim().into(),
            ..self.theme.clone()
        };
        if let Err(error) = theme.validate() {
            self.error = Some(error);
            return;
        }
        if existing.is_none()
            && self
                .appearance
                .library
                .iter()
                .any(|t| t.theme.name.eq_ignore_ascii_case(&theme.name))
        {
            self.error = Some(format!(
                "A saved theme is already named “{}”. Choose another name.",
                theme.name
            ));
            return;
        }
        match catalog::save_to_library(&dir, &theme, existing.as_deref()) {
            Ok(_) => {
                self.appearance.reload();
                self.choose_theme(ctx, theme.clone());
                self.notice = format!("Theme “{}” saved.", theme.name);
            }
            Err(error) => self.error = Some(error),
        }
    }
    fn delete_theme(&mut self, path: &std::path::Path) {
        match trash::delete(path) {
            Ok(()) => {
                self.appearance.reload();
                self.notice = "Theme moved to the trash.".into();
            }
            Err(error) => self.error = Some(format!("Cannot delete the theme: {error}")),
        }
    }

    pub(super) fn theme_preferences(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        self.workbench_preferences(ui);
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            if ui
                .selectable_label(!self.appearance.customizing, "Themes")
                .clicked()
            {
                self.appearance.customizing = false;
            }
            if ui
                .selectable_label(self.appearance.customizing, "Customize colors")
                .on_hover_text(format!("Edit the colors of {}", self.theme.name))
                .clicked()
            {
                self.appearance.customizing = true;
            }
            let actions = controls::action_width(ui, "Import…")
                + controls::action_width(ui, "Export…")
                + ui.spacing().item_spacing.x;
            ui.add_space((ui.available_size_before_wrap().x - actions).max(0.0));
            if controls::secondary_button(ui, "Import…", !self.jobs.is_running())
                .on_hover_text("Add a hedit theme JSON file to your themes")
                .clicked()
            {
                self.import_theme(ctx);
            }
            if controls::secondary_button(ui, "Export…", !self.jobs.is_running())
                .on_hover_text("Save the current colors as a JSON file")
                .clicked()
            {
                self.export_theme(ctx);
            }
        });
        ui.separator();
        if self.appearance.customizing {
            self.customize_theme(ui, ctx);
        } else {
            self.theme_gallery(ui, ctx);
        }
        ui.add_space(6.0);
        let original = match (self.appearance.follow_system, self.appearance.slot) {
            (false, _) => &self.appearance.original,
            (true, Slot::Dark) => &self.appearance.original_dark,
            (true, Slot::Light) => &self.appearance.original_light,
        };
        if self.theme != *original
            && controls::secondary_button(ui, &format!("Revert to {}", original.name), true)
                .on_hover_text("Restore the theme for this appearance from when Settings opened")
                .clicked()
        {
            self.choose_theme(ctx, original.clone());
        }
    }

    fn theme_gallery(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let mut follow = self.appearance.follow_system;
        if ui
            .checkbox(&mut follow, MATCH_SYSTEM_APPEARANCE_LABEL)
            .changed()
        {
            self.set_follow_system(ctx, follow);
        }
        if self.appearance.follow_system {
            ui.horizontal_wrapped(|ui| {
                for (slot, label, theme) in [
                    (Slot::Dark, "When dark", &self.appearance.dark),
                    (Slot::Light, "When light", &self.appearance.light),
                ] {
                    let text = format!("{label}: {}", theme.name);
                    if ui
                        .selectable_label(self.appearance.slot == slot, text)
                        .on_hover_text("Choose and customize the theme used in this appearance")
                        .clicked()
                    {
                        self.appearance.slot = slot;
                    }
                }
            });
        }
        ui.add_space(4.0);
        crate::app::bidi_view::prose_field(ui, &mut self.appearance.query, |edit| {
            edit.hint_text("Filter themes…").desired_width(220.0)
        })
        .accessible_name("Filter themes");
        ui.add_space(4.0);
        let all = self.appearance.all();
        // Lead with the kind of theme in use when Preferences opened, without
        // reordering the gallery under the pointer as themes are chosen.
        let light_first = if self.appearance.follow_system {
            self.appearance.slot == Slot::Light
        } else {
            !self.appearance.original.dark
        };
        let mut groups = vec![
            (
                "Dark",
                all.iter()
                    .filter(|(t, path)| path.is_none() && t.dark)
                    .cloned()
                    .collect::<Vec<_>>(),
            ),
            (
                "Light",
                all.iter()
                    .filter(|(t, path)| path.is_none() && !t.dark)
                    .cloned()
                    .collect(),
            ),
        ];
        if light_first {
            groups.swap(0, 1);
        }
        groups.push((
            "Your themes",
            all.iter()
                .filter(|(_, path)| path.is_some())
                .cloned()
                .collect(),
        ));
        let mut chosen = None;
        let mut delete = None;
        let mut export = None;
        let mut shown = 0;
        for (title, themes) in groups {
            let themes: Vec<_> = themes
                .into_iter()
                .filter(|(t, _)| matches(t, &self.appearance.query))
                .collect();
            if themes.is_empty() {
                continue;
            }
            shown += themes.len();
            ui.add_space(6.0);
            ui.label(RichText::new(title).strong());
            ui.add_space(2.0);
            let gap = 10.0;
            // Leave room for the scroll bar beside the last column.
            let available = ui.available_width() - 14.0;
            let columns = ((available + gap) / (136.0 + gap)).floor().max(1.0) as usize;
            let width = ((available - gap * (columns - 1) as f32) / columns as f32).floor();
            for row in themes.chunks(columns) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    for (theme, path) in row {
                        let selected = self.theme == *theme;
                        let modified =
                            !selected && self.theme.name == format!("{} (modified)", theme.name);
                        let card_id = ui.make_persistent_id(("theme-card", &theme.name, path));
                        let response = theme_card(
                            ui,
                            card_id,
                            theme,
                            selected || modified,
                            self.theme.accent.color(),
                            width,
                        )
                        .on_hover_text(if modified {
                            format!("{} — you have changed some colors", theme.name)
                        } else {
                            theme.name.clone()
                        });
                        if response.clicked() {
                            chosen = Some(theme.clone());
                        }
                        if let Some(path) = path {
                            response.context_menu(|ui| {
                                if ui.button("Export…").clicked() {
                                    export = Some(theme.clone());
                                    ui.close();
                                }
                                if controls::destructive_menu_item(
                                    ui,
                                    &self.theme,
                                    "Move to trash",
                                    true,
                                )
                                .clicked()
                                {
                                    delete = Some(path.clone());
                                    ui.close();
                                }
                            });
                        }
                    }
                });
                ui.add_space(4.0);
            }
        }
        if shown == 0 {
            ui.weak("No themes match the filter.");
        }
        if self.appearance.library.is_empty() && self.appearance.query.is_empty() {
            ui.add_space(4.0);
            ui.weak("Themes you import or save appear under “Your themes”. Right-click one to export or remove it.");
        }
        for error in &self.appearance.library_errors {
            ui.colored_label(self.theme.warning.color(), error);
        }
        if let Some(theme) = chosen {
            self.choose_theme(ctx, theme);
        }
        if let Some(path) = delete {
            self.delete_theme(&path);
        }
        if let Some(theme) = export {
            let current = std::mem::replace(&mut self.theme, theme);
            self.export_theme(ctx);
            self.theme = current;
        }
    }

    fn customize_theme(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        egui::Frame::new()
            .fill(self.theme.background.color())
            .stroke(egui::Stroke::new(1.0_f32, self.theme.border.color()))
            .corner_radius(4.0)
            .inner_margin(10.0)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(syntax::highlight_sample(
                    SAMPLE,
                    12.0,
                    ui.available_width(),
                    syntax::Language::Cuda,
                    &self.theme,
                ));
            });
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            ui.label("Name");
            crate::app::bidi_view::prose_field(ui, &mut self.theme.name, |edit| {
                edit.char_limit(80).desired_width(190.0)
            })
            .accessible_name("Theme name");
            ui.checkbox(&mut self.theme.dark, "Dark controls")
                .on_hover_text("Use dark menus, scroll bars, and other native controls");
        });
        // The saved or built-in theme these colors started from, for resets.
        let base = self
            .appearance
            .known(self.theme.name.trim_end_matches(" (modified)"));
        ui.add_space(4.0);
        egui::Grid::new("theme-colors")
            .num_columns(4)
            .spacing([12.0, 5.0])
            .show(ui, |ui| {
                for group in Group::ALL {
                    if group != Group::ALL[0] {
                        ui.label("");
                        ui.end_row();
                    }
                    ui.label(RichText::new(group.label()).strong());
                    ui.end_row();
                    for (index, role) in Role::ALL.into_iter().enumerate() {
                        if role.group() != group {
                            continue;
                        }
                        ui.label(role.label());
                        let color = self.theme.color_mut(role);
                        if ui.color_edit_button_srgb(&mut color.0).changed() {
                            self.appearance.hex[index] = color.hex();
                        }
                        let valid = Rgb::try_from(self.appearance.hex[index].clone()).is_ok();
                        // A fixed size: grid cells would otherwise keep a first-frame width.
                        let metrics = hedit::ui_style::Metrics::for_ui(ui);
                        let response = ui
                            .add_sized(
                                [(5.0 * metrics.font).max(76.0), metrics.control],
                                egui::TextEdit::singleline(&mut self.appearance.hex[index])
                                    .id_salt(("hex", index))
                                    .font(egui::TextStyle::Monospace)
                                    .char_limit(7)
                                    .text_color(if valid {
                                        self.theme.text.color()
                                    } else {
                                        self.theme.error.color()
                                    }),
                            )
                            .accessible_name(format!("{} hex color", role.label()));
                        if response.changed() {
                            if let Ok(color) = Rgb::try_from(self.appearance.hex[index].clone()) {
                                *self.theme.color_mut(role) = color;
                            }
                        }
                        if !valid {
                            response
                                .on_hover_text("Use #RRGGBB. Your last valid color stays active.");
                        }
                        match &base {
                            Some(base) if base.color(role) != self.theme.color(role) => {
                                if controls::compact_button(ui, "↺")
                                    .accessible_name(format!("Reset {} color", role.label()))
                                    .on_hover_text(format!(
                                        "Reset to {} from {}",
                                        base.color(role).hex(),
                                        base.name
                                    ))
                                    .clicked()
                                {
                                    *self.theme.color_mut(role) = base.color(role);
                                    self.appearance.hex[index] = base.color(role).hex();
                                }
                            }
                            _ => {
                                ui.label("");
                            }
                        }
                        ui.end_row();
                    }
                }
            });
        ui.add_space(8.0);
        let contrast = Theme::contrast(self.theme.text, self.theme.background);
        let selection = Theme::contrast(self.theme.selection_text, self.theme.selection);
        let low = contrast < 4.5 || selection < 4.5;
        ui.colored_label(
            if low {
                self.theme.warning.color()
            } else {
                self.theme.muted.color()
            },
            format!(
                "Contrast: text {contrast:.1}:1 · selection {selection:.1}:1{}",
                if low {
                    " · below 4.5:1, may be hard to read"
                } else {
                    ""
                }
            ),
        );
        ui.add_space(6.0);
        let saved = self
            .appearance
            .library
            .iter()
            .find(|t| t.theme.name == self.theme.name)
            .map(|t| (t.path.clone(), t.theme != self.theme));
        let mut save = None;
        ui.horizontal_wrapped(|ui| {
            if let Some((path, true)) = &saved {
                if controls::primary_button(ui, &self.theme, "Save changes", true).clicked() {
                    save = Some((self.theme.name.clone(), Some(path.clone())));
                }
            }
            if self.appearance.save_name.is_none()
                && controls::secondary_button(
                    ui,
                    "Save as new theme…",
                    self.appearance.dir.is_some(),
                )
                .on_disabled_hover_text("No theme folder is available on this system.")
                .clicked()
            {
                let taken: Vec<_> = self
                    .appearance
                    .all()
                    .into_iter()
                    .map(|(t, _)| t.name)
                    .collect();
                let name = self.theme.name.trim_end_matches(" (modified)");
                self.appearance.save_name = Some(catalog::unique_name(
                    &format!("My {name}"),
                    taken.iter().map(String::as_str),
                ));
            }
            if let Some(base) = &base {
                if *base != self.theme
                    && controls::secondary_button(ui, &format!("Reset all to {}", base.name), true)
                        .clicked()
                {
                    let base = base.clone();
                    self.choose_theme(ctx, base);
                }
            }
        });
        if let Some(name) = &mut self.appearance.save_name {
            let mut cancel = false;
            ui.horizontal_wrapped(|ui| {
                let response = crate::app::bidi_view::prose_field(ui, name, |edit| {
                    edit.char_limit(80)
                        .desired_width(190.0)
                        .hint_text("Theme name")
                })
                .accessible_name("New theme name");
                let enter = response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                if controls::primary_button(ui, &self.theme, "Save", !name.trim().is_empty())
                    .clicked()
                    || (enter && !name.trim().is_empty())
                {
                    save = Some((name.clone(), None));
                }
                cancel = controls::cancel_button(ui).clicked();
            });
            if cancel {
                self.appearance.save_name = None;
            }
        }
        if let Some((name, existing)) = save {
            self.save_theme(ctx, name, existing);
        }
    }

    /// The quick switcher: the command palette listing themes, previewing as you move.
    pub(super) fn theme_palette(&mut self, ctx: &egui::Context) {
        let down = ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowDown));
        let up = ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowUp));
        let enter = ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
        let items: Vec<_> = self
            .appearance
            .all()
            .into_iter()
            .filter(|(t, _)| matches(t, &self.palette_query))
            .map(|(t, path)| (t, path.is_some()))
            .collect();
        let mut chosen = None;
        let mut browse = false;
        let mut moved = down || up;
        // Bring the current theme into view when the switcher opens.
        let opened = self.palette_focus;
        let shown = egui::Window::new("Color theme")
            .id(egui::Id::unique("theme-switcher"))
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_TOP, [0.0, 70.0])
            .default_width(420.0)
            .show(ctx, |ui| {
                let response =
                    crate::app::bidi_view::prose_field(ui, &mut self.palette_query, |edit| {
                        edit.desired_width(f32::INFINITY)
                            .hint_text("Type a theme name, “dark”, or “light”…")
                    });
                if self.palette_focus {
                    response.request_focus();
                    self.palette_focus = false;
                }
                if response.changed() {
                    self.palette_index = 0;
                    moved = true;
                }
                self.palette_index = self.palette_index.min(items.len().saturating_sub(1));
                if down && !items.is_empty() {
                    self.palette_index = (self.palette_index + 1) % items.len();
                }
                if up && !items.is_empty() {
                    self.palette_index = (self.palette_index + items.len() - 1) % items.len();
                }
                ui.separator();
                egui::ScrollArea::vertical()
                    .max_height((ctx.viewport_rect().height() - 190.0).clamp(120.0, 360.0))
                    .show(ui, |ui| {
                        let mut previous: Option<(bool, bool)> = None;
                        for (index, (theme, saved)) in items.iter().enumerate() {
                            let group = (*saved, theme.dark);
                            if previous != Some(group) {
                                ui.weak(match group {
                                    (true, _) => "Your themes",
                                    (false, true) => "Dark",
                                    (false, false) => "Light",
                                });
                                previous = Some(group);
                            }
                            let current =
                                self.appearance.preview.as_ref().is_some_and(|t| t == theme);
                            let label = if current {
                                format!("{}  (current)", theme.name)
                            } else {
                                theme.name.clone()
                            };
                            let response = ui.add(
                                egui::Button::new(label)
                                    .selected(index == self.palette_index)
                                    .min_size(egui::vec2(ui.available_width(), 26.0)),
                            );
                            swatches(ui, response.rect, theme);
                            controls::focus_outline(ui, &response);
                            if (down || up || opened) && index == self.palette_index {
                                response.scroll_to_me(None);
                            }
                            if response.clicked() {
                                chosen = Some(theme.clone());
                            }
                        }
                    });
                if items.is_empty() {
                    ui.label("No matching themes.");
                }
                ui.separator();
                ui.horizontal(|ui| {
                    ui.weak("↑ ↓ preview    Enter choose    Esc cancel");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        browse = controls::compact_button(ui, "Customize…").clicked();
                    });
                });
            });
        if chosen.is_none() && !browse && super::overlays::clicked_away(ctx, &shown) {
            self.cancel_theme_palette(ctx);
            self.palette = false;
            self.focus_editor = true;
            return;
        }
        if enter {
            chosen = items.get(self.palette_index).map(|(t, _)| t.clone());
        }
        if let Some(theme) = chosen {
            self.appearance.preview = None;
            self.palette = false;
            self.focus_editor = true;
            self.choose_theme(ctx, theme);
        } else if browse {
            self.appearance.preview = None;
            self.palette = false;
            let theme = self.theme.clone();
            self.choose_theme(ctx, theme);
            self.appearance.customizing = false;
            self.open_appearance();
        } else if moved {
            if let Some((theme, _)) = items.get(self.palette_index) {
                if *theme != self.theme {
                    self.set_theme(ctx, theme.clone());
                }
            }
        }
    }
    pub(super) fn open_theme_palette(&mut self) {
        self.appearance.preview = Some(self.theme.clone());
        self.palette = true;
        self.commands_only = false;
        self.palette_query.clear();
        self.palette_focus = true;
        self.palette_index = self
            .appearance
            .all()
            .iter()
            .position(|(t, _)| *t == self.theme)
            .unwrap_or(0);
    }
    /// Dismiss the quick switcher and restore the theme it started from.
    pub(super) fn cancel_theme_palette(&mut self, ctx: &egui::Context) {
        if let Some(original) = self.appearance.preview.take() {
            self.set_theme(ctx, original);
        }
    }
}

/// A row of a theme's characteristic colors at the right edge of `rect`.
fn swatches(ui: &egui::Ui, rect: egui::Rect, theme: &Theme) {
    let colors = [
        theme.background,
        theme.keyword,
        theme.function,
        theme.string,
        theme.accent,
    ];
    let size = 11.0;
    let mut x = rect.right() - 8.0 - colors.len() as f32 * (size + 3.0);
    for color in colors {
        let swatch = egui::Rect::from_min_size(
            egui::pos2(x, rect.center().y - size / 2.0),
            egui::vec2(size, size),
        );
        ui.painter().rect_filled(swatch, 2.0, color.color());
        ui.painter().rect_stroke(
            swatch,
            2.0,
            egui::Stroke::new(1.0_f32, theme.border.color()),
            egui::StrokeKind::Inside,
        );
        x += size + 3.0;
    }
}

/// A miniature editor window painted in `theme`'s colors, with its name below.
fn theme_card(
    ui: &mut egui::Ui,
    id: egui::Id,
    theme: &Theme,
    selected: bool,
    ring: egui::Color32,
    width: f32,
) -> egui::Response {
    let height = (width * 0.56).round();
    let mut job = egui::text::LayoutJob::single_section(
        if selected {
            format!("✓ {}", theme.name)
        } else {
            theme.name.clone()
        },
        egui::TextFormat {
            font_id: egui::TextStyle::Small.resolve(ui.style()),
            color: if selected {
                ui.visuals().strong_text_color()
            } else {
                ui.visuals().text_color()
            },
            ..Default::default()
        },
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width((width - 2.0).max(0.0));
    let galley = ui.fonts_mut(|fonts| {
        let galley = fonts.layout_job(job);
        crate::app::bidi_view::reorder_galley(fonts, galley, crate::app::bidi_view::Base::Ltr).0
    });
    // Font fallback can make the shaped caption taller than the default row.
    let caption = (galley.size().y.ceil() + 6.0).max(ui.spacing().interact_size.y);
    let (_, rect) = ui.allocate_space(egui::vec2(width, height + caption));
    let response = ui.interact(rect, id, egui::Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), selected, &theme.name)
    });
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let painter = ui.painter_at(rect.expand(2.0));
    let preview = egui::Rect::from_min_size(rect.min, egui::vec2(width, height));
    painter.rect_filled(preview, 6.0, theme.background.color());
    let side = egui::Rect::from_min_max(
        preview.min,
        egui::pos2(preview.left() + (width * 0.2).round(), preview.bottom()),
    );
    painter.rect_filled(
        side,
        egui::CornerRadius {
            nw: 6,
            sw: 6,
            ne: 0,
            se: 0,
        },
        theme.sidebar_background().color(),
    );
    let line = (height / 7.5).max(6.0);
    let bar = |x: f32, y: f32, w: f32, color: egui::Color32| {
        painter.rect_filled(
            egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(w, (line * 0.42).max(3.0))),
            2.0,
            color,
        );
    };
    for row in 0..4 {
        let y = preview.top() + line * (1.0 + row as f32 * 1.1);
        bar(
            side.left() + 6.0,
            y,
            side.width() * if row == 1 { 0.45 } else { 0.62 },
            theme.muted.color().gamma_multiply(0.7),
        );
    }
    let code = preview.width() - side.width() - 16.0;
    let x0 = side.right() + 8.0;
    let indent = 0.08;
    let rows: [&[(f32, f32, Rgb)]; 6] = [
        &[(0.0, 0.16, theme.preprocessor), (0.19, 0.3, theme.string)],
        &[(0.0, 0.62, theme.comment)],
        &[
            (0.0, 0.18, theme.keyword),
            (0.21, 0.24, theme.function),
            (0.48, 0.2, theme.type_name),
        ],
        &[
            (indent, 0.14, theme.keyword),
            (indent + 0.17, 0.12, theme.text),
            (indent + 0.32, 0.06, theme.operator),
            (indent + 0.41, 0.22, theme.constant),
        ],
        &[
            (indent, 0.1, theme.keyword),
            (indent + 0.13, 0.3, theme.text),
            (indent + 0.46, 0.12, theme.number),
        ],
        &[(0.0, 0.06, theme.text)],
    ];
    for (row, tokens) in rows.iter().enumerate() {
        let y = preview.top() + line * (1.0 + row as f32);
        if row == 3 {
            painter.rect_filled(
                egui::Rect::from_min_max(
                    egui::pos2(side.right(), y - line * 0.28),
                    egui::pos2(preview.right(), y + line * 0.7),
                ),
                0.0,
                theme.selection.color(),
            );
        }
        for &(start, w, color) in tokens.iter() {
            bar(x0 + start * code, y, (w * code).max(3.0), color.color());
        }
        if row == 4 {
            let x = x0 + indent + 0.62 * code;
            painter.line_segment(
                [egui::pos2(x, y - line * 0.2), egui::pos2(x, y + line * 0.6)],
                egui::Stroke::new(1.5_f32, theme.accent.color()),
            );
        }
    }
    let stroke = if selected {
        egui::Stroke::new(2.0_f32, ring)
    } else if response.hovered() {
        egui::Stroke::new(1.5_f32, ring.gamma_multiply(0.6))
    } else {
        egui::Stroke::new(1.0_f32, theme.border.color())
    };
    painter.rect_stroke(preview, 6.0, stroke, egui::StrokeKind::Inside);
    painter.galley(
        egui::pos2(rect.left() + 1.0, preview.bottom() + 4.0),
        galley,
        ui.visuals().text_color(),
    );
    controls::focus_outline(ui, &response);
    response
}

#[cfg(test)]
mod card_tests {
    use super::*;

    #[test]
    fn revert_restores_the_original_theme_for_the_edited_system_slot() {
        use crate::app::tests::{click_label, frame};
        let directory = tempfile::tempdir().unwrap();
        let (workspace, _) = Workspace::restore(directory.path().join("session")).unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        app.open_preferences(PreferencesPage::Appearance);
        app.set_follow_system(&ctx, true);
        app.appearance.slot = Slot::Light;
        app.appearance.query = "GitHub Light".into();
        app.choose_theme(&ctx, catalog::builtin("GitHub Light").unwrap());

        frame(&ctx, &mut app, vec![]);
        click_label(&ctx, &mut app, "Revert to Hedit Paper");
        assert_eq!(app.appearance.light, Theme::paper());
        assert_eq!(app.appearance.dark, Theme::default());
        assert_eq!(app.theme, Theme::paper());
    }

    #[test]
    fn theme_card_scales_and_reports_selection_during_keyboard_activation() {
        use crate::app::tests::{key, run_pass, text_rect};
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let theme = Theme::default();
        let id = egui::Id::unique("theme-card-test");
        let draw = |selected, events| {
            let mut clicked = false;
            let mut rect = egui::Rect::NOTHING;
            let output = run_pass(
                &ctx,
                egui::RawInput {
                    events,
                    focused: true,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show_in_context(ctx, |ui| {
                        let response =
                            theme_card(ui, id, &theme, selected, theme.accent.color(), 190.0);
                        rect = response.rect;
                        clicked |= response.clicked();
                    });
                },
            );
            let label = if selected {
                format!("✓ {}", theme.name)
            } else {
                theme.name.clone()
            };
            let caption = output
                .shapes
                .iter()
                .find_map(|s| text_rect(&s.shape, &label))
                .unwrap();
            assert!(rect.contains_rect(caption), "{rect:?} {caption:?}");
            let tree = output.platform_output.accesskit_update.unwrap();
            assert!(tree.nodes.iter().any(|(_, node)| {
                node.role() == egui::Role::Button
                    && node.label() == Some(theme.name.as_str())
                    && node.toggled()
                        == Some(if selected {
                            egui::accesskit::Toggled::True
                        } else {
                            egui::accesskit::Toggled::False
                        })
            }));
            (rect.height(), clicked)
        };
        hedit::ui_style::apply(&ctx, 13.0, hedit::ui_style::Density::Default);
        let (small, _) = draw(false, vec![]);
        hedit::ui_style::apply(&ctx, 20.0, hedit::ui_style::Density::Comfortable);
        ctx.memory_mut(|m| m.request_focus(id));
        let (large, activated) = draw(false, vec![key(Key::Enter, Modifiers::NONE)]);
        assert!(large > small && activated);
        let (selected, activated) = draw(true, vec![]);
        assert!(!activated);
        assert_eq!(large, selected);
    }
}

#[cfg(test)]
mod migration_tests {
    use super::*;

    #[test]
    fn refreshes_only_exact_legacy_defaults_and_both_appearance_slots() {
        let mut storage = super::super::tests::MemoryStorage::default();
        for (key, name, colors) in [
            ("theme_dark", catalog::INK, LEGACY_INK),
            ("theme_light", catalog::PAPER, LEGACY_PAPER),
            ("theme_dark", catalog::INK, PRE_WORKBENCH_INK),
            ("theme_light", catalog::PAPER, PRE_WORKBENCH_PAPER),
            ("theme_dark", catalog::INK, V087_INK),
            ("theme_light", catalog::PAPER, V087_PAPER),
        ] {
            let mut old = catalog::builtin(name).unwrap();
            for (role, color) in Role::ALL.into_iter().zip(colors.split_whitespace()) {
                *old.color_mut(role) = Rgb::try_from(color.to_owned()).unwrap();
            }
            assert_ne!(old, catalog::builtin(name).unwrap());
            assert_eq!(
                refresh_saved_theme(old.clone()),
                catalog::builtin(name).unwrap()
            );
            eframe::Storage::set_string(&mut storage, key, old.to_json().unwrap());
            old.accent = Rgb::new(12, 34, 56);
            assert_eq!(
                refresh_saved_theme(old.clone()),
                old,
                "preserve customized colors even under a built-in name"
            );
        }
        let appearance = Appearance::load(Some(&storage), &Theme::default());
        assert_eq!(appearance.dark, Theme::default());
        assert_eq!(appearance.light, Theme::paper());
    }
}
