//! Navigation, accessibility, and syntax coloring shared by both diff layouts.
use super::*;
use hedit::syntax;
use std::{
    hash::{Hash, Hasher},
    ops::Range,
};

#[derive(Clone, Copy)]
pub(super) struct TextStyle {
    pub font: editor_layout::Font,
    pub language: syntax::Language,
    pub tab_size: usize,
    pub selected: bool,
}

#[derive(Clone, Copy)]
struct CodeKey<'a> {
    text: &'a str,
    emphasis: &'a [Range<usize>],
    language: &'a str,
    font: editor_layout::Font,
    tab_size: usize,
    selected: bool,
    metadata: bool,
    theme: &'a Theme,
}
impl Hash for CodeKey<'_> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.text.hash(state);
        self.emphasis.hash(state);
        self.language.hash(state);
        self.font.size.to_bits().hash(state);
        self.font.line_height.map(f32::to_bits).hash(state);
        self.tab_size.hash(state);
        self.selected.hash(state);
        self.metadata.hash(state);
        for role in hedit::theme::Role::ALL {
            self.theme.color(role).0.hash(state);
        }
    }
}
struct CodeLine {
    job: egui::text::LayoutJob,
    emphasis: Vec<Range<usize>>,
}

#[derive(Default)]
struct Highlighter;
impl egui::cache::ComputerMut<CodeKey<'_>, Arc<CodeLine>> for Highlighter {
    fn compute(&mut self, key: CodeKey<'_>) -> Arc<CodeLine> {
        let text: String = key
            .text
            .chars()
            .take(64 * 1024 / key.tab_size.max(4))
            .collect();
        let projection = hedit::advanced::Projection::new(&text, key.tab_size, &[]);
        let mut emphasis = Vec::new();
        if !key.selected && !key.emphasis.is_empty() {
            let source_bytes: Vec<_> = text
                .char_indices()
                .map(|(i, _)| i)
                .chain([text.len()])
                .collect();
            emphasis.extend(
                key.emphasis
                    .iter()
                    .filter(|r| r.end <= text.len())
                    .map(|r| {
                        let start = source_bytes.partition_point(|i| *i < r.start);
                        let end = source_bytes.partition_point(|i| *i < r.end);
                        projection.display(start)..projection.display(end)
                    }),
            );
        }
        let language =
            syntax::Language::from_id(key.language).unwrap_or(syntax::Language::PlainText);
        let runs =
            syntax::grammar::Grammar::default().highlight(&projection.text, language, key.theme);
        let mut job = editor_layout::code_job(
            &projection.text,
            language,
            key.font,
            f32::INFINITY,
            key.theme,
            runs.as_deref().map(Vec::as_slice),
        );
        if key.selected {
            for section in &mut job.sections {
                section.format.color = key.theme.selection_text.color();
            }
        } else if key.metadata {
            for section in &mut job.sections {
                section.format.color = key.theme.muted.color();
            }
        }
        Arc::new(CodeLine { job, emphasis })
    }
}

pub(super) fn paint_text(
    ui: &egui::Ui,
    theme: &Theme,
    line: &git::DiffLine,
    style: TextStyle,
    rect: egui::Rect,
    origin_x: f32,
) {
    let (galley, bidi, code) = shaped_line(ui, theme, line, style);
    let origin = egui::pos2(origin_x, rect.center().y - galley.size().y / 2.0);
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    // Keep change backgrounds out of the layout job, so they do not break
    // kerning or ligatures at the edges of an emphasized span.
    let background =
        status_color(if line.kind == '+' { 'A' } else { 'D' }, theme).gamma_multiply(0.23);
    for range in &code.emphasis {
        for bounds in bidi_view::range_rects_in_rows(
            &galley,
            &bidi,
            range.start,
            range.end,
            0..galley.rows.len(),
        ) {
            painter.rect_filled(bounds.translate(origin.to_vec2()), 0.0, background);
        }
    }
    painter.galley(origin, galley, theme.text.color());
}

pub(super) fn layout_line(
    ui: &egui::Ui,
    theme: &Theme,
    line: &git::DiffLine,
    style: TextStyle,
) -> Arc<egui::Galley> {
    shaped_line(ui, theme, line, style).0
}

fn shaped_line(
    ui: &egui::Ui,
    theme: &Theme,
    line: &git::DiffLine,
    style: TextStyle,
) -> (Arc<egui::Galley>, bidi_view::BidiRows, Arc<CodeLine>) {
    let language = if matches!(line.kind, '+' | '-' | ' ') {
        style.language
    } else {
        syntax::Language::PlainText
    };
    let text = if matches!(line.kind, '+' | '-' | ' ') {
        line.text.get(1..).unwrap_or("")
    } else {
        &line.text
    };
    let text = &text[..text
        .char_indices()
        .nth(16_384)
        .map_or(text.len(), |(i, _)| i)];
    let code = ui.ctx().memory_mut(|m| {
        m.caches
            .cache::<egui::cache::FrameCache<Arc<CodeLine>, Highlighter>>()
            .get(CodeKey {
                text,
                emphasis: &line.emphasis,
                language: language.id(),
                font: style.font,
                tab_size: style.tab_size,
                selected: style.selected,
                metadata: !matches!(line.kind, '+' | '-' | ' '),
                theme,
            })
            .clone()
    });
    ui.fonts_mut(|f| {
        let galley = f.layout_job(code.job.clone());
        let (galley, bidi) = bidi_view::apply(f, galley, bidi_view::Base::for_language(language));
        (galley, bidi, code)
    })
}

pub(super) fn last_line(diff: &Diff) -> usize {
    let old = diff.lines.iter().rev().find_map(|l| l.old).unwrap_or(1);
    let new = diff.lines.iter().rev().find_map(|l| l.new).unwrap_or(1);
    old.max(new)
}

pub(super) fn line_background(kind: char, theme: &Theme) -> Option<egui::Color32> {
    match kind {
        '+' => Some(theme.success.color().gamma_multiply(0.10)),
        '-' => Some(theme.error.color().gamma_multiply(0.10)),
        '@' => Some(theme.surface.color()),
        _ => None,
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Layout {
    #[default]
    Automatic,
    Inline,
    SideBySide,
}

impl Layout {
    const ALL: [Self; 3] = [Self::Automatic, Self::Inline, Self::SideBySide];

    fn label(self) -> &'static str {
        match self {
            Self::Automatic => "Automatic",
            Self::Inline => "Inline",
            Self::SideBySide => "Side by Side",
        }
    }
}

struct ActiveDiff {
    root: Option<PathBuf>,
    selection: Selection,
    diff: Arc<Diff>,
    hunk_lines: Vec<usize>,
    changed_inline: Arc<[usize]>,
    changed_split: Arc<[usize]>,
}

#[derive(Default)]
pub(super) struct State {
    layout: Layout,
    hide_context: bool,
    active: Option<ActiveDiff>,
    hunk: Option<usize>,
    last_split: Option<bool>,
    reveal: Option<usize>,
    visual_focus: Option<usize>,
    accessible_line: Option<usize>,
    accessible_focus: Option<egui::Id>,
    focus_accessible_line: bool,
}

impl State {
    pub(super) fn prepare(&mut self, root: Option<&Path>, selection: &Selection, diff: &Arc<Diff>) {
        if let Some(active) = self.active.as_mut().filter(|active| {
            active.root.as_deref() == root
                && active.selection == *selection
                && (Arc::ptr_eq(&active.diff, diff) || active.diff.patch == diff.patch)
        }) {
            active.diff = diff.clone();
            return;
        }
        let hunk_lines = diff
            .lines
            .iter()
            .enumerate()
            .filter_map(|(index, line)| (line.kind == '@').then_some(index))
            .collect();
        let changed_inline: Arc<[usize]> = diff
            .lines
            .iter()
            .enumerate()
            .filter_map(|(index, line)| (line.kind != ' ').then_some(index))
            .collect();
        let changed_split = diff
            .split_rows
            .iter()
            .enumerate()
            .filter_map(|(index, &(old, new))| {
                old.into_iter()
                    .chain(new)
                    .any(|line| diff.lines[line].kind != ' ')
                    .then_some(index)
            })
            .collect();
        *self = Self {
            layout: self.layout,
            hide_context: self.hide_context,
            active: Some(ActiveDiff {
                root: root.map(Path::to_path_buf),
                selection: selection.clone(),
                diff: diff.clone(),
                hunk_lines,
                changed_inline,
                changed_split,
            }),
            ..Self::default()
        };
    }

    pub(super) fn split(&self, width: f32) -> bool {
        match self.layout {
            Layout::Automatic => width >= 900.0,
            Layout::Inline => false,
            Layout::SideBySide => true,
        }
    }

    #[cfg(test)]
    pub(super) fn set_test_split(&mut self, split: bool) {
        self.layout = if split {
            Layout::SideBySide
        } else {
            Layout::Inline
        };
    }

    pub(super) fn layout_controls(&mut self, ui: &mut egui::Ui) {
        egui::ComboBox::from_id_salt("git-diff-layout")
            .selected_text(self.layout.label())
            .show_ui(ui, |ui| {
                for layout in Layout::ALL {
                    ui.selectable_value(&mut self.layout, layout, layout.label());
                }
            })
            .response
            .on_hover_text("Diff layout");
    }

    pub(super) fn navigation_controls(&mut self, ui: &mut egui::Ui, diff: &Diff) {
        if diff.hunks.is_empty() {
            return;
        }
        for (forward, label, keys) in [
            (false, "Previous hunk", Modifiers::ALT | Modifiers::SHIFT),
            (true, "Next hunk", Modifiers::ALT),
        ] {
            let shortcut = ui
                .ctx()
                .format_shortcut(&egui::KeyboardShortcut::new(keys, Key::F5));
            if controls::compact_button(ui, label)
                .on_hover_text(shortcut)
                .clicked()
            {
                self.navigate_hunk(diff, forward, self.accessible_line.is_some());
            }
        }
        ux::menu_button(ui, "Diff options", |ui| {
            if ui
                .checkbox(&mut self.hide_context, "Hide unchanged lines")
                .changed()
            {
                self.reveal = Some(self.hunk_lines(diff).start);
                ui.close();
            }
            if self.accessible_line.is_none()
                && ui
                    .button("Accessible Diff Viewer")
                    .on_hover_text("F7")
                    .clicked()
            {
                self.open_accessible_viewer(diff);
                ui.close();
            }
        });
    }

    pub(super) fn navigate_hunk(&mut self, diff: &Diff, forward: bool, accessible: bool) {
        let Some(active) = &self.active else {
            return;
        };
        let count = active.hunk_lines.len();
        if count == 0 {
            return;
        }
        let index = match self.hunk {
            Some(index) if forward => (index + 1) % count,
            Some(0) | None if !forward => count - 1,
            Some(index) => index - 1,
            None => 0,
        };
        self.show_hunk(diff, index, accessible);
    }

    pub(super) fn open_accessible_viewer(&mut self, diff: &Diff) {
        self.show_hunk(diff, self.hunk.unwrap_or(0), true);
    }

    fn show_hunk(&mut self, diff: &Diff, index: usize, accessible: bool) {
        let Some(&line) = self
            .active
            .as_ref()
            .and_then(|active| active.hunk_lines.get(index))
        else {
            return;
        };
        self.hunk = Some(index);
        self.accessible_line = accessible.then_some(line);
        self.focus_accessible_line = accessible;
        self.accessible_focus = None;
        self.reveal = (!accessible && line < diff.lines.len()).then_some(line);
        self.visual_focus = None;
    }

    pub(super) fn handle_keys(&mut self, ctx: &egui::Context, diff: &Diff) {
        if diff.hunks.is_empty() {
            return;
        }
        for (modifiers, key, forward, accessible) in [
            (Modifiers::ALT | Modifiers::SHIFT, Key::F5, false, false),
            (Modifiers::ALT, Key::F5, true, false),
            (Modifiers::SHIFT, Key::F7, false, true),
            (Modifiers::NONE, Key::F7, true, true),
        ] {
            if tab_switch::take_exact(ctx, modifiers, key) {
                self.navigate_hunk(diff, forward, accessible || self.accessible_line.is_some());
                return;
            }
        }
        let Some(line) = self.accessible_line else {
            return;
        };
        if tab_switch::take_exact(ctx, Modifiers::NONE, Key::Escape)
            || tab_switch::take_exact(ctx, Modifiers::SHIFT, Key::Escape)
        {
            self.close_accessible_viewer(self.hunk_lines(diff).start);
        } else if self.accessible_focus.is_some()
            && ctx.memory(|memory| memory.focused()) == self.accessible_focus
        {
            if tab_switch::take_exact(ctx, Modifiers::NONE, Key::Enter) {
                self.reveal_accessible_line(diff, line);
            } else {
                let range = self.hunk_lines(diff);
                let next = if tab_switch::take_exact(ctx, Modifiers::NONE, Key::ArrowUp) {
                    Some(line.saturating_sub(1).max(range.start))
                } else if tab_switch::take_exact(ctx, Modifiers::NONE, Key::ArrowDown) {
                    Some((line + 1).min(range.end - 1))
                } else {
                    None
                };
                if let Some(next) = next {
                    // egui resolves directional focus at the end of the pass.
                    ctx.memory_mut(|memory| memory.move_focus(egui::FocusDirection::None));
                    self.accessible_line = Some(next);
                    self.focus_accessible_line = next != line;
                }
            }
        }
    }

    fn hunk_lines(&self, diff: &Diff) -> Range<usize> {
        let Some((active, hunk)) = self.active.as_ref().zip(self.hunk) else {
            return 0..0;
        };
        active.hunk_lines[hunk]
            ..active
                .hunk_lines
                .get(hunk + 1)
                .copied()
                .unwrap_or(diff.lines.len())
    }

    fn close_accessible_viewer(&mut self, visual_line: usize) {
        self.accessible_line = None;
        self.accessible_focus = None;
        self.focus_accessible_line = false;
        self.reveal = Some(visual_line);
        self.visual_focus = Some(visual_line);
    }

    fn reveal_accessible_line(&mut self, diff: &Diff, line: usize) {
        let line = if diff.lines[line].kind == '-' {
            self.hunk_lines(diff)
                .filter(|&index| diff.lines[index].new.is_some())
                .min_by_key(|&index| (index.abs_diff(line), index < line))
                .unwrap_or(line)
        } else {
            line
        };
        self.close_accessible_viewer(line);
    }

    pub(super) fn accessible_canvas(&mut self, ui: &mut egui::Ui, diff: &Diff) -> bool {
        let Some(line) = self.accessible_line else {
            return false;
        };
        let range = self.hunk_lines(diff);
        ui.horizontal_wrapped(|ui| {
            ui.heading("Accessible Diff Viewer");
            ui.label(format!(
                "Hunk {} of {}",
                self.hunk.unwrap_or(0) + 1,
                diff.hunks.len()
            ));
            if controls::compact_button(ui, "Close").clicked() {
                self.close_accessible_viewer(range.start);
            }
        });
        if self.accessible_line.is_none() {
            return false;
        }
        ui.label("Up and Down to read lines. Enter to reveal a line in the diff.");
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let height = ui.spacing().interact_size.y;
            let mut scroll = egui::ScrollArea::both()
                .id_salt("git-accessible-diff")
                .auto_shrink([false, false]);
            if self.focus_accessible_line {
                let offset = (line - range.start) as f32 * height;
                scroll =
                    scroll.vertical_scroll_offset((offset - ui.available_height() * 0.25).max(0.0));
            }
            scroll.show_rows(ui, height, range.len(), |ui, rows| {
                for row in rows {
                    let index = range.start + row;
                    let label = accessible_label(&diff.lines[index]);
                    let button =
                        egui::Button::selectable(index == line, RichText::new(&label).monospace())
                            .wrap_mode(egui::TextWrapMode::Extend)
                            .min_size(egui::vec2(ui.available_width(), height));
                    let response = ui.push_id(index, |ui| ui.add(button)).inner;
                    response.widget_info(|| {
                        egui::WidgetInfo::selected(
                            egui::Role::ListItem,
                            true,
                            index == line,
                            &label,
                        )
                    });
                    if response.double_clicked() {
                        self.reveal_accessible_line(diff, index);
                        return;
                    }
                    if self.focus_accessible_line && index == line {
                        response.request_focus();
                    }
                    controls::focus_outline(ui, &response);
                    if response.has_focus() {
                        self.accessible_focus = Some(response.id);
                        self.accessible_line = Some(index);
                    }
                }
            });
            self.focus_accessible_line = false;
        });
        true
    }

    pub(super) fn is_current_hunk(&self, line: &git::DiffLine) -> bool {
        line.kind == '@' && self.hunk.is_some() && self.hunk == line.hunk
    }

    pub(super) fn visible_rows(&self, split: bool) -> Option<Arc<[usize]>> {
        let active = self.active.as_ref().filter(|_| self.hide_context)?;
        Some(if split {
            active.changed_split.clone()
        } else {
            active.changed_inline.clone()
        })
    }

    pub(super) fn scroll_area(
        &mut self,
        area: egui::ScrollArea,
        diff: &Diff,
        split: bool,
        row_height: f32,
    ) -> egui::ScrollArea {
        let layout_changed = self
            .last_split
            .replace(split)
            .is_some_and(|last| last != split);
        let line = self.reveal.take().or_else(|| {
            (layout_changed && self.hunk.is_some()).then(|| self.hunk_lines(diff).start)
        });
        let Some(line) = line else {
            return area;
        };
        let row = if split {
            diff.split_rows
                .iter()
                .position(|&(old, new)| old == Some(line) || new == Some(line))
                .unwrap_or(line)
        } else {
            line
        };
        let row = self
            .visible_rows(split)
            .map_or(row, |visible| visible.partition_point(|index| *index < row));
        area.vertical_scroll_offset(row.saturating_sub(1) as f32 * row_height)
    }

    pub(super) fn focus_visual_line(&mut self, response: &egui::Response, index: usize) {
        if self.visual_focus == Some(index) {
            self.visual_focus = None;
            response.request_focus();
        }
        if let Some(line) = self
            .active
            .as_ref()
            .and_then(|active| active.diff.lines.get(index))
            .filter(|_| response.has_focus())
        {
            let label = accessible_label(line);
            response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ListItem, true, &label));
        }
    }
}

fn accessible_label(line: &git::DiffLine) -> String {
    let text = &line.text[..line
        .text
        .char_indices()
        .nth(16_384)
        .map_or(line.text.len(), |(i, _)| i)];
    let content = text.get(1..).unwrap_or_default();
    match (line.kind, line.old, line.new) {
        ('+', _, Some(new)) => format!("Added, new line {new}: {content}"),
        ('-', Some(old), _) => format!("Removed, old line {old}: {content}"),
        (' ', Some(old), Some(new)) => {
            format!("Context, old line {old}, new line {new}: {content}")
        }
        ('@', _, _) => format!("Hunk {text}"),
        _ => text.to_owned(),
    }
}

impl SourceControl {
    pub(super) fn select_line(&mut self, index: usize, diff: &Diff, extend: bool) {
        if !diff
            .lines
            .get(index)
            .is_some_and(|l| matches!(l.kind, '+' | '-'))
        {
            return;
        }
        if let Some(anchor) = self.line_anchor.filter(|_| extend) {
            self.selected_lines.extend(
                (anchor.min(index)..=anchor.max(index))
                    .filter(|i| matches!(diff.lines[*i].kind, '+' | '-')),
            );
        } else {
            if !self.selected_lines.remove(&index) {
                self.selected_lines.insert(index);
            }
            self.line_anchor = Some(index);
        }
    }
}

impl HeditApp {
    pub(super) fn git_diff_line_menu(
        &mut self,
        response: &egui::Response,
        index: usize,
        selection: &Selection,
        diff: &Diff,
        pending: bool,
    ) {
        let line = &diff.lines[index];
        egui::Popup::context_menu(response)
            .style(ux::menu_style)
            .show(|ui| {
                if matches!(line.kind, '+' | '-') && diff.supports_partial() {
                    let selected = self.source_control.selected_lines.contains(&index);
                    let label = match (selection.kind == DiffKind::Staged, selected) {
                        (false, true) => "Stage Selected Ranges",
                        (false, false) => "Stage This Line",
                        (true, true) => "Unstage Selected Ranges",
                        (true, false) => "Unstage This Line",
                    };
                    if ui.add_enabled(!pending, egui::Button::new(label)).clicked() {
                        let lines = if selected {
                            self.source_control.selected_lines.iter().copied().collect()
                        } else {
                            vec![index]
                        };
                        self.git_apply_lines(ui.ctx(), selection, diff, lines);
                        ui.close();
                    }
                    if selection.kind == DiffKind::Working
                        && controls::destructive_menu_item(
                            ui,
                            &self.theme,
                            "Discard Changes in Selection...",
                            !pending,
                        )
                        .clicked()
                    {
                        let lines = if selected {
                            self.source_control.selected_lines.iter().copied().collect()
                        } else {
                            vec![index]
                        };
                        self.git_confirm_discard_lines(selection, diff, lines);
                        ui.close();
                    }
                    ui.separator();
                }
                if ui.button("Copy line").clicked() {
                    let text = if matches!(line.kind, '+' | '-' | ' ') {
                        line.text.get(1..).unwrap_or("")
                    } else {
                        &line.text
                    };
                    ui.ctx().copy_text(text.to_owned());
                    ui.close();
                }
                if ui.button("Copy diff").clicked() {
                    ui.ctx().copy_text(diff.patch.clone());
                    ui.close();
                }
            });
    }

    pub(super) fn git_hunk_action(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        selection: &Selection,
        diff: &Diff,
        target: (usize, egui::Rect),
        pending: bool,
    ) {
        if !diff.supports_partial() || target.0 >= diff.hunks.len() {
            return;
        }
        let label = if selection.kind == DiffKind::Staged {
            "Unstage hunk"
        } else {
            "Stage hunk"
        };
        // The header shares the diff's line height, which can be smaller than UI text.
        let font_size = egui::TextStyle::Button
            .resolve(ui.style())
            .size
            .min(target.1.height() * 0.8);
        let clicked = ui
            .add_enabled_ui(!pending, |ui| {
                let action = ui.put(
                    target.1,
                    egui::Button::new(RichText::new(label).size(font_size))
                        .small()
                        .truncate(),
                );
                controls::focus_outline(ui, &action);
                action
                    .on_hover_text(label)
                    .on_disabled_hover_text(label)
                    .clicked()
            })
            .inner;
        if clicked {
            self.git_action(
                ctx,
                Operation::Hunk {
                    selection: selection.clone(),
                    expected: diff.patch.clone(),
                    hunk: target.0,
                },
            );
        }
    }
    pub(super) fn git_text_style(&self, ui: &egui::Ui, path: &Path) -> TextStyle {
        let absolute = self
            .source_control
            .root
            .as_ref()
            .map(|root| hedit::remote::join(root, path));
        let buffer = absolute.as_deref().and_then(|path| {
            self.workspace
                .open
                .iter()
                .find(|buffer| buffer.page.info.path.as_deref().map(Path::new) == Some(path))
        });
        let language = buffer.map_or_else(
            || syntax::Language::detect(&path.to_string_lossy()),
            |b| b.language(),
        );
        let tab_size = buffer
            .and_then(|b| b.view.tab_size)
            .or_else(|| {
                self.settings
                    .syntax_specific
                    .get(language.id())
                    .and_then(|s| s.tab_size)
            })
            .or(self.settings.format.tab_size)
            .unwrap_or(4)
            .clamp(1, 8) as usize;
        TextStyle {
            font: editor_layout::Font::from_settings(ui, &self.settings),
            language,
            tab_size,
            selected: false,
        }
    }

    pub(super) fn git_line_actions(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        selection: &Selection,
        diff: &Diff,
        pending: bool,
    ) {
        let count = self.source_control.selected_lines.len();
        if count == 0 || !diff.supports_partial() {
            return;
        }
        let stage = if selection.kind == DiffKind::Staged {
            "Unstage selected"
        } else {
            "Stage selected"
        };
        let stage = format!("{stage} ({count})");
        let working = selection.kind == DiffKind::Working;
        let control_height = hedit::ui_style::Metrics::for_ui(ui).control;
        // Showing selection actions below the diff keeps the next line under the pointer.
        egui::Panel::bottom("git-selected-lines")
            .exact_size(control_height + 4.0)
            .show_separator_line(false)
            .frame(
                egui::Frame::new()
                    .fill(self.theme.elevated.color())
                    .inner_margin(egui::Margin::symmetric(4, 2)),
            )
            .show(ui, |ui| {
                let mut inline_width = controls::action_width(ui, &stage)
                    + controls::action_width(ui, "Clear selection")
                    + ui.spacing().item_spacing.x;
                if working {
                    inline_width += control_height + ui.spacing().item_spacing.x;
                }
                let mut actions = |ui: &mut egui::Ui| {
                    let stage = controls::compact_button_enabled(ui, &stage, !pending).clicked();
                    let discard = working
                        && ux::git_discard_button(
                            ui,
                            control_height,
                            "Discard Selected Changes...",
                            !pending,
                        )
                        .clicked();
                    let clear = controls::compact_button(ui, "Clear selection").clicked();
                    if stage || discard {
                        let lines = self.source_control.selected_lines.iter().copied().collect();
                        if stage {
                            self.git_apply_lines(ctx, selection, diff, lines);
                        } else {
                            self.git_confirm_discard_lines(selection, diff, lines);
                        }
                    } else if clear {
                        self.source_control.clear_line_selection();
                    }
                    stage || discard || clear
                };
                if ui.available_width() < inline_width {
                    ux::menu_button(ui, format!("{count} selected"), |ui| {
                        if actions(ui) {
                            ui.close();
                        }
                    });
                } else {
                    ui.horizontal(actions);
                }
            });
    }

    fn git_confirm_discard_lines(&mut self, selection: &Selection, diff: &Diff, lines: Vec<usize>) {
        if self.git_block_unsaved(self.git_unsaved(None)) {
            return;
        }
        self.git_confirm(
            "Discard selected changes",
            format!(
                "Discard the selected changes in {}? The file is backed up first.",
                selection.path.display()
            ),
            Operation::DiscardLines {
                selection: selection.clone(),
                expected: diff.patch.clone(),
                lines,
                backup: self.workspace.store.directory().join("git-backups"),
            },
        );
    }

    fn git_apply_lines(
        &mut self,
        ctx: &egui::Context,
        selection: &Selection,
        diff: &Diff,
        lines: Vec<usize>,
    ) {
        self.git_action(
            ctx,
            Operation::Lines {
                selection: selection.clone(),
                expected: diff.patch.clone(),
                lines,
            },
        );
    }

    pub(super) fn git_diff_line_selection(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        diff: &Diff,
        index: usize,
        pending: bool,
        content_left: f32,
    ) -> bool {
        if !diff.supports_partial() || !matches!(diff.lines[index].kind, '+' | '-') {
            return false;
        }
        response.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::Role::ListItem,
                ui.is_enabled() && !pending,
                self.source_control.selected_lines.contains(&index),
                &diff.lines[index].text,
            )
        });
        if !pending && response.clicked() {
            self.source_control
                .select_line(index, diff, ui.input(|i| i.modifiers.shift));
        }
        if self.source_control.selected_lines.contains(&index) {
            let mut content = response.rect;
            content.min.x = content_left;
            ui.painter()
                .rect_filled(content, 0.0, self.theme.selection.color());
        }
        self.source_control.selected_lines.contains(&index)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn comparison(patch: String) -> (State, Arc<Diff>) {
        let diff = Arc::new(Diff::parse(patch, false));
        let mut state = State::default();
        state.prepare(
            None,
            &Selection {
                path: "test.txt".into(),
                kind: DiffKind::Commit("HEAD".into()),
                original: None,
            },
            &diff,
        );
        (state, diff)
    }

    #[test]
    fn hunk_navigation_reveals_offscreen_headers_in_both_layouts() {
        let mut patch = String::from("@@ -1,60 +1,60 @@\n");
        patch.push_str(&"-before\n".repeat(60));
        patch.push_str(&"+after\n".repeat(60));
        patch.push_str("@@ -90 +90 @@\n-old\n+new\n");
        let (mut state, diff) = comparison(patch);
        assert!(state.split(900.0));
        assert!(!state.split(899.0));
        state.layout = Layout::Inline;
        assert!(!state.split(1000.0));
        state.layout = Layout::SideBySide;
        assert!(state.split(400.0));
        state.navigate_hunk(&diff, false, false);

        for split in [false, true] {
            let ctx = egui::Context::default();
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(440.0, 180.0),
                )),
                ..Default::default()
            };
            let target = if split { 61 } else { 121 };
            let count = if split {
                diff.split_rows.len()
            } else {
                diff.lines.len()
            };
            ctx.run_ui(input, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let area = state.scroll_area(egui::ScrollArea::vertical(), &diff, split, 20.0);
                area.show_rows(ui, 20.0, count, |_, visible| {
                    assert!(visible.start > 0);
                    assert!(visible.contains(&target));
                });
            })
            .textures_delta
            .clear();
        }
        state.navigate_hunk(&diff, true, false);
        assert_eq!(state.reveal, Some(0));
    }

    #[test]
    fn accessible_viewer_uses_the_keyboard_and_reveals_a_modified_line() {
        let (mut state, diff) =
            comparison("@@ -1 +1 @@\n-old\n+new\n@@ -30 +30 @@\n-before\n+after\n".into());
        let ctx = egui::Context::default();
        let press = |state: &mut State, key, modifiers| {
            let input = egui::RawInput {
                events: vec![egui::Event::Key {
                    key,
                    physical_key: Some(key),
                    pressed: true,
                    repeat: false,
                    modifiers,
                }],
                ..Default::default()
            };
            ctx.run_ui(input, |ui| {
                state.handle_keys(ui.ctx(), &diff);
                state.accessible_canvas(ui, &diff);
            })
            .textures_delta
            .clear();
        };
        press(&mut state, Key::F7, Modifiers::NONE);
        assert_eq!(state.accessible_line, Some(0));
        press(&mut state, Key::F7, Modifiers::NONE);
        assert_eq!(state.accessible_line, Some(3));
        press(&mut state, Key::ArrowDown, Modifiers::NONE);
        assert_eq!(state.accessible_line, Some(4));
        press(&mut state, Key::Enter, Modifiers::NONE);
        assert_eq!(state.accessible_line, None);
        assert_eq!(state.reveal, Some(5));
        assert_eq!(state.visual_focus, Some(5));
        press(&mut state, Key::F7, Modifiers::SHIFT);
        assert_eq!(state.accessible_line, Some(0));
        press(&mut state, Key::Escape, Modifiers::NONE);
        assert_eq!(state.accessible_line, None);
    }
}
