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

    fn take_tab_drop_at(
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

    pub(super) fn group_tabs(
        &mut self,
        ui: &mut egui::Ui,
        group: usize,
        focused: usize,
        active: usize,
    ) -> bool {
        if !self.settings.show_tab_bar || self.distraction_free {
            return false;
        }
        let split = self.panes.mode != 0;
        let metrics = hedit::ui_style::Metrics::for_ui(ui);
        self.tab_strip.sync(ui, &self.workspace, self.generation);
        // The single strip is already in workspace order. Only split groups need a mapping.
        let indices = split.then(|| self.tab_strip.group_indices(&self.group_tab_ids(group)));
        let group_id = self.panes.group_id(group);
        let pdf_selected = self.pdf_tabs.active(group_id).is_some();
        let review_here = self.source_control.review_tab
            && (!split || self.source_control.review_group == Some(group_id));
        let review_selected = if split {
            review_here && self.source_control.review_selected
        } else {
            self.source_control.open
        };
        let selected = (!pdf_selected && !review_selected && !self.showing_pinned_search_in(group))
            .then_some(active);
        let prefix = if !split || review_here {
            self.git_pinned_tabs_width()
        } else {
            0.0
        };
        let mut extra = if split { metrics.control } else { 28.0 };
        if review_here {
            extra += self.git_review_tabs_width();
        }
        let mut select = None;
        let mut promote = None;
        let mut close = None;
        let mut action = None;
        let mut drop = None;
        let mut focus = false;
        let mut draw = |ui: &mut egui::Ui| {
            let scroll = egui::ScrollArea::horizontal();
            let scroll = if split {
                focus |= ui
                    .selectable_label(group == focused, format!("Group {}", group + 1))
                    .clicked();
                scroll
                    .id_salt(("group-tabs", group))
                    .max_height(metrics.tab)
                    .auto_shrink([false, false])
            } else {
                scroll.id_salt("tab-strip")
            };
            scroll.show_viewport(ui, |ui, viewport| {
                let layout = self.tab_strip.layout(
                    ui,
                    viewport,
                    prefix,
                    extra,
                    indices.as_deref(),
                    (group == focused && !pdf_selected).then_some(active),
                );
                if !split {
                    ui.painter()
                        .rect_filled(layout.track, 18, self.theme.elevated.color());
                }
                ui.horizontal(|ui| {
                    if prefix > 0.0 {
                        focus |= self.git_review_tabs(ui, group, true);
                    }
                    ui.add_space(layout.before);
                    for position in layout.visible {
                        let index = indices.as_ref().map_or(position, |order| order[position]);
                        let id = self.workspace.open[index].view.id;
                        let tab = |ui: &mut egui::Ui| {
                            self.document_tab(ui, index, Some(index) == selected)
                        };
                        let shown = if split {
                            ui.push_id(("group-tab", group, id), tab)
                        } else {
                            ui.push_id((id, self.workspace.open[index].page.info.id), tab)
                        }
                        .inner;
                        if shown.selected {
                            select = Some(index);
                        }
                        if shown.promoted {
                            promote = Some(id);
                        }
                        if shown.dragged {
                            self.quality.tab_drag = Some(id);
                            self.quality.tab_drag_group = split.then_some(group);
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
                    ui.add_space(layout.after);
                    focus |= self.pdf_tabs(ui, group);
                    focus |= self.pinned_search_tab_strip(ui, group);
                    if review_here {
                        focus |= self.git_review_tabs(ui, group, false);
                    }
                    if self.new_tab_button(ui, split) {
                        action = Some(Command::New);
                    }
                });
            });
        };
        if let Some(indices) = &indices {
            let bar = ui.horizontal(draw).response;
            if drop.is_none() {
                drop = self
                    .take_tab_drop_at(ui, bar.rect)
                    .map(|(id, source)| (source.unwrap_or(group), id, indices.len()));
            }
        } else {
            draw(ui);
        }
        if self.jobs.is_running() || self.closing {
            return false;
        }
        if let Some(id) = promote {
            self.quality.promote_preview(id);
        }
        if let Some((source, id, position)) = drop {
            if split {
                self.move_group_tab(source, group, id, position);
                return true;
            }
            self.reorder_workspace_tab(id, position);
        }
        focus |= select.is_some() || close.is_some() || action.is_some();
        if focus && self.panes.focused != group {
            self.focus_group(group, false);
        }
        if let Some(index) = select {
            self.select_tab(index);
        }
        if let Some(index) = close {
            if split {
                self.select_tab(index);
            }
            self.request_tab_close(ui.ctx(), self.workspace.open[index].view.id);
        }
        if let Some(command) = action {
            self.execute(ui.ctx(), command);
        }
        focus
    }

    fn new_tab_button(&self, ui: &mut egui::Ui, split: bool) -> bool {
        if split {
            return icons::button(ui, Icon::Add, "New file in this group").clicked();
        }
        ui.add_enabled_ui(!self.jobs.is_running() && !self.closing, |ui| {
            icons::button(ui, Icon::Add, "New file")
        })
        .inner
        .on_hover_text(format!("New file · {}", self.shortcut_text(Command::New)))
        .clicked()
    }

    fn reorder_workspace_tab(&mut self, id: u64, target: usize) {
        let active = self.active().view.id;
        let Some(source) = self.workspace.open.iter().position(|b| b.view.id == id) else {
            return;
        };
        let buffer = self.workspace.open.remove(source);
        self.workspace
            .open
            .insert(target.min(self.workspace.open.len()), buffer);
        self.workspace.active = self
            .workspace
            .open
            .iter()
            .position(|b| b.view.id == active)
            .unwrap_or(0);
        self.changed();
    }
}

#[cfg(test)]
#[test]
fn middle_click_closes_only_the_tab_in_the_clicked_group() {
    use crate::app::tests::{frame, text_rect};
    for mode in [0, 1] {
        let dir = tempfile::tempdir().unwrap();
        let (mut workspace, _) = Workspace::restore(dir.path().join("session")).unwrap();
        workspace.name_scratchpad(0, "Close me").unwrap();
        workspace.new_buffer().unwrap();
        workspace.active = 0;
        let shared = workspace.open[0].view.id;
        let editing = workspace.open[1].view.id;
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        app.settings.show_sidebar = false;
        app.split(mode);
        app.select_tab(1);
        frame(&ctx, &mut app, vec![]);
        let output = frame(&ctx, &mut app, vec![]);
        let pos = output
            .shapes
            .iter()
            .filter_map(|s| text_rect(&s.shape, "Close me"))
            .map(|r| r.center())
            .min_by(|a, b| a.x.total_cmp(&b.x))
            .unwrap();
        for pressed in [true, false] {
            frame(
                &ctx,
                &mut app,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Middle,
                        pressed,
                        modifiers: Modifiers::NONE,
                    },
                ],
            );
        }
        assert_eq!(app.active().view.id, editing);
        assert_eq!(app.group_tab_ids(0), [editing]);
        if mode == 1 {
            assert_eq!(app.group_tab_ids(1), [shared]);
        }
        assert_eq!(app.workspace.open.len(), 1 + usize::from(mode));
    }
}
