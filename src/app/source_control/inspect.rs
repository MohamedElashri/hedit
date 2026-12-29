//! Less frequent Git tools share one background query path and existing review UI.
use super::*;
use git::{BlameLine, Comparison, HistoryScope, ReflogEntry, Tag};

pub(super) fn view_name(view: View) -> &'static str {
    match view {
        View::Changes => "Changes",
        View::History => "History",
        View::Branches => "Branches",
        View::Stashes => "Stashes",
        View::StashPreview => "Stash Preview",
        View::Reconcile => "Reconcile Branch",
        View::Compare => "Compare",
        View::Tags => "Tags",
        View::Recovery => "Recovery",
        View::Blame => "Line history",
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Query {
    History(HistoryScope, usize),
    Compare {
        base: String,
        head: String,
        merge_base: bool,
    },
    Reconcile {
        upstream: String,
        limit: usize,
    },
    Stash(String),
    Tags,
    Recovery(usize),
    Blame {
        path: PathBuf,
        reference: String,
    },
}
pub(super) enum Data {
    History(Vec<git::Commit>),
    Compare(Comparison),
    Reconcile(git::Reconciliation),
    Stash(git::StashPreview),
    Tags(Vec<Tag>),
    Recovery(Vec<ReflogEntry>),
    Blame(Vec<BlameLine>),
}
impl Query {
    pub(super) fn reconciliation(snapshot: &Snapshot, limit: usize) -> Option<Self> {
        (!snapshot.upstream.is_empty() && !snapshot.upstream_missing).then(|| Self::Reconcile {
            upstream: snapshot.upstream_reference().into(),
            limit,
        })
    }

    pub(super) fn run(&self, git: &Git, root: &Path) -> Result<Data, String> {
        match self {
            Self::History(scope, limit) => {
                git.scoped_history(root, *limit, scope).map(Data::History)
            }
            Self::Compare {
                base,
                head,
                merge_base,
            } => git
                .compare(root, base, head, *merge_base)
                .map(Data::Compare),
            Self::Reconcile { upstream, limit } => {
                git.reconcile(root, upstream, *limit).map(Data::Reconcile)
            }
            Self::Stash(oid) => git.stash_preview(root, oid).map(Data::Stash),
            Self::Tags => git.tags(root).map(Data::Tags),
            Self::Recovery(limit) => git.reflog(root, *limit).map(Data::Recovery),
            Self::Blame { path, reference } => git.blame(root, reference, path).map(Data::Blame),
        }
    }
}
pub(super) struct State {
    scope: HistoryScope,
    history_reference: String,
    history_path: String,
    compare_base: String,
    compare_head: String,
    merge_base: bool,
    comparison: Option<Query>,
    stash: Option<git::Stash>,
    blame_path: String,
    blame_reference: String,
    blame: Option<Query>,
    blame_rows: BlameRows,
    pub loaded: Option<Query>,
    pub data: Option<Arc<Data>>,
}
#[derive(Default)]
struct BlameRows {
    source: std::sync::Weak<Data>,
    filter: String,
    rows: Arc<Vec<usize>>,
    width: usize,
}
impl Default for State {
    fn default() -> Self {
        Self {
            scope: HistoryScope::default(),
            history_reference: String::new(),
            history_path: String::new(),
            compare_base: "HEAD".into(),
            compare_head: "HEAD".into(),
            merge_base: true,
            comparison: None,
            stash: None,
            blame_path: String::new(),
            blame_reference: "HEAD".into(),
            blame: None,
            blame_rows: BlameRows::default(),
            loaded: None,
            data: None,
        }
    }
}
#[derive(Clone)]
pub(in crate::app) enum NamedAction {
    Branch(String),
    Tag(String),
    Rename(String),
    Track(String),
}
impl NamedAction {
    pub fn title(&self) -> &'static str {
        match self {
            Self::Branch(_) => "Create branch at commit",
            Self::Tag(_) => "Create annotated tag",
            Self::Rename(_) => "Rename branch",
            Self::Track(_) => "Create tracking branch",
        }
    }
    pub fn description(&self) -> &'static str {
        match self {
            Self::Branch(_) => {
                "Keep this commit on a new branch. Your current checkout stays in place."
            }
            Self::Tag(_) => {
                "Give this commit a name and a release message. The tag is created locally."
            }
            Self::Rename(_) => {
                "Choose a new local branch name. Tracking configuration follows the branch."
            }
            Self::Track(_) => "Choose a local branch name to track this remote branch.",
        }
    }
    pub fn button(&self) -> &'static str {
        match self {
            Self::Branch(_) => "Create branch",
            Self::Tag(_) => "Create tag",
            Self::Rename(_) => "Rename",
            Self::Track(_) => "Create branch",
        }
    }
    pub fn operation(&self, name: &str, message: &str) -> Operation {
        match self {
            Self::Branch(oid) => Operation::CreateBranchAt {
                name: name.into(),
                oid: oid.clone(),
            },
            Self::Tag(oid) => Operation::CreateTag {
                name: name.into(),
                oid: oid.clone(),
                message: message.into(),
            },
            Self::Track(remote) => Operation::TrackBranch {
                local: name.into(),
                remote: remote.clone(),
            },
            Self::Rename(old) => Operation::RenameBranch {
                old: old.clone(),
                new: name.into(),
            },
        }
    }
}
impl SourceControl {
    pub(super) fn prepare_inspection_view(&mut self) {
        if self.view == View::Compare && self.inspection.comparison.is_none() {
            let Some(snapshot) = &self.snapshot else {
                return;
            };
            if snapshot.unborn {
                return;
            }
            let base = if !snapshot.upstream.is_empty() {
                snapshot.upstream.clone()
            } else if let Some(branch) = snapshot
                .branches
                .iter()
                .find(|b| !b.current && matches!(b.name.as_str(), "main" | "master"))
            {
                branch.reference.clone()
            } else {
                snapshot
                    .commits
                    .iter()
                    .find(|c| c.oid == snapshot.oid)
                    .and_then(|c| c.parents.first())
                    .cloned()
                    .unwrap_or_else(|| "HEAD".into())
            };
            self.inspection.compare_base = base.clone();
            self.inspection.compare_head = "HEAD".into();
            self.inspection.comparison = Some(Query::Compare {
                base,
                head: "HEAD".into(),
                merge_base: self.inspection.merge_base,
            });
        }
    }
    pub(super) fn inspection_query(&self) -> Option<Query> {
        match self.view {
            View::History if self.inspection.scope != HistoryScope::default() => {
                Some(Query::History(self.inspection.scope.clone(), self.limit))
            }
            View::Compare => self.inspection.comparison.clone(),
            View::StashPreview => self
                .inspection
                .stash
                .as_ref()
                .map(|stash| Query::Stash(stash.oid.clone())),
            View::Reconcile => self
                .snapshot
                .as_ref()
                .and_then(|snapshot| Query::reconciliation(snapshot, self.limit)),
            View::Tags => Some(Query::Tags),
            View::Recovery => Some(Query::Recovery(self.limit)),
            View::Blame => self.inspection.blame.clone(),
            _ => None,
        }
    }
    pub(super) fn inspection_data(&self) -> Option<Arc<Data>> {
        (self.inspection.loaded == self.inspection_query())
            .then(|| self.inspection.data.clone())
            .flatten()
    }
    pub(super) fn clear_review(&mut self) {
        self.selection = None;
        self.diff = None;
        self.commit = None;
        self.files.clear();
        self.body.clear();
        self.clear_line_selection();
    }
}
impl HeditApp {
    pub(super) fn git_open_reconciliation(&mut self, ctx: &egui::Context) {
        self.source_control.visit(ctx, View::Reconcile, true);
    }

    pub(super) fn git_preview_stash(&mut self, ctx: &egui::Context, stash: git::Stash) {
        let state = &mut self.source_control;
        state.navigate(View::StashPreview, true);
        state.clear_review();
        state.inspection.stash = Some(stash);
        state.error = None;
        state.request(ctx, None);
    }

    pub(super) fn git_name_at(&mut self, action: NamedAction) {
        self.source_control.prompt = Some(Prompt::Named {
            action,
            name: String::new(),
            message: String::new(),
        });
    }
    pub(super) fn git_start_comparison(&mut self, ctx: &egui::Context, base: String, head: String) {
        if self.source_control.pending && self.source_control.ux.activity.is_some() {
            return;
        }
        let state = &mut self.source_control;
        state.navigate(View::Compare, true);
        state.clear_review();
        state.filter.clear();
        state.view = View::Compare;
        state.inspection.compare_base = base.clone();
        state.inspection.compare_head = head.clone();
        state.inspection.comparison = Some(Query::Compare {
            base,
            head,
            merge_base: state.inspection.merge_base,
        });
        state.error = None;
        state.request(ctx, None);
    }
    pub(super) fn git_branch_history(&mut self, ctx: &egui::Context, reference: String) {
        if self.source_control.pending && self.source_control.ux.activity.is_some() {
            return;
        }
        let state = &mut self.source_control;
        state.navigate(View::History, true);
        state.clear_review();
        state.view = View::History;
        state.filter.clear();
        state.inspection.history_reference = reference.clone();
        state.inspection.scope.reference = Some(reference);
        state.request(ctx, None);
    }
    pub(super) fn git_file_history(&mut self, ctx: &egui::Context, path: PathBuf) {
        if self.source_control.pending && self.source_control.ux.activity.is_some() {
            return;
        }
        let state = &mut self.source_control;
        state.navigate(View::History, true);
        state.clear_review();
        state.view = View::History;
        state.filter.clear();
        state.inspection.history_path = path.to_string_lossy().into_owned();
        if state.inspection.scope.reference.is_none() {
            state.inspection.history_reference = "HEAD".into();
            state.inspection.scope.reference = Some("HEAD".into());
        }
        state.inspection.scope.path = Some(path);
        state.request(ctx, None);
    }
    pub(super) fn git_line_history(&mut self, ctx: &egui::Context, path: PathBuf) {
        if self.source_control.pending && self.source_control.ux.activity.is_some() {
            return;
        }
        let state = &mut self.source_control;
        state.show_review();
        state.navigate(View::Blame, true);
        state.clear_review();
        state.view = View::Blame;
        state.inspection.blame_path = path.to_string_lossy().into_owned();
        state.inspection.blame_reference = "HEAD".into();
        state.inspection.blame = Some(Query::Blame {
            path,
            reference: "HEAD".into(),
        });
        state.request(ctx, None);
    }
    pub(super) fn git_inspect_commit(&mut self, ctx: &egui::Context, oid: String) {
        if self.source_control.pending && self.source_control.ux.activity.is_some() {
            return;
        }
        let state = &mut self.source_control;
        state.show_review();
        state.navigate(View::History, true);
        state.clear_review();
        state.view = View::History;
        state.filter.clear();
        state.inspection.scope = HistoryScope {
            reference: Some(oid.clone()),
            path: None,
        };
        state.inspection.history_reference = oid.clone();
        state.inspection.history_path.clear();
        state.commit = Some(oid);
        state.request(ctx, None);
    }
    fn git_active_relative_path(&self) -> Option<PathBuf> {
        let root = self.source_control.root.as_ref()?;
        let path = Path::new(
            self.workspace
                .open
                .get(self.workspace.active)?
                .page
                .info
                .path
                .as_ref()?,
        );
        hedit::remote::relative_path(root, path)
    }
    pub(super) fn git_inspection_controls(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        snapshot: &Snapshot,
    ) {
        let pending = self.source_control.pending || self.jobs.is_running() || self.closing;
        let active_path = self.git_active_relative_path();
        ui.add_enabled_ui(!pending, |ui| match self.source_control.view {
            View::History => {
                egui::CollapsingHeader::new("History scope")
                    .id_salt("git-history-scope")
                    .show(ui, |ui| {
                        let state = &mut self.source_control.inspection;
                        ui.label("Branch or revision");
                        bidi_view::field(ui, &mut state.history_reference, |edit| {
                            edit.hint_text("All branches").desired_width(f32::INFINITY)
                        });
                        ui.label("Repository-relative file or folder");
                        bidi_view::field(ui, &mut state.history_path, |edit| {
                            edit.hint_text("All files").desired_width(f32::INFINITY)
                        });
                        let (apply, reset, active) = ui
                            .horizontal_wrapped(|ui| {
                                let apply = controls::primary_button(
                                    ui,
                                    &self.theme,
                                    "Apply scope",
                                    true,
                                )
                                .clicked();
                                let reset =
                                    controls::secondary_button(ui, "All history", true).clicked();
                                let active = controls::secondary_button(
                                    ui,
                                    "Active file",
                                    active_path.is_some(),
                                )
                                .clicked();
                                (apply, reset, active)
                            })
                            .inner;
                        if apply {
                            let reference = state.history_reference.trim();
                            state.scope = HistoryScope {
                                reference: (!reference.is_empty()).then(|| reference.to_owned()),
                                path: (!state.history_path.is_empty())
                                    .then(|| PathBuf::from(&state.history_path)),
                            };
                        }
                        if reset {
                            state.scope = HistoryScope::default();
                            state.history_reference.clear();
                            state.history_path.clear();
                        }
                        if apply || reset {
                            self.source_control.clear_review();
                            self.source_control.error = None;
                            self.source_control.request(ctx, None);
                        }
                        if let Some(path) = active_path.filter(|_| active) {
                            self.git_file_history(ctx, path);
                        }
                    });
                let scope = &self.source_control.inspection.scope;
                if scope != &HistoryScope::default() {
                    let description = format!(
                        "{} · {}",
                        scope.reference.as_deref().unwrap_or("All branches"),
                        scope.path
                            .as_ref()
                            .map_or_else(|| "All files".into(), |path| path.display().to_string())
                    );
                    ui.add(
                        egui::Label::new(
                            RichText::new(&description).small().color(self.theme.accent.color()),
                        )
                        .truncate(),
                    )
                    .on_hover_text(&description);
                }
            }
            View::Compare => {
                let state = &mut self.source_control.inspection;
                let entered_base = revision_input(ui, "Base", &mut state.compare_base, snapshot);
                let entered_head = revision_input(ui, "Head", &mut state.compare_head, snapshot);
                ui.checkbox(&mut state.merge_base, "Changes since common ancestor")
                    .on_hover_text("Show what Head introduced since the branches diverged. Turn off to compare their current contents directly.");
                let ready =
                    !state.compare_base.trim().is_empty() && !state.compare_head.trim().is_empty();
                let (apply, swapped) = ui
                    .horizontal_wrapped(|ui| {
                        let apply = controls::primary_button(ui, &self.theme, "Compare", ready)
                            .clicked();
                        let swapped = controls::secondary_button(ui, "Swap", true).clicked();
                        (apply || entered_base || entered_head, swapped)
                    })
                    .inner;
                if swapped {
                    std::mem::swap(&mut state.compare_base, &mut state.compare_head);
                }
                let base = state.compare_base.trim();
                let head = state.compare_head.trim();
                let changed = state.comparison.as_ref()
                    != Some(&Query::Compare {
                        base: base.into(),
                        head: head.into(),
                        merge_base: state.merge_base,
                    });
                if changed && !apply && !swapped {
                    ui.add(
                        egui::Label::new(
                            RichText::new("Inputs changed · Compare to update")
                                .small()
                                .color(self.theme.warning.color()),
                        )
                        .wrap(),
                    );
                }
                if (apply || swapped) && ready {
                    let (base, head) = (base.to_owned(), head.to_owned());
                    self.git_start_comparison(ctx, base, head);
                }
            }
            View::Blame => {
                let state = &mut self.source_control.inspection;
                ui.label("Repository-relative file");
                bidi_view::field(ui, &mut state.blame_path, |edit| {
                    edit.hint_text("src/main.rs").desired_width(f32::INFINITY)
                });
                revision_input(ui, "Revision", &mut state.blame_reference, snapshot);
                let (apply, active) = ui
                    .horizontal_wrapped(|ui| {
                        let apply = controls::primary_button(ui, &self.theme, "Show line history",
                            !state.blame_path.is_empty()
                                && !state.blame_reference.trim().is_empty(),
                        )
                        .clicked();
                        let active =
                            controls::secondary_button(ui, "Active file", active_path.is_some())
                                .clicked();
                        (apply, active)
                    })
                    .inner;
                if apply {
                    state.blame = Some(Query::Blame {
                        path: PathBuf::from(&state.blame_path),
                        reference: state.blame_reference.trim().into(),
                    });
                    self.source_control.clear_review();
                    self.source_control.error = None;
                    self.source_control.request(ctx, None);
                }
                if let Some(path) = active_path.filter(|_| active) {
                    self.git_line_history(ctx, path);
                }
                ui.add(
                    egui::Label::new("Saved commits only. Select a commit ID to inspect the change.")
                        .wrap(),
                );
            }
            _ => (),
        });
    }
    pub(super) fn git_inspection_sidebar(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        snapshot: &Snapshot,
    ) {
        if self.source_control.view == View::Tags
            && !snapshot.unborn
            && controls::secondary_button(ui, "Tag HEAD…", true).clicked()
        {
            self.git_name_at(NamedAction::Tag(snapshot.oid.clone()));
        }
        if self.source_control.view == View::Recovery {
            ui.add(egui::Label::new("The reflog records local branch movements. Recover a commit by giving it a new branch.").wrap());
            if controls::destructive_button(
                ui,
                &self.theme,
                "Undo last commit…",
                snapshot.can_undo && snapshot.operation.is_none(),
            )
            .clicked()
            {
                self.git_confirm(
                    "Undo last commit",
                    "Move this branch back one commit and keep its changes staged. Working files and unsaved editor text stay in place. This rewrites history; use Revert for shared commits.".into(),
                    Operation::UndoCommit {
                        expected: snapshot.oid.clone(),
                        branch: snapshot.branch.clone(),
                    },
                );
            }
            ui.separator();
        }
        if self.source_control.view == View::Reconcile {
            if controls::secondary_button(ui, "Fetch remotes", !snapshot.remotes.is_empty())
                .clicked()
            {
                self.git_action(ctx, Operation::Fetch);
            }
            if snapshot.upstream_missing || snapshot.upstream.is_empty() {
                ui.add(
                    egui::Label::new(
                        "The upstream is unavailable. Fetch or choose a tracking branch.",
                    )
                    .wrap(),
                );
                return;
            }
            let tracking = format!("{} ↔ {}", snapshot.branch, snapshot.upstream);
            ui.add(egui::Label::new(RichText::new(&tracking).strong()).truncate())
                .on_hover_text(&tracking);
            ui.add(egui::Label::new("Counts use the last fetched references.").wrap());
            if !snapshot.push_remote.is_empty() {
                let destination = format!("Push destination · {}", snapshot.push_destination());
                ui.add(egui::Label::new(&destination).truncate())
                    .on_hover_text(&destination);
            }
        }
        if self.source_control.view == View::StashPreview {
            if controls::compact_button(ui, "‹ Stashes").clicked() {
                self.source_control.visit(ctx, View::Stashes, false);
                return;
            }
            if let Some(stash) = self
                .source_control
                .inspection
                .stash
                .as_ref()
                .filter(|selected| {
                    snapshot.stashes.iter().any(|entry| {
                        entry.name == selected.name
                            && entry.oid == selected.oid
                            && entry.subject == selected.subject
                    })
                })
                .cloned()
            {
                ui.add(egui::Label::new(RichText::new(&stash.subject).strong()).wrap());
                ui.horizontal_wrapped(|ui| {
                    if controls::secondary_button(ui, "Apply stash", snapshot.operation.is_none())
                        .clicked()
                    {
                        self.git_action(ctx, Operation::ApplyStash(stash.oid.clone()));
                    }
                    if controls::destructive_button(ui, &self.theme, "Drop stash…", true).clicked()
                    {
                        self.git_confirm(
                            "Drop stash",
                            format!("Permanently drop {}: {}?", stash.name, stash.subject),
                            Operation::DropStash {
                                name: stash.name.clone(),
                                oid: stash.oid.clone(),
                                subject: stash.subject.clone(),
                            },
                        );
                    }
                });
            } else {
                ui.label("The stash list changed. Open the preview again from Stashes.");
            }
        }
        let Some(data) = self.source_control.inspection_data() else {
            return;
        };
        let filter = self.source_control.filter.clone();
        match &*data {
            Data::Compare(comparison) => {
                ui.label(format!(
                    "{} ahead · {} behind",
                    comparison.ahead, comparison.behind
                ));
                ui.label(
                    RichText::new(format!("{} changed files", comparison.files.len())).strong(),
                );
                ui.label(
                    RichText::new(format!(
                        "{} → {}",
                        &comparison.base[..8],
                        &comparison.head[..8]
                    ))
                    .small(),
                )
                .on_hover_text(
                    "Review is pinned to these commit IDs. Refresh updates moving branches.",
                );
                self.git_tree_controls(ui);
                self.git_file_tree(
                    ui,
                    ctx,
                    "comparison-files",
                    &comparison.files,
                    DiffKind::Compare {
                        base: comparison.base.clone(),
                        head: comparison.head.clone(),
                    },
                );
                if comparison.files.is_empty() {
                    ui.label("No differences in this comparison.");
                }
            }
            Data::Reconcile(result) => {
                let upstream = snapshot.upstream_reference().to_owned();
                let ready = snapshot.operation.is_none()
                    && snapshot.oid == result.head
                    && snapshot.behind > 0;
                ui.horizontal_wrapped(|ui| {
                    if controls::secondary_button(ui, "Compare files", true).clicked() {
                        self.git_start_comparison(ctx, upstream.clone(), "HEAD".into());
                    }
                    for (label, rebase) in
                        [("Rebase onto upstream…", true), ("Merge upstream…", false)]
                    {
                        if controls::secondary_button(ui, label, ready).clicked() {
                            let detail = if rebase {
                                format!(
                                    "Replay {} onto {}? This rewrites local commit IDs.",
                                    snapshot.branch, snapshot.upstream
                                )
                            } else {
                                format!("Merge {} into {}?", snapshot.upstream, snapshot.branch)
                            };
                            self.git_confirm(
                                label.trim_end_matches('…'),
                                detail,
                                Operation::Reconcile {
                                    branch: snapshot.branch.clone(),
                                    upstream: upstream.clone(),
                                    head: result.head.clone(),
                                    target: result.target.clone(),
                                    rebase,
                                },
                            );
                        }
                    }
                });
                for (title, count, commits) in [
                    ("Incoming commits", snapshot.behind, &result.incoming),
                    ("Outgoing commits", snapshot.ahead, &result.outgoing),
                ] {
                    ui.separator();
                    ui.strong(format!("{title} ({count})"));
                    let visible: Vec<_> = commits
                        .iter()
                        .filter(|commit| {
                            matches_filter(&commit.subject, &filter)
                                || matches_filter(&commit.oid, &filter)
                        })
                        .collect();
                    let row_height = ui.spacing().interact_size.y;
                    egui::ScrollArea::vertical()
                        .id_salt(title)
                        .max_height(240.0)
                        .show_rows(ui, row_height, visible.len(), |ui, rows| {
                            for index in rows {
                                let commit = visible[index];
                                ui.horizontal(|ui| {
                                    if controls::compact_button(ui, &commit.oid[..8])
                                        .on_hover_text("Inspect commit")
                                        .clicked()
                                    {
                                        self.git_inspect_commit(ctx, commit.oid.clone());
                                    }
                                    if commit.equivalent {
                                        ui.weak("≈")
                                            .on_hover_text("Equivalent patch on the other branch");
                                    }
                                    ui.add(egui::Label::new(&commit.subject).truncate())
                                        .on_hover_text(&commit.subject);
                                });
                            }
                        });
                }
                if result.truncated {
                    ui.label(format!(
                        "Showing up to {} commits on each side.",
                        self.source_control.limit
                    ));
                    if self.source_control.limit < 2000
                        && controls::secondary_button(ui, "Load more commits", true).clicked()
                    {
                        self.source_control.limit += 200;
                        self.source_control.request(ctx, None);
                    }
                }
            }
            Data::Stash(preview) => {
                self.git_tree_controls(ui);
                for section in &preview.sections {
                    ui.separator();
                    ui.strong(&section.title);
                    if section.files.is_empty() {
                        ui.weak("No files");
                    } else {
                        self.git_file_tree(
                            ui,
                            ctx,
                            &section.title,
                            &section.files,
                            section.kind.clone(),
                        );
                    }
                }
            }
            Data::Tags(tags) => {
                for tag in tags.iter().filter(|t| matches_filter(&t.name, &filter)) {
                    ui.push_id(&tag.name, |ui| {
                        ui.separator();
                        ui.add(egui::Label::new(RichText::new(&tag.name).strong()).truncate())
                            .on_hover_text(&tag.name);
                        ui.horizontal_wrapped(|ui| {
                            if let Some(oid) = &tag.commit {
                                if controls::secondary_button(ui, "Inspect commit", true).clicked()
                                {
                                    self.git_inspect_commit(ctx, oid.clone());
                                }
                            }
                            let actions = controls::secondary_button(ui, "Tag actions", true);
                            egui::Popup::menu(&actions)
                                .style(ux::menu_style)
                                .show(|ui| {
                                    if let Some(oid) = &tag.commit {
                                        if controls::secondary_button(ui, "Compare with HEAD", true)
                                            .clicked()
                                        {
                                            self.git_start_comparison(
                                                ctx,
                                                oid.clone(),
                                                "HEAD".into(),
                                            );
                                            ui.close();
                                        }
                                        if controls::secondary_button(ui, "Branch here…", true)
                                            .clicked()
                                        {
                                            self.git_name_at(NamedAction::Branch(oid.clone()));
                                            ui.close();
                                        }
                                    }
                                    if controls::secondary_button(ui, "Copy tag name", true)
                                        .clicked()
                                    {
                                        ui.ctx().copy_text(tag.name.clone());
                                        ui.close();
                                    }
                                    ui.separator();
                                    if controls::destructive_button(
                                        ui,
                                        &self.theme,
                                        "Delete local tag…",
                                        true,
                                    )
                                    .clicked()
                                    {
                                        self.git_confirm(
                                            "Delete local tag",
                                            format!(
                                                "Delete {} locally? The remote tag stays in place.",
                                                tag.name
                                            ),
                                            Operation::DeleteTag {
                                                name: tag.name.clone(),
                                                expected: tag.object.clone(),
                                            },
                                        );
                                        ui.close();
                                    }
                                });
                        });
                    });
                }
                if tags.is_empty() {
                    ui.label("No tags yet. Tag HEAD to mark a release.");
                }
            }
            Data::Recovery(entries) => {
                for entry in entries.iter().filter(|e| {
                    matches_filter(&format!("{} {} {}", e.oid, e.selector, e.subject), &filter)
                }) {
                    ui.push_id(&entry.selector, |ui| {
                        ui.add(egui::Label::new(RichText::new(&entry.subject).strong()).wrap());
                        let metadata =
                            format!("{} · {} · {}", &entry.oid[..8], entry.selector, entry.date);
                        ui.add(
                            egui::Label::new(
                                RichText::new(&metadata)
                                    .small()
                                    .color(self.theme.muted.color()),
                            )
                            .truncate(),
                        )
                        .on_hover_text(&metadata);
                        ui.horizontal_wrapped(|ui| {
                            if controls::secondary_button(ui, "Inspect commit", true).clicked() {
                                self.git_inspect_commit(ctx, entry.oid.clone());
                            }
                            if controls::secondary_button(ui, "Recover branch…", true).clicked() {
                                self.git_name_at(NamedAction::Branch(entry.oid.clone()));
                            }
                        });
                        ui.separator();
                    });
                }
                if entries.is_empty() {
                    ui.label("No local reflog entries.");
                }
                if entries.len() >= self.source_control.limit
                    && self.source_control.limit < 2000
                    && controls::secondary_button(ui, "Load more entries", true).clicked()
                {
                    self.source_control.limit += 200;
                    self.source_control.request(ctx, None);
                }
            }
            _ => (),
        }
    }
    pub(super) fn git_blame_canvas(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let Some(Query::Blame { path, reference }) = self.source_control.inspection.blame.clone()
        else {
            ui.label("Choose a file in the sidebar, or use Line history from a changed file’s context menu.");
            return;
        };
        ui.horizontal_wrapped(|ui| {
            ui.strong(path.display().to_string());
            ui.label(reference);
        });
        let Some(data) = self.source_control.inspection_data() else {
            ui.label("Loading line history…");
            return;
        };
        let Data::Blame(lines) = &*data else {
            return;
        };
        if lines.is_empty() {
            ui.label("This file is empty at the selected revision.");
            return;
        }
        let style = self.git_text_style(ui, &path);
        let font = style.font;
        let row_height = font
            .row_height(ui)
            .max(ui.spacing().interact_size.y)
            .max(24.0);
        let id_width = ui
            .painter()
            .layout_no_wrap(
                "00000000".into(),
                egui::TextStyle::Monospace.resolve(ui.style()),
                ui.visuals().text_color(),
            )
            .size()
            .x
            .ceil()
            .max(72.0);
        let language = style.language;
        let filter = self.source_control.filter.to_lowercase();
        let cache = &mut self.source_control.inspection.blame_rows;
        if cache.filter != filter
            || cache
                .source
                .upgrade()
                .is_none_or(|old| !Arc::ptr_eq(&old, &data))
        {
            cache.source = Arc::downgrade(&data);
            cache.filter = filter.clone();
            cache.rows = Arc::new(
                lines
                    .iter()
                    .enumerate()
                    .filter_map(|(index, line)| {
                        (filter.is_empty()
                            || format!(
                                "{} {} {} {}",
                                line.oid, line.author, line.summary, line.text
                            )
                            .to_lowercase()
                            .contains(&filter))
                        .then_some(index)
                    })
                    .collect(),
            );
            cache.width = cache
                .rows
                .iter()
                .map(|i| lines[*i].text.chars().take(64 * 1024).count())
                .max()
                .unwrap_or(0);
        }
        let rows = cache.rows.clone();
        let width = cache.width as f32 * font.size * 0.7 + 320.0;
        egui::ScrollArea::both().id_salt("git-blame").show_rows(
            ui,
            row_height,
            rows.len(),
            |ui, range| {
                ui.set_min_width(ui.available_width().max(width));
                for index in &rows[range] {
                    let line = &lines[*index];
                    ui.horizontal(|ui| {
                        ui.add_enabled_ui(!self.source_control.pending, |ui| {
                            let commit = ui.add_sized(
                                [id_width, row_height],
                                egui::Button::new(RichText::new(&line.oid[..8]).monospace())
                                    .frame(false),
                            );
                            controls::focus_outline(ui, &commit);
                            if commit.on_hover_text(&line.summary).clicked() {
                                self.git_inspect_commit(ctx, line.oid.clone());
                            }
                        });
                        ui.add_sized(
                            [132.0, row_height],
                            egui::Label::new(
                                RichText::new(&line.author)
                                    .small()
                                    .color(self.theme.muted.color()),
                            )
                            .truncate(),
                        )
                        .on_hover_text(format!("{}\n{}", line.author, line.summary));
                        ui.add_sized(
                            [48.0, row_height],
                            egui::Label::new(
                                RichText::new(line.number.to_string())
                                    .font(font.gutter_font())
                                    .color(self.theme.muted.color()),
                            ),
                        );
                        let text: String = line
                            .text
                            .chars()
                            .take(64 * 1024 / style.tab_size.max(4))
                            .collect();
                        let text =
                            hedit::advanced::Projection::new(&text, style.tab_size, &[]).text;
                        ui.add(
                            egui::Label::new(editor_layout::code_job(
                                &text,
                                language,
                                font,
                                f32::INFINITY,
                                &self.theme,
                                None,
                            ))
                            .selectable(true),
                        );
                    });
                }
            },
        );
    }
}
fn revision_input(ui: &mut egui::Ui, label: &str, value: &mut String, snapshot: &Snapshot) -> bool {
    const PICKER_LABEL: &str = "Choose revision";

    ui.label(label);
    let width = ui.available_width();
    let remaining = width - controls::action_width(ui, PICKER_LABEL) - ui.spacing().item_spacing.x;
    let font = egui::TextStyle::Body.resolve(ui.style()).size;
    let inline = remaining >= 8.0 * font;
    ui.horizontal_wrapped(|ui| {
        let field_width = if inline {
            remaining - ui.spacing().button_padding.x
        } else {
            f32::INFINITY
        };
        let input = bidi_view::field(ui, value, |edit| edit.desired_width(field_width));
        let entered = input.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        if !inline {
            ui.end_row();
        }
        let picker = controls::secondary_button(ui, PICKER_LABEL, true);
        picker.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::Role::Button,
                ui.is_enabled(),
                format!("Choose {label}"),
            )
        });
        egui::Popup::menu(&picker).style(ux::menu_style).show(|ui| {
            ui.set_width(width.min(320.0));
            if ui.button("HEAD").clicked() {
                *value = "HEAD".into();
                ui.close();
            }
            egui::ScrollArea::vertical()
                .max_height(260.0)
                .show(ui, |ui| {
                    for branch in &snapshot.branches {
                        if ui
                            .add(
                                egui::Button::selectable(*value == branch.reference, &branch.name)
                                    .truncate(),
                            )
                            .on_hover_text(&branch.reference)
                            .clicked()
                        {
                            *value = branch.reference.clone();
                            ui.close();
                        }
                    }
                });
        });
        entered
    })
    .inner
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::markdown_tests::text_rect;

    #[test]
    fn revision_picker_stays_visible_at_large_type_in_a_narrow_sidebar() {
        for (width, inline) in [(212.0, false), (380.0, true)] {
            let ctx = egui::Context::default();
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(640.0, 360.0),
                )),
                ..Default::default()
            };
            let mut bounds = egui::Rect::NOTHING;
            let mut value = format!("refs/heads/{}", "long-branch-".repeat(12));
            let mut output = ctx.run_ui(input, |ui| {
                egui::Panel::left("test-revision-picker")
                    .exact_size(width)
                    .show(ui, |ui| {
                        for style in [egui::TextStyle::Body, egui::TextStyle::Button] {
                            ui.style_mut()
                                .text_styles
                                .insert(style, FontId::proportional(20.0));
                        }
                        bounds = ui.max_rect();
                        revision_input(ui, "Base", &mut value, &Snapshot::default());
                    });
            });
            output.textures_delta.clear();
            let picker = output
                .shapes
                .iter()
                .find_map(|shape| {
                    text_rect(&shape.shape, "Choose revision")
                        .filter(|text| shape.clip_rect.contains_rect(*text))
                })
                .expect("revision picker label is fully visible");
            assert!(bounds.contains_rect(picker));
            assert_eq!(picker.left() > bounds.center().x, inline);
        }
    }
}
