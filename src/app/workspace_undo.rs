use super::*;
use hedit::search::{self, Restore};
use std::path::{Path, PathBuf};

#[derive(Clone)]
pub(super) struct BufferChange {
    id: u64,
    path: PathBuf,
    revision: u64,
}

impl BufferChange {
    pub(super) fn from_page(page: &Page) -> Option<Self> {
        Some(Self {
            id: page.info.id,
            path: page.info.path.as_deref()?.into(),
            revision: page.info.revision,
        })
    }

    fn check(&self, document: &Document) -> Result<(), String> {
        let info = document.info();
        if info.revision != self.revision
            || !info.path.as_deref().is_some_and(|path| {
                hedit::language_server::text::same_path(Path::new(path), &self.path)
            })
        {
            return Err("The buffer changed since the workspace edit.".into());
        }
        if document.external_change().0 {
            return Err("The file changed on disk since the workspace edit.".into());
        }
        Ok(())
    }
}

type Row = (PathBuf, Option<String>);

pub(super) struct Review {
    buffers: Vec<Row>,
    disk: Vec<Row>,
}

pub(super) struct Outcome {
    pub(super) count: usize,
    pub(super) errors: Vec<String>,
    pub(super) pages: Vec<(u64, Page, bool)>,
    pub(super) buffers: Vec<BufferChange>,
    pub(super) disk: Vec<Restore>,
}

struct OpenBuffer {
    id: u64,
    path: PathBuf,
    dirty: bool,
    page: u64,
}

fn check_open_buffer(record: &Restore, open: &[OpenBuffer]) -> Result<(), String> {
    if open
        .iter()
        .any(|buffer| buffer.path == record.path && buffer.dirty)
    {
        return Err("The open buffer has unsaved changes.".into());
    }
    Ok(())
}

impl HeditApp {
    pub(super) fn can_undo_workspace_edit(&self) -> bool {
        !self.quality.undo_buffers.is_empty() || !self.quality.replace_undo.is_empty()
    }

    pub(super) fn record_workspace_edit(&mut self, buffers: Vec<BufferChange>, disk: Vec<Restore>) {
        if !buffers.is_empty() || !disk.is_empty() {
            self.quality.undo_buffers = buffers;
            self.quality.replace_undo = disk;
            self.quality.undo_review = None;
        }
    }

    fn workspace_undo_open_buffers(&self) -> Vec<OpenBuffer> {
        self.workspace
            .open
            .iter()
            .filter_map(|buffer| {
                Some(OpenBuffer {
                    id: buffer.view.id,
                    path: quality::search_path(buffer.page.info.path.as_deref()?),
                    dirty: buffer.page.info.dirty || buffer.follow,
                    page: buffer.page.start,
                })
            })
            .collect()
    }

    pub(super) fn review_workspace_undo(&mut self, ctx: &egui::Context) {
        if self.jobs.is_running() || self.closing || !self.can_undo_workspace_edit() {
            return;
        }
        let open = self.workspace_undo_open_buffers();
        let buffers = self.quality.undo_buffers.clone();
        let disk = self.quality.replace_undo.clone();
        let editor = Arc::clone(&self.workspace.editor);
        self.job(ctx, move || {
            let buffers = buffers
                .into_iter()
                .map(|record| {
                    let result = (|| {
                        let shared = editor.get(record.id)?;
                        let document = shared.lock().map_err(|error| error.to_string())?;
                        record.check(&document)
                    })();
                    (record.path, result.err())
                })
                .collect();
            let disk = disk
                .into_iter()
                .map(|record| {
                    let reason = check_open_buffer(&record, &open)
                        .and_then(|()| search::verify_restore(&record))
                        .err();
                    (record.path, reason)
                })
                .collect();
            Ok(Action::Quality(Box::new(
                quality::Event::WorkspaceUndoReview(Review { buffers, disk }),
            )))
        });
    }

    pub(super) fn workspace_undo_window(&mut self, ctx: &egui::Context) {
        let Some(review) = self.quality.undo_review.as_ref() else {
            return;
        };
        let available = review
            .buffers
            .iter()
            .chain(&review.disk)
            .filter(|(_, reason)| reason.is_none())
            .count();
        let mut open = true;
        let mut apply = false;
        egui::Window::new("Undo Workspace Edit")
            .open(&mut open)
            .default_width(530.0)
            .collapsible(false)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .max_height(280.0)
                    .show(ui, |ui| {
                        for (path, reason) in review.buffers.iter().chain(&review.disk) {
                            ui.label(path.display().to_string());
                            if let Some(reason) = reason {
                                ui.colored_label(self.theme.warning.color(), reason);
                            }
                        }
                    });
                apply = controls::primary_button(
                    ui,
                    &self.theme,
                    &format!("Undo changes in {available} files"),
                    available > 0 && !self.jobs.is_running() && !self.closing,
                )
                .clicked();
            });
        if apply {
            self.undo_workspace_edit(ctx);
        } else if !open || ctx.input(|input| input.key_pressed(Key::Escape)) {
            self.quality.undo_review = None;
        }
    }

    pub(super) fn undo_workspace_edit(&mut self, ctx: &egui::Context) {
        if self.jobs.is_running() || self.closing || !self.can_undo_workspace_edit() {
            return;
        }
        let open = self.workspace_undo_open_buffers();
        let review = self.quality.undo_review.take();
        let buffers = std::mem::take(&mut self.quality.undo_buffers);
        let disk = std::mem::take(&mut self.quality.replace_undo);
        let editor = Arc::clone(&self.workspace.editor);
        self.job(ctx, move || {
            let mut outcome = Outcome {
                count: 0,
                errors: vec![],
                pages: vec![],
                buffers: vec![],
                disk: vec![],
            };
            for (index, record) in buffers.into_iter().enumerate() {
                let result = (|| {
                    if let Some(reason) = review.as_ref().and_then(|r| r.buffers[index].1.as_ref())
                    {
                        return Err(reason.clone());
                    }
                    let shared = editor.get(record.id)?;
                    let mut doc = shared.lock().map_err(|error| error.to_string())?;
                    record.check(&doc)?;
                    let offset = open
                        .iter()
                        .find(|buffer| buffer.id == record.id)
                        .map_or(0, |buffer| buffer.page);
                    doc.history(false, offset, record.revision)
                })();
                match result {
                    Ok(page) => {
                        outcome.count += 1;
                        outcome.pages.push((record.id, page, true));
                    }
                    Err(error) => {
                        outcome
                            .errors
                            .push(format!("{} — {error}", record.path.display()));
                        outcome.buffers.push(record);
                    }
                }
            }
            for (index, record) in disk.into_iter().enumerate() {
                let result = (|| {
                    if let Some(reason) = review.as_ref().and_then(|r| r.disk[index].1.as_ref()) {
                        return Err(reason.clone());
                    }
                    check_open_buffer(&record, &open)?;
                    search::restore(&record)
                })();
                match result {
                    Ok(()) => {
                        outcome.count += 1;
                        if let Some(buffer) = open.iter().find(|buffer| buffer.path == record.path)
                        {
                            if let Ok(shared) = editor.get(buffer.id) {
                                if let Ok(mut doc) = shared.lock() {
                                    if let Ok(page) = doc.reload(buffer.page) {
                                        outcome.pages.push((buffer.id, page, false));
                                    }
                                }
                            }
                        }
                    }
                    Err(error) => {
                        outcome
                            .errors
                            .push(format!("{} — {error}", record.path.display()));
                        outcome.disk.push(record);
                    }
                }
            }
            Ok(Action::Quality(Box::new(quality::Event::Restored(outcome))))
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires the disposable SSH fixture from make test-remote-live"]
    fn remote_undo_review_detects_conflicts_and_rechecks_at_apply() {
        use crate::app::tests::finish_app_job;
        use hedit::search::{self, FilePlan};
        use sha2::{Digest, Sha256};

        let directory = tempfile::tempdir().unwrap();
        let workspace = super::super::remote::live_test_workspace(directory.path());
        let remote = workspace.remote.as_ref().unwrap().clone();
        let root = PathBuf::from(&remote.config.root);
        let mut records = Vec::new();
        for name in ["eligible.txt", "changed-first.txt", "changed-later.txt"] {
            std::fs::write(root.join(name), "original").unwrap();
            let record = search::apply_recorded(&FilePlan {
                path: remote.path(name).unwrap(),
                open: false,
                before: "original".into(),
                after: "replacement".into(),
                hash: Sha256::digest("original").into(),
                encoding: "UTF-8".into(),
                bom: false,
                selected: true,
            })
            .unwrap();
            records.push(record);
        }

        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        app.record_workspace_edit(vec![], records);
        std::fs::write(root.join("changed-first.txt"), "external before review").unwrap();
        app.review_workspace_undo(&ctx);
        finish_app_job(&mut app, &ctx);
        let review = app.quality.undo_review.as_ref().unwrap();
        let statuses: Vec<_> = review
            .disk
            .iter()
            .map(|(_, reason)| reason.as_deref())
            .collect();
        assert_eq!(
            statuses,
            [None, Some("The file changed after replacement."), None]
        );

        std::fs::write(root.join("changed-later.txt"), "external after review").unwrap();
        app.undo_workspace_edit(&ctx);
        let deadline = Instant::now() + Duration::from_secs(10);
        while app.jobs.is_running() {
            assert!(Instant::now() < deadline, "remote undo did not finish");
            app.receive(&ctx);
            thread::sleep(Duration::from_millis(5));
        }
        let error = app.error.as_deref().unwrap();
        assert!(error.contains("changed-first.txt"));
        assert!(error.contains("changed-later.txt"));
        for (name, contents) in [
            ("eligible.txt", "original"),
            ("changed-first.txt", "external before review"),
            ("changed-later.txt", "external after review"),
        ] {
            assert_eq!(std::fs::read_to_string(root.join(name)).unwrap(), contents);
        }
        assert_eq!(app.quality.replace_undo.len(), 2);
        remote.disconnect().unwrap();
    }
}
