//! Derived tab geometry only; no document text or persistent UI cache.
use super::*;
use egui::Color32;
use hedit::icons::{FileIcon, FILE_ICON_SIZE};
use std::{collections::HashMap, path::Path};
use unicode_properties::{GeneralCategoryGroup, UnicodeGeneralCategory};

pub(super) struct TabInteraction {
    pub rect: egui::Rect,
    pub selected: bool,
    pub promoted: bool,
    pub dragged: bool,
    pub closed: bool,
    pub command: Option<Command>,
}

impl HeditApp {
    pub(super) fn document_tab(
        &self,
        ui: &mut egui::Ui,
        index: usize,
        selected: bool,
    ) -> TabInteraction {
        let can_close = self.can_close_group_tab(index);
        let split = self.panes.mode != 0;
        let buffer = &self.workspace.open[index];
        let dirty = buffer.page.info.dirty || self.notebooks.dirty(buffer.view.id);
        let label = self.tab_strip.label(index);
        let background = if selected {
            self.theme.selection
        } else {
            self.theme.elevated
        };
        let muted = controls::readable_text(&self.theme, self.theme.muted, background);
        let button = self.tab_strip.button(
            ui,
            index,
            if selected {
                controls::readable_text(&self.theme, self.theme.selection_text, background)
            } else {
                muted
            },
            muted,
            self.quality.preview == Some(buffer.view.id),
        );
        let mut command = None;
        let mut closed = false;
        let frame = egui::Frame::new()
            .fill(background.color())
            .corner_radius(18)
            .inner_margin(egui::Margin::symmetric(10, 3))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let tab = ui
                        .add(button)
                        .on_hover_text(self.document_tab_tooltip(buffer));
                    controls::focus_outline(ui, &tab);
                    tab.widget_info(|| {
                        egui::WidgetInfo::selected(
                            egui::Role::Button,
                            ui.is_enabled(),
                            selected,
                            label,
                        )
                    });
                    ui.ctx().accesskit_node_builder(tab.id, |node| {
                        node.set_role(egui::accesskit::Role::Tab);
                        node.set_selected(selected);
                        let description = match (buffer.view.pinned, dirty) {
                            (true, true) => "Pinned, unsaved changes",
                            (true, false) => "Pinned",
                            (false, true) => "Unsaved changes",
                            (false, false) => return,
                        };
                        node.set_description(description);
                    });
                    tab.context_menu(|ui| {
                        let path = buffer.page.info.path.as_deref().map(Path::new);
                        let local = self.workspace.remote.is_none();
                        for (action, available) in [
                            (Command::PinTab, true),
                            (Command::CloseOthers, true),
                            (Command::CloseRight, true),
                            (Command::CopyPath, path.is_some()),
                            (
                                Command::CopyFileLocation,
                                path.is_some() && buffer.page.start == 0,
                            ),
                            (Command::RevealInSidebar, path.is_some()),
                            (
                                Command::FileHistory,
                                local
                                    && path.is_some()
                                    && !buffer.follow
                                    && !buffer.page.info.paged,
                            ),
                            (Command::SelectForCompare, local && path.is_some()),
                            (
                                Command::CompareWithSelected,
                                local
                                    && path
                                        .zip(self.quality.compare_source.as_deref())
                                        .is_some_and(|(path, other)| path != other),
                            ),
                            (Command::Rename, path.is_none()),
                            (Command::Shelf, true),
                            (Command::MovePane, split),
                        ] {
                            if available && ui.button(action.label()).clicked() {
                                command = Some(action);
                                ui.close();
                            }
                        }
                        if ui
                            .add_enabled(can_close, egui::Button::new("Close tab"))
                            .clicked()
                        {
                            closed = true;
                            ui.close();
                        }
                    });
                    if can_close {
                        let name = format!("Close {label}");
                        closed |= controls::tab_close_button(ui, dirty, &name).clicked()
                            || tab.clicked_by(egui::PointerButton::Middle);
                    }
                    tab
                })
                .inner
            });
        if frame.inner.hovered() || frame.inner.has_focus() {
            ui.painter().rect_stroke(
                frame.response.rect,
                18,
                egui::Stroke::new(1.0, self.theme.accent.color()),
                egui::StrokeKind::Inside,
            );
        }
        TabInteraction {
            rect: frame.response.rect,
            selected: frame.inner.clicked(),
            promoted: frame.inner.double_clicked(),
            dragged: frame.inner.drag_started(),
            closed,
            command,
        }
    }
}

#[derive(Default)]
pub(super) struct Cache {
    entries: Vec<Entry>,
    index_by_id: HashMap<u64, usize>,
    offsets: Vec<f32>,
    group_offsets: Vec<f32>,
    style: Option<StripStyle>,
    synced: Option<(u64, u64)>,
    last_active: Option<Reveal>,
    dirty: bool,
    font_refresh: u8,
    height: f32,
}

#[derive(PartialEq)]
struct StripStyle {
    font: egui::FontId,
    measured_font_size: f32,
    scale: f32,
    icon_spacing: f32,
    close_width: f32,
}

#[derive(PartialEq)]
struct Reveal {
    strip: egui::Id,
    id: u64,
    position: usize,
    width: f32,
    prefix: f32,
}

pub(super) struct Layout {
    pub track: egui::Rect,
    pub visible: std::ops::Range<usize>,
    pub before: f32,
    pub after: f32,
}

fn tab_title(name: &str, pinned: bool) -> String {
    let end = name
        .char_indices()
        .skip(30)
        .find_map(|(i, c)| (c.general_category_group() != GeneralCategoryGroup::Mark).then_some(i))
        .unwrap_or(name.len());
    let mut title = name[..end].to_owned();
    if end < name.len() {
        title.push('…');
    }
    if pinned {
        title.insert_str(0, "◆ ");
    }
    title
}

fn title_job(
    title: &str,
    location: Option<&str>,
    color: Color32,
    muted: Color32,
    italics: bool,
    font: f32,
) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    job.append(
        title,
        0.0,
        egui::TextFormat {
            font_id: egui::FontId::proportional(font),
            color,
            italics,
            ..Default::default()
        },
    );
    if let Some(location) = location {
        job.append(
            &format!(" · {location}"),
            0.0,
            egui::TextFormat {
                font_id: egui::FontId::proportional((font - 1.0).max(10.0)),
                color: muted,
                italics,
                ..Default::default()
            },
        );
    }
    job
}

fn locations(workspace: &Workspace) -> Vec<Option<String>> {
    let files: Vec<_> = workspace
        .open
        .iter()
        .map(|b| (b.view.name.as_str(), b.page.info.path.as_deref()))
        .collect();
    location_hints(&files)
}

/// Compare reversed parent components so neighbouring paths determine the shortest
/// distinguishing suffix. Only metadata changes rebuild these hints; no disk I/O.
fn location_hints(files: &[(&str, Option<&str>)]) -> Vec<Option<String>> {
    let mut groups = std::collections::BTreeMap::<&str, Vec<usize>>::new();
    for (i, (name, _)) in files.iter().enumerate() {
        groups.entry(name).or_default().push(i);
    }
    let mut hints = vec![None; files.len()];
    for group in groups.values().filter(|group| group.len() > 1) {
        let parents: std::collections::BTreeSet<_> = group
            .iter()
            .filter_map(|&i| files[i].1.map(parent_components))
            .collect();
        if parents.is_empty() {
            continue;
        }
        let parents: Vec<_> = parents.into_iter().collect();
        let mut labels = std::collections::BTreeMap::new();
        for (i, parent) in parents.iter().enumerate() {
            let common =
                |other: &Vec<String>| parent.iter().zip(other).take_while(|(a, b)| a == b).count();
            let shared = i
                .checked_sub(1)
                .map_or(0, |j| common(&parents[j]))
                .max(parents.get(i + 1).map_or(0, common));
            let suffix: PathBuf = parent[..(shared + 1).min(parent.len())]
                .iter()
                .rev()
                .collect();
            labels.insert(parent, suffix.to_string_lossy().into_owned());
        }
        for &i in group {
            hints[i] = Some(files[i].1.map_or_else(
                || "Unsaved".into(),
                |path| labels[&parent_components(path)].clone(),
            ));
        }
    }
    hints
}

fn parent_components(path: &str) -> Vec<String> {
    // SSH URIs contain a session identifier, not a user-facing directory name.
    let decoded = path.strip_prefix("hedit-ssh://").map(|tail| {
        let relative = tail.split_once('/').map_or("", |(_, path)| path);
        percent_encoding::percent_decode_str(relative)
            .decode_utf8_lossy()
            .into_owned()
    });
    let parent = Path::new(decoded.as_deref().unwrap_or(path))
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    parent
        .components()
        .rev()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect()
}
struct Entry {
    id: u64,
    name: String,
    path: Option<String>,
    location: Option<String>,
    label: String,
    pinned: bool,
    close: bool,
    icon: FileIcon,
    pub title: String,
    width: f32,
}
impl Cache {
    pub fn invalidate_fonts(&mut self) {
        // egui installs new definitions on the next pass. Refresh both passes,
        // including offscreen tabs, before returning to cached geometry.
        self.font_refresh = 2;
        self.synced = None;
    }
    pub fn sync(&mut self, ui: &egui::Ui, workspace: &Workspace, generation: u64) {
        let metrics = hedit::ui_style::Metrics::for_ui(ui);
        self.height = metrics.tab;
        let style = StripStyle {
            font: ui.style().text_styles[&egui::TextStyle::Button].clone(),
            measured_font_size: metrics.font,
            scale: ui.ctx().pixels_per_point(),
            icon_spacing: ui.spacing().icon_spacing,
            close_width: metrics.control,
        };
        let key = (ui.ctx().cumulative_pass_nr(), generation);
        if self.synced == Some(key) && self.style.as_ref() == Some(&style) {
            if self.dirty {
                self.rebuild_offsets();
            }
            return;
        }
        let restyle = self.style.as_ref() != Some(&style) || self.font_refresh > 0;
        self.font_refresh = self.font_refresh.saturating_sub(1);
        let locations = (self.entries.len() != workspace.open.len()
            || self.entries.iter().zip(&workspace.open).any(|(e, b)| {
                e.id != b.view.id || e.name != b.view.name || e.path != b.page.info.path
            }))
        .then(|| locations(workspace));
        if locations.is_some() {
            self.index_by_id.clear();
            self.index_by_id.extend(
                workspace
                    .open
                    .iter()
                    .enumerate()
                    .map(|(i, b)| (b.view.id, i)),
            );
        }
        let mut changed = restyle || self.entries.len() != workspace.open.len() || self.dirty;
        for (i, b) in workspace.open.iter().enumerate() {
            let close = workspace.can_close(i);
            let location = locations
                .as_ref()
                .map_or_else(|| &self.entries[i].location, |locations| &locations[i]);
            if !restyle
                && self.entries.get(i).is_some_and(|e| {
                    e.id == b.view.id
                        && e.name == b.view.name
                        && e.path == b.page.info.path
                        && &e.location == location
                        && e.pinned == b.view.pinned
                        && e.close == close
                })
            {
                continue;
            }
            let title = tab_title(&b.view.name, b.view.pinned);
            let label = location.as_ref().map_or_else(
                || b.view.name.clone(),
                |location| format!("{} · {location}", b.view.name),
            );
            let galley = egui::WidgetText::from(title_job(
                &title,
                location.as_deref(),
                Color32::WHITE,
                Color32::GRAY,
                false,
                metrics.font,
            ))
            .into_galley(
                ui,
                Some(egui::TextWrapMode::Extend),
                f32::INFINITY,
                egui::TextStyle::Button,
            );
            let width = 20.0
                + (galley.size().x + FILE_ICON_SIZE + ui.spacing().icon_spacing).max(96.0)
                + if close { metrics.control + 2.0 } else { 0.0 };
            let entry = Entry {
                id: b.view.id,
                name: b.view.name.clone(),
                path: b.page.info.path.clone(),
                location: location.clone(),
                label,
                pinned: b.view.pinned,
                close,
                icon: b
                    .page
                    .info
                    .path
                    .as_ref()
                    .map_or(FileIcon::Generic, |_| FileIcon::for_name(&b.page.info.name)),
                title,
                width,
            };
            if i < self.entries.len() {
                self.entries[i] = entry;
            } else {
                self.entries.push(entry);
            }
            changed = true;
            self.last_active = None;
        }
        self.entries.truncate(workspace.open.len());
        if changed {
            self.rebuild_offsets();
        }
        if restyle {
            self.last_active = None;
        }
        self.style = Some(style);
        self.synced = Some(key);
    }

    fn rebuild_offsets(&mut self) {
        self.offsets.clear();
        self.offsets.push(0.0);
        for entry in &self.entries {
            self.offsets
                .push(self.offsets.last().copied().unwrap() + entry.width + 2.0);
        }
        self.dirty = false;
    }
    pub fn button(
        &self,
        ui: &egui::Ui,
        i: usize,
        color: Color32,
        muted: Color32,
        italics: bool,
    ) -> egui::Button<'static> {
        let entry = &self.entries[i];
        let title = title_job(
            &entry.title,
            entry.location.as_deref(),
            color,
            muted,
            italics,
            self.style.as_ref().map_or(13.0, |s| s.font.size),
        );
        egui::Button::image_and_text(entry.icon.image(ui, muted), title)
            .frame(false)
            .min_size(egui::vec2(96.0, 20.0))
            .sense(egui::Sense::click_and_drag())
    }
    pub fn label(&self, i: usize) -> &str {
        &self.entries[i].label
    }
    pub fn group_indices(&self, ids: &[u64]) -> Vec<usize> {
        ids.iter()
            .filter_map(|id| self.index_by_id.get(id).copied())
            .collect()
    }
    #[cfg(test)]
    pub fn width(&self) -> f32 {
        self.offsets.last().copied().unwrap_or(0.0)
    }
    pub fn height(&self) -> f32 {
        self.height
    }
    /// Positions refer to the displayed strip, which may reorder or omit workspace tabs.
    pub fn layout(
        &mut self,
        ui: &mut egui::Ui,
        viewport: egui::Rect,
        prefix: f32,
        extra_width: f32,
        group: Option<&[usize]>,
        active: Option<usize>,
    ) -> Layout {
        let height = self.height();
        let mut active_position = active;
        let offsets = if let Some(indices) = group {
            self.group_offsets.clear();
            self.group_offsets.push(0.0);
            let mut width = 0.0;
            active_position = None;
            for (position, &index) in indices.iter().enumerate() {
                if Some(index) == active {
                    active_position = Some(position);
                }
                width += self.offsets[index + 1] - self.offsets[index];
                self.group_offsets.push(width);
            }
            &self.group_offsets
        } else {
            &self.offsets
        };
        let count = offsets.len() - 1;
        let total = offsets[count];
        let origin = ui.cursor().min + egui::vec2(prefix, 0.0);
        let viewport = viewport.translate(egui::vec2(-prefix, 0.0));
        // Keep a neighboring tab on each side so scrolling can reveal it immediately.
        let first = offsets
            .partition_point(|x| *x < viewport.left())
            .saturating_sub(2)
            .min(count);
        let end = (offsets.partition_point(|x| *x <= viewport.right()) + 1).clamp(first, count);
        if let (Some(index), Some(position)) = (active, active_position) {
            let reveal = Reveal {
                strip: ui.scope_id(),
                id: self.entries[index].id,
                position,
                width: viewport.width(),
                prefix,
            };
            if self.last_active.as_ref() != Some(&reveal) {
                ui.scroll_to_rect(
                    egui::Rect::from_min_max(
                        origin + egui::vec2(offsets[position], 0.0),
                        origin + egui::vec2(offsets[position + 1], height),
                    ),
                    None,
                );
                self.last_active = Some(reveal);
            }
        }
        ui.set_min_size(egui::vec2(total + extra_width, height));
        ui.spacing_mut().item_spacing.x = 2.0;
        Layout {
            track: egui::Rect::from_min_size(origin, egui::vec2(total, height)),
            visible: first..end,
            before: offsets[first],
            after: total - offsets[end],
        }
    }
    pub fn measured(&mut self, i: usize, width: f32) -> bool {
        if (self.entries[i].width - width).abs() > 0.01 {
            self.entries[i].width = width;
            self.dirty = true;
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tab_layout_accounts_for_pinned_tabs_and_group_order() {
        let dir = tempfile::tempdir().unwrap();
        let (mut workspace, _) = Workspace::restore(dir.path().join("session")).unwrap();
        for _ in 0..6 {
            workspace.new_buffer().unwrap();
        }
        let ctx = egui::Context::default();
        let _ = crate::app::tests::run_pass(&ctx, Default::default(), |ctx| {
            egui::CentralPanel::default().show_in_context(ctx, |ui| {
                let mut cache = Cache::default();
                cache.sync(ui, &workspace, 0);
                let ids: Vec<_> = workspace.open.iter().map(|b| b.view.id).collect();
                let indices = cache.group_indices(&ids);
                assert_eq!(indices, [0, 1, 2, 3, 4, 5, 6]);
                let prefix = 184.0;
                let viewport = egui::Rect::from_min_size(
                    egui::pos2(prefix + cache.offsets[3] + 1.0, 0.0),
                    egui::vec2(20.0, cache.height()),
                );
                let single = cache.layout(ui, viewport, prefix, prefix, None, Some(0));
                assert_eq!(single.visible, 2..5);
                assert_eq!(single.before, cache.offsets[2]);
                assert_eq!(single.after, cache.width() - cache.offsets[5]);
                let split = cache.layout(ui, viewport, prefix, prefix, Some(&indices), Some(0));
                assert_eq!(split.visible, single.visible);
                assert_eq!(split.before, single.before);
                assert_eq!(split.after, single.after);

                let reordered = cache.group_indices(&[ids[6], ids[4], ids[0]]);
                let _ = cache.layout(ui, viewport, prefix, prefix, Some(&reordered), Some(0));
                assert_eq!(cache.last_active.as_ref().unwrap().position, 2);
                let empty = cache.layout(ui, viewport, prefix, prefix, Some(&[]), None);
                assert!(empty.visible.is_empty());
                assert_eq!(empty.track.width(), 0.0);
                assert_eq!(cache.last_active.as_ref().unwrap().position, 2);
            });
        });
    }

    #[test]
    fn tab_metadata_resyncs_after_an_action_and_measurements_reach_later_groups() {
        let dir = tempfile::tempdir().unwrap();
        let (mut workspace, _) = Workspace::restore(dir.path().join("session")).unwrap();
        workspace.new_buffer().unwrap();
        let ctx = egui::Context::default();
        let _ = crate::app::tests::run_pass(&ctx, Default::default(), |ctx| {
            egui::CentralPanel::default().show_in_context(ctx, |ui| {
                let mut cache = Cache::default();
                cache.sync(ui, &workspace, 0);
                let width = cache.width();
                assert!(cache.measured(0, cache.entries[0].width + 10.0));
                cache.sync(ui, &workspace, 0);
                assert_eq!(cache.width(), width + 10.0);
                workspace.open.swap(0, 1);
                workspace.open[0].view.pinned = true;
                cache.sync(ui, &workspace, 1);
                assert_eq!(cache.entries[0].id, workspace.open[0].view.id);
                assert!(cache.entries[0].pinned);
            });
        });
    }

    #[test]
    fn duplicate_names_expand_only_to_the_first_distinct_parent() {
        let hints = location_hints(&[
            ("config.json", Some("/project/client/src/config.json")),
            ("config.json", Some("/project/server/src/config.json")),
            ("config.json", Some("/project/tools/config.json")),
            ("unique.rs", Some("/project/client/src/unique.rs")),
        ]);
        for (hint, expected) in
            hints
                .iter()
                .zip([Some("client/src"), Some("server/src"), Some("tools"), None])
        {
            assert_eq!(
                hint.as_deref().map(|s| s.replace('\\', "/")),
                expected.map(str::to_owned)
            );
        }
    }

    #[test]
    fn nested_parents_repeated_paths_and_unsaved_files_stay_readable() {
        let hints = location_hints(&[
            ("a", Some("project/src/a")),
            ("a", Some("project/src/nested/src/a")),
            ("a", Some("project/src/a")),
            ("a", None),
            ("scratch", None),
            ("scratch", None),
        ]);
        assert_eq!(
            hints[0].as_deref().unwrap().replace('\\', "/"),
            "project/src"
        );
        assert_eq!(
            hints[1].as_deref().unwrap().replace('\\', "/"),
            "nested/src"
        );
        assert_eq!(hints[0], hints[2]);
        assert_eq!(hints[3].as_deref(), Some("Unsaved"));
        assert_eq!(&hints[4..], &[None, None]);
    }

    #[test]
    fn remote_paths_decode_folder_names_without_exposing_session_ids() {
        let hints = location_hints(&[
            (
                "a.rs",
                Some("hedit-ssh://private-session/client%20app/src/a.rs"),
            ),
            (
                "a.rs",
                Some("hedit-ssh://private-session/server%2Fsrc%2Fa.rs"),
            ),
        ]);
        assert_eq!(
            hints[0].as_deref().unwrap().replace('\\', "/"),
            "client app/src"
        );
        assert_eq!(
            hints[1].as_deref().unwrap().replace('\\', "/"),
            "server/src"
        );
    }

    #[test]
    fn unicode_location_is_preserved_in_the_tab_layout() {
        let hints = location_hints(&[("a", Some("مشروع/a")), ("a", Some("שלום/a"))]);
        assert_eq!(hints[0].as_deref(), Some("مشروع"));
        let job = title_job(
            "a",
            hints[0].as_deref(),
            Color32::WHITE,
            Color32::GRAY,
            true,
            13.0,
        );
        assert_eq!(job.text, "a · مشروع");
        assert_eq!(job.sections[1].format.color, Color32::GRAY);
        assert!(job.sections.iter().all(|s| s.format.italics));
    }

    #[test]
    fn tab_title_does_not_truncate_between_an_arabic_letter_and_its_marks() {
        let prefix = format!("{}بَّ", "a".repeat(29));
        assert_eq!(
            tab_title(&format!("{prefix}ت.txt"), false),
            format!("{prefix}…")
        );
    }

    #[cfg(unix)]
    #[test]
    fn filesystem_root_and_relative_directory_are_visible() {
        let hints = location_hints(&[
            ("a", Some("/a")),
            ("a", Some("a")),
            ("a", Some("/project/a")),
        ]);
        assert_eq!(
            hints,
            [Some("/".into()), Some(".".into()), Some("project".into())]
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_drives_and_unc_roots_distinguish_identical_folders() {
        let hints = location_hints(&[
            ("a", Some(r"C:\src\a")),
            ("a", Some(r"D:\src\a")),
            ("a", Some(r"\\server\share\src\a")),
        ]);
        assert_eq!(
            hints,
            [
                Some(r"C:\src".into()),
                Some(r"D:\src".into()),
                Some(r"\\server\share\src".into())
            ]
        );
    }
}
