//! Shared Git navigation, compact repository controls, and task feedback.
use super::*;

const SCM_ICON_SIZE: f32 = 14.0;
const SCM_ACTION_ICON_SIZE: f32 = 16.0;
const SCM_INLINE_ACTION_SIZE: f32 = 20.0;
pub(super) const SCM_ACTION_GAP: f32 = 3.0;
pub(super) const SCM_TRAILING_INSET: f32 = 4.0;
const SCM_TITLE_ACTION_SIZE: f32 = 22.0;
pub(super) const DISCARD_CHANGES: &str = "Discard Changes...";

/// Keep Git controls flat without changing their padding or selected states.
pub(super) fn flat_actions(ui: &mut egui::Ui) {
    flat_action_style(ui.style_mut());
}

fn flat_action_style(style: &mut egui::Style) {
    let widgets = &mut style.visuals.widgets;
    let foreground = widgets.inactive.fg_stroke;
    let outline = widgets.active.bg_stroke;
    for (state, color) in [
        (&mut widgets.noninteractive, egui::Color32::TRANSPARENT),
        (&mut widgets.inactive, egui::Color32::TRANSPARENT),
        (&mut widgets.hovered, outline.color),
        (&mut widgets.active, outline.color),
        (&mut widgets.open, outline.color),
    ] {
        state.weak_bg_fill = egui::Color32::TRANSPARENT;
        state.bg_stroke = egui::Stroke::new(outline.width, color);
        state.expansion = 0.0;
    }
    widgets.active.fg_stroke = foreground;
}

pub(super) fn menu_style(style: &mut egui::Style) {
    let outline = style.visuals.widgets.active.bg_stroke;
    egui::containers::menu::menu_style(style);
    style.visuals.widgets.active.bg_stroke = outline;
    flat_action_style(style);
}

pub(super) fn menu_button<'a, R>(
    ui: &mut egui::Ui,
    title: impl egui::IntoAtoms<'a>,
    contents: impl FnOnce(&mut egui::Ui) -> R,
) -> egui::InnerResponse<Option<R>> {
    use egui::containers::menu::{self, MenuButton, MenuConfig, SubMenuButton};
    let config = MenuConfig::find(ui).style(menu_style);
    let (response, inner) = if menu::is_in_menu(ui) {
        SubMenuButton::new(title).config(config).ui(ui, contents)
    } else {
        MenuButton::new(title).config(config).ui(ui, contents)
    };
    egui::InnerResponse::new(inner.map(|menu| menu.inner), response)
}

fn primary_action<'a>(
    ui: &mut egui::Ui,
    enabled: bool,
    content: impl FnOnce(&egui::Ui, egui::Color32) -> egui::Button<'a>,
) -> egui::Response {
    let button = content(ui, ui.visuals().strong_text_color());
    let response = ui.add_enabled(enabled, button);
    controls::focus_outline(ui, &response);
    response
}

pub(super) fn primary_button(ui: &mut egui::Ui, label: &str, enabled: bool) -> egui::Response {
    controls::wrap_action(ui, label);
    primary_action(ui, enabled, |_, _| {
        egui::Button::new(RichText::new(label).strong())
            .min_size(egui::vec2(controls::ACTION_WIDTH, 0.0))
    })
}

pub(super) fn dialog_buttons(
    ui: &mut egui::Ui,
    label: &str,
    enabled: bool,
    enter: bool,
) -> controls::Choice {
    controls::dialog_buttons_with(ui, enter, |ui| primary_button(ui, label, enabled))
}

pub(super) fn destructive_button(
    ui: &mut egui::Ui,
    theme: &Theme,
    label: &str,
    enabled: bool,
) -> egui::Response {
    controls::wrap_action(ui, label);
    let preferred = if [theme.background, theme.elevated, theme.surface]
        .into_iter()
        .all(|background| Theme::contrast(theme.error, background) >= 4.5)
    {
        theme.error.color()
    } else {
        ui.visuals().text_color()
    };
    let response = ui.add_enabled(
        enabled,
        egui::Button::new(RichText::new(label).color(preferred))
            .min_size(egui::vec2(controls::ACTION_WIDTH, 0.0)),
    );
    controls::focus_outline(ui, &response);
    response
}

fn primary_height(ui: &egui::Ui) -> f32 {
    hedit::ui_style::Metrics::for_ui(ui).control.max(28.0)
}

pub(super) fn scm_row_height(ui: &egui::Ui) -> f32 {
    (hedit::ui_style::Metrics::for_ui(ui).row - 2.0).max(22.0)
}

pub(super) fn scm_status_width(ui: &egui::Ui) -> f32 {
    (hedit::ui_style::Metrics::for_ui(ui).small * 1.8).max(24.0)
}

pub(super) fn scm_inline_action_size(ui: &egui::Ui) -> f32 {
    (scm_row_height(ui) - 2.0).max(SCM_INLINE_ACTION_SIZE)
}

pub(super) fn scm_row<R>(
    ui: &mut egui::Ui,
    content: impl FnOnce(&mut egui::Ui) -> R,
) -> egui::InnerResponse<R> {
    ui.allocate_ui_with_layout(
        egui::vec2(ui.available_width(), scm_row_height(ui)),
        egui::Layout::left_to_right(egui::Align::Center),
        content,
    )
}

pub(super) fn scm_icon(
    ui: &egui::Ui,
    icon: hedit::icons::Icon,
    color: egui::Color32,
) -> egui::Image<'static> {
    let size = egui::Vec2::splat(SCM_ICON_SIZE);
    let texture = icon.texture(ui.ctx(), size.x);
    egui::Image::new((texture.id(), size)).tint(color)
}

pub(super) fn section_toggle(
    ui: &mut egui::Ui,
    title: &str,
    compact: &str,
    expanded: bool,
    enabled: bool,
    color: egui::Color32,
) -> egui::Response {
    use hedit::icons::Icon;
    let metrics = hedit::ui_style::Metrics::for_ui(ui);
    let width = ui
        .painter()
        .layout_no_wrap(title.into(), FontId::proportional(metrics.small), color)
        .size()
        .x;
    let label = if width + SCM_ICON_SIZE + 16.0 > ui.available_width() {
        compact
    } else {
        title
    };
    let icon = if expanded {
        Icon::ChevronDown
    } else {
        Icon::ChevronRight
    };
    let response = ui.add_enabled(
        enabled,
        egui::Button::image_and_text(
            scm_icon(ui, icon, color),
            RichText::new(label).size(metrics.small).strong(),
        )
        .small()
        .frame(true)
        .min_size(egui::vec2(0.0, scm_row_height(ui)))
        .truncate(),
    );
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, response.enabled(), title));
    ui.ctx()
        .accesskit_node_builder(response.id, |node| node.set_expanded(expanded));
    controls::focus_outline(ui, &response);
    response.on_hover_text(title)
}

pub(super) fn git_icon_button(
    ui: &mut egui::Ui,
    glyph: &str,
    label: &str,
    enabled: bool,
) -> egui::Response {
    scm_action(
        ui,
        egui::Vec2::splat(scm_inline_action_size(ui)),
        label,
        enabled,
        |ui, rect, color| {
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                glyph,
                FontId::proportional(SCM_ACTION_ICON_SIZE),
                color,
            );
        },
    )
}

pub(super) fn git_discard_button(
    ui: &mut egui::Ui,
    size: f32,
    label: &str,
    enabled: bool,
) -> egui::Response {
    scm_action(
        ui,
        egui::Vec2::splat(size),
        label,
        enabled,
        |ui, rect, color| {
            let point = |x, y| rect.center() + egui::vec2(x, y);
            let stroke = egui::Stroke::new(1.5, color);
            ui.painter().add(egui::Shape::line(
                vec![point(-2.0, -6.0), point(-6.0, -2.0), point(-2.0, 2.0)],
                stroke,
            ));
            ui.painter()
                .line_segment([point(-6.0, -2.0), point(2.0, -2.0)], stroke);
            ui.painter()
                .add(egui::epaint::CubicBezierShape::from_points_stroke(
                    [
                        point(2.0, -2.0),
                        point(7.5, -2.0),
                        point(7.5, 6.0),
                        point(2.0, 6.0),
                    ],
                    false,
                    egui::Color32::TRANSPARENT,
                    stroke,
                ));
            ui.painter()
                .line_segment([point(2.0, 6.0), point(-1.0, 6.0)], stroke);
        },
    )
}

pub(super) fn scm_icon_action(
    ui: &mut egui::Ui,
    size: f32,
    icon: hedit::icons::Icon,
    label: &str,
    enabled: bool,
) -> egui::Response {
    scm_action(
        ui,
        egui::Vec2::splat(size),
        label,
        enabled,
        |ui, rect, color| {
            icon.paint(
                ui,
                egui::Rect::from_center_size(
                    rect.center(),
                    egui::Vec2::splat(SCM_ACTION_ICON_SIZE),
                ),
                color,
            );
        },
    )
}

fn scm_action(
    ui: &mut egui::Ui,
    size: egui::Vec2,
    label: &str,
    enabled: bool,
    paint_icon: impl FnOnce(&egui::Ui, egui::Rect, egui::Color32),
) -> egui::Response {
    let response = ui
        .add_enabled_ui(enabled, |ui| {
            let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
            if ui.is_rect_visible(rect) {
                let visuals = ui.style().interact(&response);
                ui.painter().rect(
                    rect.shrink(0.5),
                    3.0,
                    visuals.weak_bg_fill,
                    visuals.bg_stroke,
                    egui::StrokeKind::Inside,
                );
                paint_icon(ui, rect, visuals.fg_stroke.color);
                controls::focus_outline(ui, &response);
            }
            response.widget_info(|| {
                egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), label)
            });
            response
        })
        .inner;
    response.on_hover_text(label).on_disabled_hover_text(label)
}

#[derive(Default)]
pub(super) struct State {
    locations: BTreeMap<View, Location>,
    return_view: Option<View>,
    branch_filter: String,
    pub(super) branch_menu_open: bool,
    pub(super) collapsed_changes: BTreeSet<&'static str>,
    pub(super) reveal_output: bool,
    pub(super) graph_collapsed: bool,
    pub(super) graph_limited: bool,
    pub(super) changes_collapsed: bool,
    pub(super) show_filter: bool,
    pub(super) focus_filter: bool,
    queue: ReviewQueue,
    commit_after_input: Option<u64>,
    commit_field_pass: Option<u64>,
    pub activity: Option<&'static str>,
    pub completion: Option<&'static str>,
    pub notice: Option<&'static str>,
    pub prompt_visible: bool,
}
#[derive(Default)]
struct ReviewQueue {
    key: Option<(View, String, String, Option<String>)>,
    snapshot: Option<Arc<Snapshot>>,
    inspection: Option<Arc<inspect::Data>>,
    rows: Arc<Vec<Selection>>,
}
fn same_arc<T>(a: &Option<Arc<T>>, b: &Option<Arc<T>>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        (None, None) => true,
        _ => false,
    }
}
#[derive(Default)]
struct Location {
    filter: String,
    selection: Option<Selection>,
    commit: Option<String>,
    commit_file_filter: String,
}
pub(super) struct ActionText {
    pub running: &'static str,
    pub done: &'static str,
    pub confirm: &'static str,
}
pub(super) fn action_text(op: &Operation) -> ActionText {
    let (running, done, confirm) = match op {
        Operation::Repository(operation) => (
            operation.label(),
            "Git operation completed",
            operation.label(),
        ),
        Operation::Stage(_) => ("Staging files…", "Files staged", "Stage files"),
        Operation::StageResolved { .. } => (
            "Staging merge resolution…",
            "Merge resolution staged",
            "Stage resolution",
        ),
        Operation::Unstage(_) => ("Unstaging files…", "Files unstaged", "Unstage files"),
        Operation::Hunk { selection, .. } | Operation::Lines { selection, .. } => {
            if selection.kind == DiffKind::Staged {
                ("Unstaging changes…", "Changes unstaged", "Unstage changes")
            } else {
                ("Staging changes…", "Changes staged", "Stage changes")
            }
        }
        Operation::Commit { amend: true, .. } => {
            ("Amending commit…", "Commit amended", "Amend commit")
        }
        Operation::Commit { .. } => ("Creating commit…", "Commit created", "Commit staged"),
        Operation::CommitMerge { .. } => ("Committing merge…", "Merge committed", "Commit merge"),
        Operation::StageCommit { .. } => (
            "Staging and committing…",
            "Commit created",
            "Stage and Commit",
        ),
        Operation::Switch(_) | Operation::TrackBranch { .. } => {
            ("Switching branch…", "Branch switched", "Switch branch")
        }
        Operation::CreateBranch(_) | Operation::CreateBranchAt { .. } => {
            ("Creating branch…", "Branch created", "Create branch")
        }
        Operation::RenameBranch { .. } => ("Renaming branch…", "Branch renamed", "Rename branch"),
        Operation::DeleteBranch(_) => ("Deleting branch…", "Branch deleted", "Delete branch"),
        Operation::SetUpstream { .. } => ("Setting upstream…", "Upstream updated", "Set upstream"),
        Operation::Merge(_) | Operation::Reconcile { rebase: false, .. } => {
            ("Merging branch…", "Branch merged", "Merge branch")
        }
        Operation::Rebase(_) | Operation::Reconcile { rebase: true, .. } => {
            ("Rebasing branch…", "Rebase completed", "Rebase branch")
        }
        Operation::CherryPick(_) => ("Applying commit…", "Commit applied", "Cherry-pick commit"),
        Operation::Revert(_) => (
            "Reverting commit…",
            "Revert commit created",
            "Revert commit",
        ),
        Operation::Continue(_) => (
            "Continuing operation…",
            "Git operation continued",
            "Continue",
        ),
        Operation::Abort(_) => (
            "Aborting operation…",
            "Git operation aborted",
            "Abort operation",
        ),
        Operation::Stash(_) => ("Saving stash…", "Changes stashed", "Stash changes"),
        Operation::ApplyStash(_) => ("Applying stash…", "Stash applied", "Apply stash"),
        Operation::DropStash { .. } => ("Dropping stash…", "Stash dropped", "Drop stash"),
        Operation::CreateTag { .. } => ("Creating tag…", "Tag created", "Create tag"),
        Operation::DeleteTag { .. } => ("Deleting tag…", "Local tag deleted", "Delete local tag"),
        Operation::UndoCommit { .. } => (
            "Undoing commit…",
            "Commit undone · changes remain staged",
            "Undo commit",
        ),
        Operation::Fetch => ("Fetching remotes…", "Remote references updated", "Fetch"),
        Operation::Pull => ("Pulling changes…", "Branch updated", "Pull"),
        Operation::Push => ("Pushing commits…", "Push completed", "Push"),
        Operation::Sync => (
            "Synchronizing changes…",
            "Changes synchronized",
            "Sync Changes",
        ),
        Operation::Publish { .. } => ("Publishing branch…", "Branch published", "Publish branch"),
        Operation::AddRemote { .. } => ("Adding remote…", "Remote added", "Add remote"),
        Operation::RemoveRemote(_) => ("Removing remote…", "Remote removed", "Remove remote"),
        Operation::Discard { .. } => (
            "Restoring file…",
            "Working file restored",
            "Discard changes",
        ),
        Operation::DiscardLines { .. } => (
            "Restoring selected lines...",
            "Selected changes discarded",
            "Discard selected changes",
        ),
        Operation::Resolve { .. } => (
            "Restoring conflict side…",
            "Conflict side restored · review and stage the file",
            "Replace working file",
        ),
        Operation::Init => (
            "Initializing repository…",
            "Repository initialized",
            "Initialize repository",
        ),
    };
    ActionText {
        running,
        done,
        confirm,
    }
}

impl SourceControl {
    /// Each view remembers where the user was. Contextual links offer one step back.
    pub(super) fn visit(&mut self, ctx: &egui::Context, view: View, contextual: bool) {
        self.commit_input.close_editor();
        self.navigate(view, contextual);
        self.prepare_inspection_view();
        self.request(ctx, None);
    }
    pub(super) fn navigate(&mut self, view: View, contextual: bool) {
        if self.view != view {
            self.ux.return_view = contextual.then_some(self.view);
            self.ux.locations.insert(
                self.view,
                Location {
                    filter: self.filter.clone(),
                    selection: self.selection.clone(),
                    commit: self.commit.clone(),
                    commit_file_filter: self.commit_file_filter.clone(),
                },
            );
            let location = self.ux.locations.remove(&view).unwrap_or_default();
            self.clear_review();
            self.view = view;
            self.filter = location.filter;
            self.selection = location.selection;
            self.commit = location.commit;
            self.commit_file_filter = location.commit_file_filter;
        } else if !contextual {
            self.ux.return_view = None;
        }
    }
    fn cached_review_queue(&self) -> Option<Arc<Vec<Selection>>> {
        let cache = &self.ux.queue;
        let same_key = cache
            .key
            .as_ref()
            .is_some_and(|(view, filter, file_filter, commit)| {
                *view == self.view
                    && filter == &self.filter
                    && file_filter == &self.commit_file_filter
                    && commit == &self.commit
            });
        (same_key
            && same_arc(&cache.snapshot, &self.snapshot)
            && same_arc(&cache.inspection, &self.inspection_data()))
        .then(|| cache.rows.clone())
    }
    pub(super) fn review_queue(&mut self) -> Arc<Vec<Selection>> {
        let key = (
            self.view,
            self.filter.clone(),
            self.commit_file_filter.clone(),
            self.commit.clone(),
        );
        let data = self.inspection_data();
        if let Some(rows) = self.cached_review_queue() {
            return rows;
        }
        let rows = Arc::new(self.build_review_queue());
        self.ux.queue = ReviewQueue {
            key: Some(key),
            snapshot: self.snapshot.clone(),
            inspection: data,
            rows: rows.clone(),
        };
        rows
    }
    fn build_review_queue(&self) -> Vec<Selection> {
        let mut result = Vec::new();
        let mut append = |files: &[FileStatus], kind: DiffKind| {
            let mut paths: Vec<_> = files
                .iter()
                .filter(|f| matches_filter(&f.path.to_string_lossy(), &self.filter))
                .map(|file| {
                    file.selection(if kind == DiffKind::Working && file.untracked() {
                        DiffKind::Untracked
                    } else {
                        kind.clone()
                    })
                })
                .collect();
            paths.sort_by(|a, b| a.path.cmp(&b.path));
            result.extend(paths);
        };
        match self.view {
            View::Changes => {
                if let Some(snapshot) = &self.snapshot {
                    for category in 0..3 {
                        let files: Vec<_> = snapshot
                            .files
                            .iter()
                            .filter(|f| match category {
                                0 => f.conflict,
                                1 => f.staged(),
                                _ => f.working(),
                            })
                            .cloned()
                            .collect();
                        append(
                            &files,
                            match category {
                                0 => DiffKind::Conflict,
                                1 => DiffKind::Staged,
                                _ => DiffKind::Working,
                            },
                        );
                    }
                }
            }
            View::History => {
                if let Some(oid) = &self.commit {
                    let files: Vec<_> = self
                        .files
                        .iter()
                        .filter(|f| {
                            matches_filter(&f.path.to_string_lossy(), &self.commit_file_filter)
                        })
                        .cloned()
                        .collect();
                    // The sidebar's commit filter matches commits, not these files.
                    for file in files {
                        result.push(file.selection(DiffKind::Commit(oid.clone())));
                    }
                    result.sort_by(|a, b| a.path.cmp(&b.path));
                }
            }
            View::StashPreview => {
                if let Some(data) = self.inspection_data() {
                    if let inspect::Data::Stash(preview) = &*data {
                        for section in &preview.sections {
                            append(&section.files, section.kind.clone());
                        }
                    }
                }
            }
            View::Compare => {
                if let Some(data) = self.inspection_data() {
                    if let inspect::Data::Compare(c) = &*data {
                        append(
                            &c.files,
                            DiffKind::Compare {
                                base: c.base.clone(),
                                head: c.head.clone(),
                            },
                        );
                    }
                }
            }
            _ => (),
        }
        result
    }
    pub(in crate::app) fn can_move_review(&self, next: bool) -> bool {
        if self.ux.activity.is_some() || self.prompt.is_some() {
            return false;
        }
        let queue = self
            .cached_review_queue()
            .unwrap_or_else(|| Arc::new(self.build_review_queue()));
        let index = self
            .selection
            .as_ref()
            .and_then(|s| queue.iter().position(|item| item == s));
        match index {
            Some(i) if next => i + 1 < queue.len(),
            Some(i) => i > 0,
            None => next && !queue.is_empty(),
        }
    }
    pub(in crate::app) fn can_commit(&self) -> bool {
        self.commit_blocker().is_none()
    }
    fn commit_blocker(&self) -> Option<&'static str> {
        let Some(snapshot) = &self.snapshot else {
            return Some("Open a Git repository to commit.");
        };
        if self.pending {
            Some(if self.ux.activity.is_some() {
                "Wait for the current Git action."
            } else {
                "Refreshing repository status…"
            })
        } else if self.prompt.is_some() {
            Some("Finish the open Git dialog.")
        } else if snapshot.files.iter().any(|file| file.conflict) {
            Some("Resolve and stage conflicts before committing.")
        } else if snapshot.operation.is_some() && !snapshot.merging() {
            Some("Use Continue to finish the current Git operation.")
        } else if self.amend && snapshot.unborn {
            Some("Create the first commit before amending.")
        } else if !snapshot.merging()
            && !self.amend
            && !snapshot
                .files
                .iter()
                .any(|file| file.staged() || file.working())
        {
            Some("There are no changes to commit.")
        } else {
            None
        }
    }
    pub(in crate::app) fn move_review(&mut self, ctx: &egui::Context, next: bool) {
        let queue = self.review_queue();
        let index = self
            .selection
            .as_ref()
            .and_then(|selected| queue.iter().position(|s| s == selected));
        let target = match index {
            Some(i) if next => queue.get(i + 1),
            Some(i) => i.checked_sub(1).and_then(|i| queue.get(i)),
            None if next => queue.first(),
            _ => None,
        };
        if let Some(selection) = target {
            self.select(ctx, selection.clone());
        }
    }
}

impl HeditApp {
    pub(in crate::app) fn git_sidebar_visible(&self) -> bool {
        self.sidebar == workbench_navigation::Sidebar::SourceControl
            && self.settings.show_sidebar
            && !self.distraction_free
    }

    pub(in crate::app) fn git_commit_context(&self) -> bool {
        self.source_control.view == View::Changes
            && (self.git_sidebar_visible() || self.source_control.open)
    }

    pub(super) fn git_track_remote(
        &mut self,
        ctx: &egui::Context,
        snapshot: &Snapshot,
        branch: &git::Branch,
    ) {
        if let Some(local) = local_branch_for_checkout(snapshot, branch) {
            if !local.current {
                self.git_action(ctx, Operation::Switch(local.name.clone()));
            }
            return;
        }
        let remote = snapshot
            .remotes
            .iter()
            .filter(|remote| branch.name.starts_with(&format!("{remote}/")))
            .max_by_key(|remote| remote.len());
        let name = remote
            .and_then(|remote| branch.name.strip_prefix(&format!("{remote}/")))
            .unwrap_or(&branch.name);
        self.source_control.prompt = Some(Prompt::Named {
            action: inspect::NamedAction::Track(branch.reference.clone()),
            name: name.into(),
            message: String::new(),
        });
    }
    pub(super) fn git_repository_header(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        use hedit::icons::Icon;

        let pending = self.source_control.pending || self.jobs.is_running() || self.closing;
        let snapshot = self.source_control.snapshot.clone();
        let changes_header = snapshot.is_some() && self.source_control.view == View::Changes;
        let title = self.settings.show_activity_bar.then_some("Source Control");
        controls::sidebar_header(ui, title, |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let size =
                (hedit::ui_style::Metrics::for_ui(ui).control - 2.0).max(SCM_TITLE_ACTION_SIZE);
            let menu = scm_icon_action(ui, size, Icon::More, "More Actions", true);
            workbench_navigation::focus_sidebar_control(
                workbench_navigation::Sidebar::SourceControl,
                &menu,
            );
            egui::Popup::menu(&menu)
                .style(menu_style)
                .show(|ui| self.git_repository_actions(ui, ctx, snapshot.as_deref(), pending));
            if scm_icon_action(ui, size, Icon::Refresh, "Refresh", !pending).clicked() {
                self.source_control.error = None;
                self.prepare_source_control(ctx);
            }
            if changes_header {
                let collapsed = &mut self.source_control.ux.changes_collapsed;
                let (icon, label) = if *collapsed {
                    (Icon::ChevronRight, "Expand Working Tree")
                } else {
                    (Icon::ChevronDown, "Collapse Working Tree")
                };
                if scm_icon_action(ui, size, icon, label, true).clicked() {
                    *collapsed = !*collapsed;
                }
            } else if snapshot.is_some()
                && scm_icon_action(
                    ui,
                    size,
                    Icon::Check,
                    "Commit Changes",
                    !pending && self.git_commit_context() && self.source_control.can_commit(),
                )
                .clicked()
            {
                self.git_submit_commit(ctx);
            }
        });
        if self.source_control.repos.len() > 1
            || (snapshot.is_none() && !self.source_control.repos.is_empty())
        {
            let mut selected = None;
            ui.add_enabled_ui(!pending, |ui| {
                egui::ComboBox::from_id_salt("git-repository")
                    .width(ui.available_width())
                    .truncate()
                    .selected_text(
                        self.source_control
                            .root
                            .as_deref()
                            .map(repo_name)
                            .unwrap_or_else(|| "Select Repository".into()),
                    )
                    .show_ui(ui, |ui| {
                        for root in &self.source_control.repos {
                            let name = repo_name(root);
                            let label = if self
                                .source_control
                                .repos
                                .iter()
                                .any(|other| other != root && repo_name(other) == name)
                            {
                                root.display().to_string()
                            } else {
                                name
                            };
                            if ui
                                .selectable_label(
                                    self.source_control.root.as_ref() == Some(root),
                                    label,
                                )
                                .on_hover_text(root.display().to_string())
                                .clicked()
                            {
                                selected = Some(root.clone());
                            }
                        }
                    });
            });
            if let Some(root) = selected {
                self.source_control.change_root(ctx, root);
            }
        }
    }

    fn git_repository_actions(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        snapshot: Option<&Snapshot>,
        pending: bool,
    ) {
        let state = &self.source_control;
        if state
            .root
            .as_ref()
            .is_some_and(|root| state.repos.contains(root))
        {
            if ui
                .add_enabled(
                    !self.closing
                        && !self.jobs.is_running()
                        && state.prompt.is_none()
                        && state.ux.activity.is_none(),
                    egui::Button::new("Close Repository"),
                )
                .clicked()
            {
                self.close_git_repository();
                ui.close();
                return;
            }
            ui.separator();
        }
        controls::scrollable_menu(ui, |ui| {
            self.git_repository_menu_items(ui, ctx, snapshot, pending);
        });
    }

    fn git_repository_menu_items(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        snapshot: Option<&Snapshot>,
        pending: bool,
    ) {
        if let Some(snapshot) = snapshot {
            ui.add_enabled_ui(!pending && self.source_control.prompt.is_none(), |ui| {
                let tracking =
                    !snapshot.upstream.is_empty() && !snapshot.upstream_missing && !snapshot.unborn;
                let available = snapshot.operation.is_none();
                self.git_remote_commands(ui, ctx, snapshot);
                if ui
                    .add_enabled(
                        tracking && available && (snapshot.ahead == 0 || snapshot.behind == 0),
                        egui::Button::new("Pull"),
                    )
                    .clicked()
                {
                    self.git_action(ctx, Operation::Pull);
                    ui.close();
                }
                if ui
                    .add_enabled(snapshot.can_push(), egui::Button::new("Push"))
                    .on_hover_text(snapshot.push_destination())
                    .clicked()
                {
                    self.git_action(ctx, Operation::Push);
                    ui.close();
                }
                ui.separator();
                menu_button(ui, "Commit", |ui| {
                    let staged = snapshot.files.iter().any(FileStatus::staged);
                    for (label, amend) in [("Commit Staged", false), ("Commit (Amend)", true)] {
                        if ui
                            .add_enabled(
                                available && if amend { !snapshot.unborn } else { staged },
                                egui::Button::new(label),
                            )
                            .clicked()
                        {
                            self.git_show_changes(ctx);
                            self.source_control.amend = amend;
                            self.git_submit_current_message(ctx);
                            ui.close();
                        }
                    }
                    if ui
                        .add_enabled(
                            available && snapshot.can_undo,
                            egui::Button::new("Undo Last Commit…"),
                        )
                        .clicked()
                    {
                        self.git_confirm(
                            "Undo Last Commit",
                            "Undo the last commit and keep its changes staged?".into(),
                            Operation::UndoCommit {
                                expected: snapshot.oid.clone(),
                                branch: snapshot.branch.clone(),
                            },
                        );
                        ui.close();
                    }
                });
                menu_button(ui, "Branch", |ui| {
                    if ui
                        .add_enabled(
                            !snapshot.upstream.is_empty() && !snapshot.unborn,
                            egui::Button::new("Reconcile with Upstream"),
                        )
                        .clicked()
                    {
                        self.git_open_reconciliation(ctx);
                        ui.close();
                    }
                    if ui.button("Create Branch…").clicked() {
                        self.source_control.prompt = Some(Prompt::Branch(String::new()));
                        ui.close();
                    }
                    if ui.button("Manage Branches").clicked() {
                        self.source_control.visit(ctx, View::Branches, false);
                        ui.close();
                    }
                });
                menu_button(ui, "Stash", |ui| {
                    self.git_stash_modes(ui, snapshot);
                    if ui.button("Manage Stashes").clicked() {
                        self.source_control.visit(ctx, View::Stashes, false);
                        ui.close();
                    }
                });
                self.git_worktree_commands(ui, ctx, snapshot);
                if ui.button("Add Remote…").clicked() {
                    self.source_control.prompt = Some(Prompt::Remote {
                        name: "origin".into(),
                        url: String::new(),
                    });
                    ui.close();
                }
            });
            ui.separator();
            ui.add_enabled_ui(self.source_control.prompt.is_none(), |ui| {
                menu_button(ui, "View & Sort", |ui| {
                    for (tree, label) in [(false, "View as List"), (true, "View as Tree")] {
                        if ui
                            .selectable_value(&mut self.source_control.tree_view, tree, label)
                            .clicked()
                        {
                            ui.close();
                        }
                    }
                    if ui.button("Expand All").clicked() {
                        self.expand_git_trees();
                        ui.close();
                    }
                    if ui.button("Filter…").clicked() {
                        self.source_control.ux.show_filter = true;
                        self.source_control.ux.focus_filter = true;
                        ui.close();
                    }
                });
                menu_button(ui, "History", |ui| {
                    for (view, label) in [
                        (View::History, "Source Control Graph"),
                        (View::Compare, "Compare Revisions"),
                        (View::Tags, "Tags"),
                        (View::Recovery, "Reflog"),
                        (View::Blame, "Line History"),
                    ] {
                        if ui.button(label).clicked() {
                            if view != View::History {
                                self.source_control.show_review();
                            }
                            self.source_control.visit(ctx, view, false);
                            ui.close();
                        }
                    }
                });
            });
            ui.separator();
        }

        if ui
            .toggle_value(&mut self.source_control.output_open, "Show Git Output")
            .clicked()
        {
            self.source_control.ux.reveal_output = self.source_control.output_open;
            ui.close();
        }
        ui.add_enabled_ui(!pending, |ui| {
            if self.workspace.remote.is_none() && self.source_control.local_git_disabled() {
                if ui.button("Automatic local Git Settings").clicked() {
                    self.open_automatic_local_git_setting(ctx);
                    ui.close();
                }
            } else {
                if ui.button("Open Repository…").clicked() {
                    self.browse_git_repository(ctx);
                    ui.close();
                }
                if ui.button("Clone Repository…").clicked() {
                    self.source_control.prompt = Some(Prompt::Clone {
                        url: String::new(),
                        destination: String::new(),
                    });
                    ui.close();
                }
            }
        });
    }

    pub(in crate::app) fn git_status_controls(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.scope(|ui| self.git_status_actions(ui, ctx));
    }

    fn git_status_actions(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        flat_actions(ui);
        let Some(snapshot) = self.source_control.snapshot.clone() else {
            return;
        };
        let pending = self.source_control.pending
            || self.jobs.is_running()
            || self.closing
            || self.source_control.prompt.is_some();
        let branch = if snapshot.branch == "(detached)" {
            snapshot.oid.chars().take(8).collect()
        } else {
            snapshot.branch.clone()
        };
        self.git_branch_picker(ui, ctx, &snapshot, &branch, pending);
        self.git_remote_action(ui, ctx, &snapshot, pending, false);
    }

    fn git_show_changes(&mut self, ctx: &egui::Context) {
        if self.source_control.view != View::Changes {
            self.source_control.navigate(View::Changes, false);
            ctx.request_repaint();
        }
    }

    fn git_branch_picker(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        snapshot: &Snapshot,
        full_name: &str,
        pending: bool,
    ) {
        use super::repository_commands::{git_menu_button, git_menu_item, git_menu_width};
        use hedit::icons::Icon;

        let first = !self.source_control.ux.branch_menu_open;
        let metrics = hedit::ui_style::Metrics::for_ui(ui);
        let horizontal = ui.layout().is_horizontal();
        let mut anchor = ui.available_rect_before_wrap();
        let width = if horizontal {
            // Share the status row with the remote action and document controls.
            (anchor.width() - 3.0 * metrics.control).max(metrics.control)
        } else {
            git_menu_width(ui)
        }
        .min(16.0 * metrics.font);
        anchor.max.x = anchor.min.x + width;
        let menu = ui
            .scope_builder(egui::UiBuilder::new().max_rect(anchor), |ui| {
                let icon = scm_icon(ui, Icon::SourceControl, ui.visuals().text_color());
                let button = if horizontal && width < 2.0 * metrics.control {
                    egui::Button::image(icon)
                } else {
                    let label = RichText::new(hedit::bidi::display(full_name)).strong();
                    egui::Button::image_and_text(icon, label)
                };
                git_menu_button(ui, button, !pending, |ui| {
                    let width = git_menu_width(ui);
                    ui.set_width(width);
                    if first {
                        self.source_control.ux.branch_filter.clear();
                    }
                    let field = bidi_view::prose_field(
                        ui,
                        &mut self.source_control.ux.branch_filter,
                        |edit| edit.hint_text("Find a branch…").desired_width(width),
                    );
                    if first {
                        field.request_focus();
                    }
                    if git_menu_item(ui, egui::Button::new("New branch…"), true).clicked() {
                        self.source_control.prompt = Some(Prompt::Branch(String::new()));
                        ui.close();
                        return None;
                    }
                    let matches: Vec<_> = snapshot
                        .branches
                        .iter()
                        .filter(|branch| {
                            matches_filter(&branch.name, &self.source_control.ux.branch_filter)
                        })
                        .collect();
                    let submit = (field.has_focus() || field.lost_focus())
                        && ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Enter));
                    if submit {
                        match matches.as_slice() {
                            [branch] if !branch_is_occupied(snapshot, branch) => {
                                ui.close();
                                return Some(*branch);
                            }
                            _ => field.request_focus(),
                        }
                    }
                    if matches.is_empty() && !self.source_control.ux.branch_filter.is_empty() {
                        ui.label("No matching branches");
                    }
                    let mut scroll = egui::ScrollArea::vertical().max_height(240.0);
                    if first || field.changed() {
                        scroll = scroll.vertical_scroll_offset(0.0);
                    }
                    scroll
                        .show(ui, |ui| {
                            let mut selected = None;
                            for remote in [false, true] {
                                let mut branches = matches
                                    .iter()
                                    .copied()
                                    .filter(|branch| branch.remote == remote)
                                    .peekable();
                                if branches.peek().is_none() {
                                    continue;
                                }
                                ui.label(
                                    RichText::new(if remote {
                                        "Remote branches"
                                    } else {
                                        "Local branches"
                                    })
                                    .small()
                                    .color(self.theme.muted.color()),
                                );
                                for branch in branches {
                                    let name = hedit::bidi::display(&branch.name);
                                    let occupied = branch_is_occupied(snapshot, branch);
                                    let hint = if occupied {
                                        "Checked out in another worktree. Open it from Source Control."
                                    } else if remote {
                                        "Switch to a local branch that tracks this remote branch"
                                    } else {
                                        "Switch to this branch"
                                    };
                                    let response = git_menu_item(
                                        ui,
                                        egui::Button::selectable(branch.current, name),
                                        !occupied,
                                    )
                                    .on_hover_text(format!("{}\n{hint}", branch.name))
                                    .on_disabled_hover_text(hint);
                                    if response.clicked() {
                                        selected = Some(branch);
                                        ui.close();
                                    }
                                }
                            }
                            selected
                        })
                        .inner
                })
            })
            .inner;
        let open = menu.inner.is_some();
        if self.source_control.ux.branch_menu_open != open {
            self.source_control.ux.branch_menu_open = open;
            ctx.request_repaint();
        }
        let response = menu.response;
        response.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::Role::Button,
                response.enabled(),
                format!("Switch or create a branch ({full_name})"),
            )
        });
        response.on_hover_text(format!("{full_name}\nSwitch or create a branch"));
        match menu.inner.flatten() {
            Some(branch) if branch.remote => self.git_track_remote(ctx, snapshot, branch),
            Some(branch) if !branch.current => {
                self.git_action(ctx, Operation::Switch(branch.name.clone()));
            }
            _ => {}
        }
    }

    fn git_remote_action(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        snapshot: &Snapshot,
        pending: bool,
        primary: bool,
    ) {
        use super::repository_commands::{git_menu_item, git_menu_width};
        use hedit::icons::Icon;

        if snapshot.unborn
            || snapshot.branch == "(detached)"
            || snapshot.remotes.is_empty()
            || snapshot.operation.is_some()
        {
            return;
        }
        let publish = snapshot.upstream.is_empty() || snapshot.upstream_missing;
        let diverged = snapshot.ahead > 0 && snapshot.behind > 0;
        let action = if publish {
            "Publish Branch"
        } else if diverged {
            "Reconcile Branch"
        } else {
            "Sync Changes"
        };
        let counts = format!("{}↓ {}↑", snapshot.behind, snapshot.ahead);
        let metrics = hedit::ui_style::Metrics::for_ui(ui);
        let available = ui.available_size_before_wrap().x;
        let has_counts = !publish && (snapshot.ahead > 0 || snapshot.behind > 0);
        let full_label = if has_counts {
            format!("{action} {counts}")
        } else {
            action.to_owned()
        };
        let title = if primary
            || !ui.layout().is_horizontal()
            || available >= controls::action_width(ui, &full_label) + metrics.control
        {
            full_label.as_str()
        } else if has_counts && available >= 3.0 * metrics.control {
            counts.as_str()
        } else {
            ""
        };
        let icon = if publish {
            Icon::Remote
        } else if diverged {
            Icon::Split
        } else {
            Icon::Refresh
        };
        let button = |ui: &egui::Ui, foreground| {
            let image = scm_icon(ui, icon, foreground);
            if title.is_empty() {
                egui::Button::image(image)
            } else {
                egui::Button::image_and_text(image, RichText::new(title).color(foreground))
            }
        };
        let tooltip = if snapshot.upstream_missing {
            format!("Upstream branch missing. Publish {}", snapshot.branch)
        } else if publish {
            format!("Publish {}", snapshot.branch)
        } else if diverged {
            format!(
                "Branches have diverged. Review incoming and outgoing commits for {}",
                snapshot.upstream
            )
        } else {
            format!("Sync Changes with {}. {counts}", snapshot.upstream)
        };
        let response = if primary {
            primary_action(ui, !pending, |ui, color| {
                button(ui, color)
                    .frame(true)
                    .min_size(egui::vec2(ui.available_width(), primary_height(ui)))
                    .truncate()
            })
        } else {
            let button = button(ui, ui.visuals().text_color()).frame(true);
            git_menu_item(ui, button, !pending)
        };
        response.widget_info(|| {
            let label = if primary { full_label.as_str() } else { action };
            egui::WidgetInfo::labeled(egui::Role::Button, response.enabled(), label)
        });
        let response = response.on_hover_text(tooltip);
        if publish {
            egui::Popup::menu(&response)
                .style(menu_style)
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                .show(|ui| {
                    if pending {
                        ui.close();
                        return;
                    }
                    ui.set_width(git_menu_width(ui));
                    egui::ScrollArea::vertical()
                        .max_height(240.0)
                        .show(ui, |ui| {
                            for remote in &snapshot.remotes {
                                let name = hedit::bidi::display(remote);
                                if git_menu_item(ui, egui::Button::new(name), true)
                                    .on_hover_text(remote)
                                    .clicked()
                                {
                                    self.git_action(
                                        ctx,
                                        Operation::Publish {
                                            remote: remote.clone(),
                                            branch: snapshot.branch.clone(),
                                        },
                                    );
                                    ui.close();
                                }
                            }
                        });
                });
        } else if response.clicked() {
            if diverged {
                if !self.git_sidebar_visible() {
                    self.show_git_sidebar(ctx);
                }
                self.git_open_reconciliation(ctx);
            } else {
                self.git_confirm(
                    "Sync Changes",
                    format!(
                        "Pull from {} and push to {}?",
                        snapshot.upstream,
                        snapshot.push_destination()
                    ),
                    Operation::Sync,
                );
            }
        }
    }

    pub(super) fn git_filter(&mut self, ui: &mut egui::Ui) {
        let hint = match self.source_control.view {
            View::History => "Find commits, authors, IDs…",
            View::Reconcile => "Find commits or IDs…",
            View::Branches => "Find branches…",
            View::Stashes => "Find stashes…",
            View::Tags => "Find tags…",
            View::Recovery => "Find reflog entries…",
            View::Blame => "Find code, authors, commits…",
            _ => "Filter files…",
        };
        ui.horizontal(|ui| {
            let clear = !self.source_control.filter.is_empty();
            let width = (ui.available_width() - 36.0).max(50.0);
            let field = bidi_view::prose_field(ui, &mut self.source_control.filter, |edit| {
                edit.hint_text(hint).desired_width(width)
            });
            if std::mem::take(&mut self.source_control.ux.focus_filter) {
                field.request_focus();
            }
            if controls::close_button(
                ui,
                if clear {
                    "Clear filter"
                } else {
                    "Close filter"
                },
            )
            .clicked()
            {
                self.source_control.ux.show_filter = clear;
                self.source_control.filter.clear();
            }
        });
    }
    pub(in crate::app) fn git_submit_commit(&mut self, ctx: &egui::Context) {
        if self.request_git_commit_editor_submit() {
            return;
        }
        // A text event can arrive with the shortcut in the same input batch.
        // Let the commit field consume it before capturing the message.
        if self.git_sidebar_visible()
            && ctx.memory(|memory| memory.has_focus(egui::Id::unique("git-commit-message")))
            && self.source_control.ux.commit_field_pass != Some(ctx.cumulative_pass_nr())
            && ctx.input(|i| {
                i.events.iter().any(|event| {
                    matches!(
                        event,
                        egui::Event::Text(_)
                            | egui::Event::Paste(_)
                            | egui::Event::Ime(egui::ImeEvent::Commit(_))
                    )
                })
            })
        {
            self.source_control.ux.commit_after_input = Some(ctx.cumulative_pass_nr());
            return;
        }
        self.git_submit_current_message(ctx);
    }
    fn git_submit_current_message(&mut self, ctx: &egui::Context) {
        self.git_submit_message(ctx, None);
    }
    pub(super) fn git_submit_message(&mut self, ctx: &egui::Context, after: Option<Operation>) {
        if !self.git_commit_context()
            || self.jobs.is_running()
            || self.closing
            || !self.source_control.can_commit()
        {
            return;
        }
        if self.source_control.draft.trim().is_empty() {
            self.open_git_commit_editor(ctx, after);
            return;
        }
        if let Some(snapshot) = self
            .source_control
            .snapshot
            .as_ref()
            .filter(|snapshot| snapshot.merging())
        {
            self.git_action(
                ctx,
                Operation::CommitMerge {
                    message: self.source_control.draft.clone(),
                    expected_head: snapshot.oid.clone(),
                },
            );
            return;
        }
        if !self.source_control.amend {
            let Some(snapshot) = self.source_control.snapshot.clone() else {
                return;
            };
            if !snapshot.files.iter().any(FileStatus::staged) {
                let paths: BTreeSet<_> = snapshot
                    .files
                    .iter()
                    .filter(|file| {
                        file.working()
                            && matches_filter(
                                &file.path.to_string_lossy(),
                                &self.source_control.filter,
                            )
                    })
                    .flat_map(|file| staging_paths(file, &DiffKind::Working))
                    .collect();
                if paths.is_empty() {
                    self.source_control.error =
                        Some("No changed files match the current filter.".into());
                    return;
                }
                self.source_control.stage_request = Some(StageRequest {
                    paths: paths.into_iter().collect(),
                    message: self.source_control.draft.clone(),
                    after,
                });
                self.source_control.request(ctx, None);
                return;
            }
        }
        let op = Operation::Commit {
            message: self.source_control.draft.clone(),
            amend: self.source_control.amend,
        };
        if self.source_control.amend {
            self.git_confirm("Amend last commit", "Replace HEAD with the staged changes and this message. This rewrites its commit ID.".into(), op);
        } else {
            self.git_action_then(ctx, op, after);
        }
    }
    pub(super) fn git_commit_box(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        snapshot: &Snapshot,
    ) {
        egui::Frame::new()
            .inner_margin(egui::Margin {
                left: 4,
                right: 4,
                top: 2,
                bottom: 0,
            })
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                self.git_commit_controls(ui, ctx, snapshot);
            });
    }

    fn git_commit_controls(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, snapshot: &Snapshot) {
        use hedit::icons::Icon;

        self.git_recall_commit_message(ctx);
        let message = if self.source_control.amend && snapshot.operation.is_none() {
            "Message for amended commit"
        } else {
            "Message"
        };
        let editor_visible = self.git_commit_editor_visible();
        ui.add_enabled_ui(!editor_visible, |ui| {
            let state = &mut self.source_control;
            state.commit_input.sidebar_field.show(
                ui,
                &mut state.draft,
                egui::Id::unique("git-commit-message"),
                egui::TextStyle::Body,
                |edit| {
                    edit.hint_text(message)
                        .desired_rows(1)
                        .min_size(egui::vec2(0.0, 26.0))
                        .desired_width(f32::INFINITY)
                },
            )
        })
        .inner
        .on_hover_text(format!(
            "{} to commit",
            self.shortcut_text(Command::GitCommit)
        ));
        self.source_control.ux.commit_field_pass = Some(ctx.cumulative_pass_nr());
        if self.source_control.ux.commit_after_input.take() == Some(ctx.cumulative_pass_nr()) {
            self.git_submit_current_message(ctx);
        }

        let ready = !self.source_control.pending
            && !self.jobs.is_running()
            && !self.closing
            && self.source_control.prompt.is_none();
        let has_changes = snapshot
            .files
            .iter()
            .any(|file| file.staged() || file.working() || file.conflict);
        let remote =
            !snapshot.remotes.is_empty() && !snapshot.unborn && snapshot.branch != "(detached)";
        ui.add_space(4.0);
        if !has_changes
            && !self.source_control.amend
            && self.source_control.draft.trim().is_empty()
            && snapshot.operation.is_none()
            && remote
            && (snapshot.upstream.is_empty()
                || snapshot.upstream_missing
                || snapshot.ahead > 0
                || snapshot.behind > 0)
        {
            self.git_remote_action(ui, ctx, snapshot, !ready, true);
            ui.add_space(4.0);
            return;
        }

        let height = primary_height(ui);
        let dropdown_width = hedit::ui_style::Metrics::for_ui(ui).control;
        let label = if snapshot.operation.is_some() {
            "Continue"
        } else if self.source_control.amend {
            "Commit (Amend)"
        } else {
            "Commit"
        };
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 1.0;
            let width =
                (ui.available_width() - dropdown_width - ui.spacing().item_spacing.x).max(0.0);
            let can_continue =
                snapshot.operation.is_some() && !snapshot.files.iter().any(|file| file.conflict);
            let enabled = ready && (self.source_control.can_commit() || can_continue);
            let commit = primary_action(ui, enabled, |ui, text| {
                egui::Button::image_and_text(
                    scm_icon(ui, Icon::Check, text),
                    RichText::new(label).strong().color(text),
                )
                .small()
                .frame(true)
                .min_size(egui::vec2(width, height))
            });
            if commit
                .on_disabled_hover_text(
                    self.source_control
                        .commit_blocker()
                        .unwrap_or("Wait for Git"),
                )
                .clicked()
            {
                if let Some(operation) = snapshot
                    .operation
                    .as_ref()
                    .filter(|_| !snapshot.merging() || self.source_control.draft.trim().is_empty())
                {
                    self.git_action(ctx, Operation::Continue(operation.clone()));
                } else {
                    self.git_submit_current_message(ctx);
                }
            }
            let choices = ui
                .scope(|ui| {
                    ui.spacing_mut().button_padding.x = 4.0;
                    primary_action(ui, ready, |ui, foreground| {
                        egui::Button::image(scm_icon(ui, Icon::ChevronDown, foreground))
                            .small()
                            .frame(true)
                            .min_size(egui::vec2(dropdown_width, height))
                    })
                })
                .inner;
            choices.widget_info(|| {
                egui::WidgetInfo::labeled(egui::Role::Button, choices.enabled(), "Commit Actions")
            });
            let choices = choices.on_hover_text("Commit Actions");
            egui::Popup::menu(&choices).style(menu_style).show(|ui| {
                if let Some(operation) = &snapshot.operation {
                    if ui.button("Abort Operation…").clicked() {
                        self.git_confirm(
                            "Abort Git Operation",
                            "Restore the state Git recorded before the operation?".into(),
                            Operation::Abort(operation.clone()),
                        );
                        ui.close();
                    }
                    return;
                }
                if ui
                    .selectable_label(!self.source_control.amend, "Commit")
                    .clicked()
                {
                    self.source_control.amend = false;
                    self.git_submit_current_message(ctx);
                    ui.close();
                }
                if ui
                    .add_enabled(
                        !snapshot.unborn,
                        egui::Button::new("Commit (Amend)").selected(self.source_control.amend),
                    )
                    .clicked()
                {
                    self.source_control.amend = true;
                    self.git_submit_current_message(ctx);
                    ui.close();
                }
                let can_push = snapshot.can_push();
                let has_message = !self.source_control.draft.trim().is_empty();
                for (label, after) in [
                    ("Commit & Push", Operation::Push),
                    ("Commit & Sync", Operation::Sync),
                ] {
                    if ui
                        .add_enabled(
                            can_push
                                && has_message
                                && has_changes
                                && (!matches!(after, Operation::Sync)
                                    || (!snapshot.upstream.is_empty()
                                        && !snapshot.upstream_missing
                                        && snapshot.behind == 0)),
                            egui::Button::new(label),
                        )
                        .clicked()
                    {
                        self.source_control.amend = false;
                        self.git_submit_message(ctx, Some(after));
                        ui.close();
                    }
                }
            });
        });
        ui.add_space(4.0);
        let unsaved = self.git_unsaved(None);
        if !unsaved.is_empty() {
            ui.label(
                RichText::new(format!("{} unsaved · Git uses saved files", unsaved.len()))
                    .small()
                    .color(self.theme.warning.color()),
            );
        }
    }
    pub(in crate::app) fn git_review_shortcuts(&mut self, ctx: &egui::Context) -> bool {
        let sidebar = self.git_sidebar_visible();
        if (!self.source_control.open && !sidebar)
            || self.jobs.is_running()
            || self.closing
            || self.transient_overlay_open()
            || egui::Popup::is_any_open(ctx)
        {
            return false;
        }
        let commit_focused = sidebar
            && ctx.memory(|memory| memory.has_focus(egui::Id::unique("git-commit-message")));
        if self.git_commit_context()
            && (self.source_control.open || commit_focused)
            && tab_switch::take_exact(ctx, Modifiers::COMMAND, Key::Enter)
        {
            if !self.overridden(Command::GitCommit) {
                self.git_submit_commit(ctx);
            }
            return true;
        }
        if !self.source_control.open {
            return false;
        }
        for (modifiers, key, command) in [
            (Modifiers::ALT, Key::ArrowDown, Command::GitNextFile),
            (Modifiers::ALT, Key::ArrowUp, Command::GitPreviousFile),
        ] {
            if tab_switch::take_exact(ctx, modifiers, key) {
                if !self.overridden(command) {
                    self.execute(ctx, command);
                }
                return true;
            }
        }
        false
    }
    pub(super) fn git_review_navigation(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let queue = self.source_control.review_queue();
        let index = self
            .source_control
            .selection
            .as_ref()
            .and_then(|s| queue.iter().position(|v| v == s));
        if self.source_control.ux.return_view.is_none() && index.is_none() {
            return;
        }
        let ready = !self.jobs.is_running()
            && !self.closing
            && self.source_control.ux.activity.is_none()
            && self.source_control.prompt.is_none();
        let mut controls = |ui: &mut egui::Ui| {
            if let Some(view) = self.source_control.ux.return_view {
                if controls::compact_button_enabled(
                    ui,
                    format!("Back to {}", inspect::view_name(view)),
                    ready,
                )
                .clicked()
                {
                    self.source_control.visit(ctx, view, false);
                }
            }
            if let Some(index) = index {
                ui.label(
                    RichText::new(format!("File {} of {}", index + 1, queue.len()))
                        .size(11.0)
                        .color(self.theme.muted.color()),
                );
                if queue.len() > 1 {
                    if controls::compact_button_enabled(ui, "Previous", ready && index > 0)
                        .on_hover_text(format!(
                            "Previous file · {}",
                            self.shortcut_text(Command::GitPreviousFile)
                        ))
                        .clicked()
                    {
                        self.execute(ctx, Command::GitPreviousFile);
                    }
                    if controls::compact_button_enabled(
                        ui,
                        "Next",
                        ready && index + 1 < queue.len(),
                    )
                    .on_hover_text(format!(
                        "Next file · {}",
                        self.shortcut_text(Command::GitNextFile)
                    ))
                    .clicked()
                    {
                        self.execute(ctx, Command::GitNextFile);
                    }
                }
            }
        };
        if ui.layout().is_horizontal() {
            controls(ui);
        } else {
            ui.horizontal_wrapped(controls);
        }
    }
    pub(super) fn git_review_feedback(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let operation = self
            .source_control
            .snapshot
            .as_ref()
            .and_then(|s| s.operation.clone());
        if let Some(operation) = operation {
            let conflicts = self
                .source_control
                .snapshot
                .as_ref()
                .is_some_and(|s| s.files.iter().any(|f| f.conflict));
            egui::Frame::new()
                .fill(self.theme.warning.color().gamma_multiply(0.08))
                .inner_margin(8.0)
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.strong(&operation);
                        if self.source_control.view != View::Changes
                            && controls::compact_button(ui, "Resolve in Changes").clicked()
                        {
                            self.source_control.visit(ctx, View::Changes, false);
                        }
                        if !(self.git_sidebar_visible()
                            && self.source_control.view == View::Changes)
                            && controls::compact_button_enabled(
                                ui,
                                "Continue",
                                !conflicts && !self.source_control.pending,
                            )
                            .clicked()
                        {
                            self.git_action(ctx, Operation::Continue(operation.clone()));
                        }
                        if !(self.git_sidebar_visible()
                            && self.source_control.view == View::Changes)
                            && controls::compact_button_enabled(
                                ui,
                                "Abort…",
                                !self.source_control.pending,
                            )
                            .clicked()
                        {
                            self.git_confirm(
                                "Abort Git operation",
                                "Restore the state Git recorded when this operation began?".into(),
                                Operation::Abort(operation),
                            );
                        }
                    });
                    if conflicts {
                        ui.label("Resolve conflicts, save, and stage each resolved file.");
                    }
                });
        }
    }
    pub(super) fn git_empty_review(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.vertical_centered(|ui| {
            ui.add_space((ui.available_height() * 0.25).max(16.0));
            if self.source_control.snapshot.is_none() {
                let title = if self.source_control.pending {
                    "Reading repository…"
                } else {
                    "Open a Git repository to get started"
                };
                ui.add(egui::Label::new(RichText::new(title).size(17.0)).wrap());
                if !self.source_control.pending
                    && controls::secondary_button(ui, "Open repository…", true).clicked()
                {
                    self.browse_git_repository(ctx);
                }
                return;
            }
            let queue = self.source_control.review_queue();
            let title = match self.source_control.view {
                View::Changes if queue.len() == 1 => "1 change ready to review".into(),
                View::Changes if !queue.is_empty() => {
                    format!("{} changes ready to review", queue.len())
                }
                View::Changes
                    if self
                        .source_control
                        .snapshot
                        .as_ref()
                        .is_some_and(|s| !s.files.is_empty()) =>
                {
                    "No files match this filter".into()
                }
                View::Changes => "Working tree clean".into(),
                View::History if self.source_control.commit.is_some() => {
                    "Select a file from this commit".into()
                }
                View::History => "Select a commit to inspect its changes".into(),
                View::Compare => "Compare branches, tags, or commits".into(),
                View::Branches => "Choose a branch or remote in the sidebar".into(),
                View::Tags => "Choose a tag to inspect its commit".into(),
                View::Recovery => "Choose a reflog entry to review".into(),
                View::Stashes
                    if self
                        .source_control
                        .snapshot
                        .as_ref()
                        .is_some_and(|snapshot| snapshot.stashes.is_empty()) =>
                {
                    "No stashed changes".into()
                }
                View::Stashes => "Choose a stash to preview, apply, or pop".into(),
                View::StashPreview => "Select a stashed file to review its changes".into(),
                View::Reconcile => "Select an incoming or outgoing commit to inspect it".into(),
                View::Blame => "See who changed each line".into(),
            };
            ui.add(egui::Label::new(RichText::new(title).size(17.0)).wrap());
            ui.add_space(8.0);
            if let Some(first) = queue.first() {
                if primary_button(ui, "Review changes", !self.source_control.pending).clicked() {
                    self.source_control.select(ctx, first.clone());
                }
            } else {
                match self.source_control.view {
                    View::Changes if !self.source_control.filter.is_empty() => {
                        if controls::secondary_button(ui, "Clear filter", true).clicked() {
                            self.source_control.filter.clear();
                        }
                    }
                    View::Changes => {
                        if controls::secondary_button(ui, "View history", true).clicked() {
                            self.source_control.visit(ctx, View::History, false);
                        }
                    }
                    View::Branches => {
                        if controls::secondary_button(
                            ui,
                            "New branch…",
                            !self.source_control.pending,
                        )
                        .clicked()
                        {
                            self.source_control.prompt = Some(Prompt::Branch(String::new()));
                        }
                    }
                    View::Compare => {
                        ui.label("Choose Base and Head in the sidebar, then Compare.");
                    }
                    _ => {}
                }
            }
        });
    }
}
