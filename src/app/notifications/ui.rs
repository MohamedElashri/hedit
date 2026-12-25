use super::*;

impl SeverityFilter {
    fn label(self) -> &'static str {
        match self {
            Self::All => "All severities",
            Self::Errors => "Errors",
            Self::Warnings => "Warnings",
            Self::Information => "Information",
        }
    }
}

impl State {
    fn log_view(&mut self, ui: &mut egui::Ui) {
        let Some((id, page)) = self.shown_log else {
            return;
        };
        let back = ui.small_button("Back to notifications");
        if std::mem::take(&mut self.focus_requested) {
            back.request_focus();
        }
        if back.clicked() {
            self.shown_log = None;
            self.focus_requested = true;
            return;
        }
        let Some(text) = self.log(id) else {
            ui.weak("Log expired");
            return;
        };
        if let Some(entry) = self.entries.iter().find(|entry| entry.id == id) {
            let summary = entry.message.lines().next().unwrap_or(&entry.message);
            ui.add(egui::Label::new(RichText::new(summary).strong()).truncate());
            if let Some(context) = entry.context.as_ref().map(Context::label) {
                ui.add(
                    egui::Label::new(RichText::new(message_preview(&context)).weak()).truncate(),
                );
            }
        }
        let pages = text.len().max(1).div_ceil(MAX_LOG_VIEW_BYTES);
        let mut next = page;
        ui.horizontal_wrapped(|ui| {
            if ui.small_button("Copy log").clicked() {
                ui.ctx().copy_text(text.to_owned());
            }
            if pages > 1 {
                if ui
                    .add_enabled(page > 0, egui::Button::new("Previous page").small())
                    .clicked()
                {
                    next = page - 1;
                }
                ui.weak(format!("Page {} of {pages}", page + 1));
                if ui
                    .add_enabled(page + 1 < pages, egui::Button::new("Next page").small())
                    .clicked()
                {
                    next = page + 1;
                }
            }
        });
        let segment = log_page(text, page);
        let lines: Vec<_> = segment.lines().collect();
        if lines.is_empty() {
            ui.weak("No output was captured.");
        }
        let row_height = ui.text_style_height(&egui::TextStyle::Monospace);
        egui::ScrollArea::vertical()
            .id_salt(("notification-log", id, page))
            .auto_shrink([false, false])
            .show_rows(ui, row_height, lines.len(), |ui, range| {
                for line in &lines[range] {
                    let preview = message_preview(line);
                    ui.add(egui::Label::new(RichText::new(preview).monospace()).truncate());
                }
            });
        self.shown_log = Some((id, next));
    }
}

fn log_page(text: &str, page: usize) -> &str {
    let start = text.floor_char_boundary((page * MAX_LOG_VIEW_BYTES).min(text.len()));
    let end = text.floor_char_boundary(((page + 1) * MAX_LOG_VIEW_BYTES).min(text.len()));
    &text[start..end]
}

#[test]
fn log_pages_preserve_characters_at_utf8_boundaries() {
    let text = format!("{}💬tail", "a".repeat(MAX_LOG_VIEW_BYTES - 1));
    let first = log_page(&text, 0);
    let second = log_page(&text, 1);
    assert_eq!(first.len(), MAX_LOG_VIEW_BYTES - 1);
    assert_eq!(second, "💬tail");
    assert_eq!(format!("{first}{second}"), text);
}

impl HeditApp {
    pub(in crate::app) fn notification_button(&mut self, ui: &mut egui::Ui) {
        let unread = self.notifications.unread();
        let label = if unread == 0 {
            "Notifications".into()
        } else {
            format!("Notifications ({unread})")
        };
        let text = if unread == 0 {
            RichText::new(label)
        } else {
            RichText::new(label).color(self.notifications.unread_kind().color(&self.theme))
        };
        let response = ui
            .add(
                egui::Button::new(text)
                    .small()
                    .selected(self.notifications.open),
            )
            .on_hover_text("Show notification history and running work");
        if response.clicked() {
            if !self.notifications.open {
                overlays::record_opener(&response, overlays::Overlay::Notifications);
            }
            self.toggle_notifications();
            if !self.notifications.open {
                response.request_focus();
            }
        }
    }

    pub(in crate::app) fn error_banner(&mut self, root: &mut egui::Ui) {
        self.observe_editor_error();
        let Some(error) = self.error.as_deref() else {
            return;
        };
        let preview = message_preview(error);
        let (source, action) = self.notifications.active.clone().unwrap_or_default();
        let title = format!("{} error", source.label());
        let brief = preview
            .strip_prefix(CHECKPOINT_FAILED)
            .unwrap_or(preview)
            .trim_start()
            .lines()
            .next()
            .unwrap_or(preview);
        let theme = &self.theme;
        let mut dismiss = false;
        let mut activate = false;
        egui::Panel::top("editor-alert")
            .frame(
                egui::Frame::new()
                    .fill(theme.panel.color())
                    .stroke(egui::Stroke::new(1.0, theme.border.color()))
                    .inner_margin(egui::Margin::symmetric(10, 4)),
            )
            .show(root, |ui| {
                let compact = ui.available_width() < 450.0;
                ui.horizontal_wrapped(|ui| {
                    Kind::Error.marker(ui, theme);
                    ui.strong(&title);
                    let tools = |ui: &mut egui::Ui| {
                        dismiss = controls::close_button(ui, "Dismiss alert (Escape)").clicked();
                        ui.menu_button("View details", |ui| {
                            ui.set_max_width(
                                (ui.ctx().content_rect().width() - 40.0).clamp(160.0, 480.0),
                            );
                            egui::ScrollArea::vertical()
                                .max_height((ui.ctx().content_rect().height() * 0.4).max(64.0))
                                .show(ui, |ui| {
                                    ui.add(egui::Label::new(preview).wrap().selectable(true));
                                    if preview.len() < error.len() {
                                        ui.weak("Copy the message to see all details.");
                                    }
                                });
                            if ui.button("Copy message").clicked() {
                                ui.ctx().copy_text(error.to_owned());
                            }
                        });
                        if let Some(action) = &action {
                            activate = action.button(ui, self).clicked();
                        }
                    };
                    if compact {
                        ui.horizontal_wrapped(tools);
                    } else {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), tools);
                    }
                });
                ui.add(egui::Label::new(brief).truncate());
            });
        let ctx = root.ctx();
        if dismiss {
            self.dismiss_error();
        } else if let Some(action) = action.filter(|_| activate) {
            self.notification_action(ctx, action);
        }
    }

    pub(in crate::app) fn notification_center(&mut self, ctx: &egui::Context) {
        self.observe_notifications();
        if !self.notifications.open {
            return;
        }
        let mut open = true;
        let mut action = None;
        let mut remove = None;
        let mut clear = false;
        let mut problems = false;
        let mut read = Vec::new();
        let mut expand = None;
        let mut open_log = None;
        let mut dismiss = None;
        let panel_id = egui::Id::unique("notification-center");
        let language = self.languages.notification_progress().to_owned();
        let language_active = self.languages.notification_working();
        let mut cancel_build = false;
        let mut cancel_search = false;
        let mut cancel_language = false;
        let viewport = ctx.content_rect();
        let height = (viewport.height() - 100.0).clamp(160.0, 420.0);
        egui::Window::new("Notifications")
            .id(panel_id)
            .open(&mut open)
            .default_pos(egui::pos2(
                viewport.left() + 16.0,
                (viewport.bottom() - height - 60.0).max(viewport.top() + 12.0),
            ))
            .default_width((viewport.width() - 36.0).clamp(170.0, 530.0))
            .max_width((viewport.width() - 30.0).max(170.0))
            .default_height(height)
            .max_height((viewport.height() - 60.0).max(160.0))
            .collapsible(false)
            .show(ctx, |ui| {
                if self.notifications.shown_log.is_some() {
                    self.notifications.log_view(ui);
                    return;
                }
                if self.jobs.is_running() {
                    ui.horizontal_wrapped(|ui| {
                        ui.spinner();
                        ui.label("Working…");
                    });
                }
                if self.build.running() {
                    ui.horizontal_wrapped(|ui| {
                        ui.spinner();
                        let can_cancel = self.build.can_cancel();
                        let activity = if can_cancel {
                            if self.build.previous_workspace {
                                "Build from previous workspace"
                            } else {
                                "Build"
                            }
                        } else {
                            "Cancelling build"
                        };
                        ui.label(format!("{activity} · {}", self.build.name));
                        cancel_build = ui
                            .add_enabled(can_cancel, egui::Button::new("Cancel build").small())
                            .clicked();
                    });
                }
                if let Some(task) = &self.quality.folder_task {
                    let cancelling = task.cancel.load(Ordering::Relaxed);
                    ui.horizontal_wrapped(|ui| {
                        ui.spinner();
                        ui.label(if cancelling {
                            "Cancelling search…"
                        } else {
                            "Searching files…"
                        });
                        cancel_search = ui
                            .add_enabled(!cancelling, egui::Button::new("Cancel search").small())
                            .clicked();
                    });
                }
                if language_active {
                    ui.horizontal_wrapped(|ui| {
                        ui.spinner();
                        ui.label(if language.is_empty() {
                            "Language server operation…"
                        } else {
                            &language
                        });
                        cancel_language = ui.small_button("Cancel server operation").clicked();
                    });
                }
                ui.horizontal_wrapped(|ui| {
                    let history_unread = self
                        .notifications
                        .entries
                        .iter()
                        .filter(|entry| entry.lifecycle != Lifecycle::Open && !entry.read)
                        .count();
                    let history = if history_unread == 0 {
                        "History".to_owned()
                    } else {
                        format!("History ({history_unread})")
                    };
                    ui.selectable_value(
                        &mut self.notifications.tab,
                        Tab::Attention,
                        "Needs attention",
                    );
                    ui.selectable_value(&mut self.notifications.tab, Tab::History, history);
                    problems = ui.small_button("Open Problems").clicked();
                });
                ui.horizontal_wrapped(|ui| {
                    egui::ComboBox::from_id_salt("notification-severity")
                        .selected_text(self.notifications.filter.label())
                        .show_ui(ui, |ui| {
                            for filter in [
                                SeverityFilter::All,
                                SeverityFilter::Errors,
                                SeverityFilter::Warnings,
                                SeverityFilter::Information,
                            ] {
                                ui.selectable_value(
                                    &mut self.notifications.filter,
                                    filter,
                                    filter.label(),
                                );
                            }
                        });
                    let search = crate::app::bidi_view::prose_field(
                        ui,
                        &mut self.notifications.query,
                        |edit| {
                            edit.id_salt("notification-search")
                                .hint_text("Filter notifications")
                                .char_limit(256)
                                .desired_width(176.0)
                        },
                    );
                    if std::mem::take(&mut self.notifications.focus_requested) {
                        search.request_focus();
                    }
                    if self.notifications.tab == Tab::History {
                        clear = ui
                            .add_enabled(
                                self.notifications
                                    .entries
                                    .iter()
                                    .any(|entry| entry.lifecycle != Lifecycle::Open),
                                egui::Button::new("Clear history").small(),
                            )
                            .clicked();
                    }
                });
                ui.separator();
                let query = self.notifications.query.trim().to_lowercase();
                let filter = self.notifications.filter;
                let attention = self.notifications.tab == Tab::Attention;
                egui::ScrollArea::vertical()
                    .id_salt(("notifications", attention))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let mut matches = false;
                        for entry in self.notifications.entries.iter().rev().filter(|entry| {
                            attention == (entry.lifecycle == Lifecycle::Open)
                                && entry.matches(filter, &query)
                        }) {
                            matches = true;
                            ui.push_id(entry.id, |ui| {
                                egui::Frame::new()
                                    .fill(self.theme.panel.color())
                                    .inner_margin(egui::Margin::symmetric(8, 5))
                                    .corner_radius(egui::CornerRadius::same(4))
                                    .show(ui, |ui| {
                                        let header = ui.horizontal_wrapped(|ui| {
                                            entry.kind.marker(ui, &self.theme);
                                            ui.strong(entry.source.label());
                                            ui.weak(entry.kind.label());
                                            ui.weak(entry.caption());
                                            if let Some(label) = entry.lifecycle.label() {
                                                ui.weak(label);
                                            }
                                        });
                                        let summary =
                                            entry.message.lines().next().unwrap_or(&entry.message);
                                        let summary = ui.add(egui::Label::new(summary).truncate());
                                        if !entry.read
                                            && ui.clip_rect().contains_rect(
                                                header.response.rect.union(summary.rect),
                                            )
                                        {
                                            read.push((
                                                entry.id,
                                                summary.rect.center(),
                                                ui.layer_id(),
                                            ));
                                        }
                                        if let Some(context) =
                                            entry.context.as_ref().map(Context::label)
                                        {
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(message_preview(&context))
                                                        .small()
                                                        .weak(),
                                                )
                                                .truncate(),
                                            )
                                            .on_hover_text(message_preview(&context));
                                        }
                                        let expanded =
                                            self.notifications.expanded == Some(entry.id);
                                        ui.horizontal_wrapped(|ui| {
                                            if ui
                                                .small_button(if expanded {
                                                    "Hide details"
                                                } else {
                                                    "Details"
                                                })
                                                .clicked()
                                            {
                                                expand = Some((entry.id, expanded));
                                            }
                                            if entry.has_log {
                                                if self.notifications.log(entry.id).is_some() {
                                                    if ui.small_button("Open log").clicked() {
                                                        open_log = Some(entry.id);
                                                    }
                                                } else {
                                                    ui.weak("Log expired");
                                                }
                                            }
                                            if let Some(a) = entry.action.as_ref().filter(|a| {
                                                entry.lifecycle != Lifecycle::Superseded
                                                    && (!entry.has_log
                                                        || !matches!(
                                                            a,
                                                            Action::Output { .. }
                                                                | Action::GitLog { .. }
                                                        ))
                                            }) {
                                                if a.button(ui, self).clicked() {
                                                    action = Some(a.clone());
                                                }
                                            }
                                            if entry.count > 1 {
                                                ui.weak(format!("{} occurrences", entry.count));
                                            }
                                            if attention {
                                                let keeps_retry = entry.keeps_retry();
                                                let has_alert = self.notifications.active_entry
                                                    == Some(entry.id);
                                                if (!keeps_retry || has_alert)
                                                    && ui
                                                        .small_button(if keeps_retry {
                                                            "Dismiss alert"
                                                        } else {
                                                            "Dismiss"
                                                        })
                                                        .clicked()
                                                {
                                                    dismiss = Some(entry.id);
                                                }
                                            } else if controls::close_button(
                                                ui,
                                                "Remove from history",
                                            )
                                            .clicked()
                                            {
                                                remove = Some(entry.id);
                                            }
                                        });
                                        if expanded {
                                            ui.add(
                                                egui::Label::new(&entry.message)
                                                    .wrap()
                                                    .selectable(true),
                                            );
                                            if entry.truncated {
                                                ui.weak("Message truncated.");
                                            }
                                            if ui.small_button("Copy message").clicked() {
                                                ctx.copy_text(entry.message.clone());
                                            }
                                        }
                                    });
                            });
                        }
                        if !matches {
                            ui.weak(if filter != SeverityFilter::All || !query.is_empty() {
                                "No matching notifications."
                            } else if attention {
                                "Nothing needs attention."
                            } else {
                                "No history yet."
                            });
                        }
                    });
            });
        self.notifications.open = open;
        if !open {
            self.restore_transient_focus(ctx, overlays::Overlay::Notifications);
        }
        if ctx.input(|input| input.focused) {
            let top = ctx.top_layer_id();
            for (id, center, layer) in read {
                if top == Some(layer) && ctx.layer_id_at(center) == Some(layer) {
                    if let Some(entry) = self
                        .notifications
                        .entries
                        .iter_mut()
                        .find(|entry| entry.id == id)
                    {
                        entry.read = true;
                        ctx.request_repaint();
                    }
                }
            }
        }
        if let Some((id, expanded)) = expand {
            self.notifications.expanded = (!expanded).then_some(id);
        }
        if let Some(id) = open_log {
            self.notifications.shown_log = Some((id, 0));
            self.notifications.focus_requested = true;
        }
        if clear {
            self.notifications.clear_history();
        }
        if let Some(id) = remove {
            self.notifications.remove(id);
        }
        if let Some(id) = dismiss {
            self.notifications.dismiss_entry(id);
            if self.notifications.active_entry == Some(id) {
                self.dismiss_error();
            }
        }
        if cancel_build {
            self.cancel_build();
        }
        if cancel_search {
            if let Some(task) = &self.quality.folder_task {
                task.cancel.store(true, Ordering::Relaxed);
            }
        }
        if cancel_language {
            self.cancel_language_work();
            self.notify(
                Kind::Info,
                "Language-server operation cancelled. Refresh Language servers to resume.".into(),
                Some(Action::LanguageSession {
                    session: self.languages.notification_session(),
                }),
            );
        }
        if let Some(action) = action {
            self.notification_action(ctx, action);
        }
        if problems {
            self.notifications.open = false;
            self.set_panel(workbench_panel::Panel::Problems);
        }
    }
}
