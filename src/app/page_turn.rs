//! Read a neighbouring window of a large file without blocking edits to this one.
use super::*;

#[derive(PartialEq)]
pub(super) struct Origin {
    group: u64,
    document: u64,
    revision: u64,
    start: u64,
    cursor: usize,
    top: f64,
}

fn adjacent_page(doc: &mut Document, edge: u64, forward: bool) -> Result<Page, String> {
    if forward {
        return doc.page(edge);
    }
    let mut page = doc.page(edge.saturating_sub(PAGE_SIZE))?;
    if page.end < edge {
        // A page may end early at a newline. Read with overlap so going back
        // from an arbitrary jump never skips the tail of a line.
        page = doc.page(edge.saturating_sub(PAGE_SIZE / 2))?;
    }
    let len = edge
        .checked_sub(page.start)
        .and_then(|len| usize::try_from(len).ok())
        .filter(|&len| page.text.is_char_boundary(len))
        .ok_or("The previous page no longer meets this page.")?;
    page.text.truncate(len);
    page.end = edge;
    Ok(page)
}

impl HeditApp {
    fn page_origin(&self, ctx: &egui::Context) -> Option<Origin> {
        let b = self.active();
        if !b.page.info.paged
            || self.jobs.is_running()
            || !self.editor_input_enabled()
            || self.source_control.open
            || self.showing_pinned_search()
            || !ctx.memory(|m| m.has_focus(self.editor_id()))
            || b.view.anchor != b.view.head
            || !b.view.selections.is_empty()
            // Split views share a single page but have independent local cursors.
            || (0..self.panes.groups()).any(|i| {
                i != self.panes.focused && self.group_contains(self.panes.group_id(i), b.view.id)
            })
        {
            return None;
        }
        Some(Origin {
            group: self.panes.focused_id(),
            document: b.view.id,
            revision: b.page.info.revision,
            start: b.page.start,
            cursor: b.view.head,
            top: b.view.scroll_top,
        })
    }

    pub(super) fn page_turn_input<R>(
        &mut self,
        ui: &egui::Ui,
        scroll: &egui::scroll_area::ScrollAreaOutput<R>,
        prior_top: f64,
        before: hedit::advanced::Selection,
    ) {
        let ctx = ui.ctx();
        if self.pending_page.is_some() || before.anchor != before.head {
            return;
        }
        let b = self.active();
        let hovered = ui.rect_contains_pointer(scroll.inner_rect);
        let intent = ctx.input(|input| {
            input.events.iter().find_map(|event| match event {
                egui::Event::MouseWheel {
                    delta, modifiers, ..
                } if hovered
                    && modifiers.is_none()
                    && delta.y != 0.0
                    && prior_top == b.view.scroll_top =>
                {
                    Some((delta.y < 0.0, false))
                }
                egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } if modifiers.is_none() => match key {
                    Key::PageDown => Some((true, true)),
                    Key::PageUp => Some((false, true)),
                    Key::ArrowUp if before.head == 0 => Some((false, false)),
                    Key::ArrowDown if before.head == b.page.text.chars().count() => {
                        Some((true, false))
                    }
                    _ => None,
                },
                _ => None,
            })
        });
        let Some((forward, page_key)) = intent else {
            return;
        };
        let Some(origin) = self.page_origin(ctx) else {
            return;
        };
        let max = (scroll.content_size.y - scroll.inner_rect.height()).max(0.0);
        let top = origin.top as f32;
        let remaining = if forward { max - top } else { top };
        // A wheel event is smoothed over several frames, including the first
        // frame of the new page. Page Up/Down should cross a partial row.
        let tolerance = if page_key {
            self.settings.font_size * 1.5
        } else {
            1.0
        };
        // Blank space below the last line can still be scrollable after
        // moving the caret to the end of the page. Page Down at the final
        // caret should reach actual text.
        let at_end = page_key
            && forward
            && before.head == b.page.text.chars().count()
            && b.page.end < b.page.info.size;
        if remaining > tolerance && !at_end {
            if page_key {
                let step = scroll.inner_rect.height() * 0.9;
                let b = &mut self.workspace.open[self.workspace.active];
                b.view.scroll_top =
                    (top + if forward { step } else { -step }).clamp(0.0, max) as f64;
                b.restore_cursor = true;
                self.changed();
                ctx.request_repaint();
            }
            return;
        }
        self.start_page_turn(ctx, origin, forward);
    }

    fn start_page_turn(&mut self, ctx: &egui::Context, origin: Origin, forward: bool) {
        let page = &self.active().page;
        let edge = if forward { page.end } else { page.start };
        if (forward && edge >= page.info.size) || (!forward && edge == 0) {
            return;
        }
        let editor = Arc::clone(&self.workspace.editor);
        let id = origin.document;
        let tx = self.tx.clone();
        let wake = ctx.clone();
        match thread::Builder::new()
            .name("hedit-page".into())
            .spawn(move || {
                let result = jobs::run(|| {
                    let shared = editor.get(id)?;
                    let mut doc = shared
                        .lock()
                        .map_err(|e| e.to_string())?
                        .workspace_snapshot();
                    adjacent_page(&mut doc, edge, forward)
                });
                let _ = tx.send(Ok(Action::PageTurn(result)));
                wake.request_repaint();
            }) {
            Ok(_) => self.pending_page = Some(origin),
            Err(error) => self.error = Some(format!("Cannot read another page: {error}")),
        }
    }

    pub(super) fn finish_page_turn(&mut self, ctx: &egui::Context, result: Result<Page, String>) {
        let Some(origin) = self.pending_page.take() else {
            return;
        };
        if self.page_origin(ctx).as_ref() != Some(&origin) {
            return;
        }
        // Worker results arrive before TextEdit handles this frame's input.
        // Keep typing, paste and pointer selection on the page the user saw.
        if ctx.input(|input| {
            input.pointer.any_pressed()
                || input.events.iter().any(|e| {
                    matches!(
                        e,
                        egui::Event::Text(_)
                            | egui::Event::Paste(_)
                            | egui::Event::Cut
                            | egui::Event::Ime(_)
                            | egui::Event::Key {
                                pressed: true,
                                key: Key::Backspace | Key::Delete | Key::Enter | Key::Tab,
                                ..
                            }
                    )
                })
        }) {
            return;
        }
        let page = match result {
            Ok(page) if page.info.revision == origin.revision => page,
            Ok(_) => return,
            Err(error) => {
                self.error = Some(error);
                return;
            }
        };
        let backwards = page.start < origin.start;
        let cursor = if backwards {
            page.text.chars().count()
        } else {
            0
        };
        let b = &mut self.workspace.open[self.workspace.active];
        b.set_page(page);
        b.view.head = cursor;
        b.view.anchor = cursor;
        b.view.scroll_top = 0.0;
        b.reveal_cursor = backwards;
        self.save_view_in_group(origin.group, self.workspace.active);
        self.focus_editor = true;
        self.changed();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tests::{frame, key};

    fn paged() -> (tempfile::TempDir, egui::Context, HeditApp) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes.txt");
        std::fs::write(&path, "abc\u{e9}\r\n".repeat(310_000)).unwrap();
        let (mut workspace, _) = Workspace::restore(dir.path().join("session")).unwrap();
        let mut doc = Document::open(workspace.editor.id(), &path).unwrap();
        let page = doc.page(0).unwrap();
        assert!(page.info.paged);
        workspace.add(doc, page).unwrap();
        let ctx = egui::Context::default();
        let app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        ctx.memory_mut(|m| m.request_focus(app.editor_id()));
        (dir, ctx, app)
    }

    fn finish(app: &mut HeditApp, ctx: &egui::Context) {
        let started = Instant::now();
        while app.pending_page.is_some() {
            assert!(started.elapsed() < Duration::from_secs(5));
            app.receive(ctx);
            thread::yield_now();
        }
        assert!(app.error.is_none(), "{:?}", app.error);
    }

    #[test]
    fn undo_and_redo_follow_the_caret_when_an_edit_promotes_a_full_buffer() {
        use hedit::advanced::Selection;
        let dir = tempfile::tempdir().unwrap();
        let (mut workspace, _) = Workspace::restore(dir.path().join("session")).unwrap();
        let original = "abc\u{e9}x\r\n".repeat(262_144);
        assert_eq!(original.len() as u64, hedit::document::SMALL_LIMIT);
        workspace.open[0].page.text = original.clone();
        workspace.edit(0, "").unwrap();
        assert!(!workspace.open[0].page.info.paged);
        let head = original.chars().count() - 3;
        workspace.open[0].view.anchor = head - 1;
        workspace.open[0].view.head = head;
        workspace.open[0].view.selections = vec![Selection::caret(1)];
        let mut edited = original.clone();
        edited.replace_range(original.len() - 5..original.len() - 3, "XYZ");
        workspace.open[0].page.text = edited.clone();
        workspace.edit(0, &original).unwrap();
        assert!(workspace.open[0].page.info.paged);
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        app.set_selections(vec![Selection::caret(head + 2)]);
        for redo in [false, true, false] {
            app.history(&ctx, redo);
            crate::app::tests::finish_app_job(&mut app, &ctx);
            let b = app.active();
            let source = if redo { &edited } else { &original };
            assert!(b.page.start > 0 && b.page.text.len() as u64 <= PAGE_SIZE);
            assert_eq!(b.page.text, source[b.page.start as usize..]);
            let end = b.page.cursor_at(source.len() as u64 - 3).unwrap();
            assert_eq!(b.view.head, end);
            assert_eq!(b.view.anchor, if redo { end } else { end - 1 });
            assert!(b.view.selections.is_empty());
        }
    }

    #[test]
    fn backwards_from_a_mid_line_jump_has_no_gap_or_overlap() {
        let (_dir, _ctx, app) = paged();
        let shared = app.workspace.editor.get(app.active().view.id).unwrap();
        let mut doc = shared.lock().unwrap();
        // Jump into a line where a normal backwards read trims to the last CRLF.
        let edge = doc.page(PAGE_SIZE + 7).unwrap().start;
        let previous = adjacent_page(&mut doc, edge, false).unwrap();
        assert_eq!(previous.end, edge);
        let next = adjacent_page(&mut doc, previous.end, true).unwrap();
        assert_eq!(next.start, edge);
        let expected = "abc\u{e9}\r\n".repeat(100_000);
        assert_eq!(
            previous.text,
            expected[previous.start as usize..edge as usize]
        );
        assert_eq!(next.text, expected[edge as usize..next.end as usize]);
    }

    #[test]
    fn a_late_page_never_replaces_an_edit_or_selection() {
        let (_dir, ctx, mut app) = paged();
        let origin = app.page_origin(&ctx).unwrap();
        app.start_page_turn(&ctx, origin, true);
        assert!(app.pending_page.is_some() && !app.jobs.is_running());
        let index = app.workspace.active;
        let old = app.active().page.text.clone();
        app.workspace.open[index].page.text.insert_str(0, "edit");
        app.workspace.edit(index, &old).unwrap();
        finish(&mut app, &ctx);
        assert_eq!(app.active().page.start, 0);
        assert!(app.active().page.text.starts_with("edit"));
        assert!(app.active().page.info.dirty);
        let origin = app.page_origin(&ctx).unwrap();
        app.start_page_turn(&ctx, origin, true);
        app.workspace.open[index].view.head = 3;
        finish(&mut app, &ctx);
        assert_eq!(app.active().page.start, 0);
        assert_eq!(app.active().view.head, 3);
        assert!(app.page_origin(&ctx).is_none());
    }

    #[test]
    fn late_page_does_not_steal_focus_or_move_shared_split_views() {
        let (_dir, ctx, mut app) = paged();
        let origin = app.page_origin(&ctx).unwrap();
        app.start_page_turn(&ctx, origin, true);
        let other = egui::Id::unique("find-field");
        ctx.memory_mut(|m| m.request_focus(other));
        finish(&mut app, &ctx);
        assert_eq!(app.active().page.start, 0);
        assert!(ctx.memory(|m| m.has_focus(other)));
        ctx.memory_mut(|m| m.request_focus(app.editor_id()));
        let origin = app.page_origin(&ctx).unwrap();
        app.start_page_turn(&ctx, origin, true);
        app.split(1);
        finish(&mut app, &ctx);
        assert!(app.page_origin(&ctx).is_none());
        assert_eq!(app.active().page.start, 0);
    }

    #[test]
    fn manual_page_navigation_wins_over_a_pending_wheel_turn() {
        let (_dir, ctx, mut app) = paged();
        let origin = app.page_origin(&ctx).unwrap();
        app.start_page_turn(&ctx, origin, true);
        let target = PAGE_SIZE * 7;
        app.load_page(&ctx, target, false);
        crate::app::tests::finish_app_job(&mut app, &ctx);
        finish(&mut app, &ctx);
        assert_eq!(app.active().page.start, target);
    }

    #[test]
    fn narrow_page_controls_fit_and_report_the_first_boundary() {
        let (_dir, ctx, mut app) = paged();
        ctx.enable_accesskit();
        app.settings.ui_font_size = 20.0;
        app.settings.ui_density = hedit::ui_style::Density::Comfortable;
        app.settings.show_sidebar = false;
        let size = egui::vec2(440.0, 480.0);
        for _ in 0..3 {
            crate::app::tests::frame_size(&ctx, &mut app, vec![], size);
        }
        let output = crate::app::tests::frame_size(&ctx, &mut app, vec![], size);
        let tree = output.platform_output.accesskit_update.unwrap();
        for (label, disabled) in [
            ("|‹ Start", true),
            ("‹ Previous", true),
            ("Next ›", false),
            ("End ›|", false),
        ] {
            let (_, node) = tree
                .nodes
                .iter()
                .find(|(_, n)| n.label() == Some(label))
                .unwrap();
            assert_eq!(node.is_disabled(), disabled);
            let bounds = node.bounds().unwrap();
            assert!(
                bounds.height() >= 35.0 && bounds.x1 <= f64::from(size.x),
                "{label} {bounds:?}"
            );
        }
    }

    #[test]
    fn page_down_after_page_end_skips_scroll_past_end_padding() {
        let (_dir, ctx, mut app) = paged();
        app.settings.scroll_past_end = true;
        let edge = app.active().page.end;
        frame(&ctx, &mut app, vec![]);
        let last = if cfg!(target_os = "macos") {
            key(Key::ArrowDown, Modifiers::COMMAND | Modifiers::MAC_CMD)
        } else {
            key(Key::End, Modifiers::CTRL | Modifiers::COMMAND)
        };
        frame(&ctx, &mut app, vec![last]);
        frame(&ctx, &mut app, vec![]);
        assert_eq!(
            app.active().view.head,
            app.active().page.text.chars().count()
        );
        frame(&ctx, &mut app, vec![key(Key::PageDown, Modifiers::NONE)]);
        finish(&mut app, &ctx);
        assert_eq!(app.active().page.start, edge);
        assert_eq!(app.active().view.head, 0);
    }

    #[test]
    fn wheel_then_page_up_crosses_a_boundary_in_both_directions() {
        let (_dir, ctx, mut app) = paged();
        let edge = app.active().page.end;
        let index = app.workspace.active;
        app.workspace.open[index].view.scroll_top = 10_000_000.0;
        app.workspace.open[index].restore_cursor = true;
        frame(&ctx, &mut app, vec![]);
        frame(&ctx, &mut app, vec![]);
        assert!(app.active().view.scroll_top > 0.0);
        frame(
            &ctx,
            &mut app,
            vec![
                egui::Event::PointerMoved(egui::pos2(640.0, 410.0)),
                egui::Event::MouseWheel {
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Wheel,
                    unit: egui::MouseWheelUnit::Point,
                    delta: egui::vec2(0.0, -20.0),
                    modifiers: Modifiers::NONE,
                },
            ],
        );
        finish(&mut app, &ctx);
        assert_eq!(app.active().page.start, edge);
        frame(&ctx, &mut app, vec![]);
        frame(&ctx, &mut app, vec![key(Key::PageUp, Modifiers::NONE)]);
        finish(&mut app, &ctx);
        assert_eq!(
            app.active().page.end,
            edge,
            "scroll {}, editor focused {}, pending {}",
            app.active().view.scroll_top,
            ctx.memory(|m| m.has_focus(app.editor_id())),
            app.pending_page.is_some()
        );
        assert_eq!(
            app.active().view.head,
            app.active().page.text.chars().count()
        );
    }
}
