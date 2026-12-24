use super::*;

const BLAME_LIMIT: usize = 512 * 1024;
const BLAME_DELAY: Duration = Duration::from_millis(300);

#[derive(Default)]
pub(super) struct State {
    mini_diff: Option<MiniDiff>,
    blame_enabled: bool,
    blame_wait: Option<(BlameKey, Instant)>,
    blame_pending: Option<Pending>,
    blame_cache: Option<(BlameKey, Arc<BlameRows>)>,
}

struct MiniDiff {
    pane: usize,
    view: u64,
    revision: u64,
    line: usize,
    position: egui::Pos2,
}

#[derive(Clone, PartialEq, Eq)]
struct BlameKey {
    root: PathBuf,
    path: PathBuf,
    head: String,
    view: u64,
    revision: u64,
}

struct Pending {
    key: BlameKey,
    cancel: Arc<AtomicBool>,
    reply: Receiver<BlameRows>,
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

pub(in crate::app) struct BlameRows(Vec<Option<String>>);

impl BlameRows {
    pub(in crate::app) fn paint(
        &self,
        ui: &egui::Ui,
        line: usize,
        position: egui::Pos2,
        color: egui::Color32,
    ) {
        if let Some(Some(text)) = line.checked_sub(1).and_then(|line| self.0.get(line)) {
            if ui.clip_rect().contains(position) {
                let font = FontId::proportional(hedit::ui_style::Metrics::for_ui(ui).small);
                ui.painter()
                    .text(position, egui::Align2::LEFT_CENTER, text, font, color);
            }
        }
    }
}

fn map_blame(lines: &[git::BlameLine], text: &str) -> BlameRows {
    let before: Vec<_> = lines.iter().map(|line| line.text.as_str()).collect();
    let after: Vec<_> = text.lines().collect();
    let diff = similar::TextDiff::configure()
        .algorithm(similar::Algorithm::Patience)
        .timeout(Duration::from_millis(100))
        .diff_slices(&before, &after);
    let mut mapped = vec![None; after.len()];
    for op in diff.ops() {
        if let similar::DiffOp::Equal {
            old_index,
            new_index,
            len,
        } = *op
        {
            for (offset, line) in lines[old_index..old_index + len].iter().enumerate() {
                let hash: String = line.oid.chars().take(8).collect();
                let author: String = line.author.chars().take(100).collect();
                let summary: String = line.summary.chars().take(200).collect();
                mapped[new_index + offset] = Some(format!("{author} | {hash} {summary}"));
            }
        }
    }
    BlameRows(mapped)
}

impl HeditApp {
    pub(in crate::app) fn editor_mini_diff_ready(&self) -> bool {
        let buffer = self.active();
        !self.closing
            && !self.quality.git_pending
            && self.settings.mini_diff != "off"
            && self
                .quality
                .git_key
                .as_ref()
                .is_some_and(|(id, revision, dirty, mode)| {
                    *id == buffer.view.id
                        && *revision == buffer.page.info.revision
                        && *dirty == buffer.page.info.dirty
                        && *mode == self.settings.mini_diff
                })
    }

    pub(in crate::app) fn open_editor_mini_diff(
        &mut self,
        pane: usize,
        line: usize,
        position: egui::Pos2,
    ) {
        let buffer = self.active();
        self.source_control.editor_annotations.mini_diff = Some(MiniDiff {
            pane,
            view: buffer.view.id,
            revision: buffer.page.info.revision,
            line,
            position,
        });
    }

    pub(in crate::app) fn editor_mini_diff(&mut self, ctx: &egui::Context, pane: usize) {
        let Some(mini) = &self.source_control.editor_annotations.mini_diff else {
            return;
        };
        if mini.pane != pane {
            return;
        }
        let buffer = self.active();
        let ready = self.editor_mini_diff_ready()
            && buffer.view.id == mini.view
            && buffer.page.info.revision == mini.revision;
        if !ready {
            self.source_control.editor_annotations.mini_diff = None;
            return;
        }
        let Some(hunk) = self
            .quality
            .git_cache
            .get(&mini.view)
            .map(|diff| hedit::intelligence::hunk_at(diff, mini.line))
            .filter(|text| !text.is_empty())
        else {
            self.source_control.editor_annotations.mini_diff = None;
            return;
        };
        let selection = self.mini_diff_selection();
        let mut open = true;
        let mut review = false;
        egui::Window::new(format!("Changes near line {}", mini.line))
            .id(egui::Id::unique("editor-mini-diff"))
            .fixed_pos(mini.position)
            .default_width(520.0)
            .max_width((ctx.viewport_rect().width() - 24.0).max(0.0))
            .collapsible(false)
            .resizable(false)
            .open(&mut open)
            .show(ctx, |ui| {
                egui::ScrollArea::both().max_height(240.0).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for line in hunk.lines() {
                        let color = match line.as_bytes().first() {
                            Some(b'+') => self.theme.success.color(),
                            Some(b'-') => self.theme.error.color(),
                            Some(b'@') => self.theme.muted.color(),
                            _ => self.theme.text.color(),
                        };
                        ui.add(
                            egui::Label::new(RichText::new(line).monospace().color(color))
                                .selectable(true),
                        );
                    }
                });
                if selection.is_some() && ui.button("Open Git Diff").clicked() {
                    review = true;
                }
            });
        if !open || review {
            self.source_control.editor_annotations.mini_diff = None;
        }
        if let Some(selection) = selection.filter(|_| review) {
            self.source_control.view = View::Changes;
            self.source_control.select(ctx, selection);
            self.activate_review();
        }
    }

    fn mini_diff_selection(&self) -> Option<Selection> {
        let state = &self.source_control;
        let snapshot = state.snapshot.as_ref()?;
        if state.pending
            || state.prompt.is_some()
            || self.jobs.is_running()
            || !state.trust.permits(&snapshot.root)
        {
            return None;
        }
        let path = self.active().page.info.path.as_deref().map(Path::new)?;
        let relative = hedit::remote::relative_path(&snapshot.root, path)?;
        let file = snapshot.files.iter().find(|file| file.path == relative)?;
        let kind = if file.conflict {
            DiffKind::Conflict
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

    fn editor_blame_key(&self) -> Option<BlameKey> {
        let state = &self.source_control;
        let snapshot = state.snapshot.as_ref()?;
        let buffer = self.active();
        if self.closing
            || snapshot.unborn
            || buffer.page.info.paged
            || buffer.page.text.len() > BLAME_LIMIT
            || buffer.external
            || !state.trust.permits(&snapshot.root)
        {
            return None;
        }
        let path = buffer.page.info.path.as_deref().map(Path::new)?;
        Some(BlameKey {
            root: snapshot.root.clone(),
            path: hedit::remote::relative_path(&snapshot.root, path)?,
            head: snapshot.oid.clone(),
            view: buffer.view.id,
            revision: buffer.page.info.revision,
        })
    }

    pub(in crate::app) fn editor_blame_menu(&self) -> Option<&'static str> {
        if self.source_control.editor_annotations.blame_enabled {
            Some("Hide Inline Git Blame")
        } else {
            self.editor_blame_key().map(|_| "Show Inline Git Blame")
        }
    }

    pub(in crate::app) fn toggle_editor_blame(&mut self, ctx: &egui::Context) {
        let state = &mut self.source_control.editor_annotations;
        state.blame_enabled = !state.blame_enabled;
        ctx.request_repaint();
    }

    pub(in crate::app) fn editor_blame_rows(
        &mut self,
        ctx: &egui::Context,
    ) -> Option<Arc<BlameRows>> {
        let key = self
            .source_control
            .editor_annotations
            .blame_enabled
            .then(|| self.editor_blame_key())
            .flatten();
        let state = &mut self.source_control.editor_annotations;
        if let Some(pending) = &state.blame_pending {
            if Some(&pending.key) != key.as_ref() {
                pending.cancel.store(true, Ordering::Relaxed);
            }
            match pending.reply.try_recv() {
                Ok(rows) => {
                    if Some(&pending.key) == key.as_ref() && !pending.cancel.load(Ordering::Relaxed)
                    {
                        state.blame_cache = Some((pending.key.clone(), Arc::new(rows)));
                    }
                    state.blame_pending = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => state.blame_pending = None,
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        let Some(key) = key else {
            state.blame_wait = None;
            state.blame_cache = None;
            return None;
        };
        if let Some((_, rows)) = state
            .blame_cache
            .as_ref()
            .filter(|(cached, _)| cached == &key)
        {
            return Some(rows.clone());
        }
        if state
            .blame_wait
            .as_ref()
            .is_none_or(|(waiting, _)| waiting != &key)
        {
            state.blame_wait = Some((key.clone(), Instant::now()));
        }
        let delay = BLAME_DELAY.saturating_sub(state.blame_wait.as_ref().unwrap().1.elapsed());
        if !delay.is_zero() {
            ctx.request_repaint_after(delay);
            return None;
        }
        if state.blame_pending.is_some() {
            return None;
        }

        let text = self.active().page.text.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let git = self.source_control.git_trust().runner(cancel.clone());
        let (tx, reply) = mpsc::channel();
        let pending = Pending {
            key: key.clone(),
            cancel,
            reply,
        };
        self.source_control.editor_annotations.blame_pending = Some(pending);
        let ctx = ctx.clone();
        thread::spawn(move || {
            let rows = git
                .blame(&key.root, &key.head, &key.path)
                .map_or_else(|_| BlameRows(Vec::new()), |lines| map_blame(&lines, &text));
            let _ = tx.send(rows);
            ctx.request_repaint();
        });
        None
    }
}

#[cfg(test)]
#[test]
fn editor_blame_follows_unchanged_lines_and_omits_edits() {
    let lines = ["first", "second", "third"].map(|text| git::BlameLine {
        oid: "0123456789".into(),
        number: 0,
        author: "Example".into(),
        summary: "Commit".into(),
        text: text.into(),
    });
    let rows = map_blame(&lines, "inserted\r\nfirst\r\nreplaced\r\nthird\r\n");
    assert_eq!(rows.0[0], None);
    assert_eq!(rows.0[1].as_deref(), Some("Example | 01234567 Commit"));
    assert_eq!(rows.0[2], None);
    assert_eq!(rows.0[3].as_deref(), Some("Example | 01234567 Commit"));
}
