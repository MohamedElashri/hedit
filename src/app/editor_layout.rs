//! Keep one layout for the displayed page, including its syntax colors.
use super::inlay_hints::Display;
use eframe::egui::{self, text::Galley};
use hedit::{
    syntax::{self, Language},
    theme::Theme,
};
use std::sync::{mpsc, Arc, Weak};
mod blocks;
mod semantic;
pub(super) mod text_index;
pub(super) use text_index::TextIndex;

/// Re-highlighting more than this many bytes runs on a background thread,
/// showing the quick lexer's colors meanwhile.
const BACKGROUND: usize = 64 * 1024;

type Runs = Arc<Vec<(usize, egui::Color32)>>;

/// The editor font size and, with extra line spacing, the row height.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Font {
    pub size: f32,
    pub line_height: Option<f32>,
}

impl Font {
    pub(super) fn from_settings(ui: &egui::Ui, settings: &hedit::settings::Settings) -> Self {
        let row = ui.fonts_mut(|f| f.row_height(&egui::FontId::monospace(settings.font_size)));
        Self {
            size: settings.font_size,
            line_height: (settings.line_padding > 0.0).then_some(row + settings.line_padding),
        }
    }
    pub(super) fn id(self) -> egui::FontId {
        egui::FontId::monospace(self.size)
    }
    pub(super) fn row_height(self, ui: &egui::Ui) -> f32 {
        self.line_height
            .unwrap_or_else(|| ui.fonts_mut(|f| f.row_height(&self.id())))
    }
    pub(super) fn gutter_font(self) -> egui::FontId {
        egui::FontId::monospace(self.size - 1.0)
    }
    pub(super) fn gutter_width(self, last_line: usize, enabled: bool) -> f32 {
        if enabled {
            (last_line.to_string().len().max(3) as f32 * self.size * 0.65 + 16.0).max(42.0)
        } else {
            0.0
        }
    }
}

/// Code typography shared by editable buffers and Git review surfaces.
pub(super) fn code_job(
    text: &str,
    language: Language,
    font: Font,
    wrap_width: f32,
    theme: &Theme,
    runs: Option<&[(usize, egui::Color32)]>,
) -> egui::text::LayoutJob {
    let mut job = match runs {
        Some(runs) => syntax::layout_runs(text, runs, font.size, wrap_width),
        None => syntax::highlight_language(text, font.size, wrap_width, language, theme),
    };
    for section in &mut job.sections {
        // Syntax runs supply colors, never typography. In particular, the
        // highlighter's uncovered tail otherwise carries egui's default
        // proportional font rather than the chosen editor face and size.
        section.format.font_id = font.id();
        section.format.line_height = font.line_height;
    }
    job
}

#[derive(Default)]
pub(super) struct LayoutCache {
    inlays: Option<Arc<Display>>,
    pub(super) custom: Option<Arc<syntax::declarative::Definition>>,
    pub(super) rtl_right_edge: f32,
    semantic: Option<Arc<semantic::Colors>>,
    entry: Option<Arc<Entry>>,
    shared: Option<Arc<Entry>>,
    document: Option<(u64, u64)>,
    inactive: Vec<((u64, u64), Arc<Entry>)>,
    grammar: syntax::grammar::Grammar,
    /// A grammar highlight running on a background thread.
    job: Option<HighlightJob>,
}

struct HighlightJob {
    document: Option<(u64, u64)>,
    receiver: mpsc::Receiver<syntax::grammar::Moved>,
}

struct Entry {
    inlays: Option<Arc<Display>>,
    custom: Option<Arc<syntax::declarative::Definition>>,
    semantic: Option<Arc<semantic::Colors>>,
    language: Language,
    font: Font,
    wrap_width: f32,
    rtl_right_edge: f32,
    pixels_per_point: f32,
    atlas: Weak<()>,
    theme: Theme,
    /// The grammar colors used, or `None` for the lexer's.
    runs: Option<Runs>,
    galley: Arc<Galley>,
    blocks: Option<Vec<blocks::Block>>,
    /// Glyph directions of rows with right-to-left text.
    bidi: Arc<super::bidi_view::BidiRows>,
}

impl Entry {
    fn bytes(&self) -> usize {
        self.galley.job.text.len()
            + self.galley.cursor_cache.bytes()
            + self.galley.num_vertices * std::mem::size_of::<egui::epaint::Vertex>()
            + self.galley.num_indices * std::mem::size_of::<u32>()
            + self
                .galley
                .rows
                .iter()
                .map(|row| {
                    std::mem::size_of::<egui::epaint::text::Row>()
                        + std::mem::size_of::<egui::epaint::Mesh>()
                        + 2 * std::mem::size_of::<usize>() // shared mesh allocation header
                        + row.visuals.geometry_index_bytes()
                        + row.glyphs.len() * std::mem::size_of::<egui::epaint::text::Glyph>()
                })
                .sum::<usize>()
            + self.galley.job.sections.len() * std::mem::size_of::<egui::text::LayoutSection>()
            + self.runs.as_ref().map_or(0, |runs| {
                runs.len() * std::mem::size_of::<(usize, egui::Color32)>()
            })
            + self
                .blocks
                .as_ref()
                .map_or(0, |blocks| blocks.iter().map(blocks::Block::bytes).sum())
    }
}

impl LayoutCache {
    pub(super) fn retain_documents(&mut self, live: &std::collections::HashSet<u64>) {
        self.inactive.retain(|((id, _), _)| live.contains(id));
        if self.document.is_some_and(|(id, _)| !live.contains(&id)) {
            self.document = None;
            self.entry = None;
            self.grammar = Default::default();
        }
    }

    /// Retain a few recently used tabs within a strict inactive-layout budget.
    /// Large pages are released rather than multiplying glyph and mesh memory.
    pub(super) fn activate(&mut self, document: (u64, u64)) {
        if self.document == Some(document) {
            return;
        }
        const BUDGET: usize = 64 * 1024 * 1024;
        let next = self
            .inactive
            .iter()
            .position(|(key, _)| *key == document)
            .map(|i| self.inactive.remove(i).1);
        if let (Some(key), Some(entry)) = (self.document, self.entry.take()) {
            if entry.bytes() <= BUDGET {
                self.inactive.push((key, entry));
            }
        }
        while self.inactive.len() > 3
            || self
                .inactive
                .iter()
                .map(|(_, entry)| entry.bytes())
                .sum::<usize>()
                > BUDGET
        {
            self.inactive.remove(0);
        }
        self.document = Some(document);
        self.entry = next;
    }
    /// The height of the first laid-out row.
    #[cfg(test)]
    pub(super) fn row_height(&self) -> Option<f32> {
        let entry = self.entry.as_ref()?;
        entry.galley.rows.first().map(|row| row.rect().height())
    }
    /// The latest layout and its row directions.
    pub(super) fn last(&self) -> Option<(Arc<Galley>, Arc<super::bidi_view::BidiRows>)> {
        let entry = self.entry.as_ref()?;
        Some((Arc::clone(&entry.galley), Arc::clone(&entry.bidi)))
    }
    pub(super) fn offer_shared(&mut self, other: &Self) {
        self.shared = other
            .entry
            .clone()
            .filter(|_| self.document == other.document);
    }

    pub(super) fn set_semantic(
        &mut self,
        source: Option<Arc<Vec<hedit::language_server::text::SemanticToken>>>,
        projection: &Arc<hedit::advanced::Projection>,
        folds: &[hedit::advanced::Fold],
    ) {
        let Some(source) = source.filter(|source| !source.is_empty()) else {
            self.semantic = None;
            return;
        };
        if !self
            .semantic
            .as_ref()
            .is_some_and(|colors| colors.current(projection, &source))
        {
            self.semantic = Some(Arc::new(semantic::Colors::new(
                projection.clone(),
                source,
                folds,
            )));
        }
    }

    pub(super) fn set_inlays(
        &mut self,
        hints: Option<Arc<Vec<hedit::language_server::text::InlayHint>>>,
        projection: &Arc<hedit::advanced::Projection>,
        folds: &[hedit::advanced::Fold],
    ) -> Option<Arc<Display>> {
        if let Some(hints) = hints.filter(|hints| !hints.is_empty()) {
            if !self
                .inlays
                .as_ref()
                .is_some_and(|current| current.current(projection, &hints))
            {
                self.inlays = Some(Arc::new(Display::new(projection.clone(), hints, folds)));
            }
        } else {
            self.inlays = None;
        }
        self.inlays.clone()
    }

    pub(super) fn layout(
        &mut self,
        ui: &egui::Ui,
        text: &str,
        language: Language,
        font: Font,
        wrap_width: f32,
        theme: &Theme,
    ) -> Arc<Galley> {
        use super::bidi_view::{align_prose, Base};
        let base = Base::for_language(language);
        let rtl_right_edge = if base == Base::Auto {
            self.rtl_right_edge
        } else {
            0.0
        };
        let same_alignment =
            |entry: &Entry| entry.rtl_right_edge == rtl_right_edge || !entry.bidi.any();
        let custom_matches = |entry: &Entry| match (&entry.custom, &self.custom) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        let semantic = self
            .semantic
            .as_ref()
            .filter(|colors| colors.matches_text(text))
            .cloned();
        let semantic_matches = |entry: &Entry| match (&entry.semantic, &semantic) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        let inlays = self
            .inlays
            .as_ref()
            .filter(|hints| hints.matches(text))
            .cloned();
        let inlays_match = |entry: &Entry| match (&entry.inlays, &inlays) {
            (Some(left), Some(right)) => Arc::ptr_eq(left, right),
            (None, None) => true,
            _ => false,
        };
        if let Some(entry) = self.shared.take().filter(|entry| {
            let atlas = ui.fonts(|fonts| Arc::downgrade(fonts.atlas_identity()));
            entry.language == language
                && entry.font == font
                && entry.wrap_width == wrap_width
                && same_alignment(entry)
                && entry.pixels_per_point == ui.ctx().pixels_per_point()
                && entry.atlas.ptr_eq(&atlas)
                && entry.theme == *theme
                && custom_matches(entry)
                && semantic_matches(entry)
                && inlays_match(entry)
                && entry.galley.job.text == text
        }) {
            let galley = Arc::clone(&entry.galley);
            self.entry = Some(entry);
            return galley;
        }
        // A retained layout already owns the completed syntax colors. Reuse
        // them even when the pane's parser last highlighted a different tab.
        // Lexer-only layouts still check for a completed background highlight.
        let runs = self
            .entry
            .as_ref()
            .filter(|entry| {
                entry.language == language
                    && entry.theme == *theme
                    && custom_matches(entry)
                    && entry.galley.job.text == text
            })
            .and_then(|entry| entry.runs.clone())
            .or_else(|| match &self.custom {
                Some(custom) => Some(Arc::new(custom.highlight(text, theme))),
                None => self.grammar_runs(ui.ctx(), text, language, theme),
            });
        let pixels_per_point = ui.ctx().pixels_per_point();
        // egui can recreate the font atlas when fonts change or it fills up.
        // A galley's texture coordinates belong to that particular atlas.
        let atlas = ui.fonts(|fonts| Arc::downgrade(fonts.atlas_identity()));
        if let Some(entry) = &self.entry {
            if entry.language == language
                && entry.font == font
                && entry.wrap_width == wrap_width
                && same_alignment(entry)
                && entry.pixels_per_point == pixels_per_point
                && entry.atlas.ptr_eq(&atlas)
                && entry.theme == *theme
                && semantic_matches(entry)
                && inlays_match(entry)
                && match (&entry.runs, &runs) {
                    (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                    (None, None) => true,
                    _ => false,
                }
                && entry.galley.job.text == text
            {
                return Arc::clone(&entry.galley);
            }
        }
        let mut job = code_job(
            text,
            language,
            font,
            wrap_width,
            theme,
            runs.as_deref().map(Vec::as_slice),
        );
        if let Some(colors) = &semantic {
            colors.apply(&mut job, theme);
        }
        if let Some(inlays) = &inlays {
            inlays.reserve(ui, &mut job, font.size);
        }
        let compatible = self.entry.as_ref().filter(|entry| {
            entry.language == language
                && entry.font == font
                && entry.wrap_width == wrap_width
                && entry.pixels_per_point == pixels_per_point
                && entry.atlas.ptr_eq(&atlas)
                && entry.theme == *theme
        });
        let (mut galley, bidi, blocks) = ui.fonts_mut(|fonts| {
            if text.len() >= 16 * 1024 {
                let old = compatible.and_then(|entry| {
                    entry
                        .blocks
                        .as_ref()
                        .map(|blocks| (entry.galley.as_ref(), blocks.as_slice()))
                });
                let (galley, bidi, blocks) = blocks::layout(fonts, job, base, old);
                (galley, bidi, Some(blocks))
            } else {
                let galley = fonts.layout_job(job);
                let (galley, bidi) = super::bidi_view::apply(fonts, galley, base);
                (galley, bidi, None)
            }
        });
        align_prose(&mut galley, &bidi, rtl_right_edge);
        self.entry = Some(Arc::new(Entry {
            inlays,
            custom: self.custom.clone(),
            semantic,
            language,
            font,
            wrap_width,
            rtl_right_edge,
            pixels_per_point,
            atlas,
            theme: theme.clone(),
            runs,
            galley: Arc::clone(&galley),
            blocks,
            bidi: Arc::new(bidi),
        }));
        galley
    }
    /// Grammar colors for `text`, or `None` to use the lexer: for languages
    /// without a grammar, and while a large highlight runs in the background.
    fn grammar_runs(
        &mut self,
        ctx: &egui::Context,
        text: &str,
        language: Language,
        theme: &Theme,
    ) -> Option<Runs> {
        if let Some(job) = &self.job {
            match job.receiver.try_recv() {
                Ok(syntax::grammar::Moved(grammar)) => {
                    if job.document == self.document {
                        self.grammar = grammar;
                    }
                    self.job = None;
                }
                Err(mpsc::TryRecvError::Empty) => return None,
                Err(mpsc::TryRecvError::Disconnected) => self.job = None,
            }
        }
        if !syntax::grammar::has_grammar(language) {
            return None;
        }
        if let Some(runs) = self.grammar.cached(text, language, theme) {
            return Some(runs);
        }
        if self.grammar.cost(text, language, theme) <= BACKGROUND {
            return self.grammar.highlight(text, language, theme);
        }
        // The thread updates the cache and hands it back; edits made meanwhile
        // are then highlighted incrementally from its result.
        let moved = syntax::grammar::Moved(std::mem::take(&mut self.grammar));
        let (tx, rx) = mpsc::channel();
        let (text, theme, ctx) = (text.to_owned(), theme.clone(), ctx.clone());
        std::thread::spawn(move || {
            let mut moved = moved;
            moved.0.highlight(&text, language, &theme);
            if tx.send(moved).is_ok() {
                ctx.request_repaint();
            }
        });
        self.job = Some(HighlightJob {
            document: self.document,
            receiver: rx,
        });
        None
    }
    /// Wait for a background highlight, for tests.
    #[cfg(test)]
    pub(super) fn finish_highlight(&mut self) {
        if let Some(job) = self.job.take() {
            if let Ok(syntax::grammar::Moved(grammar)) = job.receiver.recv() {
                if job.document == self.document {
                    self.grammar = grammar;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{
        tests::{finish_app_job, frame},
        Command, HeditApp,
    };
    use hedit::workspace::Workspace;

    #[test]
    fn indexed_bracket_matches_follow_the_caret_and_source_edits() {
        let mut cache = ProjectionCache::default();
        let source = "\u{3bb}(\u{1f980})";
        cache.source_index(source);
        assert_eq!(cache.matching_bracket(1), Some((1, 3)));
        assert_eq!(cache.matching_bracket(1), Some((1, 3)));
        assert_eq!(cache.matching_bracket(usize::MAX), Some((3, 1)));

        let edited = "\u{3bb}[\u{1f980})";
        cache.source_index(edited);
        assert!(cache.bracket_match.is_none());
        assert_eq!(cache.matching_bracket(usize::MAX), None);
        assert_eq!(cache.bracket_match.as_ref().unwrap().cursor, 4);
        cache.commit_source_index(source, Arc::new(TextIndex::new(source)));
        assert_eq!(cache.matching_bracket(usize::MAX), Some((3, 1)));
    }

    #[test]
    fn typing_reuses_the_committed_source_index_in_the_editing_pane() {
        let directory = tempfile::tempdir().unwrap();
        let (mut workspace, _) = Workspace::restore(directory.path().into()).unwrap();
        let source = "alpha\nβeta\n";
        workspace.open[0].page.text = source.into();
        workspace.edit(0, "").unwrap();
        let ctx = egui::Context::default();
        // A second pass could warm the cache independently after the edit.
        ctx.options_mut(|options| options.max_passes = std::num::NonZeroUsize::MIN);
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        app.execute(&ctx, Command::SplitColumns);
        app.execute(&ctx, Command::FocusGroup2);
        frame(&ctx, &mut app, vec![]);
        let old_index = app.projections[1].index.clone().unwrap();
        let old_projection = app.projections[1].projection(4, &[]);

        frame(&ctx, &mut app, vec![egui::Event::Text("λ\n".into())]);

        let edited = "λ\nalpha\nβeta\n";
        assert_eq!(app.active().page.text, edited);
        assert_eq!(app.projections[0].source, source);
        let cache = &mut app.projections[1];
        assert_eq!(cache.source, edited);
        let adopted = cache.index.clone().unwrap();
        assert!(!Arc::ptr_eq(&adopted, &old_index));
        assert_eq!(adopted.byte(edited, 8), 9);
        assert_eq!(adopted.lines(), 4);
        assert!(Arc::ptr_eq(&adopted, &cache.source_index(edited)));
        let new_projection = cache.projection(4, &[]);
        assert!(!Arc::ptr_eq(&old_projection, &new_projection));
        assert_eq!(new_projection.text, edited);

        app.execute(&ctx, Command::Undo);
        finish_app_job(&mut app, &ctx);
        frame(&ctx, &mut app, vec![]);
        assert_eq!(app.active().page.text, source);
        let cache = &app.projections[1];
        assert_eq!(cache.source, source);
        let undone = cache.index.as_ref().unwrap();
        assert!(!Arc::ptr_eq(&adopted, undone));
        assert_eq!(undone.lines(), 3);
    }

    #[test]
    fn rejected_widget_edit_keeps_the_original_source_index() {
        let directory = tempfile::tempdir().unwrap();
        let (mut workspace, _) = Workspace::restore(directory.path().into()).unwrap();
        let source = "alpha\nβeta\n";
        workspace.open[0].page.text = source.into();
        workspace.edit(0, "").unwrap();
        let ctx = egui::Context::default();
        ctx.options_mut(|options| options.max_passes = std::num::NonZeroUsize::MIN);
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        frame(&ctx, &mut app, vec![]);
        let old_index = app.projections[0].index.clone().unwrap();

        // Advance the backend revision while the editor still shows the old page.
        let document = app.workspace.editor.get(app.active().view.id).unwrap();
        {
            let mut document = document.lock().unwrap();
            let revision = document.revision();
            document.replace(0, 0, "backend ".into(), revision).unwrap();
        }
        frame(&ctx, &mut app, vec![egui::Event::Text("λ\n".into())]);

        assert_eq!(app.workspace.open.len(), 2);
        assert_eq!(app.workspace.open[0].page.text, source);
        assert_eq!(app.active().page.text, "λ\nalpha\nβeta\n");
        let cache = &app.projections[0];
        assert_eq!(cache.source, source);
        assert!(Arc::ptr_eq(&old_index, cache.index.as_ref().unwrap()));
    }

    #[test]
    fn warm_tabs_reuse_layout_and_evict_the_least_recent_tab() {
        let ctx = egui::Context::default();
        let mut cache = LayoutCache::default();
        let font = Font {
            size: 14.0,
            line_height: None,
        };
        let mut first = None;
        let _ = crate::app::tests::run_pass(&ctx, Default::default(), |ctx| {
            egui::CentralPanel::default().show_in_context(ctx, |ui| {
                for key in 0..4 {
                    cache.activate((key, 0));
                    let galley = cache.layout(
                        ui,
                        &format!("tab {key}"),
                        Language::PlainText,
                        font,
                        800.0,
                        &Theme::default(),
                    );
                    if key == 0 {
                        first = Some(galley);
                    }
                }
                cache.activate((0, 0));
                let warm = cache.layout(
                    ui,
                    "tab 0",
                    Language::PlainText,
                    font,
                    800.0,
                    &Theme::default(),
                );
                assert!(Arc::ptr_eq(first.as_ref().unwrap(), &warm));
                cache.activate((4, 0));
                cache.layout(
                    ui,
                    "tab 4",
                    Language::PlainText,
                    font,
                    800.0,
                    &Theme::default(),
                );
                assert_eq!(cache.inactive.len(), 3);
                assert!(!cache.inactive.iter().any(|(key, _)| key.0 == 1));
            });
        });
    }

    #[test]
    fn warm_rust_tabs_reuse_completed_grammar_and_layout_across_frames() {
        let ctx = egui::Context::default();
        let theme = Theme::default();
        let font = Font {
            size: 14.0,
            line_height: None,
        };
        let first = "fn first() { let number = 1; }\n".repeat(900);
        let second = "fn second() { let name = \"example\"; }\n".repeat(900);
        let mut cache = LayoutCache::default();
        let mut render = |key, text: &str| {
            cache.activate((key, 0));
            let _ = crate::app::tests::run_pass(&ctx, Default::default(), |ctx| {
                egui::CentralPanel::default().show_in_context(ctx, |ui| {
                    cache.layout(ui, text, Language::Rust, font, 800.0, &theme);
                });
            });
            let entry = cache.entry.as_ref().unwrap();
            assert!(entry.runs.is_some());
            Arc::clone(entry)
        };
        let original_first = render(1, &first);
        let original_second = render(2, &second);
        assert!(Arc::ptr_eq(&original_first, &render(1, &first)));
        assert!(Arc::ptr_eq(&original_second, &render(2, &second)));

        let edited = first.replacen("number", "value", 1);
        let entry = render(1, &edited);
        assert!(!Arc::ptr_eq(&original_first, &entry));
        assert_eq!(entry.galley.job.text, edited);
    }

    #[test]
    fn unhighlighted_code_keeps_the_editor_font_instead_of_the_ui_default() {
        let font = Font {
            size: 23.0,
            line_height: Some(32.0),
        };
        let theme = Theme::default();
        for runs in [vec![], vec![(3, theme.keyword.color())]] {
            let job = code_job(
                "let title = \"hello\";",
                Language::Rust,
                font,
                f32::INFINITY,
                &theme,
                Some(&runs),
            );
            assert!(job.sections.iter().all(|section| {
                section.format.font_id == font.id()
                    && section.format.line_height == font.line_height
            }));
        }
    }

    #[test]
    fn large_pages_are_highlighted_in_the_background_then_incrementally() {
        let ctx = egui::Context::default();
        let theme = Theme::default();
        let font = Font {
            size: 14.0,
            line_height: None,
        };
        let large = "fn main() { let x = 1; } // note\n".repeat(4000);
        let mut cache = LayoutCache::default();
        let uses_grammar = |cache: &mut LayoutCache, text: &str| {
            let mut grammar = false;
            let _ = crate::app::tests::run_pass(&ctx, egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show_in_context(ctx, |ui| {
                    cache.layout(ui, text, Language::Rust, font, 800.0, &theme);
                    grammar = cache.entry.as_ref().unwrap().runs.is_some();
                });
            });
            grammar
        };
        assert!(
            !uses_grammar(&mut cache, &large),
            "lexer while the grammar works"
        );
        assert!(cache.job.is_some());
        cache.finish_highlight();
        assert!(uses_grammar(&mut cache, &large));
        // A small edit is highlighted right away.
        let edited = large.replacen("let x", "let y", 1);
        assert!(uses_grammar(&mut cache, &edited));
        assert!(cache.job.is_none());
    }

    #[test]
    fn unchanged_pages_reuse_layout_and_all_visual_inputs_invalidate_it() {
        let ctx = egui::Context::default();
        let mut cache = LayoutCache::default();
        let _ = crate::app::tests::run_pass(&ctx, egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show_in_context(ctx, |ui| {
                let theme = Theme::default();
                let source = "let n = 42; // λ\n".repeat(4000);
                let first = cache.layout(
                    ui,
                    &source,
                    Language::Rust,
                    Font {
                        size: 14.0,
                        line_height: None,
                    },
                    800.0,
                    &theme,
                );
                for _ in 0..20 {
                    let reused = cache.layout(
                        ui,
                        &source,
                        Language::Rust,
                        Font {
                            size: 14.0,
                            line_height: None,
                        },
                        800.0,
                        &theme,
                    );
                    assert!(Arc::ptr_eq(&first, &reused));
                }
                let edited = source.replacen("42", "43", 1);
                let changed = cache.layout(
                    ui,
                    &edited,
                    Language::Rust,
                    Font {
                        size: 14.0,
                        line_height: None,
                    },
                    800.0,
                    &theme,
                );
                assert!(!Arc::ptr_eq(&first, &changed));
                assert_eq!(changed.job.text, edited);
                let plain = cache.layout(
                    ui,
                    &edited,
                    Language::PlainText,
                    Font {
                        size: 14.0,
                        line_height: None,
                    },
                    800.0,
                    &theme,
                );
                assert!(!Arc::ptr_eq(&changed, &plain));
                assert_eq!(plain.job.sections.len(), 1);
                let zoomed = cache.layout(
                    ui,
                    &edited,
                    Language::PlainText,
                    Font {
                        size: 16.0,
                        line_height: None,
                    },
                    800.0,
                    &theme,
                );
                assert!(!Arc::ptr_eq(&plain, &zoomed));
                let wrapped = cache.layout(
                    ui,
                    &edited,
                    Language::PlainText,
                    Font {
                        size: 16.0,
                        line_height: None,
                    },
                    120.0,
                    &theme,
                );
                assert!(!Arc::ptr_eq(&zoomed, &wrapped));
                let paper = Theme::paper();
                let recolored = cache.layout(
                    ui,
                    &edited,
                    Language::PlainText,
                    Font {
                        size: 16.0,
                        line_height: None,
                    },
                    120.0,
                    &paper,
                );
                assert!(!Arc::ptr_eq(&wrapped, &recolored));
                assert_eq!(recolored.job.sections[0].format.color, paper.text.color());
            });
        });
    }

    #[test]
    fn display_scale_changes_invalidate_the_layout() {
        let ctx = egui::Context::default();
        let mut cache = LayoutCache::default();
        for scale in [1.0, 2.0] {
            ctx.set_pixels_per_point(scale);
            let _ = crate::app::tests::run_pass(&ctx, egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show_in_context(ctx, |ui| {
                    cache.layout(
                        ui,
                        "let n = 1;",
                        Language::Rust,
                        Font {
                            size: 14.0,
                            line_height: None,
                        },
                        800.0,
                        &Theme::default(),
                    );
                    assert_eq!(cache.entry.as_ref().unwrap().pixels_per_point, scale);
                });
            });
        }
    }

    #[test]
    fn replacing_fonts_invalidates_cached_texture_coordinates() {
        let ctx = egui::Context::default();
        let mut cache = LayoutCache::default();
        let mut previous = None;
        for replace in [false, true] {
            if replace {
                let mut fonts = egui::FontDefinitions::default();
                fonts
                    .families
                    .insert(egui::FontFamily::Monospace, vec!["Ubuntu-Light".into()]);
                ctx.set_fonts(fonts);
            }
            let _ = crate::app::tests::run_pass(&ctx, egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show_in_context(ctx, |ui| {
                    let galley = cache.layout(
                        ui,
                        "let n = 1;",
                        Language::Rust,
                        Font {
                            size: 14.0,
                            line_height: None,
                        },
                        800.0,
                        &Theme::default(),
                    );
                    if let Some(previous) = &previous {
                        assert!(!Arc::ptr_eq(previous, &galley));
                    }
                    previous = Some(galley);
                });
            });
        }
    }
}

/// Source coordinates survive display projections (tabs and folds) and are updated
/// from the same minimal splice as a document edit.
#[derive(Default)]
pub(super) struct ProjectionCache {
    source: String,
    index: Option<Arc<text_index::TextIndex>>,
    bracket_match: Option<BracketMatch>,
    generation: u64,
    entry: Option<(
        u64,
        u8,
        Vec<hedit::advanced::Fold>,
        Arc<hedit::advanced::Projection>,
    )>,
}

struct BracketMatch {
    cursor: usize,
    pair: Option<(usize, usize)>,
}

impl ProjectionCache {
    pub(super) fn source_index(&mut self, text: &str) -> Arc<text_index::TextIndex> {
        if let Some(index) = &mut self.index {
            if self.source != text {
                Arc::make_mut(index).update(&self.source, text);
                self.set_source(text);
            }
        } else {
            self.index = Some(Arc::new(text_index::TextIndex::new(text)));
            self.source.push_str(text);
        }
        Arc::clone(self.index.as_ref().unwrap())
    }

    /// Keep the index the widget already updated for the committed source text.
    pub(super) fn commit_source_index(&mut self, text: &str, index: Arc<TextIndex>) {
        self.set_source(text);
        self.index = Some(index);
    }

    pub(super) fn matching_bracket(&mut self, cursor: usize) -> Option<(usize, usize)> {
        let index = self.index.as_ref()?;
        let cursor = cursor.min(index.chars);
        if let Some(cached) = self
            .bracket_match
            .as_ref()
            .filter(|cached| cached.cursor == cursor)
        {
            return cached.pair;
        }
        let at = index.byte(&self.source, cursor);
        let pair = hedit::advanced::matching_bracket_at(&self.source, cursor, at, 100_000);
        self.bracket_match = Some(BracketMatch { cursor, pair });
        pair
    }

    fn set_source(&mut self, text: &str) {
        self.bracket_match = None;
        if self.source.capacity() > text.len().saturating_mul(2).max(64 * 1024) {
            self.source = text.to_owned();
        } else {
            self.source.clear();
            self.source.push_str(text);
        }
        self.generation = self.generation.wrapping_add(1);
    }

    /// Project the cached source text.
    pub(super) fn projection(
        &mut self,
        width: u8,
        folds: &[hedit::advanced::Fold],
    ) -> Arc<hedit::advanced::Projection> {
        if let Some((generation, previous_width, previous_folds, projection)) = &self.entry {
            if *generation == self.generation && *previous_width == width && previous_folds == folds
            {
                return Arc::clone(projection);
            }
        }
        let projection = Arc::new(hedit::advanced::Projection::new(
            &self.source,
            width as usize,
            folds,
        ));
        self.entry = Some((
            self.generation,
            width,
            folds.to_vec(),
            Arc::clone(&projection),
        ));
        projection
    }
}
