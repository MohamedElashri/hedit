use super::*;

const HISTORY_LIMIT: usize = 20;

#[derive(Default)]
pub(super) struct CommitInput {
    pub(super) sidebar_field: bidi_view::MultilineField,
    recent: BTreeMap<PathBuf, VecDeque<String>>,
    loaded: Option<RecentMessages>,
    recall: Option<Recall>,
    editor: Option<Editor>,
}

pub(super) struct RecentMessages {
    pub root: PathBuf,
    pub head: String,
    messages: Vec<String>,
}

impl RecentMessages {
    pub(super) fn read(git: &Git, snapshot: &Snapshot) -> Self {
        let messages = git
            .command(
                &snapshot.root,
                &[
                    "log",
                    "-20",
                    "--no-color",
                    "--no-show-signature",
                    "--encoding=UTF-8",
                    "--format=%B%x00",
                    &snapshot.oid,
                    "--",
                ],
            )
            .map(|output| {
                output
                    .split('\0')
                    .map(str::trim)
                    .filter(|message| !message.is_empty() && message.len() <= 16 * 1024)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        Self {
            root: snapshot.root.clone(),
            head: snapshot.oid.clone(),
            messages,
        }
    }
}

struct Recall {
    root: PathBuf,
    draft: String,
    messages: Vec<String>,
    index: usize,
}

struct Editor {
    root: PathBuf,
    after: Option<Operation>,
    focus: bool,
    submit: bool,
    field: bidi_view::MultilineField,
}

impl CommitInput {
    pub(super) fn history_head(&self, root: &Path) -> Option<String> {
        self.loaded
            .as_ref()
            .filter(|messages| messages.root == root)
            .map(|messages| messages.head.clone())
    }

    pub(super) fn load_messages(&mut self, messages: RecentMessages) {
        self.loaded = Some(messages);
    }

    pub(super) fn remember(&mut self, root: &Path, message: &str) {
        if message.trim().is_empty() || message.len() > 16 * 1024 {
            return;
        }
        let messages = self.recent.entry(root.to_owned()).or_default();
        messages.retain(|entry| entry != message);
        messages.push_front(message.to_owned());
        messages.truncate(HISTORY_LIMIT);
    }

    fn recalling(&self, root: &Path, draft: &str) -> Option<&Recall> {
        self.recall
            .as_ref()
            .filter(|recall| recall.root == root && recall.messages[recall.index] == draft)
    }

    pub(super) fn draft_for_storage<'a>(&'a self, root: &Path, draft: &'a str) -> &'a str {
        self.recalling(root, draft)
            .map_or(draft, |recall| recall.draft.as_str())
    }

    pub(super) fn cancel_recall(&mut self, root: &Path, draft: &mut String) {
        if self.recalling(root, draft).is_some() {
            *draft = self.recall.take().unwrap().draft;
        }
        self.recall = None;
    }

    fn move_recall(&mut self, snapshot: &Snapshot, draft: &mut String, previous: bool) -> bool {
        if self.recalling(&snapshot.root, draft).is_none() {
            self.recall = None;
        }
        if let Some(recall) = &mut self.recall {
            if previous && recall.index + 1 < recall.messages.len() {
                recall.index += 1;
            } else if !previous && recall.index > 0 {
                recall.index -= 1;
            } else if !previous {
                *draft = self.recall.take().unwrap().draft;
                return true;
            }
            draft.clone_from(&recall.messages[recall.index]);
            return true;
        }
        if !previous {
            return false;
        }
        let recent = self
            .recent
            .get(&snapshot.root)
            .into_iter()
            .flatten()
            .map(String::as_str);
        let loaded = self
            .loaded
            .as_ref()
            .filter(|history| history.root == snapshot.root && history.head == snapshot.oid)
            .into_iter()
            .flat_map(|history| history.messages.iter())
            .map(String::as_str);
        let subjects = snapshot
            .commits
            .iter()
            .map(|commit| commit.subject.as_str());
        let mut messages: Vec<String> = Vec::new();
        for message in recent.chain(loaded).chain(subjects) {
            if !message.is_empty()
                && message != draft
                && !messages
                    .iter()
                    .any(|entry| entry == message || entry.lines().next() == Some(message))
            {
                messages.push(message.into());
                if messages.len() == HISTORY_LIMIT {
                    break;
                }
            }
        }
        let Some(first) = messages.first() else {
            return false;
        };
        self.recall = Some(Recall {
            root: snapshot.root.clone(),
            draft: std::mem::replace(draft, first.clone()),
            messages,
            index: 0,
        });
        true
    }

    pub(super) fn close_editor(&mut self) {
        self.editor = None;
    }
}

impl HeditApp {
    pub(super) fn git_recall_commit_message(&mut self, ctx: &egui::Context) {
        let input = &mut self.source_control.commit_input;
        let draft = &mut self.source_control.draft;
        let Some(snapshot) = &self.source_control.snapshot else {
            return;
        };
        let id = egui::Id::unique("git-commit-message");
        if !ctx.memory(|memory| memory.has_focus(id)) {
            return;
        }
        let Some(mut state) = egui::TextEdit::load_state(ctx, id) else {
            return;
        };
        let Some(cursor) = state.cursor.char_range().filter(|range| range.is_empty()) else {
            return;
        };
        let at = draft
            .char_indices()
            .nth(cursor.primary.index.into())
            .map_or(draft.len(), |(at, _)| at);
        let recalling = input.recalling(&snapshot.root, draft).is_some();
        let previous = ((recalling && at == draft.len()) || !draft[..at].contains('\n'))
            && tab_switch::take_exact(ctx, Modifiers::NONE, Key::ArrowUp);
        let next = recalling
            && !draft[at..].contains('\n')
            && tab_switch::take_exact(ctx, Modifiers::NONE, Key::ArrowDown);
        if (previous || next) && input.move_recall(snapshot, draft, previous) {
            state
                .cursor
                .set_char_range(Some(egui::text::CCursorRange::one(
                    egui::text::CCursor::end_of_str(draft),
                )));
            state.store(ctx, id);
        }
    }

    pub(super) fn open_git_commit_editor(&mut self, ctx: &egui::Context, after: Option<Operation>) {
        let Some(root) = self.source_control.root.clone() else {
            return;
        };
        self.source_control.show_review();
        self.activate_review();
        self.source_control.commit_input.editor = Some(Editor {
            root,
            after,
            focus: true,
            submit: false,
            field: bidi_view::MultilineField::default(),
        });
        ctx.request_repaint();
    }

    pub(in crate::app) fn git_commit_editor_visible(&self) -> bool {
        self.source_control.open && self.git_review_shows_commit_editor()
    }

    pub(super) fn git_review_shows_commit_editor(&self) -> bool {
        let state = &self.source_control;
        state.view == View::Changes
            && state
                .commit_input
                .editor
                .as_ref()
                .is_some_and(|editor| state.root.as_ref() == Some(&editor.root))
    }

    pub(super) fn request_git_commit_editor_submit(&mut self) -> bool {
        if !self.git_commit_editor_visible() {
            return false;
        }
        self.source_control
            .commit_input
            .editor
            .as_mut()
            .unwrap()
            .submit = true;
        true
    }

    pub(in crate::app) fn close_git_commit_editor(&mut self) {
        self.source_control.commit_input.close_editor();
    }

    pub(super) fn git_commit_editor(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let ready = !self.jobs.is_running()
            && !self.closing
            && self.source_control.can_commit()
            && !self.source_control.draft.trim().is_empty();
        let state = &mut self.source_control;
        let Some(editor) = &mut state.commit_input.editor else {
            return;
        };
        let (mut commit, mut cancel) = (false, false);
        ui.horizontal(|ui| {
            ui.strong("Commit Message");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                commit = controls::primary_button(ui, &self.theme, "Commit", ready).clicked();
                cancel = controls::secondary_button(ui, "Cancel", true).clicked();
            });
        });
        ui.separator();
        let height = ui.available_height();
        let response = egui::ScrollArea::vertical()
            .id_salt(("git-full-commit-scroll", &editor.root))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                editor.field.show(
                    ui,
                    &mut state.draft,
                    egui::Id::unique(("git-full-commit-message", &editor.root)),
                    egui::TextStyle::Monospace,
                    |edit| {
                        edit.hint_text("Enter a commit message")
                            .desired_width(f32::INFINITY)
                            .min_size(egui::vec2(0.0, height))
                    },
                )
            })
            .inner;
        if state.open && std::mem::take(&mut editor.focus) {
            response.request_focus();
        }
        let submit = std::mem::take(&mut editor.submit);
        if !cancel
            && (commit || submit)
            && !self.jobs.is_running()
            && !self.closing
            && state.can_commit()
            && !state.draft.trim().is_empty()
        {
            let after = state
                .commit_input
                .editor
                .take()
                .and_then(|editor| editor.after);
            self.git_submit_message(ctx, after);
        } else if cancel {
            self.close_git_commit_editor();
        }
    }
}

#[cfg(test)]
#[test]
fn recall_restores_the_original_draft_and_keeps_repositories_separate() {
    let mut input = CommitInput::default();
    let root = PathBuf::from("repo");
    let snapshot = Snapshot {
        root: root.clone(),
        ..Default::default()
    };
    input.remember(&root, "older message");
    input.remember(&root, "newer message\n\nwith body");
    input.remember(Path::new("unrelated"), "another repository's message");
    let mut draft = "unsent work".to_owned();
    assert!(input.move_recall(&snapshot, &mut draft, true));
    assert_eq!(draft, "newer message\n\nwith body");
    assert_eq!(input.draft_for_storage(&root, &draft), "unsent work");
    assert!(input.move_recall(&snapshot, &mut draft, true));
    assert_eq!(draft, "older message");
    assert!(input.move_recall(&snapshot, &mut draft, true));
    assert_eq!(draft, "older message");
    assert!(input.move_recall(&snapshot, &mut draft, false));
    assert!(input.move_recall(&snapshot, &mut draft, false));
    assert_eq!(draft, "unsent work");
    assert!(!input.move_recall(&snapshot, &mut draft, false));
}
