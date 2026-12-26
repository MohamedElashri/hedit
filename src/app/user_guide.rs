//! Read the documentation shipped in this executable, without disk or network I/O.
use super::*;
use egui_commonmark::{CommonMarkCache, CommonMarkViewer};

macro_rules! documents {
    ($($path:literal),* $(,)?) => {
        const DOCUMENTS: &[(&str, &str)] = &[$(($path, include_str!(concat!("../../", $path)))),*];
    };
}
documents! {
    "USER_GUIDE.md", "DEVELOPER_GUIDE.md", "CHANGELOG.md", "LICENSE",
    "docs/linux-gui-comparison.md", "docs/macos-phase-7.md",
    "assets/licenses/theme-palettes.md", "vendor/egui_commonmark/PATCH.md",
    "vendor/libghostty-vt-sys/PATCH.md",
    "assets/dictionaries/en_US-LICENSE.txt",
    "assets/licenses/STIX-Two-Math-OFL.txt", "assets/licenses/latex-rust-NOTICE.txt",
    "assets/licenses/latex-rust-MIT.txt", "assets/licenses/latex-rust-dvipsnames.tsv",
    "assets/licenses/LPPL-1.3c.txt", "assets/licenses/mermaid-rs-renderer-MIT.txt",
    "assets/licenses/resvg-MIT.txt", "assets/licenses/egui_commonmark-MIT.txt",
    "assets/licenses/egui-epaint-MIT.txt",
    "assets/licenses/ayu-colors-MIT.txt", "assets/licenses/night-owl-MIT.txt",
    "assets/licenses/cobalt2-MIT.txt", "assets/licenses/everforest-MIT.txt",
    "assets/licenses/kanagawa-MIT.txt", "assets/licenses/flexoki-MIT.txt",
    "assets/licenses/vscode-MIT.txt", "assets/licenses/tomorrow-theme-MIT.txt",
    "assets/licenses/horizon-MIT.txt", "assets/licenses/iceberg-MIT.txt",
    "assets/licenses/papercolor-MIT.txt", "assets/licenses/synthwave-84-MIT.txt",
    "assets/licenses/alabaster-MIT.txt", "assets/licenses/Noto-Sans-OFL.txt",
    "assets/licenses/ghostty-MIT.txt",
    "assets/licenses/libghostty-rs-MIT.txt",
    "assets/licenses/lua-MIT.txt",
    "assets/licenses/Noto-Sans-Arabic-OFL.txt",
    "docs/extensions.md", "docs/extension-security.md", "docs/plugin-sdk.md", "docs/plugin-services.md", "docs/plugin-broker.md", "examples/extensions/document-assist.json", "examples/extensions/document-assist.fixtures.json", "examples/extensions/demo-visuals.json", "examples/extensions/markdown-task.json",
    "examples/extensions/markdown-quote.json", "examples/extensions/json-language-pack.json",
    "schemas/plugin-manifest.schema.json", "schemas/hedit-sdk.lua",
    "examples/extensions/scoped-json.json", "examples/extensions/scoped-json.lua", "examples/extensions/scoped-json.fixtures.json",
    "examples/extensions/.luarc.json",
    "examples/extensions/scoped-rename.json", "examples/extensions/scoped-rename.fixtures.json",
    "examples/extensions/scoped-rename/commands/replace.lua",
    "examples/extensions/scoped-rename/modules/edits.lua",
    "examples/extensions/scoped-markdown-html.json", "examples/extensions/scoped-markdown-html.lua", "examples/extensions/scoped-markdown-html.fixtures.json",
}

struct Reader {
    prepared: markdown::Prepared,
    topics: Vec<String>,
}
impl Reader {
    fn new(document: usize) -> Self {
        let (path, source) = DOCUMENTS[document];
        let text = if path.ends_with(".md") {
            source.into()
        } else {
            let language = if path.ends_with(".json") {
                "json"
            } else if path.ends_with(".lua") {
                "lua"
            } else {
                "text"
            };
            format!("```{language}\n{source}\n```\n")
        };
        let prepared = markdown::prepare(&text);
        let topics = prepared
            .topics
            .iter()
            .map(|(title, _)| title.clone())
            .collect();
        Self { prepared, topics }
    }
}

#[derive(Default)]
pub(super) struct Guide {
    pub open: bool,
    document: usize,
    reader: Option<Reader>,
    cache: CommonMarkCache,
    jump: Option<usize>,
    scroll: Option<f32>,
    position: f32,
    history: Vec<(usize, f32)>,
    notice: Option<String>,
}

impl Guide {
    fn load(&mut self, document: usize) {
        if self.reader.is_none() || self.document != document {
            self.reader = Some(Reader::new(document));
            self.document = document;
            self.notice = None;
        }
    }
    pub fn start(&mut self) {
        if self.document != 0 {
            self.scroll = Some(0.0);
            self.jump = None;
        }
        self.load(0);
        self.history.clear();
        self.open = true;
    }
    fn title(&self) -> &str {
        match self.document {
            0 => "User guide",
            1 => "Developer guide",
            2 => "Release notes",
            3 => "MIT License",
            _ => DOCUMENTS[self.document].0.rsplit('/').next().unwrap(),
        }
    }
    fn back(&mut self) {
        if let Some((document, offset)) = self.history.pop() {
            self.load(document);
            self.jump = None;
            self.scroll = Some(offset);
        }
    }
    fn jump_to(&mut self, heading: Option<usize>) {
        self.history.push((self.document, self.position));
        self.jump = heading;
        self.scroll = heading.is_none().then_some(0.0);
        self.notice = None;
    }
    /// Resolve only explicitly bundled paths, never paths on the user's disk.
    fn resolve(&self, target: &str) -> Option<(usize, String)> {
        let (path, fragment) = target.split_once('#').unwrap_or((target, ""));
        let path = percent_encoding::percent_decode_str(path)
            .decode_utf8()
            .ok()?;
        let document = if path.is_empty() {
            self.document
        } else {
            let mut parts: Vec<_> = DOCUMENTS[self.document].0.split('/').collect();
            parts.pop();
            for part in path.split('/') {
                match part {
                    "" | "." => {}
                    ".." => {
                        parts.pop()?;
                    }
                    _ => parts.push(part),
                }
            }
            DOCUMENTS.iter().position(|(p, _)| *p == parts.join("/"))?
        };
        Some((
            document,
            percent_encoding::percent_decode_str(fragment)
                .decode_utf8()
                .ok()?
                .into_owned(),
        ))
    }
    fn navigate(&mut self, ctx: &egui::Context, target: &str) {
        if target.starts_with("https://") || target.starts_with("http://") {
            ctx.open_url(egui::OpenUrl::new_tab(target));
            return;
        }
        if let Some((document, fragment)) = self.resolve(target) {
            self.history.push((self.document, self.position));
            self.load(document);
            self.notice = None;
            self.scroll = Some(0.0);
            self.jump = self
                .reader
                .as_ref()
                .unwrap()
                .prepared
                .headings
                .get(&fragment)
                .copied();
            if !fragment.is_empty() && self.jump.is_none() {
                self.notice = Some("That section is not in this bundled document.".into());
            }
        } else {
            self.notice = Some("This reference is not bundled with the application.".into());
        }
    }
}

impl HeditApp {
    pub(super) fn user_guide(&mut self, ctx: &egui::Context) {
        if !self.guide.open {
            return;
        }
        self.guide.load(self.guide.document);
        let width = (ctx.viewport_rect().width() - 56.0).clamp(160.0, 940.0);
        let height = (ctx.viewport_rect().height() - 150.0).clamp(60.0, 650.0);
        let mut close = false;
        let mut clicked = None;
        let response = egui::Modal::new(egui::Id::unique("user-guide"))
            .frame(egui::Frame::popup(&ctx.global_style()).inner_margin(14.0))
            .show(ctx, |ui| {
                controls::name_dialog(ui, self.guide.title());
                ui.set_width(width);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(self.guide.title()).size(20.0).strong());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        close = controls::close_button(ui, "Close guide · Esc").clicked();
                    });
                });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if controls::secondary_button(ui, "Back", !self.guide.history.is_empty())
                        .clicked()
                    {
                        self.guide.back();
                    }
                    egui::ComboBox::from_id_salt("guide-contents")
                        .selected_text("Contents")
                        .width((ui.available_width() - 12.0).min(350.0))
                        .height((height - 30.0).max(80.0))
                        .show_ui(ui, |ui| {
                            if ui.selectable_label(false, "Top").clicked() {
                                self.guide.jump_to(None);
                            }
                            let mut selected = None;
                            for (index, title) in self
                                .guide
                                .reader
                                .as_ref()
                                .unwrap()
                                .topics
                                .iter()
                                .enumerate()
                            {
                                if ui.selectable_label(false, title).clicked() {
                                    selected = Some(index);
                                }
                            }
                            if let Some(index) = selected {
                                self.guide.jump_to(Some(index));
                            }
                        });
                });
                ui.separator();
                if let Some(notice) = &self.guide.notice {
                    ui.weak(notice);
                }
                let reader = self.guide.reader.as_ref().unwrap();
                self.guide.cache.link_hooks_clear();
                for target in &reader.prepared.targets {
                    self.guide.cache.add_link_hook(target);
                }
                let jump = self.guide.jump;
                let found = std::rc::Rc::new(std::cell::Cell::new(false));
                let seen = std::rc::Rc::clone(&found);
                let heading_bytes = reader.prepared.heading_bytes.clone();
                let block =
                    move |ui: &mut egui::Ui, span: std::ops::Range<usize>, heading: Option<u8>| {
                        if heading.is_some()
                            && jump.is_some()
                            && heading_bytes.get(jump.unwrap()) == Some(&span.start)
                        {
                            ui.scroll_to_rect(
                                egui::Rect::from_min_size(
                                    ui.next_widget_position(),
                                    egui::vec2(1.0, 1.0),
                                ),
                                Some(egui::Align::Min),
                            );
                            seen.set(true);
                        }
                    };
                let mut scroll = egui::ScrollArea::vertical()
                    .id_salt(("guide-body", self.guide.document))
                    .auto_shrink([false, false])
                    .min_scrolled_height(height)
                    .max_height(height);
                if let Some(offset) = self.guide.scroll.take() {
                    scroll = scroll.vertical_scroll_offset(offset);
                }
                let output = scroll.show(ui, |ui| {
                    markdown_style::reader(ui, &self.theme, self.settings.font_size, |ui| {
                        let theme = self.theme.clone();
                        let code = move |ui: &mut egui::Ui, text: &str, language: Option<&str>| {
                            markdown_style::code_block(ui, &theme, text, language);
                        };
                        CommonMarkViewer::new()
                            .render_block_fn(Some(&block))
                            .render_code_block_fn(Some(&code))
                            .show_prepared(ui, &mut self.guide.cache, &reader.prepared.parsed);
                    });
                });
                self.guide.position = output.state.clamped_offset().y;
                if found.get() {
                    self.guide.jump = None;
                }
                for target in &reader.prepared.targets {
                    if self.guide.cache.get_link_hook(target) == Some(true) {
                        clicked = Some(target.clone());
                        break;
                    }
                }
            });
        if let Some(target) = clicked {
            self.guide.navigate(ctx, &target);
            ctx.request_repaint();
        }
        if close || response.should_close() {
            self.guide.open = false;
            self.focus_editor = true;
        }
    }
}

#[cfg(test)]
mod tests;
