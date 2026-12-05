use super::*;
use std::ops::Range;

const DEBOUNCE: Duration = Duration::from_millis(120);

#[derive(Clone, Copy, PartialEq, Eq)]
struct Cursor {
    view: u64,
    pane: u64,
    revision: u64,
    head: usize,
}

#[derive(Default)]
pub(super) struct State {
    cursor: Option<Cursor>,
    request_at: Option<Instant>,
    help: Option<Help>,
}

impl State {
    pub(super) fn dismiss(&mut self) {
        self.request_at = None;
        self.help = None;
    }

    pub(super) fn receive(&mut self, value: &Value) {
        self.help = Help::parse(value);
    }

    #[cfg(test)]
    pub(super) fn active_parameter(&self) -> Option<&str> {
        let help = self.help.as_ref()?;
        Some(&help.label[help.active.clone()?])
    }
}

struct Help {
    label: String,
    active: Option<Range<usize>>,
}

impl Help {
    fn parse(value: &Value) -> Option<Self> {
        let signatures = value["signatures"].as_array()?;
        let index = value["activeSignature"].as_u64().unwrap_or(0) as usize;
        let signature = signatures.get(index).or_else(|| signatures.first())?;
        let label = signature["label"].as_str()?.trim_end();
        if label.is_empty() || label.len() > 4096 {
            return None;
        }
        let parameter = signature["activeParameter"]
            .as_u64()
            .or_else(|| value["activeParameter"].as_u64())
            .unwrap_or(0) as usize;
        let target = &signature["parameters"][parameter]["label"];
        let active = if let Some(name) = target.as_str().filter(|name| !name.is_empty()) {
            label.find(name).map(|start| start..start + name.len())
        } else {
            let range = || {
                let start = utf16_byte(label, target[0].as_u64()?)?;
                let end = utf16_byte(label, target[1].as_u64()?)?;
                (start < end).then_some(start..end)
            };
            range()
        };
        Some(Self {
            label: label.to_owned(),
            active,
        })
    }
}

fn utf16_byte(text: &str, position: u64) -> Option<usize> {
    let mut units = 0;
    for (offset, ch) in text.char_indices() {
        if units == position {
            return Some(offset);
        }
        units += ch.len_utf16() as u64;
        if units > position {
            return None;
        }
    }
    (units == position).then_some(text.len())
}

fn in_call(prefix: &str) -> bool {
    let mut depth = 0usize;
    for (offset, ch) in prefix.char_indices().rev() {
        match ch {
            ')' => depth += 1,
            '(' if depth > 0 => depth -= 1,
            '(' if prefix[..offset].trim_end().ends_with(|ch: char| {
                ch.is_alphanumeric() || matches!(ch, '_' | ')' | ']' | '>')
            }) =>
            {
                return true
            }
            _ => {}
        }
    }
    false
}

impl HeditApp {
    pub(super) fn poll_signature_help(&mut self, ctx: &egui::Context) {
        if self.workspace.remote.is_some()
            || self.languages.installed.is_empty()
            || !ctx.memory(|memory| memory.has_focus(self.editor_id()))
            || self.active().page.info.paged
            || self.active().follow
        {
            self.languages.signature = State::default();
            return;
        }
        if ctx.input(|input| input.key_pressed(Key::Escape)) {
            self.languages.signature.dismiss();
            return;
        }
        let buffer = self.active();
        let cursor = Cursor {
            view: buffer.view.id,
            pane: self.panes.focused_id(),
            revision: buffer.page.info.revision,
            head: buffer.view.head,
        };
        if self.languages.signature.cursor != Some(cursor) {
            let text = &buffer.page.text;
            let end = hedit::advanced::byte(text, cursor.head);
            let mut start = end.saturating_sub(8192);
            while !text.is_char_boundary(start) {
                start += 1;
            }
            let request = in_call(&text[start..end]);
            self.languages.signature.cursor = Some(cursor);
            self.languages.signature.dismiss();
            self.languages.signature.request_at = request.then(|| Instant::now() + DEBOUNCE);
        }
        let Some(at) = self.languages.signature.request_at else {
            return;
        };
        let wait = at.saturating_duration_since(Instant::now());
        if !wait.is_zero() {
            ctx.request_repaint_after(wait);
        } else {
            self.languages.signature.request_at = None;
            self.request_language_feature(ctx, Feature::SignatureHelp);
        }
    }

    pub(in crate::app) fn signature_popup(&self, ctx: &egui::Context) {
        let (Some(help), Some(caret)) = (self.languages.signature.help.as_ref(), self.caret_screen)
        else {
            return;
        };
        let below = if self.auto.visible() {
            caret.bottom() >= ctx.viewport_rect().height() * 0.6
        } else {
            caret.top() < 80.0
        };
        let (pivot, at) = if below {
            (egui::Align2::LEFT_TOP, caret.left_bottom())
        } else {
            (egui::Align2::LEFT_BOTTOM, caret.left_top())
        };
        egui::Area::new(egui::Id::unique("signature-help"))
            .order(egui::Order::Foreground)
            .fixed_pos(at)
            .pivot(pivot)
            .interactable(false)
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_max_width((ctx.viewport_rect().width() - 24.0).clamp(100.0, 460.0));
                    let mut job = egui::text::LayoutJob::default();
                    let normal = egui::TextFormat::simple(
                        FontId::monospace(self.settings.font_size),
                        self.theme.text.color(),
                    );
                    if let Some(active) = &help.active {
                        let emphasis = egui::TextFormat {
                            background: self.theme.selection.color(),
                            ..normal.clone()
                        };
                        job.append(&help.label[..active.start], 0.0, normal.clone());
                        job.append(&help.label[active.clone()], 0.0, emphasis);
                        job.append(&help.label[active.end..], 0.0, normal);
                    } else {
                        job.append(&help.label, 0.0, normal);
                    }
                    ui.label(job);
                });
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signature_parses_active_parameter_as_utf16_in_the_signature_label() {
        let help = Help::parse(&serde_json::json!({
            "signatures": [{
                "label": "f(🦀, second)",
                "parameters": [{"label": [2, 4]}, {"label": [6, 12]}],
                "activeParameter": 1
            }]
        }))
        .unwrap();
        assert_eq!(&help.label[help.active.unwrap()], "second");
        assert!(in_call("f(g(), second"));
        assert!(!in_call("f(g())"));
    }
}
