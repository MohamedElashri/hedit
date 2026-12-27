//! Confirm tab closure; preserve open buffers in session recovery on quit.
use super::*;

pub(super) struct CloseFlow {
    tabs: VecDeque<u64>,
    prompted: Option<u64>,
}

fn needs_confirmation(buffer: &Buffer) -> bool {
    if buffer.page.info.path.is_some() {
        buffer.page.info.dirty
    } else {
        buffer.page.info.size > 0 || !buffer.page.text.is_empty()
    }
}

#[derive(Clone, Copy)]
pub(super) enum Choice {
    Save,
    Discard,
    Cancel,
}

impl HeditApp {
    pub(super) fn request_tab_close(&mut self, ctx: &egui::Context, id: u64) {
        if self.active().view.id != id
            || !self.notebook_has_focus()
            || !self.defer_notebook_command(ctx, Command::Close)
        {
            self.request_close(vec![id]);
        }
    }

    pub(super) fn request_close(&mut self, tabs: Vec<u64>) {
        if self.closing {
            return;
        }
        let tabs = self.detach_shared_tabs(tabs);
        if tabs.is_empty() {
            return;
        }
        self.cancel_opens();
        self.closing = true;
        self.close_flow = Some(CloseFlow {
            tabs: tabs.into(),
            prompted: None,
        });
        self.advance_close();
    }

    pub(super) fn request_quit(&mut self) {
        // Leave every tab open for session recovery. receive() waits for jobs
        // and a successful checkpoint before allowing the window to close.
        self.cancel_opens();
        self.close_flow = None;
        self.closing = true;
        self.focus_editor = false;
    }

    pub(super) fn cancel_close(&mut self) {
        self.restart_requested.store(false, Ordering::Relaxed);
        self.close_flow = None;
        self.focus_editor |= self.closing;
        self.closing = false;
    }

    /// IDs survive index changes as earlier tabs close. Unsaved tabs stay at
    /// the front until the user saves, closes without saving, or cancels.
    pub(super) fn advance_close(&mut self) {
        if self.jobs.is_running() || self.notebooks.has_draft() {
            return;
        }
        while let Some(flow) = self.close_flow.as_mut() {
            let Some(&id) = flow.tabs.front() else {
                self.close_flow = None;
                self.closing = false;
                self.focus_editor = true;
                return;
            };
            let Some(index) = self.workspace.open.iter().position(|b| b.view.id == id) else {
                flow.tabs.pop_front();
                continue;
            };
            let buffer = &self.workspace.open[index];
            if needs_confirmation(buffer) {
                if self.workspace.active != index {
                    self.workspace.active = index;
                    self.changed();
                }
                self.focus_editor = false;
                return;
            }
            flow.tabs.pop_front();
            let result = self.workspace.close(index);
            if let Err(error) = result {
                self.error = Some(error);
                self.cancel_close();
                return;
            }
            self.changed();
        }
    }

    pub(super) fn choose_close(&mut self, ctx: &egui::Context, choice: Choice) {
        if self.jobs.is_running() {
            return;
        }
        let Some(id) = self
            .close_flow
            .as_ref()
            .and_then(|f| f.tabs.front())
            .copied()
        else {
            return;
        };
        match choice {
            Choice::Cancel => self.cancel_close(),
            Choice::Save => {
                let Some(index) = self.workspace.open.iter().position(|b| b.view.id == id) else {
                    return;
                };
                self.workspace.active = index;
                self.save_file(ctx, false);
                if !self.jobs.is_running()
                    && !matches!(self.remote_ui.picker, Some(remote::Picker::Save(target)) if target == id)
                {
                    self.cancel_close();
                }
            }
            Choice::Discard => {
                let Some(index) = self.workspace.open.iter().position(|b| b.view.id == id) else {
                    return;
                };
                let buffer = &self.workspace.open[index];
                if self.workspace.remote.is_none() && !self.workspace.editor.is_ephemeral(id) {
                    self.discard_local(ctx, index);
                    return;
                }
                if buffer.page.info.path.is_none() {
                    if let Err(error) = self.workspace.close(index) {
                        self.error = Some(error);
                        self.cancel_close();
                        return;
                    }
                    if let Some(flow) = self.close_flow.as_mut() {
                        flow.tabs.pop_front();
                    }
                    self.changed();
                    self.advance_close();
                    return;
                }
                let editor = Arc::clone(&self.workspace.editor);
                self.job(ctx, move || {
                    let shared = editor.get(id)?;
                    let mut doc = shared.lock().map_err(|e| e.to_string())?;
                    let page = match doc.discard_changes() {
                        Ok(page) => Some(page),
                        Err(error) => {
                            // There is no disk copy to put on the shelf when
                            // a named file was never saved or was deleted.
                            let missing = doc
                                .local_path()
                                .is_some_and(|path| matches!(path.try_exists(), Ok(false)));
                            if !missing {
                                return Err(error);
                            }
                            None
                        }
                    };
                    Ok(Action::Discarded(id, page))
                });
            }
        }
    }

    // Keep the live document (including its undo stack) until both stores
    // have acknowledged the removal. A previous checkpoint must finish first.
    fn discard_local(&mut self, ctx: &egui::Context, index: usize) {
        let buffer = &self.workspace.open[index];
        let id = buffer.view.id;
        let revision = buffer.page.info.revision;
        let path = buffer.page.info.path.as_ref().map(PathBuf::from);
        let mut view = self.session_view_except(Some(id));
        view.active = view
            .open
            .get(index.min(view.open.len().saturating_sub(1)))
            .map(|v| v.id);
        let previous = self.checkpoint_worker.clone();
        let store = self.workspace.store.clone();
        let editor = self.workspace.editor.clone();
        let project = self
            .quality
            .project_path
            .clone()
            .map(|p| (p, self.project_snapshot_except(Some(id))));
        self.job(ctx, move || {
            if let Some(worker) = previous {
                worker.wait();
            }
            editor.check_membership_writable_blocking()?;
            if editor
                .get(id)?
                .lock()
                .map_err(|e| e.to_string())?
                .revision()
                != revision
            {
                return Err("The draft changed. Review it before discarding.".into());
            }
            let path = path.filter(|p| p.is_file());
            if let Some(path) = &path {
                hedit::session::remember_closed(&mut view.recently_closed, path.clone());
            }
            if let Some((project, snapshot)) = project {
                hedit::projects::save_workspace_for_session(&project, &snapshot?.read()?, &store)?;
                #[cfg(test)]
                crate::checkpoint_test::pause(store.directory(), "project-written");
            }
            store.save(&editor, view)?;
            Ok(Action::LocalDiscarded(id, revision, path))
        });
        self.discard_job = self.jobs.active_id();
    }

    pub(super) fn finish_discard(&mut self, id: u64, revision: u64, path: Option<PathBuf>) {
        let Some(index) = self.workspace.open.iter().position(|b| b.view.id == id) else {
            return;
        };
        if self.workspace.open[index].page.info.revision != revision {
            self.error = Some("The draft changed during close. Your edits are still open.".into());
            self.cancel_close();
        } else if let Err(error) = self.workspace.forget(index) {
            self.error = Some(error);
            self.cancel_close();
        } else if let Some(path) = path {
            hedit::session::remember_closed(&mut self.workspace.recently_closed, path);
        }
        self.changed();
    }

    // A held button shortcut must not activate the next prompt or type into
    // the editor when focus returns. Winit pairs Space with a text event.
    pub(super) fn filter_close_repeats(&mut self, ctx: &egui::Context) {
        ctx.input_mut(|input| {
            let mut space = false;
            input.events.retain(|event| {
                if std::mem::take(&mut space) && matches!(event, egui::Event::Text(t) if t == " ") {
                    return false;
                }
                let egui::Event::Key {
                    key: key @ (Key::Enter | Key::Space),
                    pressed: true,
                    repeat,
                    ..
                } = event
                else {
                    return true;
                };
                if !repeat {
                    self.close_key_held = self.close_flow.as_ref().map(|_| *key);
                } else if self.close_flow.is_some() || self.close_key_held == Some(*key) {
                    space = *key == Key::Space;
                    return false;
                }
                true
            });
            self.close_key_held = self.close_key_held.filter(|key| input.key_down(*key));
        });
    }

    pub(super) fn close_dialog(&mut self, ctx: &egui::Context) {
        let Some(flow) = &mut self.close_flow else {
            return;
        };
        let Some(&id) = flow.tabs.front() else {
            return;
        };
        if matches!(self.remote_ui.picker, Some(remote::Picker::Save(target)) if target == id) {
            return;
        }
        let Some(buffer) = self.workspace.open.iter().find(|b| b.view.id == id) else {
            return;
        };
        // A window close can arrive while another job is still running.
        if !needs_confirmation(buffer) {
            return;
        }
        let busy = self.jobs.is_running();
        let mut choice = None;
        let dialog = egui::Id::unique("save-before-close");
        let response = egui::Modal::new(dialog).show(ctx, |ui| {
            let viewport = ctx.content_rect();
            ui.set_width((viewport.width() - 40.0).clamp(0.0, 480.0));
            let question = format!("Save changes to {}?", buffer.view.name);
            // A long name or path must not push the warning or actions offscreen.
            egui::ScrollArea::vertical()
                .id_salt(id)
                .max_height(viewport.height() * 0.4)
                .show(ui, |ui| {
                    controls::dialog_heading(ui, &question);
                    if let Some(path) = &buffer.page.info.path {
                        ui.label(path);
                    } else {
                        ui.label("This tab hasn't been saved to a file.");
                    }
                });
            ui.add_space(8.0);
            let remote_note = self.workspace.remote.is_some() && buffer.page.info.path.is_none();
            ui.label(if remote_note {
                "This note will remain in Closed Files on the host."
            } else if buffer.page.info.path.is_some() {
                "Your changes will be lost if you don't save them."
            } else {
                "Discarding this note removes it from the session. You cannot reopen it."
            });
            ui.add_space(12.0);
            // Never carry a focused Discard button over to the next document.
            ui.push_id(id, |ui| {
                if busy {
                    ui.disable();
                }
                ui.horizontal_wrapped(|ui| {
                    let save =
                        controls::primary_button(ui, &self.theme, Command::Save.label(), true);
                    if !busy && flow.prompted != Some(id) {
                        save.request_focus();
                        flow.prompted = Some(id);
                    }
                    if save.clicked() {
                        choice = Some(Choice::Save);
                    }
                    let discard = if remote_note {
                        controls::secondary_button(ui, "Close", true)
                    } else {
                        controls::destructive_button(ui, &self.theme, "Discard", true)
                    };
                    if discard.clicked() {
                        choice = Some(Choice::Discard);
                    }
                    if controls::secondary_button(ui, "Cancel", true).clicked() {
                        choice = Some(Choice::Cancel);
                    }
                });
            });
            if busy {
                ui.spinner();
            }
        });
        if !busy && response.should_close() {
            choice = Some(Choice::Cancel);
        }
        if !busy
            && choice.is_none()
            && response.is_top_modal
            && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter))
        {
            choice = Some(Choice::Save);
        }
        if let Some(choice) = choice {
            self.choose_close(ctx, choice);
        }
    }
}
