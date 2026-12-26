//! Resolve merge markers in an editor buffer and optionally stage the saved result.
use super::*;
use hedit::git::{Conflict, Operation, Selection};
use std::{ops::Range, path::Path};

const LIMIT: usize = 512 * 1024;

#[derive(Clone)]
struct Block {
    whole: Range<usize>,
    current: Range<usize>,
    incoming: Range<usize>,
}

fn marker(line: &str, symbol: char, width: usize) -> bool {
    let length = line.chars().take_while(|&c| c == symbol).count();
    length == width
        && line[length..]
            .chars()
            .next()
            .is_none_or(char::is_whitespace)
}

fn blocks(text: &str, width: usize) -> Result<Vec<Block>, &'static str> {
    let mut offset = 0;
    let mut lines = text.split_inclusive('\n');
    let mut blocks = Vec::new();
    while let Some(line) = lines.next() {
        let start = offset;
        offset += line.len();
        if !marker(line, '<', width) {
            continue;
        }
        let current_start = offset;
        let mut base = None;
        let mut separator = None;
        let mut closed = false;
        for line in lines.by_ref() {
            let at = offset;
            offset += line.len();
            if marker(line, '<', width) {
                break;
            }
            if marker(line, '|', width) && separator.is_none() {
                base = Some(at);
            } else if marker(line, '=', width) && line.trim_end().len() == width {
                if separator.is_some() {
                    break;
                }
                separator = Some((at, offset));
            } else if marker(line, '>', width) {
                if let Some((divide, incoming_start)) = separator {
                    blocks.push(Block {
                        whole: start..offset,
                        current: current_start..base.unwrap_or(divide),
                        incoming: incoming_start..at,
                    });
                    closed = true;
                }
                break;
            }
        }
        if !closed {
            return Err("The conflict markers are incomplete or nested.");
        }
    }
    Ok(blocks)
}

#[derive(Clone)]
pub(super) struct Request {
    root: PathBuf,
    selection: Selection,
    expected: String,
    width: usize,
}

#[derive(Clone)]
pub(super) struct Draft {
    id: u64,
    revision: u64,
    path: String,
    text: String,
    request: Request,
    blocks: Result<Vec<Block>, &'static str>,
    selected: usize,
}

impl Draft {
    fn choose(&mut self, current: bool, incoming: bool) {
        let Ok(blocks) = &self.blocks else { return };
        let Some(block) = blocks.get(self.selected) else {
            return;
        };
        let mut replacement = String::new();
        if current {
            replacement.push_str(&self.text[block.current.clone()]);
        }
        if incoming {
            replacement.push_str(&self.text[block.incoming.clone()]);
        }
        self.text.replace_range(block.whole.clone(), &replacement);
        self.rescan();
    }

    fn rescan(&mut self) {
        self.blocks = if self.text.len() <= LIMIT {
            blocks(&self.text, self.request.width)
        } else {
            Err("The result exceeds the 512 KiB limit.")
        };
        self.selected = self.selected.min(
            self.blocks
                .as_ref()
                .map_or(0, |blocks| blocks.len().saturating_sub(1)),
        );
    }
}

pub(super) struct Applied {
    page: Page,
    original_revision: u64,
    save: Option<Result<(Info, Stage), String>>,
}

pub(super) struct Stage {
    id: u64,
    revision: u64,
    path: String,
    root: PathBuf,
    operation: Operation,
}

impl HeditApp {
    pub(super) fn resolve_conflict_blocks(
        &mut self,
        ctx: &egui::Context,
        root: PathBuf,
        selection: Selection,
        conflict: &Conflict,
    ) {
        let path = root.join(&selection.path);
        self.quality.conflict_path = Some(Request {
            root,
            selection,
            expected: conflict.expected.clone(),
            width: conflict.marker_width,
        });
        self.quality.conflict_draft = None;
        self.open_existing(ctx, path);
    }

    pub(super) fn conflict_blocks_window(&mut self, ctx: &egui::Context) {
        if !self.opens.pending() && !self.jobs.is_running() {
            if let Some(request) = self.quality.conflict_path.take() {
                let buffer = self.active();
                let path = request.root.join(&request.selection.path);
                if buffer.page.info.path.as_deref().map(Path::new) == Some(path.as_path()) {
                    if buffer.page.info.paged || buffer.follow || buffer.page.text.len() > LIMIT {
                        self.error = Some(
                            "Resolve blocks requires a fully loaded file up to 512 KiB.".into(),
                        );
                    } else {
                        let parsed = blocks(&buffer.page.text, request.width);
                        if parsed.as_ref().is_ok_and(Vec::is_empty) {
                            self.notice = "No conflict markers found in the editor.".into();
                        } else {
                            self.quality.conflict_draft = Some(Draft {
                                id: buffer.view.id,
                                revision: buffer.page.info.revision,
                                path: buffer.page.info.path.clone().unwrap(),
                                request,
                                blocks: parsed,
                                text: buffer.page.text.clone(),
                                selected: 0,
                            });
                        }
                    }
                }
            }
        }
        let active = self.active();
        let matches = |draft: &Draft| {
            active.view.id == draft.id
                && active.page.info.revision == draft.revision
                && active.page.info.path.as_ref() == Some(&draft.path)
        };
        let valid = self.quality.conflict_draft.as_ref().is_some_and(matches);
        let can_complete = self.quality.conflict_draft.as_ref().is_some_and(|draft| {
            valid
                && !active.page.info.dirty
                && !active.external
                && !self.notebooks.dirty(draft.id)
                && self.git_merge_root_matches(&draft.request.root)
        });
        let Some(draft) = self.quality.conflict_draft.as_mut() else {
            return;
        };
        let mut open = true;
        let mut apply = false;
        let mut complete = false;
        let mut choice = None;
        let editable = !self.jobs.is_running() && !self.closing;
        egui::Window::new("Resolve Conflict Blocks")
            .open(&mut open)
            .default_width(740.0)
            .max_width((ctx.viewport_rect().width() - 32.0).max(300.0))
            .collapsible(false)
            .show(ctx, |ui| {
                if !editable {
                    ui.disable();
                }
                match &draft.blocks {
                    Ok(blocks) if !blocks.is_empty() => {
                        ui.horizontal_wrapped(|ui| {
                            if controls::secondary_button(ui, "Previous", draft.selected > 0)
                                .clicked()
                            {
                                draft.selected -= 1;
                            }
                            ui.label(format!(
                                "Conflict {} of {}",
                                draft.selected + 1,
                                blocks.len()
                            ));
                            if controls::secondary_button(
                                ui,
                                "Next",
                                draft.selected + 1 < blocks.len(),
                            )
                            .clicked()
                            {
                                draft.selected += 1;
                            }
                            for (label, first, second) in [
                                ("Accept Current", true, false),
                                ("Accept Incoming", false, true),
                                ("Accept Both", true, true),
                            ] {
                                if controls::secondary_button(ui, label, true).clicked() {
                                    choice = Some((first, second));
                                }
                            }
                        });
                        let block = &blocks[draft.selected];
                        ui.columns(2, |columns| {
                            for (column, label, range) in [
                                (0, "Current", &block.current),
                                (1, "Incoming", &block.incoming),
                            ] {
                                columns[column].strong(label);
                                egui::ScrollArea::both()
                                    .id_salt(label)
                                    .max_height((ctx.viewport_rect().height() * 0.18).min(140.0))
                                    .show(&mut columns[column], |ui| {
                                        ui.monospace(&draft.text[range.clone()]);
                                    });
                            }
                        });
                    }
                    Ok(_) => {
                        ui.label("All conflict blocks resolved.");
                    }
                    Err(error) => {
                        ui.label(*error);
                    }
                }
                if let Some((first, second)) = choice {
                    draft.choose(first, second);
                }
                ui.separator();
                ui.strong("Result");
                let changed = egui::ScrollArea::both()
                    .max_height((ctx.viewport_rect().height() * 0.28).min(230.0))
                    .show(ui, |ui| {
                        let id = ui.make_persistent_id("conflict-result");
                        bidi_view::code_field(ui, &mut draft.text, id, |edit| {
                            edit.desired_width(f32::INFINITY)
                        })
                        .changed()
                    })
                    .inner;
                if changed {
                    draft.rescan();
                }
                if !valid {
                    ui.label("The editor changed. Reopen the conflict to apply a new result.");
                }
                let ready = valid && editable && draft.blocks.as_ref().is_ok_and(Vec::is_empty);
                ui.horizontal_wrapped(|ui| {
                    apply = controls::primary_button(ui, &self.theme, "Apply to Editor", ready)
                        .clicked();
                    complete = controls::secondary_button(
                        ui,
                        "Complete Merge",
                        ready && can_complete,
                    )
                    .on_hover_text("Save the result and stage this file")
                    .on_disabled_hover_text(
                        "Complete Merge requires a saved file and an available Git repository.",
                    )
                    .clicked();
                });
            });
        if apply || complete {
            let draft = draft.clone();
            let editor = Arc::clone(&self.workspace.editor);
            let history = self.file_history_root();
            let trust = self.source_control.git_trust();
            self.job_with_cancel(ctx, move |cancel| {
                let request = draft.request;
                let reviewed = if complete {
                    let git = trust.runner(cancel);
                    Some(git.prepare_conflict_resolution(
                        &request.root,
                        &request.selection,
                        &request.expected,
                    )?)
                } else {
                    None
                };
                let shared = editor.get(draft.id)?;
                let mut doc = shared.lock().map_err(|error| error.to_string())?;
                let info = doc.info();
                if info.path.as_ref() != Some(&draft.path)
                    || info.revision != draft.revision
                    || (complete && info.dirty)
                {
                    return Err(
                        "The editor changed. Reopen the conflict to apply a new result.".into(),
                    );
                }
                let bytes = if complete {
                    Some(hedit::text_encoding::encode(
                        &draft.text,
                        &info.encoding,
                        info.bom,
                    )?)
                } else {
                    None
                };
                doc.replace(0, info.size, draft.text, draft.revision)?;
                let page = doc.page(0)?;
                let save = reviewed.zip(bytes).map(|(expected_index, bytes)| {
                    file_history::save(&mut doc, None, history).map(|info| {
                        let stage = Stage {
                            id: draft.id,
                            revision: info.revision,
                            path: draft.path,
                            root: request.root,
                            operation: Operation::StageResolved {
                                selection: request.selection,
                                expected_index,
                                bytes,
                            },
                        };
                        (info, stage)
                    })
                });
                Ok(Action::Quality(Box::new(quality::Event::ConflictApplied(
                    Applied {
                        page,
                        original_revision: draft.revision,
                        save,
                    },
                ))))
            });
        } else if !open {
            self.quality.conflict_draft = None;
        }
    }

    pub(super) fn finish_conflict_edit(&mut self, applied: Applied) {
        let id = applied.page.info.id;
        let source_revision = applied.page.info.revision;
        if self
            .quality
            .conflict_draft
            .as_ref()
            .is_some_and(|draft| draft.id == id && draft.revision == applied.original_revision)
        {
            self.quality.conflict_draft = None;
        }
        let _ = self.tx.send(Ok(Action::Page(id, applied.page, None)));
        match applied.save {
            Some(Ok((info, stage))) => {
                let _ = self.tx.send(Ok(Action::Saved {
                    view: id,
                    source_revision,
                    info,
                    operation: None,
                }));
                let _ = self.tx.send(Ok(Action::Quality(Box::new(
                    quality::Event::ConflictSaved(stage),
                ))));
            }
            Some(Err(error)) => {
                let _ = self.tx.send(Err(error));
            }
            None => {}
        }
    }

    pub(super) fn finish_conflict_save(&mut self, ctx: &egui::Context, stage: Stage) {
        if !self.closing
            && self.git_merge_root_matches(&stage.root)
            && self.workspace.open.iter().any(|buffer| {
                buffer.view.id == stage.id
                    && buffer.page.info.revision == stage.revision
                    && buffer.page.info.path.as_ref() == Some(&stage.path)
                    && !buffer.page.info.dirty
                    && !self.notebooks.dirty(stage.id)
            })
            && !self.jobs.is_running()
        {
            self.git_action(ctx, stage.operation);
        } else {
            self.notice =
                "Saved the result. Review and stage the resolved file in Source Control.".into();
        }
    }
}

#[cfg(test)]
#[test]
fn resolves_multiple_diff3_blocks_without_changing_surrounding_lines() {
    let text = "keep\r\n<<<<<<< HEAD\r\na\r\n||||||| base\r\nold\r\n=======\r\nb\r\n>>>>>>> other\r\nmiddle\n<<<<<<< HEAD\n=======\nc\n>>>>>>> other\nend";
    let mut draft = Draft {
        id: 1,
        revision: 1,
        path: String::new(),
        text: text.into(),
        request: Request {
            root: PathBuf::new(),
            selection: Selection {
                path: PathBuf::new(),
                original: None,
                kind: hedit::git::DiffKind::Conflict,
            },
            expected: String::new(),
            width: 7,
        },
        blocks: blocks(text, 7),
        selected: 0,
    };
    assert_eq!(draft.blocks.as_ref().unwrap().len(), 2);
    draft.choose(true, true);
    draft.choose(true, false);
    assert_eq!(draft.text, "keep\r\na\r\nb\r\nmiddle\nend");
    assert!(draft.blocks.unwrap().is_empty());
}

#[cfg(test)]
#[test]
fn accepts_marker_width_set_by_gitattributes() {
    let text = "<<<<< HEAD\nours\n=====\ntheirs\n>>>>> topic\n";
    let result = blocks(text, 5).unwrap();
    assert_eq!(result.len(), 1);
    assert_eq!(&text[result[0].current.clone()], "ours\n");
    assert_eq!(&text[result[0].incoming.clone()], "theirs\n");
}
