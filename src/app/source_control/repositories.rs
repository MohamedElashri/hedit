use super::*;
use std::sync::mpsc::TryRecvError;

const REFRESH_INTERVAL: Duration = Duration::from_secs(8);
const MAX_ROOTS_PER_BATCH: usize = 4;
const MAX_FILES_PER_REPOSITORY: usize = 120;

#[derive(Clone)]
struct RemoteAuthority {
    connection: Weak<hedit::remote::Connection>,
    stamp: hedit::remote::ExecutionAuthority,
}

impl PartialEq for RemoteAuthority {
    fn eq(&self, other: &Self) -> bool {
        self.connection.ptr_eq(&other.connection) && self.stamp == other.stamp
    }
}

impl RemoteAuthority {
    fn is_current(&self) -> bool {
        self.connection
            .upgrade()
            .is_some_and(|connection| connection.execution_authority().ok() == Some(self.stamp))
    }
}

struct Changes {
    files: Vec<FileStatus>,
    total: usize,
}

impl Changes {
    fn new(mut files: Vec<FileStatus>) -> Self {
        let total = files.len();
        files.truncate(MAX_FILES_PER_REPOSITORY);
        Self { files, total }
    }
}

struct Entry {
    checked: Instant,
    changes: Result<Changes, String>,
}

struct Job {
    replies: Receiver<(PathBuf, Entry)>,
    cancel: Arc<AtomicBool>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

#[derive(Default)]
pub(super) struct State {
    roots: Vec<PathBuf>,
    trust: GitTrust,
    remote: Option<RemoteAuthority>,
    entries: BTreeMap<PathBuf, Entry>,
    job: Option<Job>,
}

impl State {
    fn refresh_scope(
        &mut self,
        roots: Vec<PathBuf>,
        trust: GitTrust,
        remote: Option<RemoteAuthority>,
    ) {
        // Replacing a local grant revokes the grant in all existing clones.
        if self.roots == roots
            && self.remote == remote
            && self.roots.iter().all(|root| self.trust.permits(root))
        {
            return;
        }
        self.cancel();
        self.roots = roots;
        self.trust = trust;
        self.remote = remote;
        self.entries.clear();
    }

    fn cancel(&self) {
        if let Some(job) = &self.job {
            job.cancel.store(true, Ordering::Relaxed);
        }
    }

    fn receive(&mut self) {
        let Some(job) = &self.job else { return };
        loop {
            match job.replies.try_recv() {
                Ok((root, reply)) => {
                    if !job.cancel.load(Ordering::Relaxed)
                        && self.trust.permits(&root)
                        && (!hedit_core::backend::is_remote(&root)
                            || self
                                .remote
                                .as_ref()
                                .is_some_and(RemoteAuthority::is_current))
                    {
                        self.entries.insert(root, reply);
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.job = None;
                    break;
                }
            }
        }
    }

    fn refresh(&mut self, ctx: &egui::Context, active: Option<&Path>) {
        if self.job.is_some() {
            return;
        }
        let now = Instant::now();
        let mut candidates: Vec<_> = self
            .roots
            .iter()
            .filter(|root| Some(root.as_path()) != active)
            .collect();
        candidates.sort_by_key(|root| self.entries.get(*root).map(|entry| entry.checked));
        let next = candidates.first().and_then(|root| self.entries.get(*root));
        if let Some(next) = next {
            let after =
                REFRESH_INTERVAL.saturating_sub(now.saturating_duration_since(next.checked));
            if !after.is_zero() {
                ctx.request_repaint_after(after);
                return;
            }
        }
        let roots: Vec<_> = candidates
            .into_iter()
            .take_while(|root| {
                self.entries.get(*root).is_none_or(|entry| {
                    now.saturating_duration_since(entry.checked) >= REFRESH_INTERVAL
                })
            })
            .take(MAX_ROOTS_PER_BATCH)
            .cloned()
            .collect();
        if roots.is_empty() {
            return;
        }

        let (sender, replies) = mpsc::sync_channel(MAX_ROOTS_PER_BATCH);
        let cancel = Arc::new(AtomicBool::new(false));
        let git = self.trust.runner(cancel.clone());
        let remote = self.remote.clone();
        let ctx = ctx.clone();
        thread::spawn(move || {
            for root in roots {
                if git.cancel.load(Ordering::Relaxed) {
                    break;
                }
                if hedit_core::backend::is_remote(&root)
                    && !remote.as_ref().is_some_and(RemoteAuthority::is_current)
                {
                    break;
                }
                let changes = git.status_files(&root).map(Changes::new);
                let reply = Entry {
                    checked: Instant::now(),
                    changes,
                };
                if sender.send((root, reply)).is_err() {
                    break;
                }
                ctx.request_repaint();
            }
            drop(sender);
            ctx.request_repaint();
        });
        self.job = Some(Job { replies, cancel });
    }
}

impl HeditApp {
    pub(super) fn poll_git_repository_overview(&mut self, ctx: &egui::Context) {
        let state = &mut self.source_control;
        let overview = &mut state.repository_overview;
        if state.repos.len() < 2 || self.closing {
            overview.refresh_scope(vec![], GitTrust::default(), None);
            overview.receive();
            return;
        }
        let remote = self.workspace.remote.as_ref().and_then(|connection| {
            Some(RemoteAuthority {
                connection: Arc::downgrade(connection),
                stamp: connection.execution_authority().ok()?,
            })
        });
        let roots = state
            .repos
            .iter()
            .filter(|root| {
                if hedit_core::backend::is_remote(root) {
                    remote.is_some()
                } else {
                    state.trust.permits(root)
                }
            })
            .cloned()
            .collect();
        overview.refresh_scope(roots, state.trust.clone(), remote);
        if !state.sidebar_visible {
            overview.cancel();
        }
        overview.receive();
        if state.sidebar_visible && !state.pending && state.prompt.is_none() {
            overview.refresh(ctx, state.root.as_deref());
        }
    }

    pub(super) fn git_repository_overview(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let state = &self.source_control;
        if state.repos.len() < 2 {
            return;
        }
        let enabled =
            !state.pending && state.prompt.is_none() && !self.jobs.is_running() && !self.closing;
        let mut target = None;
        egui::CollapsingHeader::new("Repositories")
            .id_salt("git-repository-overview")
            .default_open(true)
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("git-repository-overview-scroll")
                    .max_height(225.0)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        for root in &state.repos {
                            let name = repo_name(root);
                            let active = state.root.as_ref() == Some(root);
                            if active {
                                let label = state.snapshot.as_ref().map_or_else(
                                    || format!("{name} (selected)"),
                                    |snapshot| format!("{name} ({})", snapshot.files.len()),
                                );
                                ui.strong(label).on_hover_text(root.display().to_string());
                                continue;
                            }

                            let entry = state.repository_overview.entries.get(root);
                            let changes = entry.and_then(|entry| entry.changes.as_ref().ok());
                            let label = changes.map_or(name.clone(), |changes| {
                                format!("{name} ({})", changes.total)
                            });
                            egui::CollapsingHeader::new(label)
                                .id_salt(root)
                                .show(ui, |ui| {
                                    if ui
                                        .add_enabled(enabled, egui::Button::new("Open Repository"))
                                        .on_hover_text(root.display().to_string())
                                        .clicked()
                                    {
                                        target = Some((root.clone(), None));
                                    }
                                    if let Some(changes) = changes {
                                        if let Some(selection) =
                                            repository_changes(ui, changes, enabled)
                                        {
                                            target = Some((root.clone(), Some(selection)));
                                        }
                                    } else if let Some(Err(error)) =
                                        entry.map(|entry| &entry.changes)
                                    {
                                        ui.label("Changes unavailable").on_hover_text(error);
                                    } else if state.repository_overview.roots.contains(root) {
                                        ui.label("Loading changes...");
                                    }
                                })
                                .header_response
                                .on_hover_text(root.display().to_string());
                        }
                    });
            });

        if let Some((root, selection)) = target {
            let state = &mut self.source_control;
            state.navigate(View::Changes, false);
            if let Some(selection) = selection {
                state.set_root(Some(root));
                state.select(ctx, selection);
            } else {
                state.change_root(ctx, root);
            }
        }
    }
}

fn repository_changes(ui: &mut egui::Ui, changes: &Changes, enabled: bool) -> Option<Selection> {
    if changes.files.is_empty() {
        ui.label("Working tree clean");
        return None;
    }
    let mut selected = None;
    for (title, kind) in [
        ("Merge Changes", DiffKind::Conflict),
        ("Staged Changes", DiffKind::Staged),
        ("Changes", DiffKind::Working),
    ] {
        let mut files = changes
            .files
            .iter()
            .filter(|file| match kind {
                DiffKind::Conflict => file.conflict,
                DiffKind::Staged => file.staged(),
                _ => file.working(),
            })
            .peekable();
        if files.peek().is_none() {
            continue;
        }
        ui.small(title);
        for file in files {
            let path = file.path.display().to_string();
            let label = file
                .path
                .file_name()
                .unwrap_or(file.path.as_os_str())
                .to_string_lossy();
            ui.push_id((&file.path, title), |ui| {
                if ui
                    .add_enabled(enabled, egui::Button::new(label).frame(false).small())
                    .on_hover_text(path)
                    .clicked()
                {
                    selected = Some(file.selection(if file.untracked() {
                        DiffKind::Untracked
                    } else {
                        kind.clone()
                    }));
                }
            });
        }
    }
    if changes.total > changes.files.len() {
        ui.small(format!(
            "Showing {} of {} changed files",
            changes.files.len(),
            changes.total
        ));
    }
    selected
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replacing_repository_scope_rejects_an_in_flight_reply() {
        let removed = PathBuf::from("removed");
        let next = PathBuf::from("next");
        let (sender, replies) = mpsc::sync_channel(MAX_ROOTS_PER_BATCH);
        let cancel = Arc::new(AtomicBool::new(false));
        let mut state = State {
            roots: vec![removed.clone()],
            job: Some(Job {
                replies,
                cancel: cancel.clone(),
            }),
            ..State::default()
        };

        state.refresh_scope(vec![next], GitTrust::default(), None);
        assert!(cancel.load(Ordering::Relaxed));
        sender
            .send((
                removed,
                Entry {
                    checked: Instant::now(),
                    changes: Ok(Changes::new(vec![])),
                },
            ))
            .unwrap();
        drop(sender);
        state.receive();

        assert!(state.entries.is_empty());
        assert!(state.job.is_none());
    }
}
