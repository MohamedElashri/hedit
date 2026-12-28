//! Path-based, compact folder trees for working changes and commit review.
use super::*;
use std::ffi::OsString;

#[derive(Clone)]
struct Entry {
    path: PathBuf,
    name: String,
    depth: usize,
    file: Option<usize>,
    count: usize,
}
#[derive(Default)]
struct Node {
    path: PathBuf,
    children: BTreeMap<OsString, Node>,
    file: Option<usize>,
}
impl Node {
    fn flatten(&self, depth: usize, entries: &mut Vec<Entry>) -> usize {
        let mut node = self;
        let mut name = self
            .path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        while node.file.is_none() && node.children.len() == 1 {
            let child = node.children.values().next().unwrap();
            if child.file.is_some() {
                break;
            }
            name.push('/');
            name.push_str(&child.path.file_name().unwrap_or_default().to_string_lossy());
            node = child;
        }
        let index = entries.len();
        entries.push(Entry {
            path: node.path.clone(),
            name,
            depth,
            file: node.file,
            count: 0,
        });
        let mut count = usize::from(node.file.is_some());
        // Folders precede files, with stable platform-native path ordering.
        for directory in [true, false] {
            for child in node
                .children
                .values()
                .filter(|n| n.file.is_none() == directory)
            {
                count += child.flatten(depth + 1, entries);
            }
        }
        entries[index].count = count;
        count
    }
}

#[derive(Default)]
pub(super) struct FileTree {
    files: Vec<FileStatus>,
    entries: Vec<Entry>,
    collapsed: BTreeSet<PathBuf>,
    visible: Arc<Vec<Entry>>,
    query: Option<(String, bool)>,
}
impl FileTree {
    fn update(&mut self, files: &[FileStatus]) {
        if self.files == files {
            return;
        }
        self.files = files.to_vec();
        self.query = None;
        let mut root = Node::default();
        for (index, file) in files.iter().enumerate() {
            let mut node = &mut root;
            let mut path = PathBuf::new();
            for component in file.path.components() {
                path.push(component);
                node = node
                    .children
                    .entry(component.as_os_str().into())
                    .or_insert_with(|| Node {
                        path: path.clone(),
                        ..Default::default()
                    });
            }
            node.file = Some(index);
        }
        self.entries.clear();
        for directory in [true, false] {
            for child in root
                .children
                .values()
                .filter(|n| n.file.is_none() == directory)
            {
                child.flatten(0, &mut self.entries);
            }
        }
    }
    fn visible(&mut self, filter: &str, tree: bool) -> Arc<Vec<Entry>> {
        if self
            .query
            .as_ref()
            .is_some_and(|(old, mode)| old == filter && *mode == tree)
        {
            return self.visible.clone();
        }
        let mut matches = BTreeSet::new();
        for file in self.files.iter().filter(|_| !filter.is_empty()) {
            if matches_filter(&file.path.to_string_lossy(), filter) {
                matches.extend(file.path.ancestors().map(Path::to_path_buf));
            }
        }
        let mut visible: Vec<_> = self
            .entries
            .iter()
            .filter(|entry| {
                (filter.is_empty() || matches.contains(&entry.path))
                    && (tree || entry.file.is_some())
                    && (!tree
                        || !filter.is_empty()
                        || !entry
                            .path
                            .ancestors()
                            .skip(1)
                            .any(|p| self.collapsed.contains(p)))
            })
            .cloned()
            .collect();
        if !tree {
            visible.sort_by(|a, b| {
                a.path
                    .file_name()
                    .cmp(&b.path.file_name())
                    .then_with(|| a.path.cmp(&b.path))
            });
        }
        self.visible = Arc::new(visible);
        self.query = Some((filter.into(), tree));
        self.visible.clone()
    }
}

fn folder_staging_paths(
    files: &[FileStatus],
    folder: &Path,
    filter: &str,
    kind: &DiffKind,
) -> Vec<PathBuf> {
    files
        .iter()
        .filter(|file| {
            file.path.starts_with(folder) && matches_filter(&file.path.to_string_lossy(), filter)
        })
        .flat_map(|file| staging_paths(file, kind))
        .collect()
}

impl HeditApp {
    pub(super) fn expand_git_trees(&mut self) {
        self.source_control.ux.collapsed_changes.clear();
        for tree in self.source_control.trees.values_mut() {
            tree.collapsed.clear();
            tree.query = None;
        }
    }

    pub(super) fn git_tree_controls(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.source_control.tree_view, true, "Tree");
            ui.selectable_value(&mut self.source_control.tree_view, false, "List");
            let has_collapsed_folders = self.source_control.tree_view
                && self
                    .source_control
                    .trees
                    .values()
                    .any(|tree| !tree.collapsed.is_empty());
            let has_collapsed_groups = self.source_control.view == View::Changes
                && !self.source_control.ux.collapsed_changes.is_empty();
            if (has_collapsed_folders || has_collapsed_groups)
                && controls::compact_button(ui, "Expand all").clicked()
            {
                self.expand_git_trees();
            }
        });
    }

    pub(super) fn git_file_tree(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        id: &str,
        files: &[FileStatus],
        kind: DiffKind,
    ) {
        let tree_view = self.source_control.tree_view;
        let tree = self.source_control.trees.entry(id.into()).or_default();
        tree.update(files);
        let filter = if id == "commit-files" {
            &self.source_control.commit_file_filter
        } else {
            &self.source_control.filter
        };
        let rows = tree.visible(filter, tree_view);
        let filtered = !filter.is_empty();
        if rows.is_empty() && !files.is_empty() {
            ui.label(
                RichText::new("No matching files")
                    .small()
                    .color(self.theme.muted.color()),
            );
            return;
        }
        let row_height = ux::scm_row_height(ui);
        let order: Vec<_> = if ctx.input(|input| input.modifiers.shift) {
            rows.iter()
                .filter_map(|row| row.file)
                .map(|index| {
                    let file = &files[index];
                    let kind = if kind == DiffKind::Working && file.untracked() {
                        DiffKind::Untracked
                    } else {
                        kind.clone()
                    };
                    file.selection(kind)
                })
                .collect()
        } else {
            Vec::new()
        };
        let mut draw_rows = |ui: &mut egui::Ui, range: std::ops::Range<usize>| {
            for row in &rows[range] {
                if let Some(index) = row.file {
                    let file = &files[index];
                    let kind = if kind == DiffKind::Working && file.untracked() {
                        DiffKind::Untracked
                    } else {
                        kind.clone()
                    };
                    self.git_file_row_at(
                        ui,
                        ctx,
                        file,
                        kind.clone(),
                        if tree_view { row.depth } else { 0 },
                        (!tree_view, &order),
                    );
                } else {
                    let expanded =
                        !self.source_control.trees[id].collapsed.contains(&row.path) || filtered;
                    let response = ui
                        .push_id(&row.path, |ui| {
                            let folder_row = |ui: &mut egui::Ui| {
                                tree_row::show_with_height(
                                    ui,
                                    &self.theme,
                                    tree_row::Row {
                                        name: &format!("{}  ({})", row.name, row.count),
                                        path: &row.path.to_string_lossy(),
                                        icon_name: row
                                            .name
                                            .split_once('/')
                                            .map_or(&row.name, |(first, _)| first),
                                        directory: true,
                                        expanded,
                                        selected: false,
                                        depth: row
                                            .depth
                                            .min(((ui.available_width() - 92.0) / 12.0).max(0.0)
                                                as usize),
                                        symlink: false,
                                        badge: None,
                                        badge_hint: None,
                                        roving: false,
                                    },
                                    row_height,
                                )
                            };
                            let action = match kind {
                                DiffKind::Working => Some(("+", "Stage")),
                                DiffKind::Staged => Some(("\u{2212}", "Unstage")),
                                _ => None,
                            };
                            let (response, clicked) = ux::scm_row(ui, |ui| {
                                ui.spacing_mut().item_spacing.x = ux::SCM_ACTION_GAP;
                                let action_width = action.map_or(0.0, |_| {
                                    ux::scm_inline_action_size(ui)
                                        + 2.0 * ux::SCM_ACTION_GAP
                                        + ux::scm_status_width(ui)
                                });
                                let width =
                                    (ui.available_width() - action_width - ux::SCM_TRAILING_INSET)
                                        .max(0.0);
                                let response = ui
                                    .allocate_ui_with_layout(
                                        egui::vec2(width, row_height),
                                        egui::Layout::left_to_right(egui::Align::Center),
                                        folder_row,
                                    )
                                    .inner;
                                let clicked = action.is_some_and(|(glyph, action)| {
                                    let label = if filtered {
                                        format!("{action} Matching Changes in {}", row.name)
                                    } else {
                                        format!("{action} Folder {}", row.name)
                                    };
                                    let enabled = !self.source_control.pending
                                        && !self.jobs.is_running()
                                        && !self.closing;
                                    ux::git_icon_button(ui, glyph, &label, enabled).clicked()
                                });
                                (response, clicked)
                            })
                            .inner;
                            if clicked {
                                let paths = folder_staging_paths(
                                    files,
                                    &row.path,
                                    &self.source_control.filter,
                                    &kind,
                                );
                                if !paths.is_empty() {
                                    let operation = if kind == DiffKind::Staged {
                                        Operation::Unstage(paths)
                                    } else {
                                        Operation::Stage(paths)
                                    };
                                    self.git_action(ctx, operation);
                                }
                            }
                            response
                        })
                        .inner;
                    if response.clicked() {
                        let tree = self.source_control.trees.get_mut(id).unwrap();
                        tree.query = None;
                        if !tree.collapsed.remove(&row.path) {
                            tree.collapsed.insert(row.path.clone());
                        }
                    }
                    if response.has_focus()
                        && ui.input(|i| {
                            i.key_pressed(Key::ArrowLeft) || i.key_pressed(Key::ArrowRight)
                        })
                    {
                        self.source_control.trees.get_mut(id).unwrap().query = None;
                        if ui.input(|i| i.key_pressed(Key::ArrowLeft)) {
                            self.source_control
                                .trees
                                .get_mut(id)
                                .unwrap()
                                .collapsed
                                .insert(row.path.clone());
                        }
                        if ui.input(|i| i.key_pressed(Key::ArrowRight)) {
                            self.source_control
                                .trees
                                .get_mut(id)
                                .unwrap()
                                .collapsed
                                .remove(&row.path);
                        }
                    }
                }
            }
        };
        if id == "commit-files" {
            egui::ScrollArea::vertical()
                .id_salt(("git-tree", id))
                .max_height(350.0)
                .auto_shrink([false, true])
                .show_rows(ui, row_height, rows.len(), draw_rows);
        } else {
            // Sidebar groups share one scroll area. Reserve the full list height
            // and mount only the rows that intersect its viewport.
            let spacing = ui.spacing().item_spacing.y;
            let stride = row_height + spacing;
            let height = (stride * rows.len() as f32 - spacing).max(0.0);
            let (_, rect) = ui.allocate_space(egui::vec2(ui.available_width(), height));
            let clip = ui.clip_rect().intersect(rect);
            if clip.is_positive() {
                let start = ((clip.top() - rect.top()) / stride).floor() as usize;
                let end = (((clip.bottom() - rect.top()) / stride).ceil() as usize).min(rows.len());
                let row_rect = egui::Rect::from_min_max(
                    egui::pos2(rect.left(), rect.top() + start as f32 * stride),
                    rect.max,
                );
                let mut visible = ui.new_child(
                    egui::UiBuilder::new()
                        .id_salt(("git-tree", id))
                        .max_rect(row_rect),
                );
                visible.set_clip_rect(clip);
                visible.skip_ahead_auto_ids(start);
                draw_rows(&mut visible, start..end);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compacts_paths_preserves_distinct_files_and_reveals_filtered_descendants() {
        let files: Vec<_> = [
            "src/app/ui/one.rs",
            "src/app/ui/two.rs",
            "tests/one.rs",
            "README.md",
        ]
        .iter()
        .map(|p| FileStatus {
            path: p.into(),
            original: None,
            index: '.',
            worktree: 'M',
            conflict: false,
        })
        .collect();
        let mut tree = FileTree::default();
        tree.update(&files);
        assert_eq!(tree.entries[0].name, "src/app/ui");
        assert_eq!(tree.entries[0].count, 2);
        tree.collapsed.insert("src/app/ui".into());
        assert_eq!(tree.visible("", true).len(), 4);
        let found = tree.visible("one.rs", true);
        assert_eq!(found.len(), 4);
        assert_eq!(found.iter().filter(|r| r.file.is_some()).count(), 2);
        assert_eq!(tree.visible("src/app/ui/two", true).len(), 2);
        assert_eq!(tree.visible("", false).len(), 4);
        assert!(tree.visible("missing", true).is_empty());
    }

    #[test]
    fn folder_staging_keeps_filtered_descendants_and_both_sides_of_renames() {
        let files = [
            FileStatus {
                path: "src/ui/new.rs".into(),
                original: Some("old.rs".into()),
                index: 'R',
                worktree: 'M',
                conflict: false,
            },
            FileStatus {
                path: "src/ui/nested/sibling.rs".into(),
                original: None,
                index: '.',
                worktree: 'M',
                conflict: false,
            },
            FileStatus {
                path: "src/ui-other/new.rs".into(),
                original: None,
                index: '.',
                worktree: 'M',
                conflict: false,
            },
        ];
        let folder = Path::new("src/ui");
        assert_eq!(
            folder_staging_paths(&files, folder, "", &DiffKind::Working),
            [
                PathBuf::from("src/ui/new.rs"),
                PathBuf::from("src/ui/nested/sibling.rs")
            ]
        );
        assert_eq!(
            folder_staging_paths(&files, folder, "new.rs", &DiffKind::Staged),
            [PathBuf::from("src/ui/new.rs"), PathBuf::from("old.rs")]
        );
    }
}
