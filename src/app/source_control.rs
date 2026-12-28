//! The native Git workspace. Git and directory dialogs never block painting.
use super::*;
use hedit::git::{self, Diff, DiffKind, FileStatus, Git, Operation, Selection, Snapshot};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::Weak,
};
mod commit_input;
mod commit_patches;
mod diff_view;
mod editor_annotations;
mod file_tree;
mod inspect;
mod notebooks;
mod repositories;
mod repository_commands;
mod review_tabs;
#[cfg(test)]
#[path = "source_control_tests.rs"]
mod tests;
pub(super) mod timeline;
mod trust;
mod ux;
pub(super) use trust::GitTrust;
use trust::{Repository, Store};

#[derive(Clone, Copy, Debug, Default, Hash, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum View {
    #[default]
    Changes,
    History,
    Branches,
    Stashes,
    StashPreview,
    Reconcile,
    Compare,
    Tags,
    Recovery,
    Blame,
}
pub(super) enum Prompt {
    Repository(repository_commands::RepositoryPrompt),
    Confirm {
        title: String,
        detail: String,
        operation: Operation,
        after: Option<Box<Operation>>,
    },
    Branch(String),
    Named {
        action: inspect::NamedAction,
        name: String,
        message: String,
    },
    Stash(String),
    Clone {
        url: String,
        destination: String,
    },
    Remote {
        name: String,
        url: String,
    },
}
struct StageRequest {
    paths: Vec<PathBuf>,
    message: String,
    after: Option<Operation>,
}
struct ChangeDrag {
    root: PathBuf,
    selections: Vec<Selection>,
}

impl ChangeDrag {
    fn paths_for(&self, target: &DiffKind, snapshot: &Snapshot) -> Option<Vec<PathBuf>> {
        if self.root != snapshot.root || self.selections.is_empty() {
            return None;
        }
        let paths = self
            .selections
            .iter()
            .try_fold(BTreeSet::new(), |mut paths, selection| {
                let source = &selection.kind;
                if !matches!(
                    (source, target),
                    (DiffKind::Staged, DiffKind::Working)
                        | (DiffKind::Working | DiffKind::Untracked, DiffKind::Staged)
                ) {
                    return None;
                }
                let file = selected_change(snapshot, selection)?;
                paths.extend(staging_paths(file, source));
                Some(paths)
            })?;
        Some(paths.into_iter().collect())
    }
}

fn selected_change<'a>(snapshot: &'a Snapshot, selection: &Selection) -> Option<&'a FileStatus> {
    snapshot.files.iter().find(|file| {
        let present = match selection.kind {
            DiffKind::Staged => file.staged(),
            DiffKind::Untracked => file.untracked(),
            DiffKind::Working => file.working() && !file.untracked(),
            _ => false,
        };
        present && !file.conflict && file.selection(selection.kind.clone()) == *selection
    })
}

#[derive(Default)]
struct ChangeSelection {
    rows: Vec<Selection>,
    anchor: Option<Selection>,
}

impl ChangeSelection {
    fn click(&mut self, row: &Selection, modifiers: egui::Modifiers, order: &[Selection]) {
        if let Some((start, end)) = modifiers
            .shift
            .then(|| {
                let anchor = self.anchor.as_ref()?;
                Some((
                    order.iter().position(|item| item == anchor)?,
                    order.iter().position(|item| item == row)?,
                ))
            })
            .flatten()
        {
            self.rows = order[start.min(end)..=start.max(end)].to_vec();
            return;
        }
        self.anchor = Some(row.clone());
        if modifiers.command {
            if let Some(index) = self.rows.iter().position(|item| item == row) {
                self.rows.remove(index);
                return;
            }
        } else {
            self.rows.clear();
        }
        self.rows.push(row.clone());
    }

    fn for_row(&self, row: &Selection) -> Vec<Selection> {
        if self.rows.contains(row) {
            self.rows
                .iter()
                .filter(|item| {
                    item.kind == row.kind
                        || matches!(
                            (&item.kind, &row.kind),
                            (DiffKind::Working, DiffKind::Untracked)
                                | (DiffKind::Untracked, DiffKind::Working)
                        )
                })
                .cloned()
                .collect()
        } else {
            vec![row.clone()]
        }
    }
}
struct Reply {
    repositories: Vec<(PathBuf, PathBuf)>,
    explicit_repository: bool,
    stage_review: Option<(StageRequest, Result<git::StageReview, String>)>,
    root: Option<PathBuf>,
    snapshot: Result<Option<Snapshot>, String>,
    snapshot_is_summary: bool,
    selection: Option<Selection>,
    requested_selection: Option<Selection>,
    diff: Option<Result<Diff, String>>,
    commit: Option<String>,
    files: Vec<FileStatus>,
    body: String,
    detail_error: Option<String>,
    preserve_review: bool,
    outcome: Option<Result<String, String>>,
    committed: Option<String>,
    inspection: Option<(inspect::Query, Result<inspect::Data, String>)>,
    commit_patches: Option<commit_patches::Page>,
    graph: Option<GraphDetails>,
    recent_messages: Option<commit_input::RecentMessages>,
}

struct GraphDetails {
    reference: Option<String>,
    commits: Option<Snapshot>,
    upstream: Option<git::Reconciliation>,
}

#[derive(Default)]
struct ChangeGroups {
    snapshot: Weak<Snapshot>,
    files: [Arc<[FileStatus]>; 3],
}

impl ChangeGroups {
    fn for_snapshot(&mut self, snapshot: &Arc<Snapshot>) -> [Arc<[FileStatus]>; 3] {
        let current = Arc::downgrade(snapshot);
        if !self.snapshot.ptr_eq(&current) {
            let [mut conflicts, mut staged, mut working] = std::array::from_fn(|_| Vec::new());
            for file in &snapshot.files {
                if file.conflict {
                    conflicts.push(file.clone());
                }
                if file.staged() {
                    staged.push(file.clone());
                }
                if file.working() {
                    working.push(file.clone());
                }
            }
            self.files = [conflicts.into(), staged.into(), working.into()];
            self.snapshot = current;
        }
        self.files.clone()
    }
}

pub(super) struct SourceControl {
    pub open: bool,
    pub review_tab: bool,
    pub review_selected: bool,
    pub review_group: Option<u64>,
    pub reveal_review: bool,
    diff_tabs: review_tabs::ReviewTabs,
    sidebar_visible: bool,
    status_visible: bool,
    sidebar_initialized: bool,
    discovered_folders: Vec<String>,
    discovered_active_parent: Option<PathBuf>,
    discovered_roots: BTreeMap<PathBuf, PathBuf>,
    removed_folders: BTreeSet<PathBuf>,
    explicit_roots: BTreeSet<PathBuf>,
    closed_roots: BTreeSet<PathBuf>,
    trust: GitTrust,
    trust_store: Option<Store>,
    trust_reviewed: Option<PathBuf>,
    trust_pending: Option<workspace_trust::Request<Option<workspace_trust::Grant<Repository>>>>,
    pub view: View,
    pub prompt: Option<Prompt>,
    pub pending: bool,
    inspection: inspect::State,
    ux: ux::State,
    root: Option<PathBuf>,
    repos: Vec<PathBuf>,
    repository_overview: repositories::State,
    editor_annotations: editor_annotations::State,
    graph_reference: Option<String>,
    graph_details: Option<Arc<GraphDetails>>,
    snapshot: Option<Arc<Snapshot>>,
    snapshot_is_summary: bool,
    change_groups: ChangeGroups,
    change_selection: ChangeSelection,
    discard_review: Option<Selection>,
    selection: Option<Selection>,
    diff: Option<Arc<Diff>>,
    notebook_review: notebooks::Review,
    raw_notebook: Option<Selection>,
    commit: Option<String>,
    commit_patches: commit_patches::State,
    files: Vec<FileStatus>,
    body: String,
    drafts: BTreeMap<PathBuf, String>,
    draft: String,
    commit_input: commit_input::CommitInput,
    stage_request: Option<StageRequest>,
    amend: bool,
    filter: String,
    limit: usize,
    error: Option<String>,
    error_operation: Option<&'static str>,
    output_scope: u64,
    output: VecDeque<String>,
    output_open: bool,
    diff_view: diff_view::State,
    tree_view: bool,
    commit_file_filter: String,
    trees: BTreeMap<String, file_tree::FileTree>,
    selected_lines: BTreeSet<usize>,
    line_anchor: Option<usize>,
    last_refresh: Instant,
    refresh: bool,
    cancel: Arc<AtomicBool>,
    // None is a cancelled native directory picker, not a Git failure.
    tx: Sender<Option<Reply>>,
    rx: Receiver<Option<Reply>>,
}
fn snapshot(
    git: &Git,
    trust: &GitTrust,
    root: &Path,
    limit: usize,
    summary: bool,
) -> Result<Option<Snapshot>, String> {
    if !trust.permits(root) {
        return Ok(None);
    }
    if summary {
        git.local_status_snapshot(root).map(Some)
    } else {
        git.snapshot(root, limit).map(Some)
    }
}

impl SourceControl {
    pub(super) fn git_trust(&self) -> GitTrust {
        self.trust.clone()
    }

    pub(super) fn use_saved_trust(&mut self, data: &Path) {
        self.trust_store = Some(Store::new(data));
    }

    pub(super) fn saved_git_trust_directory(&self) -> Option<&Path> {
        self.trust_store.as_ref().map(Store::directory)
    }

    fn trust_required(&self) -> Option<&Path> {
        let root = self.root.as_deref()?;
        (!self.trust.permits(root)
            && (self.explicit_roots.contains(root)
                || self.discovered_roots.values().any(|known| known == root)))
        .then_some(root)
    }

    pub(super) fn notification_error(&self) -> Option<(u64, &str)> {
        self.error
            .as_deref()
            .map(|error| (self.output_scope, error))
    }
    pub(super) fn notification_output_is_current(&self, scope: u64) -> bool {
        self.output_scope == scope
    }
    pub(super) fn notification_root(&self) -> Option<String> {
        self.root.as_ref().map(|root| root.display().to_string())
    }
    fn report_error(&mut self, notifications: &mut notifications::State, error: String) {
        self.report_operation_error(notifications, None, error);
    }

    fn operation_context(&self, activity: Option<&str>) -> Option<String> {
        match (self.notification_root(), activity) {
            (Some(root), Some(activity)) => Some(format!("{root} · {activity}")),
            (root, None) => root,
            (None, Some(activity)) => Some(activity.to_owned()),
        }
    }

    fn report_operation_error(
        &mut self,
        notifications: &mut notifications::State,
        activity: Option<&'static str>,
        error: String,
    ) {
        notifications.record_git(
            self.output_scope,
            self.operation_context(activity),
            error.clone(),
        );
        self.error_operation = activity;
        self.error = Some(error);
    }

    fn resolve_operation_error(
        &mut self,
        notifications: &mut notifications::State,
        activity: Option<&'static str>,
    ) {
        if let Some(context) = self.operation_context(activity) {
            notifications.resolve_context(notifications::Scope::Git(self.output_scope), &context);
        }
        if activity.is_some() && self.error_operation == activity {
            self.error = None;
            self.error_operation = None;
        }
    }
    pub(super) fn open_notification_output(&mut self) {
        self.output_open = true;
        self.ux.reveal_output = true;
    }
}
impl Default for SourceControl {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            open: false,
            review_tab: false,
            review_selected: false,
            review_group: None,
            reveal_review: false,
            diff_tabs: review_tabs::ReviewTabs::default(),
            sidebar_visible: false,
            status_visible: false,
            sidebar_initialized: false,
            discovered_folders: vec![],
            discovered_active_parent: None,
            discovered_roots: BTreeMap::new(),
            removed_folders: BTreeSet::new(),
            explicit_roots: BTreeSet::new(),
            closed_roots: BTreeSet::new(),
            trust: GitTrust::default(),
            trust_store: None,
            trust_reviewed: None,
            trust_pending: None,
            view: View::default(),
            prompt: None,
            pending: false,
            inspection: inspect::State::default(),
            ux: ux::State::default(),
            root: None,
            repos: vec![],
            repository_overview: repositories::State::default(),
            editor_annotations: editor_annotations::State::default(),
            graph_reference: None,
            graph_details: None,
            snapshot: None,
            snapshot_is_summary: false,
            change_groups: ChangeGroups::default(),
            change_selection: ChangeSelection::default(),
            discard_review: None,
            selection: None,
            diff: None,
            notebook_review: Default::default(),
            raw_notebook: None,
            commit: None,
            commit_patches: commit_patches::State::default(),
            files: vec![],
            body: String::new(),
            drafts: BTreeMap::new(),
            commit_input: commit_input::CommitInput::default(),
            draft: String::new(),
            stage_request: None,
            amend: false,
            filter: String::new(),
            limit: 200,
            error: None,
            error_operation: None,
            output: VecDeque::new(),
            output_open: false,
            output_scope: 0,
            diff_view: diff_view::State::default(),
            tree_view: false,
            commit_file_filter: String::new(),
            trees: BTreeMap::new(),
            selected_lines: BTreeSet::new(),
            line_anchor: None,
            last_refresh: Instant::now(),
            refresh: false,
            cancel: Arc::new(AtomicBool::new(false)),
            tx,
            rx,
        }
    }
}
impl Drop for SourceControl {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}
impl SourceControl {
    pub(super) fn show_review(&mut self) {
        self.diff_tabs.clear_active();
        self.open = true;
        self.review_selected = true;
        self.review_group = None;
        self.review_tab = true;
        self.reveal_review = true;
    }

    pub(super) fn load(storage: Option<&dyn eframe::Storage>) -> Self {
        let drafts: BTreeMap<String, String> = storage
            .and_then(|s| eframe::get_value(s, "git-commit-drafts"))
            .unwrap_or_default();
        let mut state = Self::default();
        state.tree_view = storage
            .and_then(|s| eframe::get_value(s, "git-tree-view"))
            .unwrap_or(false);
        state.removed_folders = storage
            .and_then(|s| eframe::get_value(s, "git-removed-folders"))
            .unwrap_or_default();
        state.diff_tabs = review_tabs::ReviewTabs::load(storage);
        state.review_tab = !state.diff_tabs.is_empty();
        state.drafts.extend(
            drafts
                .into_iter()
                .map(|(root, message)| (PathBuf::from(root), message)),
        );
        state
    }
    pub(super) fn save(&self, storage: &mut dyn eframe::Storage) {
        let mut drafts = self.drafts.clone();
        if let Some(root) = &self.root {
            drafts.insert(
                root.clone(),
                self.commit_input
                    .draft_for_storage(root, &self.draft)
                    .to_owned(),
            );
        }
        let drafts: BTreeMap<_, _> = drafts
            .into_iter()
            .filter(|(_, message)| !message.is_empty())
            .filter_map(|(root, message)| root.to_str().map(|root| (root.to_owned(), message)))
            .collect();
        eframe::set_value(storage, "git-commit-drafts", &drafts);
        eframe::set_value(storage, "git-tree-view", &self.tree_view);
        eframe::set_value(storage, "git-removed-folders", &self.removed_folders);
        self.diff_tabs.save(storage);
    }
    pub(super) fn change_count(&self) -> usize {
        self.snapshot
            .as_ref()
            .map_or(0, |snapshot| snapshot.files.len())
    }
    fn reviewing(&self) -> bool {
        self.open || self.review_selected || self.sidebar_visible
    }
    pub(super) fn due(&self) -> Option<Duration> {
        let reviewing = self.reviewing();
        let needs_review = reviewing && self.snapshot_is_summary;
        if (reviewing || (self.status_visible && self.snapshot.is_some()))
            && !self.pending
            && self
                .root
                .as_deref()
                .is_some_and(|root| self.trust.permits(root))
            && self.prompt.is_none()
            && (!self.ux.branch_menu_open || needs_review)
        {
            Some(if self.refresh || needs_review {
                Duration::ZERO
            } else {
                Duration::from_secs(if reviewing { 4 } else { 15 })
                    .saturating_sub(self.last_refresh.elapsed())
            })
        } else {
            None
        }
    }
    fn request(&mut self, ctx: &egui::Context, operation: Option<Operation>) {
        self.request_with_discovery(ctx, operation, None, vec![], false);
    }
    fn refresh_visible_snapshot(&mut self, ctx: &egui::Context) {
        self.request_with_discovery(ctx, None, None, vec![], !self.reviewing());
    }
    fn request_with_discovery(
        &mut self,
        ctx: &egui::Context,
        operation: Option<Operation>,
        after: Option<Operation>,
        directories: Vec<PathBuf>,
        summary: bool,
    ) {
        if self.pending {
            self.refresh = true;
            return;
        }
        let Some(directory) = self.root.clone() else {
            return;
        };
        let initializing = matches!(operation, Some(Operation::Init));
        if !initializing && !self.trust.permits(&directory) {
            return;
        }
        // SSH keeps its existing snapshot request. Explicit and staged actions
        // still need the complete result and any pending review details.
        let summary = summary
            && operation.is_none()
            && self.stage_request.is_none()
            && !hedit_core::backend::is_remote(&directory);
        self.pending = true;
        self.refresh = false;
        self.ux.activity = operation.as_ref().map(|op| ux::action_text(op).running);
        self.ux.completion = operation.as_ref().map(|op| ux::action_text(op).done);
        if operation.is_some() {
            self.error = None;
            self.ux.notice = None;
        }
        self.cancel = Arc::new(AtomicBool::new(false));
        let trust = self.git_trust();
        let git = trust.runner(self.cancel.clone());
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let selection = (!summary).then(|| self.selection.clone()).flatten();
        let keep_comparison = selection
            .as_ref()
            .is_some_and(|selection| self.diff_tabs.keeps_comparison(&directory, selection));
        let raw_notebook = self.raw_notebook.clone();
        let commit = (!summary).then(|| self.commit.clone()).flatten();
        let patches = self.commit_patches.request(commit.as_deref());
        let limit = self.limit;
        let query = (!summary).then(|| self.inspection_query()).flatten();
        let reconciling = !summary && self.view == View::Reconcile;
        let show_graph =
            self.sidebar_visible && self.view == View::Changes && !self.ux.graph_collapsed;
        let graph_reference = self.graph_reference.clone();
        let history_head = self.commit_input.history_head(&directory);
        let load_commit_history = self.sidebar_visible || self.open;
        let stage_request = self.stage_request.take();
        if stage_request.is_some() {
            self.ux.activity = Some("Preparing files for commit…");
        }
        thread::spawn(move || {
            let stage_review = stage_request.map(|request| {
                let review = git.stage_review(&directory, &request.paths);
                (request, review)
            });
            let mut committed = match &operation {
                Some(
                    Operation::Commit { message, .. }
                    | Operation::CommitMerge { message, .. }
                    | Operation::StageCommit { message, .. },
                ) => Some(message.clone()),
                _ => None,
            };
            let outcome = operation.map(|op| {
                let result = if initializing {
                    Git::new(git.cancel.clone()).execute(&directory, &op)
                } else {
                    git.execute(&directory, &op)
                };
                if result.is_err() {
                    committed = None;
                }
                let message = result?;
                if let Some(after) = after {
                    let next = git.execute(&directory, &after).map_err(|error| {
                        format!("Commit created. The next Git action failed.\n{error}")
                    })?;
                    Ok(format!("{message}\n{next}"))
                } else {
                    Ok(message)
                }
            });
            // Cancellation may have happened after a successful mutation. A later
            // explicit refresh reads the actual repository instead of guessing.
            let discovered = if initializing {
                git.discover(&directory)
            } else {
                Ok(directory.clone())
            };
            let snapshot = discovered
                .as_ref()
                .map_err(Clone::clone)
                .and_then(|root| snapshot(&git, &trust, root, limit, summary));
            let ready = snapshot.as_ref().ok().and_then(Option::as_ref);
            let recent_messages = ready
                .filter(|state| {
                    load_commit_history
                        && !state.unborn
                        && history_head.as_ref() != Some(&state.oid)
                })
                .map(|state| commit_input::RecentMessages::read(&git, state));
            let graph = ready.filter(|_| show_graph).map(|state| {
                let commits = graph_reference.as_ref().and_then(|reference| {
                    let scope = git::HistoryScope {
                        reference: Some(reference.clone()),
                        path: None,
                    };
                    git.scoped_history(&directory, limit, &scope)
                        .ok()
                        .map(|commits| Snapshot {
                            graph: git::history_graph(&commits),
                            commits,
                            unborn: state.unborn,
                            ..Snapshot::default()
                        })
                });
                let upstream = ((state.ahead > 0 || state.behind > 0) && !state.upstream_missing)
                    .then(|| {
                        git.reconcile(&directory, state.upstream_reference(), 16)
                            .ok()
                    })
                    .flatten();
                GraphDetails {
                    reference: graph_reference,
                    commits,
                    upstream,
                }
            });
            let root = match &snapshot {
                Ok(Some(state)) => Some(state.root.clone()),
                Ok(None) => discovered.ok(),
                Err(_) => None,
            };
            let query = if reconciling {
                ready.and_then(|state| inspect::Query::reconciliation(state, limit))
            } else {
                query
            };
            let inspection = query.and_then(|query| {
                let data = match &snapshot {
                    Ok(Some(_)) => query.run(&git, &directory),
                    Ok(None) => return None,
                    Err(error) => Err(error.clone()),
                };
                Some((query, data))
            });
            let requested_selection = selection;
            let mut selection = ready.and_then(|s| {
                requested_selection.as_ref().and_then(|selected| {
                    current_selection(s, selected)
                        .filter(|actual| !keep_comparison || actual.kind == selected.kind)
                })
            });
            if let Some(Selection {
                kind: DiffKind::Compare { base, head },
                ..
            }) = &selection
            {
                let valid = match &inspection {
                    Some((_, Ok(inspect::Data::Compare(comparison)))) => &comparison.base == base && &comparison.head == head,
                    Some((_, Ok(inspect::Data::Stash(preview)))) => preview.sections.iter().any(|section| {
                        matches!(&section.kind, DiffKind::Compare { base: stash_base, head: stash_head }
                            if stash_base == base && stash_head == head)
                    }),
                    _ => false,
                };
                if !valid {
                    selection = None;
                }
            }
            let (files, body, detail_error) = match commit.as_ref().filter(|_| ready.is_some()) {
                Some(id) => match git
                    .commit_files(&directory, id)
                    .and_then(|files| git.commit_message(&directory, id).map(|body| (files, body)))
                {
                    Ok((files, body)) => (files, body, None),
                    Err(error) => (
                        vec![],
                        String::new(),
                        Some(format!("Cannot load commit {id}: {error}")),
                    ),
                },
                None => (vec![], String::new(), None),
            };
            let diff = selection
                .as_ref()
                .filter(|s| !notebooks::is_candidate(s) || raw_notebook.as_ref() == Some(*s))
                .map(|s| git.diff(&directory, s));
            let commit_patches = patches.and_then(|index| {
                let oid = commit.as_deref().filter(|_| detail_error.is_none())?;
                Some(commit_patches::Page::read(
                    &git, &directory, oid, &files, index,
                ))
            });
            let (repositories, _) = discover_git_roots(&git, &directories);
            let _ = tx.send(Some(Reply {
                repositories,
                explicit_repository: initializing,
                stage_review,
                root,
                snapshot,
                snapshot_is_summary: summary,
                selection,
                requested_selection,
                diff,
                commit,
                files,
                body,
                detail_error,
                // Reads on this worker share the cancelled operation's signal.
                // Keep the last review until a fresh worker reconciles Git state.
                preserve_review: git.cancel.load(Ordering::Relaxed),
                outcome,
                committed,
                inspection,
                commit_patches,
                graph,
                recent_messages,
            }));
            ctx.request_repaint();
        });
    }
    fn change_root(&mut self, ctx: &egui::Context, root: PathBuf) {
        if self.pending || self.root.as_ref() == Some(&root) {
            return;
        }
        self.set_root(Some(root));
        self.request(ctx, None);
    }
    fn set_root(&mut self, root: Option<PathBuf>) {
        if self.root != root {
            self.diff_tabs.clear_active();
            self.trust_reviewed = None;
            self.output.clear();
            self.output_open = false;
        }
        if let Some(old) = &self.root {
            self.commit_input.cancel_recall(old, &mut self.draft);
            self.drafts
                .insert(old.clone(), std::mem::take(&mut self.draft));
        }
        self.draft = root
            .as_ref()
            .and_then(|root| self.drafts.get(root))
            .cloned()
            .unwrap_or_default();
        self.root = root;
        self.commit_input.close_editor();
        self.error_operation = None;
        self.output_scope = self.output_scope.wrapping_add(1);
        self.prompt = None;
        self.inspection = inspect::State::default();
        self.ux = ux::State::default();
        self.snapshot = None;
        self.snapshot_is_summary = false;
        self.graph_reference = None;
        self.graph_details = None;
        self.change_groups = ChangeGroups::default();
        self.change_selection = ChangeSelection::default();
        self.discard_review = None;
        self.selection = None;
        self.diff = None;
        self.notebook_review.invalidate();
        self.raw_notebook = None;
        self.commit = None;
        self.commit_patches = commit_patches::State::default();
        self.files.clear();
        self.body.clear();
        self.error = None;
        self.amend = false;
        self.trees.clear();
        self.clear_line_selection();
    }

    fn prune_repositories(&mut self, folders: &[hedit::session::FolderView]) {
        let allowed = |root: &Path| {
            repository_in_scope(
                root,
                folders,
                &self.removed_folders,
                &self.explicit_roots,
                &self.discovered_roots,
                &self.closed_roots,
            )
        };
        let had_diff_tabs = !self.diff_tabs.is_empty();
        self.repos.retain(|root| allowed(root));
        self.diff_tabs.retain(allowed);
        if self.root.as_deref().is_some_and(|root| !allowed(root)) {
            if self.ux.activity.is_none() {
                self.cancel.store(true, Ordering::Relaxed);
            }
            // Discard any queued result for the detached repository.
            (self.tx, self.rx) = mpsc::channel();
            self.trust_pending = None;
            self.pending = false;
            self.refresh = false;
            self.stage_request = None;
            self.set_root(self.repos.first().cloned());
            self.view = View::Changes;
            self.sidebar_initialized = false;
            self.open = false;
            self.review_tab = !self.diff_tabs.is_empty();
            self.review_selected = false;
            self.review_group = None;
            self.reveal_review = false;
        } else if had_diff_tabs && self.diff_tabs.is_empty() && !self.review_selected {
            self.review_tab = false;
        }
    }
    fn select(&mut self, ctx: &egui::Context, selection: Selection) {
        self.commit_input.close_editor();
        self.show_review();
        if self.view == View::Changes {
            if let Some(root) = &self.root {
                self.diff_tabs.open(root.clone(), selection.clone());
            }
        }
        if self.selection.as_ref() != Some(&selection) {
            let structured = notebooks::is_candidate(&selection);
            self.selection = Some(selection);
            self.diff = None;
            self.notebook_review.invalidate();
            self.raw_notebook = None;
            self.clear_line_selection();
            if !structured || self.snapshot.is_none() {
                self.request(ctx, None);
            }
        }
    }
    fn show_raw_notebook(&mut self, ctx: &egui::Context, selection: Selection) {
        self.raw_notebook = Some(selection);
        self.notebook_review.invalidate();
        self.request(ctx, None);
    }
    fn log(&mut self, message: String) {
        if self.output.len() == 40 {
            self.output.pop_front();
        }
        self.output.push_back(message);
    }
    fn clear_line_selection(&mut self) {
        self.selected_lines.clear();
        self.line_anchor = None;
    }
}

impl HeditApp {
    pub(super) fn invalidate_notebook_review(&mut self) {
        if self
            .source_control
            .selection
            .as_ref()
            .is_some_and(|selection| {
                notebooks::is_candidate(selection) && !selection.kind.read_only()
            })
        {
            self.source_control.notebook_review.invalidate();
        }
    }
    #[cfg(test)]
    pub(super) fn open_source_control(&mut self, ctx: &egui::Context) {
        self.close_transient(ctx);
        self.source_control.open = true;
        self.source_control.review_tab = true;
        self.source_control.reveal_review = true;
        self.sidebar = workbench_navigation::Sidebar::SourceControl;
        self.settings.show_sidebar = true;
        self.distraction_free = false;
        self.focus_editor = false;
        ctx.memory_mut(|m| {
            if let Some(id) = m.focused() {
                m.surrender_focus(id);
            }
        });
        self.prepare_source_control(ctx);
    }
    pub(super) fn prepare_source_control(&mut self, ctx: &egui::Context) {
        self.source_control.trust_reviewed = None;
        self.prepare_git_repositories(ctx, false);
    }
    pub(super) fn trust_git_repository(&mut self, ctx: &egui::Context) {
        self.approve_git_trust(ctx, self.source_control.trust_store.clone());
    }

    fn approve_git_trust(&mut self, ctx: &egui::Context, store: Option<Store>) {
        if self.source_control.pending || self.closing {
            return;
        }
        let Some(root) = self.source_control.trust_required().map(Path::to_owned) else {
            return;
        };
        self.request_git_trust(root, ctx, move |root| {
            match store {
                Some(store) => store.approve(root),
                None => Repository::capture(&Git::default(), root),
            }
            .map(Some)
            .map_err(|error| format!("Could not trust this Git repository: {error}"))
        });
    }

    fn request_git_trust(
        &mut self,
        root: PathBuf,
        ctx: &egui::Context,
        request: impl FnOnce(&Path) -> Result<Option<workspace_trust::Grant<Repository>>, String>
            + Send
            + 'static,
    ) {
        self.source_control.trust_reviewed = Some(root.clone());
        self.source_control.error = None;
        self.source_control.pending = true;
        self.source_control.trust_pending =
            Some(workspace_trust::Request::start(root, ctx, request));
    }

    fn restore_git_trust(&mut self, ctx: &egui::Context) {
        let state = &self.source_control;
        if state.pending || self.closing {
            return;
        }
        let (Some(root), Some(store)) = (state.trust_required(), state.trust_store.clone()) else {
            return;
        };
        if state.trust_reviewed.as_deref() == Some(root) {
            return;
        }
        self.request_git_trust(root.to_owned(), ctx, move |root| {
            store
                .restore(root)
                .map_err(|error| format!("Could not read saved Git trust: {error}"))
        });
    }

    fn revoke_git_trust(&mut self, ctx: &egui::Context) {
        let state = &self.source_control;
        let Some(root) = state
            .root
            .as_ref()
            .filter(|root| !hedit_core::backend::is_remote(root) && state.trust.permits(root))
        else {
            return;
        };
        if state.pending || self.closing {
            return;
        }
        let store = state.trust_store.clone();
        self.request_git_trust(root.clone(), ctx, move |root| {
            if let Some(store) = store {
                store
                    .revoke(root)
                    .map_err(|error| format!("Could not revoke Git trust: {error}"))?;
            }
            Ok(None)
        });
    }

    fn poll_git_trust(&mut self, ctx: &egui::Context) {
        let Some((root, result)) = self
            .source_control
            .trust_pending
            .as_ref()
            .and_then(workspace_trust::Request::poll)
        else {
            return;
        };
        self.source_control.trust_pending = None;
        self.source_control.pending = false;
        if self.source_control.root.as_ref() != Some(&root) || self.closing {
            return;
        }
        match result {
            Ok(Some(grant)) => {
                self.source_control.trust.insert(root, grant);
                self.explorer.badges.invalidate();
                self.source_control.refresh_visible_snapshot(ctx);
            }
            Ok(None) if self.source_control.trust.permits(&root) => {
                self.source_control.trust.retain(|trusted| trusted != root);
                self.source_control.set_root(Some(root));
                self.explorer.badges.invalidate();
            }
            Ok(None) => {}
            Err(error) => self
                .source_control
                .report_error(&mut self.notifications, error),
        }
    }

    fn git_trust_prompt(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) -> bool {
        let Some(root) = self.source_control.trust_required() else {
            return false;
        };
        ui.label(root.display().to_string());
        ui.label("Git can run programs configured by this repository.");
        let persistent = self.source_control.trust_store.is_some();
        if persistent {
            ui.label("hedit remembers this repository across windows until you revoke trust.");
        }
        let enabled = !self.source_control.pending && !self.closing;
        if controls::secondary_button(ui, "Trust Git Repository", enabled).clicked() {
            self.trust_git_repository(ctx);
        }
        if persistent && controls::secondary_button(ui, "Trust for This Window", enabled).clicked()
        {
            self.approve_git_trust(ctx, None);
        }
        true
    }
    fn prepare_git_repositories(&mut self, ctx: &egui::Context, quiet: bool) {
        if self.source_control.pending {
            self.source_control.refresh = true;
            return;
        }
        self.source_control.sidebar_initialized = true;
        self.source_control.discovered_folders = self
            .workspace
            .folders
            .iter()
            .map(|folder| folder.path.clone())
            .collect();
        for path in &self.source_control.discovered_folders {
            self.source_control.removed_folders.remove(Path::new(path));
        }
        let mut directories: Vec<_> = self
            .source_control
            .discovered_folders
            .iter()
            .map(PathBuf::from)
            .collect();
        self.source_control.discovered_active_parent = self
            .active()
            .page
            .info
            .path
            .as_ref()
            .and_then(|path| Path::new(path).parent())
            .map(Path::to_owned);
        if let Some(parent) = &self.source_control.discovered_active_parent {
            if !self.source_control.removed_folders.iter().any(|removed| {
                parent.starts_with(removed)
                    && !self.workspace.folders.iter().any(|folder| {
                        let folder = Path::new(&folder.path);
                        folder.starts_with(removed) && parent.starts_with(folder)
                    })
            }) {
                directories.insert(0, parent.clone());
            }
        }
        if let Some(root) = &self.source_control.root {
            directories.insert(0, root.clone());
        }
        let mut seen = BTreeSet::new();
        directories.retain(|directory| seen.insert(directory.clone()));
        let summary = quiet && !self.source_control.reviewing();
        if self.source_control.snapshot.is_some() {
            self.source_control
                .request_with_discovery(ctx, None, None, directories, summary);
        } else if !directories.is_empty() {
            self.discover_source_control(ctx, directories, quiet, summary);
        }
    }
    fn discover_source_control(
        &mut self,
        ctx: &egui::Context,
        directories: Vec<PathBuf>,
        quiet: bool,
        summary: bool,
    ) {
        if self.source_control.pending {
            return;
        }
        self.source_control.pending = true;
        self.source_control.cancel = Arc::new(AtomicBool::new(false));
        let trust = self.source_control.git_trust();
        let git = trust.runner(self.source_control.cancel.clone());
        let tx = self.source_control.tx.clone();
        let ctx = ctx.clone();
        let closed_roots = self.source_control.closed_roots.clone();
        // Use a separate result channel for the directory picker/discovery so
        // no filesystem probing or Git runs on the UI thread.
        thread::spawn(move || {
            let (roots, error) = discover_git_roots(&git, &directories);
            if quiet && roots.is_empty() {
                let _ = tx.send(None);
                ctx.request_repaint();
                return;
            }
            let repository = roots.iter().find(|(_, root)| !closed_roots.contains(root));
            let root = repository
                .map(|(_, root)| root.clone())
                .or_else(|| directories.first().filter(|_| roots.is_empty()).cloned());
            let summary = summary
                && repository.is_some_and(|(_, root)| !hedit_core::backend::is_remote(root));
            let snapshot = match repository {
                Some((_, root)) => snapshot(&git, &trust, root, 200, summary),
                None => error.map_or(Ok(None), Err),
            };
            let _ = tx.send(Some(Reply {
                repositories: roots,
                explicit_repository: false,
                stage_review: None,
                root,
                snapshot,
                snapshot_is_summary: summary,
                selection: None,
                requested_selection: None,
                diff: None,
                commit: None,
                files: vec![],
                body: String::new(),
                detail_error: None,
                preserve_review: false,
                outcome: None,
                committed: None,
                inspection: None,
                commit_patches: None,
                graph: None,
                recent_messages: None,
            }));
            ctx.request_repaint();
        });
    }
    fn browse_git_repository(&mut self, ctx: &egui::Context) {
        if self.workspace.remote.is_some() {
            self.error=Some("Add the remote repository folder using Open remote folder, then open Source Control.".into());
            return;
        }
        if self.source_control.pending {
            return;
        }
        self.source_control.pending = true;
        self.source_control.cancel = Arc::new(AtomicBool::new(false));
        let cancel = self.source_control.cancel.clone();
        let trust = self.source_control.git_trust();
        let tx = self.source_control.tx.clone();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let directory = rfd::FileDialog::new()
                .set_title("Open Git repository")
                .pick_folder();
            let Some(directory) = directory else {
                let _ = tx.send(None);
                ctx.request_repaint();
                return;
            };
            if cancel.load(Ordering::Relaxed) {
                let _ = tx.send(None);
                ctx.request_repaint();
                return;
            }
            let git = trust.runner(cancel);
            let discovered = git.discover(&directory);
            let snapshot = discovered
                .as_ref()
                .map_err(Clone::clone)
                .and_then(|root| snapshot(&git, &trust, root, 200, false));
            let root = discovered.unwrap_or(directory);
            let _ = tx.send(Some(Reply {
                repositories: vec![],
                explicit_repository: true,
                stage_review: None,
                root: Some(root),
                snapshot,
                snapshot_is_summary: false,
                selection: None,
                requested_selection: None,
                diff: None,
                commit: None,
                files: vec![],
                body: String::new(),
                detail_error: None,
                preserve_review: false,
                outcome: None,
                committed: None,
                inspection: None,
                commit_patches: None,
                graph: None,
                recent_messages: None,
            }));
            ctx.request_repaint();
        });
    }

    fn close_git_repository(&mut self) {
        let state = &mut self.source_control;
        if let Some(root) = state.root.clone() {
            state.explicit_roots.remove(&root);
            state.closed_roots.insert(root);
            state.prune_repositories(&self.workspace.folders);
        }
    }

    pub(super) fn git_folder_opened(&mut self, folder: &Path) {
        let state = &mut self.source_control;
        let root = state
            .discovered_roots
            .get(folder)
            .map_or(folder, PathBuf::as_path);
        if state.closed_roots.remove(root) {
            state.sidebar_initialized = false;
        }
    }

    pub(super) fn git_folders_removed(&mut self, removed: impl IntoIterator<Item = PathBuf>) {
        let state = &mut self.source_control;
        for folder in removed {
            // Git reports canonical local roots, while a restored workspace can
            // still contain an alias (such as /var on macOS or a drive prefix).
            let canonical = self
                .workspace
                .remote
                .is_none()
                .then(|| folder.canonicalize().ok())
                .flatten();
            let location = canonical.as_deref().unwrap_or(&folder);
            let discovered = state.discovered_roots.get(&folder).cloned();
            let affected = |root: &Path| {
                root.starts_with(location)
                    || location.starts_with(root)
                    || discovered.as_deref() == Some(root)
            };
            state.explicit_roots.retain(|root| !affected(root));
            state.trust.retain(|root| !affected(root));
            if state
                .trust_pending
                .as_ref()
                .is_some_and(|pending| affected(pending.root()))
            {
                state.trust_pending = None;
                state.pending = false;
            }
            // A missing or retargeted alias can still have a discovered Git root.
            if let Some(root) =
                discovered.filter(|root| !root.starts_with(location) && !location.starts_with(root))
            {
                state.removed_folders.insert(root);
            }
            state.removed_folders.extend(canonical);
            state.removed_folders.insert(folder);
        }
        state.prune_repositories(&self.workspace.folders);
    }

    pub(super) fn poll_source_control(&mut self, ctx: &egui::Context) {
        let removed: Vec<_> = self
            .source_control
            .discovered_folders
            .iter()
            .filter(|old| {
                !self
                    .workspace
                    .folders
                    .iter()
                    .any(|folder| folder.path == **old)
            })
            .map(PathBuf::from)
            .filter(|folder| !self.source_control.removed_folders.contains(folder))
            .collect();
        if !removed.is_empty() {
            self.git_folders_removed(removed);
        }
        self.source_control.sidebar_visible = self.git_sidebar_visible();
        self.source_control.status_visible =
            self.settings.show_status_bar && !self.distraction_free;
        self.poll_git_trust(ctx);
        if self.source_control.snapshot.is_some() && self.source_control.trust_required().is_some()
        {
            self.source_control
                .set_root(self.source_control.root.clone());
        }
        if !self.source_control.status_visible {
            self.source_control.ux.branch_menu_open = false;
        }
        while let Ok(reply) = self.source_control.rx.try_recv() {
            let state = &mut self.source_control;
            state.pending = false;
            let activity = state.ux.activity.take();
            let completion = state.ux.completion.take();
            state.last_refresh = Instant::now();
            let Some(reply) = reply else {
                continue;
            };
            let folders = &self.workspace.folders;
            for (directory, root) in &reply.repositories {
                // A discovery result can arrive after its folder was removed.
                if state.removed_folders.contains(directory)
                    && !folders
                        .iter()
                        .any(|folder| Path::new(&folder.path) == directory)
                {
                    state.removed_folders.insert(root.clone());
                }
                state
                    .discovered_roots
                    .insert(directory.clone(), root.clone());
            }
            if !reply.repositories.is_empty() {
                // A remaining folder may have a Git root of its own.
                state.prune_repositories(folders);
            }
            for (_, root) in reply.repositories {
                if !state.repos.contains(&root)
                    && repository_in_scope(
                        &root,
                        folders,
                        &state.removed_folders,
                        &state.explicit_roots,
                        &state.discovered_roots,
                        &state.closed_roots,
                    )
                {
                    state.repos.push(root);
                }
            }
            if let Some(root) = reply.root {
                if reply.explicit_repository && reply.snapshot.is_ok() {
                    state.closed_roots.remove(&root);
                    state.explicit_roots.insert(root.clone());
                }
                if !repository_in_scope(
                    &root,
                    folders,
                    &state.removed_folders,
                    &state.explicit_roots,
                    &state.discovered_roots,
                    &state.closed_roots,
                ) {
                    state.set_root(state.repos.first().cloned());
                    state.sidebar_initialized = state.root.is_none();
                    continue;
                }
                if state.root.as_ref() != Some(&root) {
                    state.set_root(Some(root.clone()));
                }
                // Discovery also returns the folder to initialize when it found no Git root.
                if !state.repos.contains(&root)
                    && (state.explicit_roots.contains(&root)
                        || reply.snapshot.as_ref().is_ok_and(Option::is_some))
                {
                    state.repos.push(root);
                }
            }
            if let Some(outcome) = reply.outcome {
                state.notebook_review.invalidate();
                match outcome {
                    Ok(message) => {
                        state.ux.notice = completion;
                        let scope = notifications::Scope::Git(state.output_scope);
                        let context = state.operation_context(activity);
                        state.resolve_operation_error(&mut self.notifications, activity);
                        self.notifications.record(
                            notifications::Event {
                                scope,
                                kind: notifications::Kind::Success,
                                context: context.map(Into::into),
                                message: completion.unwrap_or("Git operation completed").into(),
                                action: None,
                            },
                            Some(message.clone()),
                        );
                        state.log(message);
                    }
                    Err(error) => {
                        state.log(error.clone());
                        state.report_operation_error(&mut self.notifications, activity, error);
                    }
                }
            }
            if let Some(message) = reply.committed {
                if let Some(root) = &state.root {
                    state.commit_input.remember(root, &message);
                }
                if state.draft == message {
                    state.draft.clear();
                }
                state.amend = false;
            }
            if reply.preserve_review {
                if state.cancel.load(Ordering::Relaxed) {
                    state.refresh = true;
                }
                continue;
            }
            match reply.snapshot {
                Ok(Some(snapshot)) if state.trust.permits(&snapshot.root) => {
                    state.resolve_operation_error(
                        &mut self.notifications,
                        Some("Refresh repository"),
                    );
                    state
                        .change_selection
                        .rows
                        .retain(|row| selected_change(&snapshot, row).is_some());
                    state.snapshot = Some(Arc::new(snapshot));
                    state.snapshot_is_summary = reply.snapshot_is_summary;
                    if reply.snapshot_is_summary {
                        continue;
                    }
                    if let Some(messages) = reply.recent_messages {
                        state.commit_input.load_messages(messages);
                    }
                    if let Some(graph) = reply
                        .graph
                        .filter(|graph| graph.reference == state.graph_reference)
                    {
                        state.graph_details = Some(Arc::new(graph));
                    }
                    if state.selection == reply.requested_selection {
                        let same_diff = state.selection == reply.selection
                            && state.diff.as_ref().map(|d| &d.patch)
                                == reply
                                    .diff
                                    .as_ref()
                                    .and_then(|d| d.as_ref().ok())
                                    .map(|d| &d.patch);
                        if !same_diff {
                            state.clear_line_selection();
                        }
                        if let Some(selection) = &reply.selection {
                            state.diff_tabs.follow_preview(selection);
                        }
                        state.selection = reply.selection;
                        state.diff = None;
                        if let Some(diff) = reply.diff {
                            match diff {
                                Ok(diff) => state.diff = Some(Arc::new(diff)),
                                Err(error) => {
                                    state.diff = None;
                                    state.report_error(&mut self.notifications, error);
                                }
                            }
                        }
                    }
                    if state.commit == reply.commit && reply.commit.is_some() {
                        if let Some(page) = reply.commit_patches {
                            state.commit_patches.receive(page);
                        }
                        state.files = reply.files;
                        state.body = reply.body;
                        if let Some(error) = reply.detail_error {
                            state.report_error(&mut self.notifications, error);
                            state.selection = None;
                            state.diff = None;
                            state.clear_line_selection();
                        }
                    }
                }
                Ok(None) => {
                    state.resolve_operation_error(
                        &mut self.notifications,
                        Some("Refresh repository"),
                    );
                }
                Ok(Some(_)) => {}
                Err(error) => {
                    state.snapshot = None;
                    state.snapshot_is_summary = false;
                    state.change_groups = ChangeGroups::default();
                    state.selection = None;
                    state.diff = None;
                    state.clear_line_selection();
                    if state.error.is_none() {
                        state.report_operation_error(
                            &mut self.notifications,
                            Some("Refresh repository"),
                            error,
                        );
                    }
                }
            }
            if let Some((query, result)) = reply.inspection {
                if state.inspection_query().as_ref() == Some(&query) {
                    match result {
                        Ok(data) => {
                            state.inspection.loaded = Some(query);
                            state.inspection.data = Some(Arc::new(data));
                        }
                        Err(error) => {
                            state.inspection.data = None;
                            state.inspection.loaded = None;
                            state.report_error(&mut self.notifications, error);
                        }
                    }
                }
            }
            if let Some((request, review)) = reply.stage_review {
                match review {
                    Ok(review) if state.snapshot.is_some() => {
                        let detail = if request.after.is_some() {
                            "Stage and commit these files, then run the selected remote action?"
                        } else {
                            "Stage and commit these files?"
                        };
                        self.git_confirm_then(
                            "No Staged Changes",
                            detail.into(),
                            Operation::StageCommit {
                                paths: request.paths,
                                message: request.message,
                                review,
                            },
                            request.after,
                        );
                    }
                    Ok(_) => {}
                    Err(error) => state.report_error(&mut self.notifications, error),
                }
            }
        }
        if (self.source_control.sidebar_visible || self.source_control.status_visible)
            && !self.source_control.pending
            && (!self.source_control.sidebar_initialized
                || (self.source_control.snapshot.is_none()
                    && self.source_control.discovered_active_parent.as_deref()
                        != self
                            .active()
                            .page
                            .info
                            .path
                            .as_ref()
                            .and_then(|path| Path::new(path).parent()))
                || self
                    .source_control
                    .discovered_folders
                    .iter()
                    .map(String::as_str)
                    .ne(self
                        .workspace
                        .folders
                        .iter()
                        .map(|folder| folder.path.as_str())))
        {
            self.prepare_git_repositories(ctx, !self.source_control.sidebar_visible);
        }
        if !self.source_control.pending {
            if let Some(selection) = self.source_control.discard_review.take() {
                self.git_confirm_discard(&selection);
            }
        }
        self.restore_git_trust(ctx);
        self.poll_git_repository_overview(ctx);
        if self.source_control.due() == Some(Duration::ZERO) {
            self.source_control.refresh_visible_snapshot(ctx);
        }
    }
    fn git_unsaved(&self, paths: Option<&[PathBuf]>) -> Vec<String> {
        let Some(root) = &self.source_control.root else {
            return vec![];
        };
        self.workspace
            .open
            .iter()
            .filter(|b| b.page.info.dirty || self.notebooks.dirty(b.view.id))
            .filter_map(|b| {
                let path = b.page.info.path.as_ref()?;
                let relative = hedit::remote::relative_path(root, Path::new(path))?;
                if paths.is_none_or(|paths| paths.contains(&relative)) {
                    Some(b.view.name.clone())
                } else {
                    None
                }
            })
            .collect()
    }
    pub(super) fn git_merge_root_matches(&self, root: &Path) -> bool {
        self.workspace.remote.is_none()
            && self.source_control.root.as_deref() == Some(root)
            && self.source_control.trust.permits(root)
            && self.source_control.snapshot.is_some()
            && !self.source_control.pending
            && self.source_control.prompt.is_none()
    }

    pub(super) fn git_action(&mut self, ctx: &egui::Context, operation: Operation) {
        self.git_action_then(ctx, operation, None);
    }

    pub(super) fn git_selection_paths(&self, stage: bool) -> Option<Vec<PathBuf>> {
        let state = &self.source_control;
        let snapshot = state.snapshot.as_ref()?;
        if state.pending || state.prompt.is_some() || self.jobs.is_running() || self.closing {
            return None;
        }
        let mut selections = state.change_selection.rows.clone();
        if selections.is_empty() {
            selections.extend(state.selection.iter().cloned());
        }
        selections.retain(|row| {
            matches!(
                (&row.kind, stage),
                (DiffKind::Working | DiffKind::Untracked, true) | (DiffKind::Staged, false)
            )
        });
        ChangeDrag {
            root: snapshot.root.clone(),
            selections,
        }
        .paths_for(
            &if stage {
                DiffKind::Staged
            } else {
                DiffKind::Working
            },
            snapshot,
        )
    }

    pub(super) fn git_stage_selection(&mut self, ctx: &egui::Context, stage: bool) {
        if let Some(paths) = self.git_selection_paths(stage) {
            self.git_action(
                ctx,
                if stage {
                    Operation::Stage(paths)
                } else {
                    Operation::Unstage(paths)
                },
            );
        }
    }
    fn git_action_then(
        &mut self,
        ctx: &egui::Context,
        operation: Operation,
        after: Option<Operation>,
    ) {
        if self.git_worktree_action_blocked(&operation) {
            return;
        }
        if self.source_control.pending || self.jobs.is_running() || self.closing {
            return;
        }
        let unsaved = if operation.changes_worktree()
            || after.as_ref().is_some_and(Operation::changes_worktree)
        {
            self.git_unsaved(None)
        } else if let Operation::Stage(paths) | Operation::StageCommit { paths, .. } = &operation {
            self.git_unsaved(Some(paths))
        } else if let Operation::StageResolved { selection, .. } = &operation {
            self.git_unsaved(Some(std::slice::from_ref(&selection.path)))
        } else if let Operation::Hunk {
            selection:
                selection @ Selection {
                    kind: DiffKind::Working,
                    ..
                },
            ..
        }
        | Operation::Lines {
            selection:
                selection @ Selection {
                    kind: DiffKind::Working,
                    ..
                },
            ..
        } = &operation
        {
            self.git_unsaved(Some(std::slice::from_ref(&selection.path)))
        } else {
            vec![]
        };
        if !unsaved.is_empty() {
            self.source_control.report_error(&mut self.notifications, format!("Save or close these edited files before this Git action: {}. Your editor text has been kept.", unsaved.join(", ")));
            return;
        }
        self.source_control
            .request_with_discovery(ctx, Some(operation), after, vec![], false);
    }
    fn git_confirm(&mut self, title: &str, detail: String, operation: Operation) {
        self.git_confirm_then(title, detail, operation, None);
    }
    fn git_confirm_then(
        &mut self,
        title: &str,
        detail: String,
        operation: Operation,
        after: Option<Operation>,
    ) {
        self.source_control.prompt = Some(Prompt::Confirm {
            title: title.into(),
            detail,
            operation,
            after: after.map(Box::new),
        });
    }
    pub(super) fn source_control_sidebar(&mut self, root: &mut egui::Ui) {
        let context = root.ctx().clone();
        let ctx = &context;
        egui::Panel::left("source-control")
            .show_separator_line(false)
            .default_size(310.0)
            .min_size(260.0)
            .max_size((ctx.viewport_rect().width() * 0.4).clamp(260.0, 520.0))
            .frame(controls::sidebar_frame(&self.theme))
            .show(root, |ui| {
                if !self.settings.show_activity_bar
                    && self.workspace_header(ui, true) == Some(false)
                {
                    self.focus_editor = true;
                    ctx.memory_mut(|m| {
                        if let Some(id) = m.focused() {
                            m.surrender_focus(id);
                        }
                    });
                }
                self.git_repository_header(ui, ctx);
                self.git_repository_overview(ui, ctx);
                if !self.source_control.open {
                    self.git_activity(ui);
                }
                if self.source_control.snapshot_is_summary {
                    ui.label("Loading Source Control…");
                    return;
                }
                let pending = self.source_control.pending || self.jobs.is_running() || self.closing;
                let Some(snapshot) = self.source_control.snapshot.clone() else {
                    self.git_sidebar_feedback(ui, ctx);
                    ui.add_space(hedit::ui_style::Metrics::for_ui(ui).gap);
                    if self.git_trust_prompt(ui, ctx) {
                        return;
                    }
                    ui.label(
                        if self.source_control.pending && self.source_control.ux.activity.is_none()
                        {
                            "Looking for a Git repository…"
                        } else {
                            "No Git repository found."
                        },
                    );
                    if !pending
                        && controls::secondary_button(ui, "Open repository…", true).clicked()
                    {
                        self.browse_git_repository(ctx);
                    }
                    if self.source_control.root.is_some()
                        && !pending
                        && controls::secondary_button(ui, "Initialize repository here…", true)
                            .clicked()
                    {
                        self.git_confirm(
                            "Initialize repository",
                            format!(
                                "Create a Git repository in {}?",
                                self.source_control.root.as_ref().unwrap().display()
                            ),
                            Operation::Init,
                        );
                    }
                    return;
                };
                if self.source_control.view == View::Changes {
                    self.git_graph_pane(ui, ctx, &snapshot);
                    if self.source_control.ux.changes_collapsed {
                        self.git_sidebar_feedback(ui, ctx);
                        return;
                    }
                    self.git_commit_box(ui, ctx, &snapshot);
                    ui.separator();
                } else {
                    ui.horizontal_wrapped(|ui| {
                        if controls::compact_button(ui, "‹ Changes").clicked() {
                            self.source_control.visit(ctx, View::Changes, false);
                        }
                        ui.strong(if self.source_control.view == View::History {
                            "Source Control Graph"
                        } else {
                            inspect::view_name(self.source_control.view)
                        });
                    });
                    ui.separator();
                }
                let mut scroll = egui::ScrollArea::vertical()
                    .id_salt((
                        "git-sidebar-scroll",
                        &snapshot.root,
                        self.source_control.view,
                    ))
                    .auto_shrink([false, false]);
                let reveal_output = std::mem::take(&mut self.source_control.ux.reveal_output);
                if reveal_output && !self.source_control.open {
                    scroll = scroll.vertical_scroll_offset(0.0);
                }
                scroll.show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    self.git_inspection_controls(ui, ctx, &snapshot);
                    self.git_sidebar_feedback(ui, ctx);
                    if self.source_control.view != View::Changes
                        || self.source_control.ux.show_filter
                        || !self.source_control.filter.is_empty()
                    {
                        self.git_filter(ui);
                    }
                    let reading = self.source_control.ux.activity.is_none()
                        && matches!(self.source_control.view, View::Changes | View::History);
                    ui.add_enabled_ui(
                        (!pending || reading) && self.source_control.prompt.is_none(),
                        |ui| match self.source_control.view {
                            View::Changes => {
                                ui.scope(|ui| {
                                    ui.spacing_mut().item_spacing.y = 0.0;
                                    self.git_changes(ui, ctx, &snapshot);
                                });
                            }
                            View::History => {
                                let mut history = (*snapshot).clone();
                                if let Some(data) = self.source_control.inspection_data() {
                                    if let inspect::Data::History(commits) = &*data {
                                        history.commits = commits.clone();
                                        history.graph = git::history_graph(commits);
                                    }
                                } else if self.source_control.inspection_query().is_some() {
                                    history.commits.clear();
                                    history.graph.clear();
                                }
                                self.git_history(ui, ctx, &history);
                            }
                            View::Branches => self.git_branches(ui, ctx, &snapshot),
                            View::Stashes => self.git_stashes(ui, ctx, &snapshot),
                            _ => self.git_inspection_sidebar(ui, ctx, &snapshot),
                        },
                    );
                });
            });
    }
    fn git_graph_pane(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, snapshot: &Snapshot) {
        let expanded = !self.source_control.ux.graph_collapsed;
        let graph = self.source_control.graph_details.clone();
        let panel = egui::Panel::bottom("source-control-graph").resizable(expanded);
        let panel = if expanded {
            panel
                .default_size(180.0)
                .min_size(100.0)
                .max_size((ui.available_height() * 0.40).max(100.0))
        } else {
            panel.exact_size(ux::scm_row_height(ui))
        };
        panel.show(ui, |ui| {
            ux::scm_row(ui, |ui| {
                let icon = if expanded {
                    hedit::icons::Icon::ChevronDown
                } else {
                    hedit::icons::Icon::ChevronRight
                };
                let size = egui::Vec2::splat(12.0);
                let texture = icon.texture(ui.ctx(), size.x);
                if ui
                    .add(
                        egui::Button::image_and_text(
                            egui::Image::new((texture.id(), size)).tint(self.theme.muted.color()),
                            RichText::new("Source Control Graph").small().strong(),
                        )
                        .small()
                        .frame(false)
                        .min_size(egui::vec2(0.0, ux::scm_row_height(ui))),
                    )
                    .clicked()
                {
                    self.source_control.ux.graph_collapsed = expanded;
                    if !expanded && !self.source_control.pending {
                        self.source_control.request(ctx, None);
                    }
                }
                if expanded {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let pending =
                            self.source_control.pending || self.jobs.is_running() || self.closing;
                        let refresh = ux::scm_icon_action(
                            ui,
                            ux::SCM_INLINE_ACTION_SIZE,
                            hedit::icons::Icon::Refresh,
                            "Refresh Graph",
                            !pending,
                        );
                        if refresh.clicked() {
                            self.prepare_source_control(ctx);
                        }
                        let label = if snapshot.ahead > 0 || snapshot.behind > 0 {
                            format!("{} in / {} out", snapshot.behind, snapshot.ahead)
                        } else {
                            "Refs".into()
                        };
                        ui.menu_button(label, |ui| {
                            ui.add_enabled_ui(!pending, |ui| {
                                let state = &mut self.source_control;
                                let mut reference = state.graph_reference.clone();
                                ui.selectable_value(&mut reference, None, "All branches and tags");
                                egui::ScrollArea::vertical()
                                    .max_height(160.0)
                                    .show(ui, |ui| {
                                        for branch in &snapshot.branches {
                                            ui.selectable_value(
                                                &mut reference,
                                                Some(branch.reference.clone()),
                                                &branch.name,
                                            );
                                        }
                                    });
                                if reference != state.graph_reference {
                                    state.graph_reference = reference;
                                    state.graph_details = None;
                                    state.request(ctx, None);
                                    ui.close();
                                }
                                if let Some(upstream) =
                                    graph.as_ref().and_then(|graph| graph.upstream.as_ref())
                                {
                                    for (title, commits) in [
                                        ("Incoming", &upstream.incoming),
                                        ("Outgoing", &upstream.outgoing),
                                    ] {
                                        if commits.is_empty() {
                                            continue;
                                        }
                                        ui.separator();
                                        ui.strong(title);
                                        for commit in commits.iter().take(6) {
                                            let subject = git_commit_galley(
                                                ui,
                                                RichText::new(&commit.subject),
                                                egui::TextWrapMode::Wrap,
                                            );
                                            if ui.add(egui::Button::new(subject).wrap()).clicked() {
                                                self.git_inspect_commit(ctx, commit.oid.clone());
                                                ui.close();
                                            }
                                        }
                                    }
                                }
                                if !snapshot.upstream.is_empty()
                                    && ui.button("Reconcile with upstream").clicked()
                                {
                                    self.git_open_reconciliation(ctx);
                                    ui.close();
                                }
                            });
                        });
                    });
                }
            });
            if expanded {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let scoped = graph.as_ref().and_then(|graph| graph.commits.as_ref());
                        if self.source_control.graph_reference.is_none() {
                            self.git_graph_commits(ui, ctx, snapshot);
                        } else if let Some(scoped) = scoped {
                            self.git_graph_commits(ui, ctx, scoped);
                        } else {
                            ui.label(if self.source_control.pending {
                                "Loading branch history..."
                            } else {
                                "Branch history unavailable."
                            });
                        }
                    });
            }
        });
    }
    fn git_changes(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, snapshot: &Arc<Snapshot>) {
        use hedit::icons::Icon;

        if snapshot.files.is_empty() {
            ui.label("Working tree clean");
            return;
        }
        let filtered = !self.source_control.filter.is_empty();
        let groups = self.source_control.change_groups.for_snapshot(snapshot);
        let drag = egui::DragAndDrop::payload::<ChangeDrag>(ctx);
        let can_change_index =
            !self.source_control.pending && !self.jobs.is_running() && !self.closing;
        for (kind, files) in [DiffKind::Conflict, DiffKind::Staged, DiffKind::Working]
            .into_iter()
            .zip(groups)
        {
            let (title, action) = match kind {
                DiffKind::Conflict => ("Merge Changes", None),
                DiffKind::Staged => (
                    "Staged Changes",
                    Some(if filtered {
                        "Unstage Matching Changes"
                    } else {
                        "Unstage All Changes"
                    }),
                ),
                _ => (
                    "Changes",
                    Some(if filtered {
                        "Stage Matching Changes"
                    } else {
                        "Stage All Changes"
                    }),
                ),
            };
            let drop_paths = drag
                .as_deref()
                .and_then(|drag| drag.paths_for(&kind, snapshot));
            if files.is_empty() && drop_paths.is_none() {
                continue;
            }
            let group_top = ui.next_widget_position();
            let matches = |file: &FileStatus| {
                matches_filter(&file.path.to_string_lossy(), &self.source_control.filter)
            };
            let count = if filtered {
                files.iter().filter(|file| matches(file)).count()
            } else {
                files.len()
            };
            let mut bulk_action = false;
            let collapsed = &mut self.source_control.ux.collapsed_changes;
            let mut expanded = filtered || !collapsed.contains(title);
            ux::scm_row(ui, |ui| {
                let row_height = ux::scm_row_height(ui);
                ui.spacing_mut().item_spacing.x = 6.0;
                let icon = if expanded {
                    Icon::ChevronDown
                } else {
                    Icon::ChevronRight
                };
                let label = RichText::new(title).strong();
                let header = ui.add_enabled(
                    !filtered,
                    egui::Button::image_and_text(
                        ux::scm_icon(ui, icon, self.theme.muted.color()),
                        label,
                    )
                    .small()
                    .frame(false)
                    .min_size(egui::vec2(0.0, row_height)),
                );
                controls::focus_outline(ui, &header);
                if header.clicked() {
                    expanded = !expanded;
                    if expanded {
                        collapsed.remove(title);
                    } else {
                        collapsed.insert(title);
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = ux::SCM_ACTION_GAP;
                    ui.add_space(ux::SCM_TRAILING_INSET);
                    ui.add_sized(
                        [ux::scm_status_width(ui), row_height],
                        egui::Label::new(
                            RichText::new(count.to_string())
                                .small()
                                .color(self.theme.muted.color()),
                        )
                        .halign(egui::Align::Center)
                        .truncate(),
                    )
                    .on_hover_text(format!("{count} files"));
                    if let Some(label) = action {
                        let enabled = count > 0 && can_change_index;
                        let glyph = if kind == DiffKind::Staged { "−" } else { "+" };
                        bulk_action = ux::git_icon_button(ui, glyph, label, enabled).clicked();
                    }
                });
                if let Some(label) = action {
                    header.context_menu(|ui| {
                        if ui
                            .add_enabled(count > 0 && can_change_index, egui::Button::new(label))
                            .clicked()
                        {
                            bulk_action = true;
                            ui.close();
                        }
                    });
                }
            });
            if bulk_action {
                let paths = files
                    .iter()
                    .filter(|file| matches(file))
                    .flat_map(|file| staging_paths(file, &kind))
                    .collect();
                let operation = if kind == DiffKind::Staged {
                    Operation::Unstage(paths)
                } else {
                    Operation::Stage(paths)
                };
                self.git_action(ctx, operation);
            }
            if expanded {
                self.git_file_tree(ui, ctx, title, &files, kind.clone());
            }
            if let Some(paths) = drop_paths {
                let area = egui::Rect::from_min_max(
                    group_top,
                    egui::pos2(ui.max_rect().right(), ui.next_widget_position().y),
                );
                if ui.is_enabled()
                    && can_change_index
                    && !self.source_control.pending
                    && ui.rect_contains_pointer(area)
                {
                    ui.painter().rect_stroke(
                        area.shrink(0.5),
                        3.0,
                        egui::Stroke::new(1.0, self.theme.accent.color()),
                        egui::StrokeKind::Inside,
                    );
                    if ui.input(|input| input.pointer.button_released(egui::PointerButton::Primary))
                        && egui::DragAndDrop::take_payload::<ChangeDrag>(ctx).is_some()
                    {
                        self.git_action(
                            ctx,
                            if kind == DiffKind::Staged {
                                Operation::Stage(paths)
                            } else {
                                Operation::Unstage(paths)
                            },
                        );
                    }
                }
            }
        }
    }
    fn git_file_row_at(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        file: &FileStatus,
        kind: DiffKind,
        depth: usize,
        row_layout: (bool, &[Selection]),
    ) {
        use hedit::icons::{FileIcon, FILE_ICON_SIZE};

        let selection = file.selection(kind.clone());
        let (list, order) = row_layout;
        let selected = if self.source_control.change_selection.rows.is_empty() || kind.read_only() {
            self.source_control.selection.as_ref() == Some(&selection)
        } else {
            self.source_control
                .change_selection
                .rows
                .contains(&selection)
        };
        let conflict = kind == DiffKind::Conflict;
        let code = if conflict {
            '!'
        } else if kind == DiffKind::Staged || kind.read_only() {
            file.index
        } else {
            file.worktree
        };
        let (mark, status) = match code {
            '!' | 'U' => ("!", "Conflict"),
            'A' => ("A", "Added"),
            'D' => ("D", "Deleted"),
            'R' => ("R", "Renamed"),
            'C' => ("C", "Copied"),
            '?' => ("U", "Untracked"),
            'T' => ("T", "Type changed"),
            _ => ("M", "Modified"),
        };
        let color = status_color(code, &self.theme);
        let show_discard = kind == DiffKind::Working;
        let discard_label = "Discard Changes...";
        ui.push_id((&file.path, format!("{kind:?}")), |ui| {
            ux::scm_row(ui, |ui| {
                let spacing = ux::SCM_ACTION_GAP;
                ui.spacing_mut().item_spacing.x = spacing;
                let metrics = hedit::ui_style::Metrics::for_ui(ui);
                let row_height = ux::scm_row_height(ui);
                let action_slot = ux::SCM_INLINE_ACTION_SIZE + spacing;
                let discard_width = if show_discard { action_slot } else { 0.0 };
                let show_open = ui.available_width() >= metrics.font * 21.0 + discard_width;
                let action_width = if kind.read_only() {
                    0.0
                } else if show_open {
                    action_slot * 2.0 + discard_width
                } else {
                    action_slot + discard_width
                };
                let status_width = ux::scm_status_width(ui);
                let reserved = action_width + status_width + spacing + ux::SCM_TRAILING_INSET;
                let left = ui.next_widget_position().x;
                let indent =
                    (depth as f32 * 12.0).min((ui.available_width() - reserved - 78.0).max(0.0));
                ui.add_space(indent);
                let width = (ui.available_width() - reserved).max(0.0);
                let name = file.path.file_name().unwrap_or(file.path.as_os_str());
                let label = name.to_string_lossy();
                let accessible_name = if list {
                    file.path.to_string_lossy()
                } else {
                    label.clone()
                };
                let draggable = matches!(
                    kind,
                    DiffKind::Working | DiffKind::Staged | DiffKind::Untracked
                );
                let (rect, row) = ui.allocate_exact_size(
                    egui::vec2(width, row_height),
                    if draggable {
                        egui::Sense::click_and_drag()
                    } else {
                        egui::Sense::click()
                    },
                );
                if draggable && row.drag_started() {
                    if let Some(root) = &self.source_control.root {
                        row.dnd_set_drag_payload(ChangeDrag {
                            root: root.clone(),
                            selections: self.source_control.change_selection.for_row(&selection),
                        });
                    }
                }
                let status_cell = egui::Rect::from_min_size(
                    egui::pos2(rect.right() + action_width + spacing, rect.top()),
                    egui::vec2(status_width, row_height),
                );
                let status_response = ui.interact(
                    status_cell,
                    row.id.with("status"),
                    egui::Sense::click().difference(egui::Sense::focusable_noninteractive()),
                );
                let row = row.union(status_response);
                let row_bounds =
                    egui::Rect::from_min_max(egui::pos2(left, row.rect.top()), row.rect.max);
                let highlighted =
                    selected || ui.rect_contains_pointer(row_bounds) || row.has_focus();
                let background = if selected {
                    self.theme.selection
                } else if highlighted {
                    self.theme.hover()
                } else {
                    self.theme.elevated
                };
                if highlighted {
                    ui.painter().rect_filled(
                        row_bounds,
                        ui.visuals().widgets.inactive.corner_radius,
                        background.color(),
                    );
                }
                let icon_rect = egui::Rect::from_min_size(
                    egui::pos2(rect.left() + 5.0, rect.center().y - FILE_ICON_SIZE / 2.0),
                    egui::Vec2::splat(FILE_ICON_SIZE),
                );
                FileIcon::for_name(&name.to_string_lossy()).paint(
                    ui,
                    icon_rect,
                    self.theme.muted.color(),
                );
                let painter = ui
                    .painter()
                    .with_clip_rect(row_bounds.intersect(ui.clip_rect()));
                let [r, g, b, _] = color.to_array();
                let mark_color = if selected {
                    self.theme.selection_text.color()
                } else if Theme::contrast(hedit::theme::Rgb([r, g, b]), background) >= 4.5 {
                    color
                } else {
                    self.theme.text.color()
                };
                painter.text(
                    status_cell.center(),
                    egui::Align2::CENTER_CENTER,
                    mark,
                    FontId::monospace(metrics.small),
                    mark_color,
                );
                let name_x = icon_rect.right() + 5.0;
                let name_right = (rect.right() - spacing).max(name_x);
                let name_area = egui::Rect::from_min_max(
                    egui::pos2(name_x, rect.top()),
                    egui::pos2(name_right, rect.bottom()),
                );
                let painter = painter.with_clip_rect(name_area.intersect(painter.clip_rect()));
                let galley =
                    egui::WidgetText::from(RichText::new(label.as_ref()).size(metrics.font))
                        .into_galley(
                            ui,
                            Some(egui::TextWrapMode::Truncate),
                            name_area.width(),
                            egui::TextStyle::Body,
                        );
                let directory_x = name_x + galley.size().x + 7.0;
                painter.galley(
                    egui::pos2(name_x, rect.center().y - galley.size().y / 2.0),
                    galley,
                    if selected {
                        self.theme.selection_text.color()
                    } else {
                        ui.visuals().text_color()
                    },
                );
                if let Some(dir) = file
                    .path
                    .parent()
                    .filter(|dir| list && !dir.as_os_str().is_empty() && directory_x < name_right)
                {
                    let directory = egui::WidgetText::from(
                        RichText::new(dir.to_string_lossy()).size(metrics.small),
                    )
                    .into_galley(
                        ui,
                        Some(egui::TextWrapMode::Truncate),
                        name_right - directory_x,
                        egui::TextStyle::Body,
                    );
                    painter.galley(
                        egui::pos2(directory_x, rect.center().y - directory.size().y / 2.0),
                        directory,
                        self.theme.muted.color(),
                    );
                }
                row.widget_info(|| {
                    egui::WidgetInfo::selected(
                        egui::Role::ListItem,
                        ui.is_enabled(),
                        selected,
                        format!("{accessible_name} · {status}"),
                    )
                });
                controls::focus_outline(ui, &row);
                let row = row.on_hover_text(file.original.as_ref().map_or_else(
                    || format!("{}\n{status}", file.path.display()),
                    |old| format!("{} → {}\n{status}", old.display(), file.path.display()),
                ));
                if row.clicked() || row.double_clicked() {
                    if draggable {
                        self.source_control.change_selection.click(
                            &selection,
                            ctx.input(|input| input.modifiers),
                            order,
                        );
                    }
                    self.source_control.select(ctx, selection);
                }
                if row.double_clicked() {
                    self.source_control.diff_tabs.keep_active();
                }
                let staged = kind == DiffKind::Staged;
                let action = if conflict {
                    "Stage Resolved File"
                } else if staged {
                    "Unstage Changes"
                } else {
                    "Stage Changes"
                };
                let enabled =
                    !self.source_control.pending && !self.jobs.is_running() && !self.closing;
                let can_stage = enabled && !kind.read_only();
                let mut stage = false;
                let mut discard = false;
                row.context_menu(|ui| {
                    if !kind.read_only()
                        && ui
                            .add_enabled(can_stage, egui::Button::new(action))
                            .clicked()
                    {
                        stage = true;
                        ui.close();
                    }
                    if ui.button("Open File").clicked() {
                        self.git_open_file(ctx, &file.path);
                        ui.close();
                    }
                    if ui.button("File History").clicked() {
                        self.git_file_history(ctx, file.path.clone());
                        ui.close();
                    }
                    if ui.button("Line History").clicked() {
                        self.git_line_history(ctx, file.path.clone());
                        ui.close();
                    }
                    if show_discard
                        && ui
                            .add_enabled(enabled, egui::Button::new(discard_label))
                            .on_disabled_hover_text("Wait for the current Git action")
                            .clicked()
                    {
                        discard = true;
                        ui.close();
                    }
                });
                if !kind.read_only() {
                    if show_open && ux::git_open_file_button(ui).clicked() {
                        self.git_open_file(ctx, &file.path);
                    }
                    if show_discard {
                        discard |= ux::git_discard_button(ui, discard_label, enabled).clicked();
                    }
                    let glyph = if staged { "−" } else { "+" };
                    stage |= ux::git_icon_button(ui, glyph, action, can_stage).clicked();
                }
                ui.allocate_space(egui::vec2(status_width, row_height));
                if discard {
                    self.git_request_discard(ctx, file.selection(kind.clone()));
                }
                if stage {
                    let paths = if draggable {
                        let selection = file.selection(kind.clone());
                        self.source_control.snapshot.as_ref().and_then(|snapshot| {
                            ChangeDrag {
                                root: snapshot.root.clone(),
                                selections: self
                                    .source_control
                                    .change_selection
                                    .for_row(&selection),
                            }
                            .paths_for(
                                &if staged {
                                    DiffKind::Working
                                } else {
                                    DiffKind::Staged
                                },
                                snapshot,
                            )
                        })
                    } else {
                        Some(staging_paths(file, &kind))
                    };
                    let Some(paths) = paths else { return };
                    self.git_action(
                        ctx,
                        if staged {
                            Operation::Unstage(paths)
                        } else {
                            Operation::Stage(paths)
                        },
                    );
                }
            });
        });
    }
    fn git_open_file(&mut self, ctx: &egui::Context, path: &Path) {
        if let Some(root) = &self.source_control.root {
            let path = hedit::remote::join(root, path);
            self.open_existing(ctx, path);
        }
    }

    fn git_edit_beside_diff(&mut self, ctx: &egui::Context, path: &Path) {
        if self.panes.groups() == 1 {
            self.split(1);
        }
        let current = self.panes.focused;
        let next = if current + 1 < self.panes.groups() {
            current + 1
        } else {
            current - 1
        };
        self.focus_group(next, false);
        self.git_open_file(ctx, path);
    }

    fn git_request_discard(&mut self, ctx: &egui::Context, selection: Selection) {
        let state = &mut self.source_control;
        state.select(ctx, selection.clone());
        if notebooks::is_candidate(&selection) && state.raw_notebook.as_ref() != Some(&selection) {
            state.show_raw_notebook(ctx, selection.clone());
        }
        if state.pending {
            state.discard_review = Some(selection);
        } else {
            self.git_confirm_discard(&selection);
        }
    }

    fn git_confirm_discard(&mut self, selection: &Selection) {
        let state = &self.source_control;
        if state.selection.as_ref() != Some(selection) || state.prompt.is_some() {
            return;
        }
        let Some(diff) = state.diff.as_ref().filter(|diff| !diff.patch.is_empty()) else {
            return;
        };
        self.git_confirm(
            "Discard working changes",
            format!(
                "Restore {} from the index? The current file is backed up before it is replaced.",
                selection.path.display()
            ),
            Operation::Discard {
                selection: selection.clone(),
                expected: diff.patch.clone(),
                backup: self.workspace.store.directory().join("git-backups"),
            },
        );
    }

    fn git_graph_commits(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, snapshot: &Snapshot) {
        use hedit::icons::Icon;

        ui.spacing_mut().item_spacing.y = 0.0;
        let row_height = ux::scm_row_height(ui);
        for (commit, lanes) in snapshot.commits.iter().zip(&snapshot.graph) {
            ui.push_id(&commit.oid, |ui| {
                let selected = self.source_control.commit.as_ref() == Some(&commit.oid);
                let (row, response) = ui.allocate_exact_size(
                    egui::vec2(ui.available_width(), row_height),
                    egui::Sense::click(),
                );
                if !selected && !ui.is_rect_visible(row) {
                    return;
                }
                let (fill, text) = if selected {
                    (
                        self.theme.selection.color(),
                        self.theme.selection_text.color(),
                    )
                } else if response.hovered() || response.has_focus() {
                    (self.theme.hover().color(), self.theme.text.color())
                } else {
                    (egui::Color32::TRANSPARENT, self.theme.text.color())
                };
                ui.painter().rect_filled(row, 3.0, fill);
                let lanes_width = (lanes.width as f32 * 12.0 + 8.0).min(68.0);
                let graph = egui::Rect::from_min_size(
                    egui::pos2(row.left(), row.center().y - 8.0),
                    egui::vec2(lanes_width, 16.0),
                );
                let disclosure = egui::Rect::from_center_size(
                    egui::pos2(graph.right() + 6.0, row.center().y),
                    egui::Vec2::splat(12.0),
                );
                let icon = if selected {
                    Icon::ChevronDown
                } else {
                    Icon::ChevronRight
                };
                icon.paint(ui, disclosure, text);

                let subject = egui::Rect::from_min_max(
                    egui::pos2(disclosure.right() + 3.0, row.top()),
                    egui::pos2(row.right() - 3.0, row.bottom()),
                );
                let mut subject_end = subject.right();
                if let Some(reference) = commit
                    .refs
                    .split(", ")
                    .next()
                    .filter(|part| !part.is_empty())
                {
                    let reference = reference.strip_prefix("HEAD -> ").unwrap_or(reference);
                    let galley = git_commit_galley(
                        ui,
                        RichText::new(reference).small(),
                        egui::TextWrapMode::Extend,
                    );
                    let width = (galley.size().x + 10.0).min(subject.width() * 0.36);
                    if width > 16.0 {
                        let badge = egui::Rect::from_min_size(
                            egui::pos2(subject.right() - width, row.center().y - 8.0),
                            egui::vec2(width, 16.0),
                        );
                        ui.painter()
                            .rect_filled(badge, 4.0, self.theme.elevated.color());
                        paint_git_graph_text(
                            ui,
                            badge.shrink2(egui::vec2(4.0, 0.0)),
                            galley,
                            self.theme.text.color(),
                        );
                        subject_end = badge.left() - 5.0;
                    }
                }
                let galley = git_commit_galley(
                    ui,
                    RichText::new(&commit.subject),
                    egui::TextWrapMode::Extend,
                );
                paint_git_graph_text(
                    ui,
                    egui::Rect::from_min_max(
                        subject.min,
                        egui::pos2(subject_end, subject.bottom()),
                    ),
                    galley,
                    text,
                );

                response.widget_info(|| {
                    egui::WidgetInfo::selected(
                        egui::Role::ListItem,
                        ui.is_enabled(),
                        selected,
                        &commit.subject,
                    )
                });
                controls::focus_outline(ui, &response);
                let response = response.on_hover_ui(|ui| {
                    ui.add(egui::Label::new(git_commit_galley(
                        ui,
                        RichText::new(&commit.subject).strong(),
                        egui::TextWrapMode::Wrap,
                    )));
                    ui.add(egui::Label::new(git_commit_galley(
                        ui,
                        RichText::new(&commit.author),
                        egui::TextWrapMode::Wrap,
                    )));
                    ui.weak(&commit.date);
                    if !commit.refs.is_empty() {
                        ui.add(egui::Label::new(git_commit_galley(
                            ui,
                            RichText::new(&commit.refs).small(),
                            egui::TextWrapMode::Wrap,
                        )));
                    }
                });
                let mut open = response.double_clicked();
                response.context_menu(|ui| {
                    if ui.button("Open Commit Details").clicked() {
                        open = true;
                        ui.close();
                    }
                    if ui.button("Copy Commit ID").clicked() {
                        ctx.copy_text(commit.oid.clone());
                        ui.close();
                    }
                    if ui.button("Copy Commit Subject").clicked() {
                        ctx.copy_text(commit.subject.clone());
                        ui.close();
                    }
                });
                if open {
                    self.git_inspect_commit(ctx, commit.oid.clone());
                } else if response.clicked() {
                    let state = &mut self.source_control;
                    state.commit = (!selected).then(|| commit.oid.clone());
                    state.files.clear();
                    state.body.clear();
                    if state.commit.is_some() {
                        state.request(ctx, None);
                    }
                }

                if selected && !response.clicked() && !open {
                    ui.horizontal_top(|ui| {
                        ui.add_space(disclosure.right() - row.left());
                        ui.vertical(|ui| {
                            let files = self.source_control.files.clone();
                            if files.is_empty() {
                                ui.weak(if self.source_control.pending {
                                    "Loading files..."
                                } else {
                                    "No changed files"
                                });
                            } else {
                                self.git_file_tree(
                                    ui,
                                    ctx,
                                    "commit-files",
                                    &files,
                                    DiffKind::Commit(commit.oid.clone()),
                                );
                            }
                        });
                    });
                }
                paint_graph(
                    ui,
                    lanes,
                    graph,
                    row,
                    ui.next_widget_position().y,
                    &self.theme,
                );
            });
        }
        self.git_history_footer(ui, ctx, snapshot);
    }

    fn git_history(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, snapshot: &Snapshot) {
        let filter = if self.source_control.view == View::History {
            self.source_control.filter.clone()
        } else {
            String::new()
        };
        if !filter.is_empty()
            && !snapshot
                .commits
                .iter()
                .any(|c| matches_filter(&format!("{} {} {}", c.subject, c.author, c.oid), &filter))
        {
            ui.label("No matching commits. Clear the filter to see all loaded commits.");
        }
        for (index, commit) in snapshot.commits.iter().enumerate() {
            if !matches_filter(
                &format!("{} {} {}", commit.subject, commit.author, commit.oid),
                &filter,
            ) {
                continue;
            }
            let selected = self.source_control.commit.as_ref() == Some(&commit.oid);
            ui.push_id(&commit.oid, |ui| {
                let response = egui::Frame::new()
                    .fill(if selected {
                        self.theme.selection.color()
                    } else {
                        egui::Color32::TRANSPARENT
                    })
                    .inner_margin(7.0)
                    .show(ui, |ui| {
                        ui.horizontal_top(|ui| {
                            let graph = &snapshot.graph[index];
                            let (rect, _) = ui.allocate_exact_size(
                                egui::vec2((graph.width as f32 * 12.0 + 8.0).min(84.0), 36.0),
                                egui::Sense::hover(),
                            );
                            ui.vertical(|ui| {
                                ui.add(egui::Label::new(git_commit_galley(
                                    ui,
                                    RichText::new(&commit.subject).strong(),
                                    egui::TextWrapMode::Wrap,
                                )));
                                ui.add(egui::Label::new(git_commit_galley(
                                    ui,
                                    RichText::new(format!("{} · {}", commit.author, commit.date))
                                        .small()
                                        .color(self.theme.muted.color()),
                                    egui::TextWrapMode::Wrap,
                                )));
                                if !commit.refs.is_empty() {
                                    ui.add(egui::Label::new(git_commit_galley(
                                        ui,
                                        RichText::new(&commit.refs)
                                            .small()
                                            .color(self.theme.accent.color()),
                                        egui::TextWrapMode::Wrap,
                                    )));
                                }
                            });
                            rect
                        })
                        .inner
                    });
                let graph_rect = response.inner;
                let row_rect = response.response.rect;
                if filter.is_empty() {
                    paint_graph(
                        ui,
                        snapshot.graph.get(index).unwrap(),
                        graph_rect,
                        row_rect,
                        row_rect.bottom(),
                        &self.theme,
                    );
                }
                let response = response.response;
                let click = ui.interact(
                    response.rect,
                    ui.scope_id().with("commit"),
                    egui::Sense::click(),
                );
                click.widget_info(|| {
                    egui::WidgetInfo::selected(
                        egui::Role::ListItem,
                        ui.is_enabled(),
                        selected,
                        &commit.subject,
                    )
                });
                if click.clicked() {
                    if self.source_control.view != View::History {
                        self.source_control.navigate(View::History, false);
                        self.source_control.prepare_inspection_view();
                    }
                    self.source_control.show_review();
                }
                if click.clicked() && !selected {
                    self.source_control.commit = Some(commit.oid.clone());
                    self.source_control.selection = None;
                    self.source_control.diff = None;
                    self.source_control.clear_line_selection();
                    self.source_control.files.clear();
                    self.source_control.body.clear();
                    self.source_control.request(ctx, None);
                }
            });
        }
        self.git_history_footer(ui, ctx, snapshot);
    }

    fn git_history_footer(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, snapshot: &Snapshot) {
        if snapshot.commits.len() >= self.source_control.limit
            && self.source_control.limit < 2000
            && controls::secondary_button(ui, "Load more commits", true).clicked()
        {
            self.source_control.limit += 200;
            self.source_control.request(ctx, None);
        }
        if snapshot.unborn {
            ui.label("No commits yet.");
        }
    }
    fn git_branches(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, snapshot: &Snapshot) {
        if controls::secondary_button(ui, "New branch…", true).clicked() {
            self.source_control.prompt = Some(Prompt::Branch(String::new()));
        }
        self.git_branch_from_menu(ui, snapshot);
        self.git_worktree_commands(ui, ctx, snapshot);
        ui.add_space(8.0);
        let filter = self.source_control.filter.clone();
        for remote in [false, true] {
            ui.strong(if remote {
                "Remote branches"
            } else {
                "Local branches"
            });
            for branch in snapshot
                .branches
                .iter()
                .filter(|b| b.remote == remote && matches_filter(&b.name, &filter))
            {
                ui.push_id(&branch.reference, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(if branch.current { "●" } else { "○" }).color(self.theme.accent.color()));
                        ui.label(RichText::new(&branch.name).strong()).on_hover_text(format!("{}\n{}", branch.oid, branch.upstream));
                        ui.menu_button("…", |ui| {
                            self.git_branch_extra_actions(ui, ctx, snapshot, branch);
                            if !branch.current && ui.button(if remote { if snapshot.branches.iter().any(|local| !local.remote && local.upstream == branch.reference) { "Switch tracking branch" } else { "Create tracking branch…" } } else { "Switch branch" }).clicked() {
                                if remote { self.git_track_remote(ctx, snapshot, branch); } else { self.git_action(ctx, Operation::Switch(branch.name.clone())); } ui.close();
                            }
                            if ui.button("Compare with current branch").clicked() {
                                self.git_start_comparison(ctx, branch.reference.clone(), "HEAD".into()); ui.close();
                            }
                            if ui.button("View branch history").clicked() {
                                self.git_branch_history(ctx, branch.reference.clone()); ui.close();
                            }
                            if !branch.current && ui.button("Rebase current branch onto this…").clicked() {
                                self.git_confirm("Rebase current branch", format!("Replay {} onto {}? This rewrites commit IDs. Git stops for conflicts; Continue and Abort are available in Changes.", snapshot.branch, branch.name), Operation::Rebase(branch.reference.clone())); ui.close();
                            }
                            if !remote && ui.button("Rename branch…").clicked() {
                                self.source_control.prompt = Some(Prompt::Named { action: inspect::NamedAction::Rename(branch.name.clone()), name: branch.name.clone(), message: String::new() }); ui.close();
                            }
                            if remote && snapshot.branch != "(detached)" && ui.button("Set as upstream…").clicked() {
                                self.git_confirm("Set upstream", format!("Track {} from {}? Pull uses this upstream.", branch.name, snapshot.branch), Operation::SetUpstream { branch: snapshot.branch.clone(), upstream: branch.reference.clone() }); ui.close();
                            }
                            if !branch.current && ui.button("Merge into current branch…").clicked() {
                                self.git_confirm("Merge branch", format!("Merge {} into {}? Git will stop if there are conflicts.", branch.name, snapshot.branch), Operation::Merge(branch.reference.clone())); ui.close();
                            }
                            if !branch.current && !remote && ui.button("Delete branch…").clicked() {
                                self.git_confirm("Delete branch", format!("Delete {}? Git will refuse if it contains unmerged commits.", branch.name), Operation::DeleteBranch(branch.name.clone())); ui.close();
                            }
                        });
                    });
                });
            }
            ui.add_space(12.0);
        }
        ui.strong("Remotes");
        for remote in &snapshot.remotes {
            ui.horizontal_wrapped(|ui| {
                ui.label(remote);
                if controls::compact_button(ui, "Remove…").clicked() { self.git_confirm("Remove remote", format!("Remove the configuration and tracking references for {remote}? The remote server is unchanged."), Operation::RemoveRemote(remote.clone())); }
            });
        }
        if controls::secondary_button(ui, "Add remote…", true).clicked() {
            self.source_control.prompt = Some(Prompt::Remote {
                name: "origin".into(),
                url: String::new(),
            });
        }
    }
    fn git_stashes(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, snapshot: &Snapshot) {
        let blocked = if snapshot.unborn {
            Some("Create the first commit before stashing changes.")
        } else if snapshot.operation.is_some() || snapshot.files.iter().any(|file| file.conflict) {
            Some("Finish the current Git operation before stashing changes.")
        } else if snapshot.files.is_empty() {
            Some("There are no changes to stash.")
        } else {
            None
        };
        if controls::primary_button(ui, &self.theme, "Stash changes…", blocked.is_none())
            .on_disabled_hover_text(blocked.unwrap_or_default())
            .clicked()
        {
            self.source_control.prompt = Some(Prompt::Stash(String::new()));
        }
        ui.menu_button("Stash options", |ui| self.git_stash_modes(ui, snapshot));
        ui.add_space(8.0);
        let filter = self.source_control.filter.clone();
        let mut stashes = snapshot
            .stashes
            .iter()
            .filter(|stash| {
                matches_filter(&stash.subject, &filter) || matches_filter(&stash.name, &filter)
            })
            .peekable();
        if stashes.peek().is_none() {
            ui.label(if snapshot.stashes.is_empty() {
                "No stashed changes."
            } else {
                "No matching stashes."
            });
        }
        for stash in stashes {
            ui.push_id(&stash.name, |ui| {
                ui.strong(&stash.name);
                ui.add(egui::Label::new(&stash.subject).wrap());
                ui.horizontal_wrapped(|ui| {
                    if controls::secondary_button(ui, "Preview", true).clicked() {
                        self.git_preview_stash(ctx, stash.clone());
                    }
                    self.git_pop_stash(ui, ctx, stash);
                    if controls::secondary_button(ui, "Apply", true)
                        .on_hover_text(
                            "Restore saved changes and their index state; keep the stash",
                        )
                        .clicked()
                    {
                        self.git_action(ctx, Operation::ApplyStash(stash.oid.clone()));
                    }
                    if controls::destructive_button(ui, &self.theme, "Drop…", true).clicked() {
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
                ui.separator();
            });
        }
    }
    pub(super) fn source_control_editor(&mut self, root: &mut egui::Ui) {
        let context = root.ctx().clone();
        let ctx = &context;
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(self.theme.background.color())
                    .inner_margin(14.0),
            )
            .show(root, |ui| self.source_control_contents(ui));
        self.git_prompt(ctx);
    }
    pub(super) fn source_control_contents(&mut self, ui: &mut egui::Ui) {
        let ctx = &ui.ctx().clone();
        if self.source_control.snapshot_is_summary {
            ui.label("Loading Git review…");
            return;
        }
        if self.git_review_shows_commit_editor() {
            self.git_commit_editor(ui, ctx);
            return;
        }
        let theme = self.theme.clone();
        let reviewing_changes =
            self.source_control.view == View::Changes && self.source_control.selection.is_some();
        if reviewing_changes {
            self.git_activity(ui);
        } else {
            ui.horizontal(|ui| {
                ui.heading(inspect::view_name(self.source_control.view));
                self.git_activity(ui);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.toggle_value(&mut self.source_control.output_open, "Git output");
                });
            });
        }
        self.git_feedback(ui, ctx);
        if !reviewing_changes {
            ui.separator();
        }
        if self.source_control.trust_required().is_some() {
            if !self.git_sidebar_visible() {
                self.git_trust_prompt(ui, ctx);
            }
            return;
        }
        if !reviewing_changes {
            self.git_review_navigation(ui, ctx);
        }
        if self.source_control.view == View::History {
            if let Some(oid) = self.source_control.commit.clone() {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(&oid[..8])
                            .monospace()
                            .size(11.0)
                            .color(theme.muted.color()),
                    )
                    .on_hover_text(&oid);
                    if controls::compact_button(ui, "Copy ID").clicked() {
                        ui.ctx().copy_text(oid.clone());
                    }
                    ui.add_enabled_ui(!self.source_control.pending, |ui| {
                        if controls::compact_button(ui, "Cherry-pick…").clicked() {
                            self.git_confirm(
                                "Cherry-pick commit",
                                format!("Apply commit {} to the current branch?", &oid[..8]),
                                Operation::CherryPick(oid.clone()),
                            );
                        }
                        if controls::compact_button(ui, "Revert…").clicked() {
                            self.git_confirm(
                                "Revert commit",
                                format!("Create a new commit that reverses {}?", &oid[..8]),
                                Operation::Revert(oid.clone()),
                            );
                        }
                        ui.menu_button("More…", |ui| {
                            if ui.button("Branch here…").clicked() {
                                self.git_name_at(inspect::NamedAction::Branch(oid.clone()));
                                ui.close();
                            }
                            if ui.button("Tag…").clicked() {
                                self.git_name_at(inspect::NamedAction::Tag(oid.clone()));
                                ui.close();
                            }
                            if ui.button("Compare with HEAD").clicked() {
                                self.git_start_comparison(ctx, oid.clone(), "HEAD".into());
                                ui.close();
                            }
                        });
                    });
                });
                egui::ScrollArea::vertical()
                    .id_salt("git-commit-body")
                    .max_height(100.0)
                    .show(ui, |ui| {
                        let message = git_commit_galley(
                            ui,
                            RichText::new(&self.source_control.body),
                            egui::TextWrapMode::Wrap,
                        );
                        ui.add(egui::Label::new(message).selectable(true));
                    });
                ui.separator();
                if self.git_commit_patches(ui, ctx, &oid) {
                    return;
                }
                if ui.available_width() >= 640.0 {
                    egui::Panel::left("git-commit-files")
                        .default_size(210.0)
                        .min_size(140.0)
                        .max_size(ui.available_width() * 0.4)
                        .resizable(true)
                        .show(ui, |ui| {
                            self.git_commit_files(ui, ctx, &oid);
                        });
                } else {
                    egui::CollapsingHeader::new(format!(
                        "Files · {}",
                        self.source_control.files.len()
                    ))
                    .id_salt("git-compact-commit-files")
                    .default_open(true)
                    .show(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt("git-compact-file-scroll")
                            .max_height(140.0)
                            .show(ui, |ui| {
                                self.git_commit_files(ui, ctx, &oid);
                            });
                    });
                    ui.separator();
                }
            }
        }
        if self.source_control.view == View::Blame {
            self.git_blame_canvas(ui, ctx);
        } else {
            self.git_diff_canvas(ui, ctx);
        }
    }
    fn git_activity(&mut self, ui: &mut egui::Ui) {
        if let Some(activity) = self.source_control.ux.activity {
            ui.horizontal_wrapped(|ui| {
                ui.spinner();
                ui.label(RichText::new(activity).color(self.theme.muted.color()));
                if controls::compact_button(ui, "Cancel").clicked() {
                    self.source_control.cancel.store(true, Ordering::Relaxed);
                }
            });
        }
    }
    fn git_sidebar_feedback(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if !self.source_control.open {
            self.git_feedback(ui, ctx);
        }
    }
    fn git_feedback(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        self.git_review_feedback(ui, ctx);
        if let Some(error) = self.source_control.error.clone() {
            let color = self.theme.error.color();
            egui::Frame::new()
                .fill(color.gamma_multiply(0.10))
                .inner_margin(8.0)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        notifications::Kind::Error.marker(ui, &self.theme);
                        ui.strong("Git error");
                        if !self.source_control.output.is_empty() {
                            ui.toggle_value(&mut self.source_control.output_open, "Git output");
                        }
                        if controls::close_button(ui, "Dismiss Git message").clicked() {
                            self.source_control.error = None;
                        }
                    });
                    egui::ScrollArea::vertical()
                        .id_salt("git-error")
                        .max_height(92.0)
                        .show(ui, |ui| {
                            ui.add(egui::Label::new(error).wrap().selectable(true));
                        });
                });
        }
        if self.source_control.output_open {
            egui::ScrollArea::vertical()
                .id_salt("git-output")
                .max_height(150.0)
                .stick_to_bottom(true)
                .show(ui, |ui| {
                    for text in &self.source_control.output {
                        ui.add(
                            egui::Label::new(RichText::new(text).monospace().size(11.0))
                                .wrap()
                                .selectable(true),
                        );
                        ui.separator();
                    }
                });
        }
    }
    fn git_commit_files(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, oid: &str) {
        self.git_tree_controls(ui);
        bidi_view::prose_field(ui, &mut self.source_control.commit_file_filter, |edit| {
            edit.hint_text("Filter files…").desired_width(f32::INFINITY)
        });
        ui.add_enabled_ui(self.source_control.ux.activity.is_none(), |ui| {
            self.git_file_tree(
                ui,
                ctx,
                "commit-files",
                &self.source_control.files.clone(),
                DiffKind::Commit(oid.into()),
            );
        });
    }
    fn git_stage_file_button(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        selection: &Selection,
    ) {
        let staged = selection.kind == DiffKind::Staged;
        let label = if staged { "Unstage file" } else { "Stage file" };
        if controls::compact_button(ui, label).clicked() {
            let paths = self
                .source_control
                .snapshot
                .as_ref()
                .and_then(|s| s.files.iter().find(|f| f.path == selection.path))
                .map_or_else(
                    || vec![selection.path.clone()],
                    |file| staging_paths(file, &selection.kind),
                );
            self.git_action(
                ctx,
                if staged {
                    Operation::Unstage(paths)
                } else {
                    Operation::Stage(paths)
                },
            );
        }
    }

    fn git_diff_canvas(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let theme = self.theme.clone();
        let Some(selection) = self.source_control.selection.clone() else {
            self.git_empty_review(ui, ctx);
            return;
        };
        let pending = self.source_control.pending
            || self.jobs.is_running()
            || self.closing
            || self.source_control.prompt.is_some();
        let alternate = self
            .source_control
            .snapshot
            .as_ref()
            .and_then(|snapshot| match selection.kind {
                DiffKind::Working | DiffKind::Untracked => snapshot
                    .files
                    .iter()
                    .any(|file| file.path == selection.path && file.staged())
                    .then_some(DiffKind::Staged),
                DiffKind::Staged => snapshot
                    .files
                    .iter()
                    .find(|file| file.path == selection.path && file.working())
                    .map(|file| {
                        if file.untracked() {
                            DiffKind::Untracked
                        } else {
                            DiffKind::Working
                        }
                    }),
                _ => None,
            });
        let mut next = None;
        ui.horizontal_wrapped(|ui| {
            let path = selection.original.as_ref().map_or_else(
                || selection.path.display().to_string(),
                |original| format!("{} → {}", original.display(), selection.path.display()),
            );
            ui.label(RichText::new(path).strong());
            if let Some(alternate) = alternate {
                ui.add_enabled_ui(!pending, |ui| {
                    let staged = selection.kind == DiffKind::Staged;
                    if ui.selectable_label(staged, "Staged").clicked() && !staged {
                        next = Some(alternate.clone());
                    }
                    if ui.selectable_label(!staged, "Unstaged").clicked() && staged {
                        next = Some(alternate);
                    }
                });
            } else {
                ui.label(
                    RichText::new(match selection.kind {
                        DiffKind::Staged => "Staged changes",
                        DiffKind::Commit(_) => "Commit ↔ parent",
                        DiffKind::Compare { .. } => "Base ↔ head",
                        DiffKind::Untracked => "Untracked file",
                        DiffKind::Working => "Unstaged changes",
                        DiffKind::Conflict => "Merge conflict",
                    })
                    .size(10.0)
                    .color(theme.muted.color()),
                );
            }
            if self.source_control.view == View::Changes {
                self.git_review_navigation(ui, ctx);
            }
            if controls::compact_button(ui, "Open file").clicked() {
                self.git_open_file(ctx, &selection.path);
            }
            if matches!(selection.kind, DiffKind::Working | DiffKind::Untracked)
                && controls::compact_button_enabled(ui, "Edit beside diff", !pending).clicked()
            {
                self.git_edit_beside_diff(ctx, &selection.path);
            }
            if notebooks::is_candidate(&selection) {
                let raw = self.source_control.raw_notebook.as_ref() == Some(&selection);
                if ui.selectable_label(!raw, "Notebook diff").clicked() && raw {
                    self.source_control.raw_notebook = None;
                }
                if ui.selectable_label(raw, "Raw diff").clicked() && !raw {
                    self.source_control
                        .show_raw_notebook(ctx, selection.clone());
                }
            }
            if self.source_control.view == View::Changes {
                ui.toggle_value(&mut self.source_control.output_open, "Git output");
            }
        });
        if let Some(kind) = next {
            if let Some(file) = self.source_control.snapshot.as_ref().and_then(|snapshot| {
                snapshot.files.iter().find(|file| {
                    file.path == selection.path
                        && match kind {
                            DiffKind::Staged => file.staged(),
                            DiffKind::Untracked => file.untracked(),
                            _ => file.working() && !file.untracked(),
                        }
                })
            }) {
                self.source_control.select(ctx, file.selection(kind));
            }
            return;
        }
        if notebooks::is_candidate(&selection)
            && self.source_control.raw_notebook.as_ref() != Some(&selection)
        {
            self.notebook_diff_canvas(ui, ctx, &selection, pending);
            return;
        }
        let Some(diff) = self.source_control.diff.clone() else {
            ui.label(if self.source_control.pending {
                "Loading diff…"
            } else {
                "Diff unavailable. Refresh or choose another file."
            });
            return;
        };
        if let Some(conflict) = &diff.conflict {
            self.git_conflict_canvas(ui, ctx, &selection, conflict);
            return;
        }
        self.source_control.diff_view.prepare(
            self.source_control.root.as_deref(),
            &selection,
            &diff,
        );
        if !self.transient_overlay_open() && !egui::Popup::is_any_open(ctx) {
            self.source_control.diff_view.handle_keys(ctx, &diff);
        }
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(format!("+{}", diff.additions)).color(status_color('A', &theme)),
            );
            ui.label(
                RichText::new(format!("−{}", diff.deletions)).color(status_color('D', &theme)),
            );
            ui.add_enabled_ui(!pending, |ui| {
                if !selection.kind.read_only() {
                    self.git_stage_file_button(ui, ctx, &selection);
                    if selection.kind == DiffKind::Working
                        && !diff.patch.is_empty()
                        && controls::compact_button(ui, "Discard working changes…").clicked()
                    {
                        self.git_confirm_discard(&selection);
                    }
                }
            });
            if controls::compact_button(ui, "Copy diff").clicked() {
                ui.ctx().copy_text(diff.patch.clone());
            }
            self.source_control.diff_view.layout_controls(ui);
            self.source_control.diff_view.navigation_controls(ui, &diff);
        });
        self.git_line_actions(ui, ctx, &selection, &diff, pending);
        ui.separator();
        if diff.lines.is_empty() {
            ui.label("No changes in this comparison. Refresh or choose another file.");
            return;
        }
        if self.source_control.diff_view.accessible_canvas(ui, &diff) {
            return;
        }
        if self.source_control.diff_view.split(ui.available_width()) {
            self.git_split_diff(ui, ctx, &selection, &diff, pending);
            return;
        }
        let text_style = self.git_text_style(ui, &selection.path);
        let font = text_style.font.id();
        let height = text_style.font.row_height(ui);
        let gutter = text_style
            .font
            .gutter_width(diff_view::last_line(&diff), self.settings.line_numbers);
        let text_left = gutter * 2.0 + 28.0;
        let wide = diff.max_line_chars as f32 * font.size * 0.65 + text_left;
        let visible = self.source_control.diff_view.visible_rows(false);
        let count = visible.as_ref().map_or(diff.lines.len(), |rows| rows.len());
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let scroll = egui::ScrollArea::both()
                .id_salt((
                    "git-diff-canvas",
                    &selection.path,
                    format!("{:?}", selection.kind),
                ))
                .auto_shrink([false, false]);
            self.source_control
                .diff_view
                .scroll_area(scroll, &diff, false, height)
                .show_rows(ui, height, count, |ui, rows| {
                    ui.set_min_width(ui.available_width().max(wide));
                    for row in rows {
                        let row = visible.as_ref().map_or(row, |indices| indices[row]);
                        let line = &diff.lines[row];
                        let (rect, response) = ui.allocate_exact_size(
                            egui::vec2(ui.available_width(), height),
                            egui::Sense::click(),
                        );
                        let color = match line.kind {
                            '+' => status_color('A', &theme),
                            '-' => status_color('D', &theme),
                            '@' => theme.accent.color(),
                            _ => theme.text.color(),
                        };
                        if let Some(fill) = diff_view::line_background(line.kind, &theme) {
                            ui.painter().rect_filled(rect, 0.0, fill);
                        }
                        ui.painter().rect_filled(
                            egui::Rect::from_min_size(
                                egui::pos2(ui.clip_rect().left(), rect.top()),
                                egui::vec2(gutter * 2.0, height),
                            ),
                            0.0,
                            theme.background.color(),
                        );
                        let selected = self.git_diff_line_selection(
                            ui,
                            &response,
                            &diff,
                            row,
                            pending,
                            ui.clip_rect().left() + gutter * 2.0,
                        );
                        self.source_control
                            .diff_view
                            .focus_visual_line(&response, row);
                        if self.source_control.diff_view.is_current_hunk(line) {
                            ui.painter().rect_filled(
                                rect,
                                0.0,
                                theme.accent.color().gamma_multiply(0.13),
                            );
                        }
                        let left = ui.clip_rect().left();
                        let code_left = rect.left() + text_left;
                        let center = rect.center().y;
                        for (offset, number) in
                            [(gutter - 6.0, line.old), (gutter * 2.0 - 6.0, line.new)]
                        {
                            if let Some(number) = number.filter(|_| gutter > 0.0) {
                                ui.painter().text(
                                    egui::pos2(left + offset, center),
                                    egui::Align2::RIGHT_CENTER,
                                    number.to_string(),
                                    text_style.font.gutter_font(),
                                    theme.muted.color(),
                                );
                            }
                        }
                        ui.painter().line_segment(
                            [
                                egui::pos2(left + gutter * 2.0, rect.top()),
                                egui::pos2(left + gutter * 2.0, rect.bottom()),
                            ],
                            egui::Stroke::new(1.0_f32, theme.border.color()),
                        );
                        if matches!(line.kind, '+' | '-') {
                            ui.painter().text(
                                egui::pos2(left + gutter * 2.0 + 6.0, center),
                                egui::Align2::LEFT_CENTER,
                                line.kind,
                                font.clone(),
                                if selected {
                                    theme.selection_text.color()
                                } else {
                                    color
                                },
                            );
                        }
                        diff_view::paint_text(
                            ui,
                            &theme,
                            line,
                            diff_view::TextStyle {
                                selected,
                                ..text_style
                            },
                            egui::Rect::from_min_max(
                                egui::pos2(left + text_left, rect.top()),
                                rect.max,
                            ),
                            code_left,
                        );
                        if let Some(hunk) = line.hunk.filter(|_| line.kind == '@') {
                            let button = egui::Rect::from_min_size(
                                egui::pos2(ui.clip_rect().right() - 120.0, rect.top()),
                                egui::vec2(112.0, height),
                            );
                            self.git_hunk_action(
                                ui,
                                ctx,
                                &selection,
                                &diff,
                                (hunk, button),
                                pending,
                            );
                        }
                        self.git_diff_line_menu(&response, row, &selection, &diff, pending);
                    }
                });
        });
    }
    pub(super) fn git_prompt(&mut self, ctx: &egui::Context) {
        let Some(mut prompt) = self.source_control.prompt.take() else {
            self.source_control.ux.prompt_visible = false;
            return;
        };
        let first = !self.source_control.ux.prompt_visible;
        self.source_control.ux.prompt_visible = true;
        let title = match &prompt {
            Prompt::Repository(prompt) => prompt.title(),
            Prompt::Confirm { title, .. } => title.as_str(),
            Prompt::Branch(_) => "Create branch",
            Prompt::Named { action, .. } => action.title(),
            Prompt::Stash(_) => "Stash changes",
            Prompt::Clone { .. } => "Clone repository",
            Prompt::Remote { .. } => "Add remote",
        }
        .to_owned();
        let mut choice = controls::Choice::None;
        let dialog = egui::Id::unique("git-prompt");
        egui::Modal::new(dialog).show(ctx, |ui| {
            ui.set_width(410.0_f32.min(ctx.viewport_rect().width() - 48.0));
            controls::name_dialog(ui, &title);
            ui.strong(title);
            ui.add_space(10.0);
            let submit = ui.input_mut(|input| {
                if !matches!(prompt, Prompt::Confirm { .. }) {
                    return input.consume_key(Modifiers::COMMAND, Key::Enter);
                }
                // A held commit shortcut can deliver repeats after the dialog
                // opens. Only a fresh press in a mounted dialog can confirm.
                let mut submit = false;
                input.events.retain(|event| match event {
                    egui::Event::Key {
                        key: Key::Enter,
                        pressed: true,
                        repeat,
                        modifiers,
                        ..
                    } if modifiers.matches_exact(Modifiers::COMMAND) => {
                        submit |= !first && !repeat;
                        false
                    }
                    _ => true,
                });
                submit
            });
            choice = match &mut prompt {
                Prompt::Repository(prompt) => prompt.show(ui, ctx, &self.theme, first, submit),
                Prompt::Confirm {
                    detail,
                    operation: op,
                    ..
                } => {
                    egui::ScrollArea::vertical()
                        .max_height((ctx.content_rect().height() * 0.45).min(260.0))
                        .show(ui, |ui| {
                            ui.add(egui::Label::new(detail.as_str()).wrap());
                            if let Operation::StageCommit { paths, .. } = op {
                                for path in paths {
                                    ui.add(egui::Label::new(path.display().to_string()).wrap());
                                }
                            }
                        });
                    ui.add_space(12.0);
                    controls::review_buttons(ui, first, submit, |ui| {
                        let label = ux::action_text(op).confirm;
                        match op {
                            Operation::Discard { .. }
                            | Operation::DiscardLines { .. }
                            | Operation::DropStash { .. }
                            | Operation::DeleteTag { .. }
                            | Operation::DeleteBranch(_)
                            | Operation::RemoveRemote(_)
                            | Operation::Resolve { .. }
                            | Operation::Abort(_) => {
                                controls::destructive_button(ui, &self.theme, label, true)
                            }
                            _ => controls::primary_button(ui, &self.theme, label, true),
                        }
                    })
                }
                Prompt::Branch(name) | Prompt::Stash(name) => {
                    let entered = git_prompt_input(
                        ui,
                        ctx,
                        name,
                        "git-prompt-name",
                        "Name or description",
                        first,
                    );
                    let ready = !name.trim().is_empty();
                    ui.add_space(10.0);
                    controls::dialog_buttons(ui, &self.theme, "Create", ready, entered || submit)
                }
                Prompt::Named {
                    action,
                    name,
                    message,
                } => {
                    ui.label(action.description());
                    let entered = git_prompt_input(ui, ctx, name, "git-prompt-name", "Name", first);
                    let tag = matches!(action, inspect::NamedAction::Tag(_));
                    if tag {
                        let id = ui.make_persistent_id("git-tag-message");
                        let field =
                            bidi_view::multiline(ui, message, id, egui::TextStyle::Body, |edit| {
                                edit.hint_text("Tag message")
                                    .desired_rows(3)
                                    .desired_width(f32::INFINITY)
                            });
                        if entered {
                            field.request_focus();
                        }
                    }
                    let ready = !name.trim().is_empty() && (!tag || !message.trim().is_empty());
                    controls::dialog_buttons(
                        ui,
                        &self.theme,
                        action.button(),
                        ready,
                        submit || (entered && !tag),
                    )
                }
                Prompt::Clone { url, destination } => {
                    ui.label("Repository URL or local path");
                    let next =
                        git_prompt_input(ui, ctx, url, "git-clone-url", "URL or local path", first);
                    ui.label("Full path to a new destination folder");
                    let entered = git_prompt_input(
                        ui,
                        ctx,
                        destination,
                        "git-clone-destination",
                        "New destination folder",
                        next,
                    );
                    let ready = !url.trim().is_empty() && !destination.trim().is_empty();
                    controls::dialog_buttons(ui, &self.theme, "Clone", ready, entered || submit)
                }
                Prompt::Remote { name, url } => {
                    ui.label("Remote name");
                    let next =
                        git_prompt_input(ui, ctx, name, "git-remote-name", "Remote name", first);
                    ui.label("Remote URL");
                    let entered =
                        git_prompt_input(ui, ctx, url, "git-remote-url", "Remote URL", next);
                    let ready = !name.trim().is_empty() && !url.trim().is_empty();
                    controls::dialog_buttons(
                        ui,
                        &self.theme,
                        "Add remote",
                        ready,
                        entered || submit,
                    )
                }
            };
        });
        if choice == controls::Choice::None {
            self.source_control.prompt = Some(prompt);
            return;
        }
        self.source_control.ux.prompt_visible = false;
        if choice == controls::Choice::Cancel {
            self.restore_transient_focus(ctx, overlays::Overlay::GitPrompt);
            return;
        }
        let (op, after) = match &prompt {
            Prompt::Confirm {
                operation, after, ..
            } => (operation.clone(), after.as_deref().cloned()),
            Prompt::Repository(prompt) => (prompt.operation(), None),
            Prompt::Named {
                action,
                name,
                message,
            } => (action.operation(name.trim(), message), None),
            Prompt::Branch(name) => (Operation::CreateBranch(name.trim().into()), None),
            Prompt::Stash(name) => (Operation::Stash(name.trim().into()), None),
            Prompt::Clone { url, destination } => {
                self.git_clone(ctx, url.trim().into(), PathBuf::from(destination.trim()));
                return;
            }
            Prompt::Remote { name, url } => (
                Operation::AddRemote {
                    name: name.trim().into(),
                    url: url.trim().into(),
                },
                None,
            ),
        };
        self.git_action_then(ctx, op, after);
    }
    fn git_split_diff(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        selection: &Selection,
        diff: &Diff,
        pending: bool,
    ) {
        let theme = self.theme.clone();
        let text_style = self.git_text_style(ui, &selection.path);
        let font = text_style.font.id();
        let height = text_style.font.row_height(ui);
        let gutter = text_style
            .font
            .gutter_width(diff_view::last_line(diff), self.settings.line_numbers);
        ui.columns(2, |columns| {
            columns[0].label(RichText::new("Before").small().color(theme.muted.color()));
            columns[1].label(RichText::new("After").small().color(theme.muted.color()));
        });
        let half = (ui.available_width() / 2.0).max(260.0);
        let text_left = gutter + 12.0;
        let wide = diff.max_line_chars as f32 * font.size * 0.65 + text_left;
        let visible = self.source_control.diff_view.visible_rows(true);
        let count = visible
            .as_ref()
            .map_or(diff.split_rows.len(), |rows| rows.len());
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let scroll = egui::ScrollArea::both()
                .id_salt((
                    "git-split-diff",
                    &selection.path,
                    format!("{:?}", selection.kind),
                ))
                .auto_shrink([false, false]);
            self.source_control
                .diff_view
                .scroll_area(scroll, diff, true, height)
                .show_rows(ui, height, count, |ui, rows| {
                    ui.set_min_width((wide + half).max(half * 2.0));
                    for row in rows {
                        let row = visible.as_ref().map_or(row, |indices| indices[row]);
                        let (old, new) = diff.split_rows[row];
                        let (rect, _) = ui.allocate_exact_size(
                            egui::vec2(ui.available_width(), height),
                            egui::Sense::hover(),
                        );
                        for (column, index) in [(0, old), (1, new)] {
                            let scroll = rect.left() - ui.clip_rect().left();
                            let cell = egui::Rect::from_min_size(
                                egui::pos2(
                                    ui.clip_rect().left() + column as f32 * half,
                                    rect.top(),
                                ),
                                egui::vec2(half, height),
                            );
                            let Some(index) = index else {
                                ui.painter()
                                    .rect_filled(cell, 0.0, theme.background.color());
                                continue;
                            };
                            let line = &diff.lines[index];
                            if let Some(fill) = diff_view::line_background(line.kind, &theme) {
                                ui.painter().rect_filled(cell, 0.0, fill);
                            }
                            ui.painter().rect_filled(
                                egui::Rect::from_min_size(cell.min, egui::vec2(gutter, height)),
                                0.0,
                                theme.background.color(),
                            );
                            let response = ui.interact(
                                cell,
                                ui.scope_id().with(("diff-cell", row, column)),
                                egui::Sense::click(),
                            );
                            let selected = self.git_diff_line_selection(
                                ui,
                                &response,
                                diff,
                                index,
                                pending,
                                cell.left() + gutter,
                            );
                            if column == 1 || new.is_none() {
                                self.source_control
                                    .diff_view
                                    .focus_visual_line(&response, index);
                            }
                            if self.source_control.diff_view.is_current_hunk(line) {
                                ui.painter().rect_filled(
                                    cell,
                                    0.0,
                                    theme.accent.color().gamma_multiply(0.13),
                                );
                            }
                            let number = if column == 0 { line.old } else { line.new };
                            if let Some(number) = number.filter(|_| gutter > 0.0) {
                                ui.painter().text(
                                    egui::pos2(cell.left() + gutter - 6.0, cell.center().y),
                                    egui::Align2::RIGHT_CENTER,
                                    number.to_string(),
                                    text_style.font.gutter_font(),
                                    theme.muted.color(),
                                );
                            }
                            diff_view::paint_text(
                                ui,
                                &theme,
                                line,
                                diff_view::TextStyle {
                                    selected,
                                    ..text_style
                                },
                                egui::Rect::from_min_max(
                                    egui::pos2(cell.left() + text_left - 5.0, cell.top()),
                                    cell.max,
                                ),
                                cell.left() + text_left + scroll,
                            );
                            self.git_diff_line_menu(&response, index, selection, diff, pending);
                            if let Some(hunk) =
                                line.hunk.filter(|_| column == 1 && line.kind == '@')
                            {
                                let button = egui::Rect::from_min_size(
                                    egui::pos2(ui.clip_rect().right() - 120.0, cell.top()),
                                    egui::vec2(112.0, height),
                                );
                                self.git_hunk_action(
                                    ui,
                                    ctx,
                                    selection,
                                    diff,
                                    (hunk, button),
                                    pending,
                                );
                            }
                        }
                        ui.painter().line_segment(
                            [
                                egui::pos2(ui.clip_rect().left() + half, rect.top()),
                                egui::pos2(ui.clip_rect().left() + half, rect.bottom()),
                            ],
                            egui::Stroke::new(1.0_f32, theme.border.color()),
                        );
                    }
                });
        });
    }
    fn git_conflict_canvas(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        selection: &Selection,
        conflict: &git::Conflict,
    ) {
        ui.label("Review both sides, then open the file to combine changes. Save and stage the resolved result.");
        let rebase = self
            .source_control
            .snapshot
            .as_ref()
            .and_then(|s| s.operation.as_deref())
            == Some("Rebase in progress");
        if rebase {
            ui.label(RichText::new("During rebase, Current is the branch being rebased onto; Incoming is the commit being replayed.").small().color(self.theme.muted.color()));
        }
        let enabled = !self.source_control.pending && self.source_control.prompt.is_none();
        ui.add_enabled_ui(enabled, |ui| { ui.horizontal_wrapped(|ui| {
            if controls::secondary_button(ui, "Open to resolve", true).clicked() { self.git_open_file(ctx, &selection.path); }
            if let Some(root) = self.source_control.root.as_ref().filter(|_| self.workspace.remote.is_none()) {
                if controls::secondary_button(ui, "Resolve conflict blocks…", true).clicked() {
                    self.resolve_conflict_blocks(ctx, root.clone(), selection.clone(), conflict);
                }
            }
            for (ours, label, content) in [(true,"Use Current…",&conflict.ours),(false,"Use Incoming…",&conflict.theirs)] {
                if controls::secondary_button(ui, label, content.is_some()).clicked() {
                    self.git_confirm("Replace conflict file", format!("Replace {} with the complete {} version? The working file is backed up first. Review and stage it afterward to mark it resolved.", selection.path.display(),if ours { "Current" } else { "Incoming" }), Operation::Resolve { selection: selection.clone(), ours, expected: conflict.expected.clone(), backup: self.workspace.store.directory().join("git-backups") });
                }
            }
            if controls::secondary_button(ui, "Stage resolved file", true).clicked() { self.git_action(ctx, Operation::Stage(vec![selection.path.clone()])); }
        }); });
        ui.separator();
        let text_style = self.git_text_style(ui, &selection.path);
        let theme = self.theme.clone();
        if let Some(base) = &conflict.base {
            ui.collapsing("Common ancestor", |ui| {
                conflict_text(ui, "base", base, 110.0, &theme, text_style);
            });
        }
        let height = ui.available_height();
        if ui.available_width() > 660.0 {
            ui.columns(2, |columns| {
                for (index, label, text) in [
                    (0, "Current · ours", &conflict.ours),
                    (1, "Incoming · theirs", &conflict.theirs),
                ] {
                    columns[index].strong(label);
                    conflict_text(
                        &mut columns[index],
                        label,
                        text.as_deref().unwrap_or("File deleted on this side."),
                        height - 28.0,
                        &theme,
                        text_style,
                    );
                }
            });
        } else {
            for (label, text) in [
                ("Current · ours", &conflict.ours),
                ("Incoming · theirs", &conflict.theirs),
            ] {
                ui.strong(label);
                conflict_text(
                    ui,
                    label,
                    text.as_deref().unwrap_or("File deleted on this side."),
                    (height - 56.0) / 2.0,
                    &theme,
                    text_style,
                );
            }
        }
    }
    fn git_clone(&mut self, ctx: &egui::Context, url: String, destination: PathBuf) {
        let destination = if let Some(remote) = &self.workspace.remote {
            match remote.path(&destination.to_string_lossy()) {
                Ok(path) => path,
                Err(e) => {
                    self.error = Some(e);
                    return;
                }
            }
        } else {
            destination
        };
        if self.source_control.pending {
            return;
        }
        self.source_control.pending = true;
        self.source_control.refresh = false;
        self.source_control.error = None;
        self.source_control.ux.notice = None;
        self.source_control.ux.activity = Some("Cloning repository…");
        self.source_control.ux.completion = Some("Repository cloned");
        self.source_control.cancel = Arc::new(AtomicBool::new(false));
        let git = Git::new(self.source_control.cancel.clone());
        let trust = self.source_control.git_trust();
        let scoped_git = trust.runner(git.cancel.clone());
        let tx = self.source_control.tx.clone();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let cloned = git.clone_repository(&url, &destination);
            let root = cloned.as_ref().ok().cloned();
            let preserve_review = cloned.is_err();
            let outcome = Some(
                cloned
                    .as_ref()
                    .map(|r| format!("Cloned repository into {}", r.display()))
                    .map_err(Clone::clone),
            );
            let snapshot = cloned.and_then(|root| snapshot(&scoped_git, &trust, &root, 200, false));
            let _ = tx.send(Some(Reply {
                repositories: vec![],
                explicit_repository: true,
                stage_review: None,
                root,
                snapshot,
                snapshot_is_summary: false,
                selection: None,
                requested_selection: None,
                diff: None,
                commit: None,
                files: vec![],
                body: String::new(),
                detail_error: None,
                preserve_review,
                outcome,
                committed: None,
                inspection: None,
                commit_patches: None,
                graph: None,
                recent_messages: None,
            }));
            ctx.request_repaint();
        });
    }
}
/// Focus only on opening a field, and select prefilled names for replacement.
fn git_prompt_input(
    ui: &mut egui::Ui,
    ctx: &egui::Context,
    text: &mut String,
    id: &str,
    hint: &str,
    focus: bool,
) -> bool {
    let field = bidi_view::field(ui, text, |edit| {
        edit.id_salt(id)
            .hint_text(hint)
            .desired_width(f32::INFINITY)
    });
    if focus {
        field.request_focus();
        let mut state = egui::TextEdit::load_state(ctx, field.id).unwrap_or_default();
        state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::two(
                egui::text::CCursor::new(0),
                egui::text::CCursor::new(text.chars().count()),
            )));
        state.store(ctx, field.id);
    }
    field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter) && !i.modifiers.command)
}
fn repo_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}
/// Follow a file between groups after Git changes the index. Commit comparisons
/// are immutable; files with no remaining changes leave the review pane.
fn repository_in_scope(
    root: &Path,
    folders: &[hedit::session::FolderView],
    removed: &BTreeSet<PathBuf>,
    explicit: &BTreeSet<PathBuf>,
    discovered: &BTreeMap<PathBuf, PathBuf>,
    closed: &BTreeSet<PathBuf>,
) -> bool {
    !closed.contains(root)
        && (explicit.contains(root)
            || !removed
                .iter()
                .any(|folder| root.starts_with(folder) || folder.starts_with(root))
            || folders.iter().any(|folder| {
                let path = Path::new(&folder.path);
                discovered
                    .get(path)
                    .map_or_else(|| path.starts_with(root), |known| known == root)
            }))
}

fn discover_git_roots(
    git: &Git,
    directories: &[PathBuf],
) -> (Vec<(PathBuf, PathBuf)>, Option<String>) {
    let mut roots = Vec::new();
    let mut error = None;
    for directory in directories {
        match git.discover(directory) {
            Ok(root) => roots.push((directory.clone(), root)),
            Err(message) if !no_repository(&message) => {
                error.get_or_insert(message);
            }
            Err(_) => {}
        }
    }
    (roots, error)
}

fn no_repository(error: &str) -> bool {
    let first = error.lines().next().unwrap_or_default();
    first == "fatal: not a git repository (or any of the parent directories): .git"
        || first.starts_with("fatal: not a git repository (or any parent up to mount point ")
}

fn staging_paths(file: &FileStatus, kind: &DiffKind) -> Vec<PathBuf> {
    // A staged rename's old path is no longer in the index. Stage worktree
    // edits to the destination alone, but unstage an index rename as a pair.
    let code = if *kind == DiffKind::Staged {
        file.index
    } else {
        file.worktree
    };
    if code == 'R' {
        file.paths()
    } else {
        vec![file.path.clone()]
    }
}

fn current_selection(snapshot: &Snapshot, selected: &Selection) -> Option<Selection> {
    if selected.kind.read_only() {
        return Some(selected.clone());
    }
    let mut files = snapshot
        .files
        .iter()
        .filter(|file| file.path == selected.path);
    let first = files.next()?;
    // A staged deletion and a new, untracked file can share the same path.
    let file = std::iter::once(first)
        .chain(files)
        .find(|file| match selected.kind {
            DiffKind::Conflict => file.conflict,
            DiffKind::Staged => file.staged(),
            DiffKind::Untracked => file.untracked(),
            DiffKind::Working => file.working() && !file.untracked(),
            _ => false,
        })
        .unwrap_or(first);
    let kind = if file.conflict {
        DiffKind::Conflict
    } else if selected.kind == DiffKind::Staged && file.staged() {
        DiffKind::Staged
    } else if file.untracked() {
        DiffKind::Untracked
    } else if file.working() {
        DiffKind::Working
    } else if file.staged() {
        DiffKind::Staged
    } else {
        return None;
    };
    Some(file.selection(kind))
}
fn conflict_text(
    ui: &mut egui::Ui,
    id: &str,
    text: &str,
    height: f32,
    theme: &Theme,
    style: diff_view::TextStyle,
) {
    let lines: Vec<_> = text.lines().collect();
    let row_height = style.font.row_height(ui);
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::ScrollArea::both()
            .id_salt(("git-conflict", id))
            .max_height(height.max(40.0))
            .auto_shrink([false, false])
            .show_rows(ui, row_height, lines.len(), |ui, rows| {
                for index in rows {
                    let line = git::DiffLine {
                        text: format!(" {}", lines[index]),
                        old: None,
                        new: None,
                        kind: ' ',
                        hunk: None,
                        emphasis: vec![],
                    };
                    let galley = diff_view::layout_line(ui, theme, &line, style);
                    ui.add(egui::Label::new(galley).extend().selectable(true));
                }
            });
    });
}
fn matches_filter(value: &str, filter: &str) -> bool {
    value.to_lowercase().contains(&filter.to_lowercase())
}
fn status_color(code: char, theme: &Theme) -> egui::Color32 {
    match code {
        'A' => theme.success.color(),
        'D' | '!' | 'U' => theme.error.color(),
        'M' | 'R' | 'C' => theme.warning.color(),
        '?' => theme.muted.color(),
        _ => theme.accent.color(),
    }
}

fn branch_icon(ui: &mut egui::Ui, color: egui::Color32) {
    let (r, _) = ui.allocate_exact_size(egui::vec2(18.0, 22.0), egui::Sense::hover());
    let a = egui::pos2(r.left() + 4.0, r.top() + 4.0);
    let b = egui::pos2(a.x, r.bottom() - 4.0);
    let c = egui::pos2(r.right() - 3.0, r.top() + 6.0);
    let p = ui.painter();
    let stroke = egui::Stroke::new(1.5_f32, color);
    p.line_segment([a, b], stroke);
    p.line_segment([b, c], stroke);
    for point in [a, b, c] {
        p.circle_filled(point, 2.5, color);
    }
}
fn git_commit_galley(ui: &egui::Ui, text: RichText, wrap: egui::TextWrapMode) -> Arc<egui::Galley> {
    bidi_view::prose_galley(ui, text, wrap, ui.available_width())
}

fn paint_git_graph_text(
    ui: &egui::Ui,
    rect: egui::Rect,
    galley: Arc<egui::Galley>,
    color: egui::Color32,
) {
    let clip = rect.intersect(ui.clip_rect());
    if !clip.is_positive() {
        return;
    }
    let size = galley.size();
    let x = if size.x > rect.width() && hedit::bidi::Line::new(galley.text()).base_rtl() {
        rect.right() - size.x
    } else {
        rect.left()
    };
    ui.painter().with_clip_rect(clip).galley(
        egui::pos2(x, rect.center().y - size.y * 0.5),
        galley,
        color,
    );
}

fn paint_graph(
    ui: &egui::Ui,
    row: &git::GraphRow,
    graph: egui::Rect,
    rect: egui::Rect,
    next_top: f32,
    theme: &Theme,
) {
    let x = |lane: usize| graph.left() + (lane as f32 * 12.0 + 4.0).min(graph.width() - 3.0);
    let y = graph.top() + 8.0;
    let stroke = |lane: usize| {
        egui::Stroke::new(
            1.5_f32,
            [
                theme.accent.color(),
                status_color('A', theme),
                status_color('D', theme),
                theme.muted.color(),
            ][lane % 4],
        )
    };
    let p = ui.painter();
    if row.incoming {
        p.line_segment(
            [
                egui::pos2(x(row.node), rect.top()),
                egui::pos2(x(row.node), y),
            ],
            stroke(row.node),
        );
    }
    for &(from, to, parent) in &row.edges {
        if !parent {
            p.line_segment(
                [egui::pos2(x(from), rect.top()), egui::pos2(x(from), y)],
                stroke(from),
            );
        }
        p.line_segment(
            [egui::pos2(x(from), y), egui::pos2(x(to), rect.bottom())],
            stroke(from),
        );
        if next_top > rect.bottom() {
            p.line_segment(
                [
                    egui::pos2(x(to), rect.bottom()),
                    egui::pos2(x(to), next_top),
                ],
                stroke(from),
            );
        }
    }
    p.circle_filled(egui::pos2(x(row.node), y), 3.5, stroke(row.node).color);
}
