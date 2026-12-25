//! Remote Explorer hosts and their saved workspaces.
use super::*;
use hedit::icons::{self, Icon};
use hedit::ui_style::Metrics;
use std::collections::BTreeMap;

pub(super) enum Action {
    Open(RemoteConfig),
    Browse(RemoteConfig),
    Edit(RemoteConfig),
    Remove(usize),
    SshConfig,
}

struct Group<'a> {
    host: &'a str,
    listed_alias: bool,
    workspaces: Vec<(usize, &'a RemoteConfig, Option<usize>)>,
}

impl Group<'_> {
    fn last(&self) -> Option<&RemoteConfig> {
        self.workspaces.first().map(|(_, profile, _)| *profile)
    }

    fn config(&self, ssh_config: Option<PathBuf>) -> RemoteConfig {
        if self.listed_alias {
            ConnectChoice::Host(self.host).config(ssh_config)
        } else {
            self.last()
                .expect("a saved-only host has a workspace")
                .clone()
        }
    }

    fn show(
        &self,
        ui: &mut egui::Ui,
        id: egui::Id,
        expanded: bool,
        ssh_config: Option<PathBuf>,
        ready: bool,
        local: bool,
    ) -> Option<Action> {
        let mut choice = None;
        let can_open = ready && (local || self.last().is_some());
        let can_browse = ready && local;
        let connect = || {
            if !local {
                self.last()
                    .cloned()
                    .unwrap_or_else(|| self.config(ssh_config.clone()))
            } else {
                self.config(ssh_config.clone())
            }
        };
        ui.push_id(id, |ui| {
            ui.horizontal(|ui| {
                let m = Metrics::for_ui(ui);
                let button_count = if local { 2.0 } else { 1.0 };
                let width = (ui.available_width()
                    - button_count * (m.control + ui.spacing().item_spacing.x))
                    .max(0.0);
                let arrow = if expanded {
                    Icon::ChevronDown
                } else {
                    Icon::ChevronRight
                };
                let row = tree_row(ui, arrow, self.host, width).on_hover_text(self.host);
                let key = if expanded {
                    egui::Key::ArrowLeft
                } else {
                    egui::Key::ArrowRight
                };
                if row.clicked()
                    || row.has_focus()
                        && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, key))
                {
                    ui.data_mut(|data| data.insert_temp(id, !expanded));
                }
                row.context_menu(|ui| {
                    if ui
                        .add_enabled(can_open, egui::Button::new("Open in New Window"))
                        .clicked()
                    {
                        choice = Some(Action::Open(connect()));
                        ui.close();
                    }
                    if ui
                        .add_enabled(can_browse, egui::Button::new("Browse Remote Folders..."))
                        .clicked()
                    {
                        choice = Some(Action::Browse(self.config(ssh_config.clone())));
                        ui.close();
                    }
                    if ui
                        .add_enabled(ready && local, egui::Button::new("Connection settings…"))
                        .clicked()
                    {
                        choice = Some(Action::Edit(self.config(ssh_config.clone())));
                        ui.close();
                    }
                    if ui.button("SSH configuration…").clicked() {
                        choice = Some(Action::SshConfig);
                        ui.close();
                    }
                });
                if local
                    && ui
                        .add_enabled_ui(can_browse, |ui| {
                            icons::button(
                                ui,
                                Icon::FolderOpen,
                                &format!("Browse folders on {}", self.host),
                            )
                        })
                        .inner
                        .clicked()
                {
                    choice = Some(Action::Browse(self.config(ssh_config.clone())));
                }
                if ui
                    .add_enabled_ui(can_open, |ui| {
                        let label = if local && self.listed_alias {
                            "Open remote home in a new window"
                        } else {
                            "Open workspace in a new window"
                        };
                        icons::button(ui, Icon::Remote, label)
                    })
                    .inner
                    .clicked()
                {
                    choice = Some(Action::Open(connect()));
                }
            });
        });
        choice
    }
}

fn tree_row(ui: &mut egui::Ui, icon: Icon, label: &str, width: f32) -> egui::Response {
    let metrics = Metrics::for_ui(ui);
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(width, metrics.control), egui::Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), label));
    if ui.is_rect_visible(rect) {
        let visuals = ui.style().interact(&response);
        if response.hovered() || response.has_focus() {
            ui.painter().rect_filled(rect, 2.0, visuals.weak_bg_fill);
        }
        icon.paint(
            ui,
            egui::Rect::from_center_size(
                egui::pos2(rect.left() + 10.0, rect.center().y),
                egui::Vec2::splat(14.0),
            ),
            ui.visuals().weak_text_color(),
        );
        let label_width = (rect.width() - 24.0).max(0.0);
        let galley = egui::WidgetText::from(label).into_galley(
            ui,
            Some(egui::TextWrapMode::Truncate),
            label_width,
            egui::TextStyle::Body,
        );
        let galley = ui.fonts_mut(|fonts| {
            crate::app::bidi_view::reorder_galley(fonts, galley, crate::app::bidi_view::Base::Ltr).0
        });
        ui.painter()
            .with_clip_rect(rect.intersect(ui.clip_rect()))
            .galley(
                egui::pos2(rect.left() + 22.0, rect.center().y - galley.size().y / 2.0),
                galley,
                visuals.text_color(),
            );
        controls::focus_outline(ui, &response);
    }
    response
}

fn show_workspace(
    ui: &mut egui::Ui,
    index: usize,
    profile: &RemoteConfig,
    ready: bool,
    local: bool,
    can_remove: bool,
) -> Option<Action> {
    let mut choice = None;
    ui.push_id(("ssh-workspace", index), |ui| {
        ui.horizontal(|ui| {
            ui.add_space(16.0);
            let root = if profile.root.is_empty() {
                "Remote home"
            } else {
                &profile.root
            };
            let width = ui.available_width();
            let row = ui
                .add_enabled_ui(ready, |ui| tree_row(ui, Icon::Folder, root, width))
                .inner
                .on_hover_text(ConnectChoice::Workspace(profile).label());
            if row.clicked() {
                choice = Some(Action::Open(profile.clone()));
            }
            row.context_menu(|ui| {
                if ui
                    .add_enabled(ready && local, egui::Button::new("Edit workspace…"))
                    .clicked()
                {
                    choice = Some(Action::Edit(profile.clone()));
                    ui.close();
                }
                if ui
                    .add_enabled(can_remove, egui::Button::new("Remove saved workspace"))
                    .clicked()
                {
                    choice = Some(Action::Remove(index));
                    ui.close();
                }
            });
        });
    });
    choice
}

fn groups(remote: &RemoteUi) -> Vec<Group<'_>> {
    let catalog = remote.catalog.as_ref();
    let aliases = remote
        .hosts
        .aliases
        .iter()
        .filter(|host| catalog.is_none_or(|catalog| catalog.imports.includes(host)));
    let mut groups = BTreeMap::<String, Group<'_>>::new();
    for host in aliases {
        groups
            .entry(host.to_ascii_lowercase())
            .or_insert_with(|| Group {
                host,
                listed_alias: true,
                workspaces: Vec::new(),
            });
    }
    if let Some(catalog) = catalog {
        for (index, profile) in catalog.workspaces.iter().enumerate() {
            let group = groups
                .entry(profile.target.host.to_ascii_lowercase())
                .or_insert_with(|| Group {
                    host: &profile.target.host,
                    listed_alias: false,
                    workspaces: Vec::new(),
                });
            group
                .workspaces
                .push((index, profile, catalog.open_order(profile)));
        }
    }
    let mut groups: Vec<_> = groups.into_values().collect();
    for group in &mut groups {
        group
            .workspaces
            .sort_unstable_by_key(|&(index, _, recent)| std::cmp::Reverse((recent, index)));
    }
    groups
}

pub(super) fn show(
    ui: &mut egui::Ui,
    remote: &RemoteUi,
    ready: bool,
    local: bool,
) -> Option<Action> {
    enum Row<'a> {
        Host(&'a Group<'a>, egui::Id, bool),
        Workspace(usize, &'a RemoteConfig),
        Empty(egui::Id),
    }

    let query = remote.query.trim().to_lowercase();
    let ssh_config = remote.ssh_config();
    let groups = groups(remote);
    let mut rows = Vec::new();
    for group in &groups {
        let host_matches = group.host.to_lowercase().contains(&query);
        let mut folders = group
            .workspaces
            .iter()
            .filter(|(_, profile, _)| {
                host_matches
                    || ConnectChoice::Workspace(profile)
                        .label()
                        .to_lowercase()
                        .contains(&query)
            })
            .peekable();
        if !host_matches && folders.peek().is_none() {
            continue;
        }
        let id = ui.make_persistent_id(("ssh-host-expanded", group.host.to_ascii_lowercase()));
        let expanded = (!query.is_empty() && folders.peek().is_some())
            || ui.data(|data| data.get_temp::<bool>(id)).unwrap_or(false);
        rows.push(Row::Host(group, id, expanded));
        if expanded {
            if folders.peek().is_none() {
                rows.push(Row::Empty(id));
            } else {
                rows.extend(folders.map(|(index, profile, _)| Row::Workspace(*index, profile)));
            }
        }
    }
    if rows.is_empty() && remote.loading.is_none() {
        if !query.is_empty() {
            ui.weak("No hosts or folders match the filter.");
        } else if remote.hosts.aliases.is_empty() {
            ui.label("No SSH hosts found. Add a Host entry in SSH configuration or connect to a hostname.");
        }
    }
    let mut choice = None;
    ui.spacing_mut().item_spacing = egui::vec2(2.0, 0.0);
    egui::ScrollArea::vertical()
        .id_salt("ssh-host-tree")
        .auto_shrink([false, false])
        .show_rows(
            ui,
            Metrics::for_ui(ui).control,
            rows.len(),
            |ui, visible| {
                for row in &rows[visible] {
                    let action = match row {
                        Row::Host(group, id, expanded) => {
                            group.show(ui, *id, *expanded, ssh_config.clone(), ready, local)
                        }
                        Row::Workspace(index, profile) => show_workspace(
                            ui,
                            *index,
                            profile,
                            ready,
                            local,
                            ready && remote.can_save_catalog(),
                        ),
                        Row::Empty(id) => {
                            ui.push_id(id.with("empty"), |ui| {
                                ui.horizontal(|ui| {
                                    ui.add_space(16.0);
                                    ui.add_sized(
                                        [ui.available_width(), Metrics::for_ui(ui).control],
                                        egui::Label::new(RichText::new("No saved folders").weak())
                                            .truncate(),
                                    );
                                });
                            });
                            None
                        }
                    };
                    if action.is_some() {
                        choice = action;
                    }
                }
            },
        );
    choice
}

#[cfg(test)]
mod tests {
    use super::*;
    use hedit::remote::explorer::HostImports;

    #[test]
    fn groups_keep_saved_only_hosts_and_prefer_the_most_recent_connection() {
        let mut recent = ConnectChoice::Host("DEVBOX").config(None);
        recent.root = "/project".into();
        let mut saved = recent.clone();
        saved.root = "/saved-later".into();
        let mut hidden_saved = ConnectChoice::Host("hidden").config(None);
        hidden_saved.root = "/work".into();
        let mut catalog = Catalog::default();
        catalog.remember_opened(recent.clone(), false).unwrap();
        catalog.remember(saved.clone()).unwrap();
        catalog.remember(hidden_saved.clone()).unwrap();
        catalog
            .set_imports(HostImports::Selected(["devbox".into()].into()))
            .unwrap();
        let remote = RemoteUi {
            catalog: Some(catalog),
            hosts: ssh_config::Hosts {
                aliases: vec!["devbox".into(), "hidden".into(), "unused".into()],
                warnings: vec![],
            },
            ..Default::default()
        };
        let groups = groups(&remote);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].host, "devbox");
        assert_eq!(groups[0].last(), Some(&recent));
        assert_eq!(groups[0].workspaces[1].1, &saved);
        assert!(!groups[1].listed_alias);
        assert_eq!(groups[1].last(), Some(&hidden_saved));
    }
}
