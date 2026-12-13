//! The notebook review has its own bounded worker so status refresh can continue.
use super::*;

#[derive(Clone, PartialEq, Eq)]
struct Key {
    root: PathBuf,
    selection: Selection,
    generation: u64,
}

struct Work {
    key: Key,
    cancel: Arc<AtomicBool>,
    reply: Receiver<Result<git::NotebookReview, String>>,
}

#[derive(Default)]
pub(super) struct Review {
    generation: u64,
    target: Option<Key>,
    running: Option<Work>,
    page: Option<Arc<git::NotebookReview>>,
    error: Option<String>,
    request: Option<(usize, Option<[u8; 32]>)>,
}

impl Drop for Review {
    fn drop(&mut self) {
        self.invalidate();
    }
}

impl Review {
    pub(super) fn invalidate(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        if let Some(work) = &self.running {
            work.cancel.store(true, Ordering::Relaxed);
        }
        self.target = None;
        self.page = None;
        self.error = None;
        self.request = None;
    }

    fn target(&mut self, root: PathBuf, selection: Selection) {
        let key = Key {
            root,
            selection,
            generation: self.generation,
        };
        if self.target.as_ref() != Some(&key) {
            self.invalidate();
            self.target = Some(Key {
                generation: self.generation,
                ..key
            });
            self.request = Some((0, None));
        }
    }

    fn pump(&mut self, ctx: &egui::Context, trust: &GitTrust) {
        if let Some(work) = &self.running {
            let response = match work.reply.try_recv() {
                Ok(response) => response,
                Err(mpsc::TryRecvError::Disconnected) => Err("The notebook review stopped.".into()),
                Err(mpsc::TryRecvError::Empty) => return,
            };
            if self.target.as_ref() == Some(&work.key) && trust.permits(&work.key.root) {
                match response {
                    Ok(page) => {
                        self.page = Some(Arc::new(page));
                        self.error = None;
                    }
                    Err(error) => {
                        self.page = None;
                        self.error = Some(error);
                    }
                }
            }
            self.running = None;
        }
        let Some(key) = self.target.clone() else {
            return;
        };
        if !trust.permits(&key.root) {
            self.invalidate();
            return;
        }
        let Some((offset, identity)) = self.request.take() else {
            return;
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let git = trust.runner(cancel.clone());
        let (sender, reply) = mpsc::sync_channel(1);
        let wake = ctx.clone();
        let root = key.root.clone();
        let selection = key.selection.clone();
        match thread::Builder::new()
            .name("hedit-notebook-diff".into())
            .spawn(move || {
                let result = jobs::run(|| {
                    git.notebook_review(
                        &root,
                        git::NotebookSelection {
                            selection,
                            offset,
                            identity,
                        },
                    )
                });
                let _ = sender.send(result);
                wake.request_repaint();
            }) {
            Ok(_) => self.running = Some(Work { key, cancel, reply }),
            Err(error) => self.error = Some(error.to_string()),
        }
    }
}

pub(super) fn is_candidate(selection: &Selection) -> bool {
    selection.kind != DiffKind::Conflict && hedit::notebook::is_notebook(&selection.path)
}

impl HeditApp {
    pub(super) fn notebook_diff_canvas(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        selection: &Selection,
        pending: bool,
    ) {
        let Some(root) = self.source_control.root.clone() else {
            return;
        };
        let trust = self.source_control.git_trust();
        self.source_control
            .notebook_review
            .target(root, selection.clone());
        self.source_control.notebook_review.pump(ctx, &trust);
        let page = self.source_control.notebook_review.page.clone();
        let busy = self.source_control.notebook_review.running.is_some();
        ui.horizontal_wrapped(|ui| {
            if let Some(review) = &page {
                ui.label(format!("{} cell changes", review.page.total));
            }
            if ui.small_button("Refresh notebook diff").clicked() {
                self.source_control.notebook_review.invalidate();
                ctx.request_repaint();
            }
            ui.add_enabled_ui(
                !pending && !busy && page.is_some() && !selection.kind.read_only(),
                |ui| {
                    let staged = selection.kind == DiffKind::Staged;
                    if ui
                        .small_button(if staged { "Unstage file" } else { "Stage file" })
                        .clicked()
                    {
                        let paths = self
                            .source_control
                            .snapshot
                            .as_ref()
                            .and_then(|snapshot| {
                                snapshot
                                    .files
                                    .iter()
                                    .find(|file| file.path == selection.path)
                            })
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
                },
            );
        });
        if let Some(error) = &self.source_control.notebook_review.error {
            ui.label(error);
        }
        let Some(review) = page else {
            if busy {
                ui.spinner();
            }
            return;
        };
        if review.mode_changed {
            ui.label("File mode changed");
        }
        if review.page.metadata {
            ui.label("Notebook metadata changed");
        }
        if review.page.total == 0 && !review.page.metadata && !review.mode_changed {
            ui.label(if review.page.raw_changed {
                "No cell changes. See Raw diff for JSON changes."
            } else {
                "No cell changes"
            });
        }
        if review.page.total > hedit::notebook::DIFF_PAGE_SIZE {
            ui.horizontal(|ui| {
                let page = &review.page;
                let limit = hedit::notebook::DIFF_PAGE_SIZE;
                let next = page.offset + page.changes.len();
                if ui
                    .add_enabled(
                        !busy && page.offset > 0,
                        egui::Button::new("Previous changes"),
                    )
                    .clicked()
                {
                    self.source_control.notebook_review.request =
                        Some((page.offset.saturating_sub(limit), Some(page.identity)));
                    ctx.request_repaint();
                }
                ui.label(format!("{}–{} of {}", page.offset + 1, next, page.total));
                if ui
                    .add_enabled(
                        !busy && next < page.total,
                        egui::Button::new("Next changes"),
                    )
                    .clicked()
                {
                    self.source_control.notebook_review.request = Some((next, Some(page.identity)));
                    ctx.request_repaint();
                }
            });
        }
        let theme = self.theme.clone();
        egui::ScrollArea::vertical()
            .id_salt(("notebook-review", review.page.identity, review.page.offset))
            .show(ui, |ui| {
                for change in &review.page.changes {
                    let status = match change.change {
                        hedit::notebook::ChangeKind::Added => "Added",
                        hedit::notebook::ChangeKind::Removed => "Removed",
                        hedit::notebook::ChangeKind::Modified if change.moved => "Moved",
                        hedit::notebook::ChangeKind::Modified => "Modified",
                    };
                    let position = match (change.old, change.new) {
                        (Some(a), Some(b)) if a != b => format!("{} → {}", a + 1, b + 1),
                        (a, b) => (b.or(a).unwrap_or(0) + 1).to_string(),
                    };
                    let title = format!("{status} · {} cell {position}", change.kind.label());
                    let details = [
                        (change.source, "Source"),
                        (change.kind_changed, "Cell type"),
                        (change.outputs, "Outputs"),
                        (change.attachments, "Attachments"),
                        (change.metadata, "Metadata"),
                        (change.execution, "Execution count"),
                    ]
                    .into_iter()
                    .filter_map(|(changed, name)| changed.then_some(name))
                    .collect::<Vec<_>>()
                    .join(" · ");
                    egui::CollapsingHeader::new(if details.is_empty() {
                        title
                    } else {
                        format!("{title} · {details}")
                    })
                    .id_salt((change.old, change.new))
                    .default_open(change.source && review.page.changes.len() <= 4)
                    .show(ui, |ui| {
                        if change.source {
                            let diff = similar::TextDiff::from_lines(&change.before, &change.after);
                            for line in diff.iter_all_changes() {
                                use similar::ChangeTag;
                                let (prefix, color) = match line.tag() {
                                    ChangeTag::Delete => ('−', status_color('D', &theme)),
                                    ChangeTag::Insert => ('+', status_color('A', &theme)),
                                    ChangeTag::Equal => (' ', theme.muted.color()),
                                };
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(format!(
                                            "{prefix} {}",
                                            line.value().trim_end_matches('\n')
                                        ))
                                        .monospace()
                                        .color(color),
                                    )
                                    .selectable(true),
                                );
                            }
                        } else {
                            ui.label(details);
                        }
                    });
                }
            });
    }
}
