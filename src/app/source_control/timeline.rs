//! Active-file history combines Git commits and saved versions in Explorer.
use super::*;
use crate::app::file_history;
use std::{cmp::Reverse, path::Component};

const REFRESH: Duration = Duration::from_secs(5);
const COMMIT_LIMIT: &str = "-50";

#[derive(Clone, PartialEq, Eq)]
struct Source {
    id: u64,
    path: PathBuf,
    history_root: Option<PathBuf>,
    git_available: bool,
}

#[derive(Clone)]
enum Entry {
    Commit {
        selection: Selection,
        subject: String,
        timestamp: u128,
    },
    Saved(file_history::Version),
}

impl Entry {
    fn timestamp(&self) -> u128 {
        match self {
            Self::Commit { timestamp, .. } => *timestamp,
            Self::Saved(version) => version.timestamp(),
        }
    }
}

#[derive(Default)]
struct Page {
    repository: Option<(PathBuf, bool)>,
    entries: Vec<Entry>,
    issues: Vec<String>,
}

struct Pending {
    cancel: Arc<AtomicBool>,
    reply: Receiver<Page>,
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

#[derive(Default)]
pub(in crate::app) struct State {
    expanded: bool,
    source: Option<Source>,
    saved_revision: Option<u64>,
    head: Option<String>,
    pending: Option<Pending>,
    page: Option<Page>,
    refreshed: Option<Instant>,
}

impl State {
    fn invalidate(&mut self) {
        self.refreshed = None;
        if let Some(pending) = &self.pending {
            pending.cancel.store(true, Ordering::Release);
        }
    }

    fn poll(
        &mut self,
        ctx: &egui::Context,
        source: Source,
        saved_revision: Option<u64>,
        head: Option<String>,
        trust: GitTrust,
    ) {
        if self.source.as_ref() != Some(&source) {
            self.page = None;
            self.saved_revision = None;
            self.source = Some(source.clone());
            self.invalidate();
        }
        if let Some(revision) =
            saved_revision.filter(|&revision| self.saved_revision != Some(revision))
        {
            self.saved_revision = Some(revision);
            self.invalidate();
        }
        if self.head != head {
            self.head = head;
            self.invalidate();
        }
        if self
            .page
            .as_ref()
            .and_then(|page| page.repository.as_ref())
            .is_some_and(|(root, permitted)| trust.permits(root) != *permitted)
        {
            self.page = None;
            self.invalidate();
        }
        if let Some(pending) = &self.pending {
            match pending.reply.try_recv() {
                Ok(page) => {
                    if !pending.cancel.load(Ordering::Acquire)
                        && page
                            .repository
                            .as_ref()
                            .is_none_or(|(root, permitted)| trust.permits(root) == *permitted)
                    {
                        self.page = Some(page);
                        self.refreshed = Some(Instant::now());
                    }
                    self.pending = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => self.pending = None,
                Err(mpsc::TryRecvError::Empty) => return,
            }
        }
        if let Some(delay) = self
            .refreshed
            .and_then(|time| REFRESH.checked_sub(time.elapsed()))
            .filter(|delay| !delay.is_zero())
        {
            ctx.request_repaint_after(delay);
            return;
        }
        let (send, reply) = mpsc::sync_channel(1);
        let cancel = Arc::new(AtomicBool::new(false));
        self.pending = Some(Pending {
            cancel: cancel.clone(),
            reply,
        });
        let ctx = ctx.clone();
        thread::spawn(move || {
            let page = collect(&source, &trust, cancel);
            let _ = send.send(page);
            ctx.request_repaint();
        });
    }
}

fn collect(source: &Source, trust: &GitTrust, cancel: Arc<AtomicBool>) -> Page {
    let mut page = Page::default();
    if let Some(history) = &source.history_root {
        match file_history::versions_for(history, &source.path) {
            Ok(versions) => page.entries.extend(versions.into_iter().map(Entry::Saved)),
            Err(error) => page.issues.push(format!("Saved versions: {error}")),
        }
    }
    if !source.git_available {
        page.issues
            .push(if hedit_core::backend::is_remote(&source.path) {
                "Connect to the trusted SSH workspace to show Git history.".into()
            } else {
                "Enable Automatic local Git in Settings to show Git history.".into()
            });
    } else if let Some(parent) = source.path.parent() {
        let git = trust.runner(cancel);
        if let Some((root, path)) = git.discover(parent).ok().and_then(|root| {
            let path = hedit::remote::relative_path(&root, &source.path)?;
            Some((root, path))
        }) {
            let permitted = trust.permits(&root);
            if permitted {
                match commits(&git, &root, &path) {
                    Ok(commits) => page.entries.extend(commits),
                    Err(error) => page.issues.push(format!("Git history: {error}")),
                }
            } else {
                page.issues
                    .push("Open this repository in Source Control to show Git history.".into());
            }
            page.repository = Some((root, permitted));
        }
    }
    page.entries.sort_by_key(|entry| Reverse(entry.timestamp()));
    page
}

fn commits(git: &Git, root: &Path, path: &Path) -> Result<Vec<Entry>, String> {
    let path_text = path.to_str().ok_or("The Git path is not valid UTF-8.")?;
    let head = match git.command(root, &["rev-parse", "--verify", "--quiet", "HEAD"]) {
        Ok(head) => head,
        Err(error) => {
            // An unborn branch has a symbolic HEAD without an object.
            return if git
                .command(root, &["symbolic-ref", "--quiet", "HEAD"])
                .is_ok()
            {
                Ok(vec![])
            } else {
                Err(error)
            };
        }
    };
    let oid = head.trim();
    if !valid_oid(oid) {
        return Err("Git returned an invalid HEAD revision.".into());
    }
    let output = git.command(
        root,
        &[
            "--literal-pathspecs",
            "log",
            COMMIT_LIMIT,
            "--follow",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--no-show-signature",
            "--encoding=UTF-8",
            "--format=tformat:%H%x00%ct%x00%s%x00",
            "--name-status",
            "-z",
            oid,
            "--",
            path_text,
        ],
    )?;
    parse_commits(&output, path).ok_or_else(|| "Git returned an invalid file history.".into())
}

fn valid_oid(value: &str) -> bool {
    matches!(value.len(), 40 | 64) && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn parse_commits(output: &str, path: &Path) -> Option<Vec<Entry>> {
    let mut fields = output.split_terminator('\0').peekable();
    let mut current = path.to_path_buf();
    let mut entries = vec![];
    while let Some(oid) = fields.next() {
        if !valid_oid(oid) {
            return None;
        }
        let seconds = fields.next()?.parse::<i64>().ok()?.max(0) as u128;
        let subject = fields.next()?.chars().take(1000).collect();
        if !fields.next()?.is_empty() {
            return None;
        }
        let mut original = None;
        // The extra NUL separates the commit header from its name-status data.
        // Path tokens can contain any character other than NUL.
        while let Some(status) = fields.next_if(|field| !valid_oid(field)) {
            let status = status.trim_start_matches('\n');
            let from = fields.next()?;
            if status.starts_with(['R', 'C']) {
                let to = fields.next()?;
                if Path::new(to) == current {
                    let old = PathBuf::from(from);
                    if from.contains('\u{fffd}')
                        || !old
                            .components()
                            .all(|part| matches!(part, Component::Normal(_)))
                    {
                        return Some(entries);
                    }
                    original = Some(old);
                }
            }
        }
        entries.push(Entry::Commit {
            selection: Selection {
                path: current.clone(),
                original: original.clone(),
                kind: DiffKind::Commit(oid.into()),
            },
            subject,
            timestamp: seconds * 1_000_000_000,
        });
        if let Some(original) = original {
            current = original;
        }
    }
    Some(entries)
}

impl HeditApp {
    pub(in crate::app) fn explorer_timeline(&mut self, ui: &mut egui::Ui) {
        let timeline = &self.explorer.timeline;
        let expanded = timeline.expanded;
        let panel = egui::Panel::bottom("explorer-timeline").resizable(expanded);
        let panel = if expanded {
            panel
                .default_size(172.0)
                .min_size(80.0)
                .max_size((ui.available_height() * 0.45).max(80.0))
        } else {
            panel.exact_size(ux::scm_row_height(ui))
        };
        panel.show(ui, |ui| {
            let (toggle, refresh) = timeline_header(ui, expanded, self.theme.muted.color());
            if toggle.clicked() {
                self.explorer.timeline.expanded = !expanded;
                if expanded {
                    self.explorer.timeline.invalidate();
                }
                ui.ctx().request_repaint();
            }
            if refresh.is_some_and(|action| action.clicked()) {
                self.explorer.timeline.invalidate();
            }
            if expanded && self.explorer.timeline.expanded {
                self.timeline_contents(ui);
            }
        });
    }

    fn timeline_contents(&mut self, ui: &mut egui::Ui) {
        ux::flat_actions(ui);
        let active = self.active();
        let Some(path) = active.page.info.path.as_ref().map(PathBuf::from) else {
            let state = &mut self.explorer.timeline;
            state.source = None;
            state.page = None;
            state.invalidate();
            ui.label("Open a file to see its Timeline.");
            return;
        };
        let git_available =
            self.workspace
                .remote
                .as_ref()
                .map_or(self.settings.automatic_local_git, |remote| {
                    let (connected, trusted, _, _) = remote.status();
                    connected && trusted
                });
        let saved_revision = (!active.page.info.dirty).then_some(active.page.info.revision);
        let compare_saved = !active.follow && !active.page.info.paged;
        let source = Source {
            id: active.view.id,
            path: path.clone(),
            history_root: self.file_history_root(),
            git_available,
        };
        let head = self
            .source_control
            .snapshot
            .as_ref()
            .filter(|snapshot| hedit::remote::relative_path(&snapshot.root, &path).is_some())
            .map(|snapshot| snapshot.oid.clone());
        let trust = self.source_control.git_trust();
        self.explorer
            .timeline
            .poll(ui.ctx(), source, saved_revision, head, trust);
        let Some(page) = &self.explorer.timeline.page else {
            ui.label("Loading file history...");
            return;
        };
        let ready = !self.jobs.is_running() && !self.closing;
        let state = &self.source_control;
        let git_ready = ready
            && state.prompt.is_none()
            && state.ux.activity.is_none()
            && page.repository.as_ref().is_some_and(|(root, permitted)| {
                *permitted
                    && (state.root.as_ref() == Some(root) || !state.pending)
                    && repository_in_scope(
                        root,
                        &self.workspace.folders,
                        &state.removed_folders,
                        &state.explicit_roots,
                        &state.discovered_roots,
                        &state.closed_roots,
                    )
            });
        let mut picked = None;
        egui::ScrollArea::vertical()
            .id_salt(("timeline-entries", &path))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if page.entries.is_empty() && page.issues.is_empty() {
                    ui.label("No Git commits or saved versions for this file.");
                }
                for issue in &page.issues {
                    ui.add(egui::Label::new(issue).wrap());
                }
                let mut version_number = page
                    .entries
                    .iter()
                    .filter(|entry| matches!(entry, Entry::Saved(_)))
                    .count();
                for entry in &page.entries {
                    let when = file_history::age(entry.timestamp());
                    let (enabled, label, detail) = match entry {
                        Entry::Commit {
                            selection, subject, ..
                        } => {
                            let DiffKind::Commit(oid) = &selection.kind else {
                                continue;
                            };
                            let title = if subject.is_empty() {
                                "Commit"
                            } else {
                                subject
                            };
                            (
                                git_ready,
                                format!("{} {title}", &oid[..8]),
                                format!("{title}\nCommit {oid}\n{when}"),
                            )
                        }
                        Entry::Saved(_) => {
                            let label = format!("Saved version {version_number} - {when}");
                            version_number -= 1;
                            let detail =
                                format!("{label}\nCompare this saved version with the editor");
                            (ready && compare_saved, label, detail)
                        }
                    };
                    let row = ui.add_enabled(enabled, egui::Button::new(label).small().truncate());
                    controls::focus_outline(ui, &row);
                    let row = if enabled {
                        row.on_hover_text(detail)
                    } else {
                        row.on_disabled_hover_text(detail)
                    };
                    if row.clicked() {
                        picked = Some(entry.clone());
                    }
                }
            });
        match picked {
            Some(Entry::Commit { selection, .. }) => {
                if let Some((root, true)) = &page.repository {
                    self.open_timeline_commit(ui.ctx(), root.clone(), selection);
                }
            }
            Some(Entry::Saved(version)) => {
                let versions = page
                    .entries
                    .iter()
                    .filter_map(|entry| match entry {
                        Entry::Saved(saved) => Some(saved.clone()),
                        Entry::Commit { .. } => None,
                    })
                    .collect();
                self.open_saved_version(ui.ctx(), version, versions);
            }
            None => {}
        }
    }

    fn open_timeline_commit(&mut self, ctx: &egui::Context, root: PathBuf, selection: Selection) {
        let state = &mut self.source_control;
        if !state.trust.permits(&root) || state.ux.activity.is_some() {
            return;
        }
        if state.root.as_ref() != Some(&root) {
            if state.pending {
                return;
            }
            if !state.repos.contains(&root) {
                state.repos.push(root.clone());
            }
            state.set_root(Some(root));
        }
        state.view = View::Changes;
        state.select(ctx, selection);
        self.activate_review();
    }
}

fn timeline_header(
    ui: &mut egui::Ui,
    expanded: bool,
    color: egui::Color32,
) -> (egui::Response, Option<egui::Response>) {
    egui::Sides::new()
        .height(ux::scm_row_height(ui))
        .shrink_left()
        .truncate()
        .show(
            ui,
            |ui| ux::section_toggle(ui, "Timeline", "Timeline", expanded, true, color),
            |ui| {
                expanded.then(|| {
                    ux::scm_icon_action(
                        ui,
                        ux::scm_inline_action_size(ui),
                        hedit::icons::Icon::Refresh,
                        "Refresh Timeline",
                        true,
                    )
                })
            },
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn narrow_timeline_header_keeps_toggle_and_refresh_reachable() {
        let ctx = egui::Context::default();
        hedit::ui_style::apply(&ctx, 20.0, hedit::ui_style::Density::Comfortable);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(104.0, 100.0));
        for expanded in [false, true] {
            let _ = crate::app::tests::run_pass(
                &ctx,
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ctx| {
                    ctx.root_ui(|ui| {
                        let (toggle, refresh) = timeline_header(ui, expanded, egui::Color32::WHITE);
                        assert!(screen.expand(1.0).contains_rect(toggle.interact_rect));
                        assert!(toggle.interact_rect.is_positive());
                        assert_eq!(refresh.is_some(), expanded);
                        if let Some(refresh) = refresh {
                            assert!(screen.expand(1.0).contains_rect(refresh.interact_rect));
                            assert!(refresh.interact_rect.is_positive());
                            assert!(toggle.interact_rect.right() <= refresh.interact_rect.left());
                        }
                    });
                },
            );
        }
    }

    #[test]
    fn timeline_combines_saves_with_trusted_commits_across_a_rename() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        let git = Git::default();
        git.command(&root, &["init", "-b", "main"]).unwrap();
        let commit = |message| {
            git.command(
                &root,
                &[
                    "-c",
                    "user.name=Timeline Test",
                    "-c",
                    "user.email=timeline@example.invalid",
                    "-c",
                    "commit.gpgSign=false",
                    "commit",
                    "-m",
                    message,
                ],
            )
            .unwrap();
        };
        std::fs::write(root.join("old.txt"), "first version\n").unwrap();
        git.command(&root, &["add", "--", "old.txt"]).unwrap();
        commit("Add file");
        git.command(&root, &["mv", "old.txt", "new.txt"]).unwrap();
        commit("Rename file");
        let path = root.join("new.txt");
        let history_root = root.join("saved");
        let mut document = Document::open(1, &path).unwrap();
        let info = document.info();
        document
            .replace(0, info.size, "saved version\n".into(), info.revision)
            .unwrap();
        file_history::save(&mut document, None, Some(history_root.clone())).unwrap();

        let source = Source {
            id: 1,
            path,
            history_root: Some(history_root),
            git_available: true,
        };
        let mut trust = GitTrust::default();
        let load = |trust: &GitTrust| collect(&source, trust, Arc::new(AtomicBool::new(false)));
        let untrusted = load(&trust);
        assert_eq!(untrusted.entries.len(), 2);
        assert!(untrusted
            .entries
            .iter()
            .all(|entry| matches!(entry, Entry::Saved(_))));

        trust.grant(root.clone());
        let page = load(&trust);
        assert!(page.issues.is_empty(), "{:?}", page.issues);
        assert_eq!(page.entries.len(), 4);
        assert!(page
            .entries
            .windows(2)
            .all(|pair| pair[0].timestamp() >= pair[1].timestamp()));
        let commits: Vec<_> = page
            .entries
            .iter()
            .filter_map(|entry| match entry {
                Entry::Commit { selection, .. } => Some(selection),
                Entry::Saved(_) => None,
            })
            .collect();
        assert_eq!(commits[0].path, Path::new("new.txt"));
        assert_eq!(commits[0].original.as_deref(), Some(Path::new("old.txt")));
        assert_eq!(commits[1].path, Path::new("old.txt"));
        let diff = git.diff(&root, commits[1]).unwrap();
        assert!(diff.patch.contains("+first version"));
    }

    #[test]
    fn switching_files_discards_an_already_queued_timeline_reply() {
        let first = Source {
            id: 1,
            path: "old.txt".into(),
            history_root: None,
            git_available: false,
        };
        let mut second = first.clone();
        second.id = 2;
        second.path = "new.txt".into();
        let (send, reply) = mpsc::sync_channel(1);
        let cancel = Arc::new(AtomicBool::new(false));
        send.send(Page {
            issues: vec!["stale result".into()],
            ..Page::default()
        })
        .unwrap();
        let mut state = State {
            source: Some(first),
            pending: Some(Pending {
                cancel: cancel.clone(),
                reply,
            }),
            ..State::default()
        };
        state.poll(
            &egui::Context::default(),
            second,
            None,
            None,
            GitTrust::default(),
        );
        assert!(cancel.load(Ordering::Acquire));
        assert!(state.page.is_none());
        assert_eq!(state.source.unwrap().id, 2);
    }
}
