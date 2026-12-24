//! Per-group tab strips contain IDs and derived geometry, never text buffers.
use super::*;
use hedit::icons::{self, Icon};

impl HeditApp {
    pub(super) fn document_tab_tooltip(&self, buffer: &Buffer) -> String {
        let Some(path) = buffer.page.info.path.as_deref() else {
            return "Unsaved file · included in recovery".to_owned();
        };
        let mut tooltip = self
            .workspace
            .remote
            .as_ref()
            .and_then(|remote| {
                let relative = remote.relative(std::path::Path::new(path)).ok()?;
                Some(format!(
                    "{}:{}/{}",
                    remote.config.target.host,
                    remote.config.root.trim_end_matches('/'),
                    String::from_utf8_lossy(&relative)
                ))
            })
            .unwrap_or_else(|| path.to_owned());
        if self.quality.preview == Some(buffer.view.id) {
            tooltip.push_str("\nDouble-click to keep open");
        }
        tooltip
    }

    pub(super) fn finish_tab_drag(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.pointer.any_released() || !i.pointer.any_down()) {
            self.quality.tab_drag = None;
            self.quality.tab_drag_group = None;
        }
    }

    pub(super) fn take_tab_drop_at(
        &mut self,
        ui: &egui::Ui,
        rect: egui::Rect,
    ) -> Option<(u64, Option<usize>)> {
        // The entire tab, including its close control, is a drop target.
        if self.quality.tab_drag.is_some()
            && ui.input(|i| i.pointer.button_released(egui::PointerButton::Primary))
            && ui.rect_contains_pointer(rect)
        {
            return Some((
                self.quality.tab_drag.take()?,
                self.quality.tab_drag_group.take(),
            ));
        }
        None
    }

    pub(super) fn group_tabs(&mut self, ui: &mut egui::Ui, group: usize, focused: usize) -> bool {
        if !self.settings.show_tab_bar || self.distraction_free {
            return false;
        }
        let metrics = hedit::ui_style::Metrics::for_ui(ui);
        self.tab_strip.sync(ui, &self.workspace);
        let lookup: std::collections::HashMap<_, _> = self
            .workspace
            .open
            .iter()
            .enumerate()
            .map(|(i, b)| (b.view.id, i))
            .collect();
        let indices: Vec<_> = self
            .group_tab_ids(group)
            .iter()
            .filter_map(|id| lookup.get(id).copied())
            .collect();
        let mut offsets = Vec::with_capacity(indices.len() + 1);
        offsets.push(0.0);
        for &index in &indices {
            offsets.push(offsets.last().copied().unwrap() + self.tab_strip.entry_width(index));
        }
        let total = offsets.last().copied().unwrap_or(0.0);
        let mut select = None;
        let mut promote = None;
        let mut close = None;
        let mut action = None;
        let mut drop = None;
        let mut focus = false;
        let pdf_selected = self.showing_pdf();
        let review_here = self.source_control.review_tab
            && self.source_control.review_group == Some(self.panes.focused_id());
        let mut review = false;
        let mut close_review = false;
        let bar = ui
            .horizontal(|ui| {
                focus |= ui
                    .selectable_label(group == focused, format!("Group {}", group + 1))
                    .clicked();
                egui::ScrollArea::horizontal()
                    .id_salt(("group-tabs", group))
                    .max_height(metrics.tab)
                    .auto_shrink([false, false])
                    .show_viewport(ui, |ui, viewport| {
                        let first = offsets
                            .partition_point(|x| *x < viewport.left())
                            .saturating_sub(2)
                            .min(indices.len());
                        let end = (offsets.partition_point(|x| *x <= viewport.right()) + 1)
                            .min(indices.len());
                        let origin = ui.cursor().min;
                        if group == focused && !pdf_selected {
                            if let Some(position) =
                                indices.iter().position(|i| *i == self.workspace.active)
                            {
                                if self.tab_strip.reveal(
                                    self.active().view.id,
                                    position,
                                    viewport.width(),
                                ) {
                                    ui.scroll_to_rect(
                                        egui::Rect::from_min_max(
                                            origin + egui::vec2(offsets[position], 0.0),
                                            origin + egui::vec2(offsets[position + 1], metrics.tab),
                                        ),
                                        None,
                                    );
                                }
                            }
                        }
                        ui.set_min_size(egui::vec2(
                            total + metrics.control + if review_here { 160.0 } else { 0.0 },
                            metrics.tab,
                        ));
                        ui.spacing_mut().item_spacing.x = 2.0;
                        ui.horizontal(|ui| {
                            ui.add_space(offsets[first]);
                            for (position, &index) in
                                indices.iter().enumerate().take(end).skip(first)
                            {
                                let id = self.workspace.open[index].view.id;
                                let selected = index == self.workspace.active
                                    && !pdf_selected
                                    && !self.showing_pinned_search()
                                    && !(review_here && self.source_control.review_selected);
                                let shown = ui
                                    .push_id(("group-tab", group, id), |ui| {
                                        self.document_tab(
                                            ui,
                                            index,
                                            selected,
                                            self.can_close_group_tab(index),
                                            true,
                                        )
                                    })
                                    .inner;
                                if shown.selected {
                                    select = Some(index);
                                }
                                if shown.promoted {
                                    promote = Some(id);
                                }
                                if shown.dragged {
                                    self.quality.tab_drag = Some(id);
                                    self.quality.tab_drag_group = Some(group);
                                }
                                if shown.closed {
                                    close = Some(index);
                                }
                                if let Some(command) = shown.command {
                                    if command != Command::Shelf {
                                        select = Some(index);
                                    }
                                    action = Some(command);
                                }
                                if let Some((id, source)) = self.take_tab_drop_at(ui, shown.rect) {
                                    drop = Some((source.unwrap_or(group), id, position));
                                }
                                if self.tab_strip.measured(index, shown.rect.width()) {
                                    ui.ctx().request_repaint();
                                }
                            }
                            ui.add_space(total - offsets[end]);
                            focus |= self.pdf_tabs(ui, group);
                            focus |= self.pinned_search_tab_strip(ui);
                            if review_here {
                                ui.horizontal(|ui| {
                                    let tab = ui.selectable_label(
                                        self.source_control.review_selected,
                                        "Git review",
                                    );
                                    if std::mem::take(&mut self.source_control.reveal_review) {
                                        tab.scroll_to_me(Some(egui::Align::Max));
                                    }
                                    review = tab.clicked();
                                    close_review =
                                        controls::close_button(ui, "Close Git review").clicked();
                                });
                            }
                            if icons::button(ui, Icon::Add, "New file in this group").clicked() {
                                action = Some(Command::New);
                                focus = true;
                            }
                        });
                    });
            })
            .response;
        if drop.is_none() {
            drop = self
                .take_tab_drop_at(ui, bar.rect)
                .map(|(id, source)| (source.unwrap_or(group), id, indices.len()));
        }
        if self.jobs.is_running() || self.closing {
            return false;
        }
        if let Some(id) = promote {
            self.quality.promote_preview(id);
        }
        if review {
            self.activate_review();
            focus = true;
        }
        if close_review {
            self.source_control.review_tab = false;
            self.leave_review();
            self.focus_editor = true;
            focus = true;
        }
        if let Some((source, id, position)) = drop {
            self.move_group_tab(source, group, id, position);
            return true;
        }
        if let Some(index) = select {
            self.select_tab(index);
            focus = true;
        }
        if let Some(index) = close {
            self.select_tab(index);
            self.request_tab_close(ui.ctx(), self.workspace.open[index].view.id);
            focus = true;
        }
        if let Some(command) = action {
            self.execute(ui.ctx(), command);
            focus = true;
        }
        focus
    }
}
