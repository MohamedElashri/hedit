//! Only a commit is a document edit. Keeping candidate text out of TextEdit's
//! buffer also keeps it out of history, split views, saves and checkpoints.
use super::*;

pub(super) struct Preedit {
    owner: egui::Id,
    revision: u64,
    selection: (usize, usize),
    text: String,
    active: Option<std::ops::Range<usize>>,
}

impl HeditApp {
    pub(super) fn editor_ime(&mut self, ctx: &egui::Context) {
        use egui::{Event, ImeEvent};

        let id = self.editor_id();
        if !ctx.memory(|m| m.owns_ime_events(id)) || !self.editor_input_enabled() {
            self.editor_preedit = None;
            return;
        }
        self.ime_composing = false;
        let b = self.active();
        let revision = b.page.info.revision;
        let selection = (b.view.anchor, b.view.head);
        let mut interrupt = self
            .editor_preedit
            .as_ref()
            .is_some_and(|p| p.owner != id || p.revision != revision || p.selection != selection);
        if interrupt {
            self.editor_preedit = None;
        }
        ctx.input_mut(|input| {
            input.events.retain_mut(|event| {
                match event {
                    Event::Ime(ImeEvent::Preedit {
                        text,
                        active_range_chars,
                    }) => {
                        self.editor_preedit = (!text.is_empty()).then(|| Preedit {
                            owner: id,
                            revision,
                            selection,
                            text: std::mem::take(text),
                            active: active_range_chars.take(),
                        });
                        return false;
                    }
                    Event::Ime(ImeEvent::Commit(text)) => {
                        self.editor_preedit = None;
                        if matches!(text.as_str(), "" | "\n" | "\r") {
                            return false;
                        }
                        *event = Event::Text(std::mem::take(text));
                    }
                    Event::WindowFocused(false)
                    | Event::PointerButton { pressed: true, .. }
                    | Event::Key {
                        key:
                            Key::Escape
                            | Key::ArrowUp
                            | Key::ArrowDown
                            | Key::ArrowLeft
                            | Key::ArrowRight
                            | Key::Home
                            | Key::End
                            | Key::PageUp
                            | Key::PageDown
                            | Key::Backspace
                            | Key::Delete,
                        pressed: true,
                        ..
                    }
                    | Event::AccessKitActionRequest(egui::accesskit::ActionRequest {
                        action: egui::accesskit::Action::SetTextSelection,
                        ..
                    })
                    | Event::Text(_)
                    | Event::Paste(_)
                    | Event::Cut => {
                        interrupt |= self.editor_preedit.take().is_some();
                    }
                    _ => {}
                }
                true
            });
        });
        if interrupt {
            ctx.memory_mut(|m| m.interrupt_ime());
        }
    }
}

impl Preedit {
    pub(super) fn paint(
        &self,
        ui: &egui::Ui,
        id: egui::Id,
        caret: Option<egui::Rect>,
        font: FontId,
        theme: &Theme,
    ) {
        let Some(caret) = caret.filter(|_| self.owner == id) else {
            return;
        };
        let color = theme.text.color();
        let (galley, bidi) = ui.fonts_mut(|fonts| {
            let galley = fonts.layout_no_wrap(self.text.clone(), font, color);
            bidi_view::reorder_galley(fonts, galley, bidi_view::Base::Auto)
        });
        let clip = ui.clip_rect();
        // Keep the candidate distinct from the existing line, including
        // when replacing a selection or composing at the right edge.
        let x = caret
            .left()
            .min(clip.right() - galley.size().x - 4.0)
            .max(clip.left() + 4.0);
        let above = caret.top() - galley.size().y - 5.0;
        let y = if above >= clip.top() + 3.0 {
            above
        } else {
            caret.bottom() + 5.0
        };
        let pos = egui::pos2(x, y.min(clip.bottom() - galley.size().y - 3.0));
        let rect = egui::Rect::from_min_size(pos, galley.size());
        let painter = ui.painter();
        painter.rect(
            rect.expand2(egui::vec2(4.0, 3.0)),
            3.0,
            theme.surface.color(),
            egui::Stroke::new(1.0, theme.accent.color()),
            egui::StrokeKind::Inside,
        );
        let style = &ui.visuals().ime_composition;
        painter.hline(
            rect.x_range(),
            rect.bottom(),
            style.inactive_underline_stroke,
        );
        let mut candidate = rect;
        if let Some(range) = &self.active {
            candidate = bidi_view::caret_rect(&galley, &bidi, range.end).translate(pos.to_vec2());
            if range.is_empty() {
                painter.vline(
                    candidate.left(),
                    rect.y_range(),
                    ui.visuals().text_cursor.stroke,
                );
            } else {
                for part in bidi_view::range_rects_in_rows(
                    &galley,
                    &bidi,
                    range.start,
                    range.end,
                    0..galley.rows.len(),
                ) {
                    let part = part.translate(pos.to_vec2());
                    painter.hline(part.x_range(), part.bottom(), style.active_underline_stroke);
                }
            }
        }
        let to_global = ui
            .ctx()
            .layer_transform_to_global(ui.layer_id())
            .unwrap_or_default();
        ui.output_mut(|o| {
            if let Some(ime) = &mut o.ime {
                ime.cursor_rect = to_global * candidate;
            }
        });
        painter.galley(pos, galley, color);
    }
}
