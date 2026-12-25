//! Draw right-to-left text in a laid-out galley: joined Arabic letters and
//! bidirectional reordering, with carets, selections, and clicks to match.
//!
//! egui lays text out left to right, one glyph per character. The text stays
//! in logical order, so editing, copying, and searching are unchanged; only
//! the glyphs of lines with right-to-left text move to their visual places.
//! Rows of those lines then need these helpers for anything positional,
//! because egui assumes glyph x positions grow with the character index.
use eframe::egui::{
    self,
    epaint::text::{CharIndex, FontsView, PlacedRow, Row},
    text::Galley,
};
use hedit::bidi;
use std::{ops::Range, sync::Arc};

/// The drawing direction of each glyph in a row whose line has
/// right-to-left text.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct RowDirs {
    pub rtl: Vec<bool>,
    /// The line reads right to left overall.
    pub base_rtl: bool,
}

/// Directions for the rows of one galley; empty when it has no
/// right-to-left text.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct BidiRows {
    pub(super) rows: Vec<Option<RowDirs>>,
}

impl BidiRows {
    pub(super) fn any(&self) -> bool {
        !self.rows.is_empty()
    }
    pub(super) fn row(&self, row: usize) -> Option<&RowDirs> {
        self.rows.get(row).and_then(Option::as_ref)
    }
}

/// The rows of each line (paragraph) of `galley`.
fn lines(galley: &Galley) -> Vec<Range<usize>> {
    let mut lines = Vec::new();
    let mut start = 0;
    for (i, row) in galley.rows.iter().enumerate() {
        if row.ends_with_newline || i + 1 == galley.rows.len() {
            lines.push(start..i + 1);
            start = i + 1;
        }
    }
    lines
}

/// How each line's base direction is chosen.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Base {
    /// From the line's first strong letter, for prose.
    Auto,
    /// Always left to right, for code and the interface.
    Ltr,
}

impl Base {
    /// Prose formats read each line in its own direction; code reads left to
    /// right, so a comment in Arabic keeps `//` at its start.
    pub(super) fn for_language(language: hedit::syntax::Language) -> Self {
        use hedit::syntax::Language;
        match language {
            Language::PlainText | Language::Markdown | Language::Latex => Self::Auto,
            _ => Self::Ltr,
        }
    }
}

/// Join and reorder the right-to-left lines of `galley`, returning it (a copy
/// when anything changed) and the directions of its rows.
pub(super) fn apply(
    fonts: &mut FontsView<'_>,
    galley: Arc<Galley>,
    base: Base,
) -> (Arc<Galley>, BidiRows) {
    if galley.elided {
        return (galley, BidiRows::default());
    }
    reorder_galley(fonts, galley, base)
}

/// Layout read-only prose with the same bidi ordering as the editor. Clipped
/// labels can reorder just their visible glyphs because they have no caret.
pub(super) fn prose_galley(
    ui: &egui::Ui,
    text: egui::RichText,
    wrap: egui::TextWrapMode,
    width: f32,
) -> Arc<Galley> {
    let rtl = bidi::has_rtl(text.text());
    let galley =
        egui::WidgetText::from(text).into_galley(ui, Some(wrap), width, egui::TextStyle::Body);
    if rtl {
        ui.fonts_mut(|fonts| reorder_galley(fonts, galley, Base::Auto).0)
    } else {
        galley
    }
}

pub(super) fn reorder_galley(
    fonts: &mut FontsView<'_>,
    galley: Arc<Galley>,
    base: Base,
) -> (Arc<Galley>, BidiRows) {
    if !bidi::has_rtl(galley.text()) {
        return (galley, BidiRows::default());
    }
    let mut galley = (*galley).clone();
    let mut dirs = vec![None; galley.rows.len()];
    let pixels_per_point = galley.pixels_per_point;
    let mut byte_offset = 0;
    for rows in lines(&galley) {
        let chars: Vec<char> = galley.rows[rows.clone()]
            .iter()
            .flat_map(|row| row.glyphs.iter().map(|g| g.chr))
            .collect();
        let text: String = chars.iter().collect();
        let paragraph_byte = byte_offset;
        byte_offset += text.len() + usize::from(galley.rows[rows.end - 1].ends_with_newline);
        if !bidi::has_rtl(&text) {
            continue;
        }
        let line = bidi::Line::with_base(&text, (base == Base::Ltr).then_some(false));
        let shaped = bidi::shape(&chars);
        let mut start = 0;
        let mut byte = paragraph_byte;
        let job = &galley.job;
        let mut section = job.sections.partition_point(|s| s.byte_range.end.0 <= byte);
        for r in rows {
            let row = Arc::make_mut(&mut galley.rows[r].row);
            let mut formats = Vec::with_capacity(row.glyphs.len());
            for glyph in &row.glyphs {
                while section + 1 < job.sections.len()
                    && byte >= job.sections[section].byte_range.end.0
                {
                    section += 1;
                }
                formats.push(&job.sections[section.min(job.sections.len() - 1)].format);
                byte += glyph.chr.len_utf8();
            }
            let count = row.glyphs.len();
            let rtl = line.row_rtl(start, start + count);
            let quads: Vec<bool> = row.glyphs.iter().map(|g| !g.uv_rect.is_nothing()).collect();
            let hidden: Vec<bool> = (0..count).map(|i| shaped[start + i].hidden).collect();
            substitute(fonts, &formats, row, &shaped[start..start + count], &rtl);
            for (glyph, hidden) in row.glyphs.iter_mut().zip(&hidden) {
                if *hidden {
                    glyph.advance_width = 0.0;
                }
            }
            let mut x = 0.0;
            for i in line.visual(start, start + count) {
                let glyph = &mut row.glyphs[i - start];
                glyph.pos.x = x;
                x += glyph.advance_width;
            }
            row.size.x = x.max(0.0);
            retessellate(row, &formats, &quads, &hidden, pixels_per_point);
            dirs[r] = Some(RowDirs {
                rtl,
                base_rtl: line.base_rtl(),
            });
            start += count;
        }
    }
    update_bounds(&mut galley);
    galley.invalidate_cursor_index();
    (Arc::new(galley), BidiRows { rows: dirs })
}

fn update_bounds(galley: &mut Galley) {
    galley.mesh_bounds = galley.rows.iter().fold(egui::Rect::NOTHING, |bounds, row| {
        bounds.union(row.visuals.mesh_bounds.translate(row.pos.to_vec2()))
    });
    galley.rect.max.x = galley
        .rows
        .iter()
        .map(|row| row.rect().max.x)
        .fold(galley.rect.max.x, f32::max);
}

/// Place RTL paragraphs against the right edge of the editor's text area.
/// Each row keeps its own width and logical glyph positions.
pub(super) fn align_prose(galley: &mut Arc<Galley>, bidi: &BidiRows, right_edge: f32) {
    if right_edge <= 0.0 || !bidi.rows.iter().flatten().any(|row| row.base_rtl) {
        return;
    }
    let galley = Arc::make_mut(galley);
    let ppp = galley.pixels_per_point;
    for (row, dirs) in galley.rows.iter_mut().zip(&bidi.rows) {
        if dirs.as_ref().is_some_and(|dirs| dirs.base_rtl) {
            row.pos.x = ((right_edge - row.size.x).max(0.0) * ppp).floor() / ppp;
        }
    }
    update_bounds(galley);
    galley.invalidate_cursor_index();
}

/// Swap glyphs for their joined forms, and mirror brackets in right-to-left
/// runs, when the font has the replacement.
fn substitute(
    fonts: &mut FontsView<'_>,
    formats: &[&egui::TextFormat],
    row: &mut Row,
    shaped: &[bidi::Shaped],
    rtl: &[bool],
) {
    let mut wanted: Vec<(egui::FontId, String, Vec<usize>)> = Vec::new();
    for (i, glyph) in row.glyphs.iter().enumerate() {
        let shape = shaped[i];
        let target = if rtl[i] {
            bidi::mirror(shape.glyph).unwrap_or(shape.glyph)
        } else {
            shape.glyph
        };
        if shape.hidden || target == glyph.chr {
            continue;
        }
        let font = &formats[i].font_id;
        if !fonts.has_glyph(font, target) {
            continue;
        }
        match wanted.iter_mut().find(|(f, _, _)| f == font) {
            Some((_, text, indices)) => {
                text.push(target);
                indices.push(i);
            }
            None => wanted.push((font.clone(), target.to_string(), vec![i])),
        }
    }
    for (font, text, indices) in wanted {
        let laid = fonts.layout_no_wrap(text, font, egui::Color32::WHITE);
        let Some(source) = laid.rows.first() else {
            continue;
        };
        for (glyph, &i) in source.glyphs.iter().zip(&indices) {
            row.glyphs[i].uv_rect = glyph.uv_rect;
            row.glyphs[i].advance_width = glyph.advance_width;
            row.glyphs[i].is_color = glyph.is_color;
        }
    }
}

/// Move each glyph's quad in the row's mesh to its new place and texture.
/// Glyphs keep the vertices egui gave them, four per drawn glyph in order.
fn retessellate(
    row: &mut Row,
    formats: &[&egui::TextFormat],
    quads: &[bool],
    hidden: &[bool],
    pixels_per_point: f32,
) {
    let round = |v: f32| (v * pixels_per_point).round() / pixels_per_point;
    let mesh = &mut row.visuals.mesh;
    for (i, glyph) in row.glyphs.iter().enumerate() {
        if !quads[i] {
            continue;
        }
        let vertex = glyph.first_vertex as usize;
        let Some(vertices) = mesh.vertices.get_mut(vertex..vertex + 4) else {
            break;
        };
        if hidden[i] || glyph.uv_rect.is_nothing() {
            let at = vertices[0].pos;
            for v in vertices.iter_mut() {
                v.pos = at;
            }
            continue;
        }
        let uv = glyph.uv_rect;
        let mut left_top = glyph.pos + uv.offset;
        left_top.x = round(left_top.x);
        left_top.y = round(left_top.y);
        let rect = egui::Rect::from_min_size(left_top, uv.size);
        let texture = egui::Rect::from_min_max(
            egui::pos2(uv.min[0] as f32, uv.min[1] as f32),
            egui::pos2(uv.max[0] as f32, uv.max[1] as f32),
        );
        let slant = if formats[i].italics {
            rect.height() * 0.25 * egui::Vec2::X
        } else {
            egui::Vec2::ZERO
        };
        let corners = [
            (rect.left_top() + slant, texture.left_top()),
            (rect.right_top() + slant, texture.right_top()),
            (rect.left_bottom(), texture.left_bottom()),
            (rect.right_bottom(), texture.right_bottom()),
        ];
        for (v, (pos, uv)) in vertices.iter_mut().zip(corners) {
            v.pos = pos;
            v.uv = uv;
        }
    }
    row.visuals.mesh_bounds = mesh.calc_bounds();
    row.visuals.mesh_cache.invalidate();
}

/// The x of a caret before character `column` of `row`, relative to the
/// galley. In right-to-left runs the caret sits on the glyph's right edge.
pub(super) fn caret_x(row: &PlacedRow, dirs: Option<&RowDirs>, column: usize) -> f32 {
    let Some(dirs) = dirs else {
        return row.x_offset(CharIndex(column)) + row.pos.x;
    };
    match (column.min(row.glyphs.len()), row.glyphs.is_empty()) {
        (_, true) => row.pos.x,
        (0, false) => leading(row, dirs, 0),
        // Follow the character before the caret, the one just typed.
        (c, false) => trailing(row, dirs, c - 1),
    }
}

/// Where text read in the glyph's direction ends: right edge when left to right.
fn trailing(row: &PlacedRow, dirs: &RowDirs, i: usize) -> f32 {
    let glyph = &row.glyphs[i];
    row.pos.x
        + glyph.pos.x
        + if dirs.rtl[i] {
            0.0
        } else {
            glyph.advance_width
        }
}

/// Where text read in the glyph's direction starts.
fn leading(row: &PlacedRow, dirs: &RowDirs, i: usize) -> f32 {
    let glyph = &row.glyphs[i];
    row.pos.x
        + glyph.pos.x
        + if dirs.rtl[i] {
            glyph.advance_width
        } else {
            0.0
        }
}

/// Where a caret before `column` also belongs when the characters on either
/// side run in different directions: the start of the next character. GTK
/// shows this second place as a half-height caret.
pub(super) fn split_caret_x(row: &PlacedRow, dirs: Option<&RowDirs>, column: usize) -> Option<f32> {
    let dirs = dirs?;
    if column == 0 || column >= row.glyphs.len() || dirs.rtl[column - 1] == dirs.rtl[column] {
        return None;
    }
    let other = leading(row, dirs, column);
    ((other - caret_x(row, Some(dirs), column)).abs() > 0.5).then_some(other)
}

/// Every screen position of each caret in `row`, as (column, x).
fn caret_places(row: &PlacedRow, dirs: &RowDirs) -> Vec<(usize, f32)> {
    (0..=row.glyphs.len())
        .flat_map(|c| {
            std::iter::once((c, caret_x(row, Some(dirs), c)))
                .chain(split_caret_x(row, Some(dirs), c).map(|x| (c, x)))
        })
        .collect()
}

/// The row of `galley` holding character `index`, and the column within it.
fn locate(galley: &Galley, index: usize) -> (usize, usize) {
    let cursor = galley.layout_from_cursor(egui::text::CCursor::new(index));
    (cursor.row, cursor.column.0)
}

/// The character index where `row` starts.
fn row_start(galley: &Galley, row: usize) -> usize {
    galley.row_start(row)
}

/// The caret before character `index`, relative to the galley.
pub(super) fn caret_rect(galley: &Galley, bidi: &BidiRows, index: usize) -> egui::Rect {
    cursor_rect(galley, bidi, egui::text::CCursor::new(index))
}

fn cursor_rect(galley: &Galley, bidi: &BidiRows, cursor: egui::text::CCursor) -> egui::Rect {
    let cursor = galley.layout_from_cursor(cursor);
    let Some(dirs) = bidi.row(cursor.row) else {
        return galley.pos_from_layout_cursor(&cursor);
    };
    let r = &galley.rows[cursor.row];
    let x = caret_x(r, Some(dirs), cursor.column.0);
    egui::Rect::from_min_max(egui::pos2(x, r.min_y()), egui::pos2(x, r.max_y()))
}

/// Horizontal spans covering columns `start..end` of `row`: one for
/// left-to-right rows, and one per visual run otherwise.
pub(super) fn spans(
    row: &PlacedRow,
    dirs: Option<&RowDirs>,
    start: usize,
    end: usize,
) -> Vec<(f32, f32)> {
    let end = end.min(row.glyphs.len());
    if dirs.is_none() || start >= end {
        return vec![(
            row.pos.x + row.x_offset(CharIndex(start)),
            row.pos.x + row.x_offset(CharIndex(end)),
        )];
    }
    let mut parts: Vec<(f32, f32)> = row.glyphs[start..end]
        .iter()
        .map(|g| (row.pos.x + g.pos.x, row.pos.x + g.pos.x + g.advance_width))
        .collect();
    parts.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut merged: Vec<(f32, f32)> = Vec::new();
    for (a, b) in parts {
        match merged.last_mut() {
            Some(last) if a <= last.1 + 0.5 => last.1 = last.1.max(b),
            _ => merged.push((a, b)),
        }
    }
    merged
}

/// Rectangles, relative to the galley, covering characters `start..end`.
#[cfg(test)]
pub(super) fn range_rects(
    galley: &Galley,
    bidi: &BidiRows,
    start: usize,
    end: usize,
) -> Vec<egui::Rect> {
    range_rects_in_rows(galley, bidi, start, end, 0..galley.rows.len())
}

pub(super) fn range_rects_in_rows(
    galley: &Galley,
    bidi: &BidiRows,
    start: usize,
    end: usize,
    rows: Range<usize>,
) -> Vec<egui::Rect> {
    if start >= end {
        return Vec::new();
    }
    let (first, first_column) = locate(galley, start);
    let (last, last_column) = locate(galley, end);
    let mut rects = Vec::new();
    for (row, r) in galley
        .rows
        .iter()
        .enumerate()
        .take(last.saturating_add(1).min(rows.end))
        .skip(first.max(rows.start))
    {
        let a = if row == first { first_column } else { 0 };
        let b = if row == last {
            last_column
        } else {
            r.glyphs.len()
        };
        for (x0, x1) in spans(r, bidi.row(row), a, b) {
            // A selected line break shows as a sliver past the row's end.
            let x1 = if row != last && x1 <= x0 {
                x0 + 4.0
            } else {
                x1
            };
            rects.push(egui::Rect::from_min_max(
                egui::pos2(x0, r.min_y()),
                egui::pos2(x1, r.max_y()),
            ));
        }
    }
    rects
}

/// The glyph of character `index`, relative to the galley.
pub(super) fn glyph_rect(galley: &Galley, index: usize) -> Option<egui::Rect> {
    let (row, column) = locate(galley, index);
    let r = galley.rows.get(row)?;
    let glyph = r.glyphs.get(column)?;
    Some(egui::Rect::from_min_max(
        egui::pos2(r.pos.x + glyph.pos.x, r.min_y()),
        egui::pos2(r.pos.x + glyph.pos.x + glyph.advance_width, r.max_y()),
    ))
}

/// The row at height `y`, or the nearest one.
fn row_at(galley: &Galley, y: f32) -> usize {
    galley.row_at_y(y)
}

/// The character index of the caret nearest `pos`, relative to the galley, or
/// `None` when that row needs no special handling.
pub(super) fn hit(galley: &Galley, bidi: &BidiRows, pos: egui::Vec2) -> Option<usize> {
    hit_cursor(galley, bidi, pos).map(|cursor| cursor.index.0)
}

fn hit_cursor(galley: &Galley, bidi: &BidiRows, pos: egui::Vec2) -> Option<egui::text::CCursor> {
    let row = row_at(galley, pos.y);
    let dirs = bidi.row(row)?;
    let r = &galley.rows[row];
    let column = caret_places(r, dirs)
        .into_iter()
        .min_by(|a, b| (a.1 - pos.x).abs().total_cmp(&(b.1 - pos.x).abs()))
        .map_or(0, |(c, _)| c);
    Some(
        galley.cursor_from_layout(egui::epaint::text::cursor::LayoutCursor {
            row,
            column: CharIndex(column),
        }),
    )
}

/// Collapse a selection without taking an extra arrow step. Within one visual
/// row use its left/right edge; across rows retain document-order endpoints.
pub(super) fn visual_selection_edge(
    galley: &Galley,
    bidi: &BidiRows,
    anchor: usize,
    head: usize,
    right: bool,
) -> usize {
    if locate(galley, anchor).0 == locate(galley, head).0 {
        let a = caret_rect(galley, bidi, anchor).left();
        let h = caret_rect(galley, bidi, head).left();
        if a != h {
            return if (a > h) == right { anchor } else { head };
        }
    }
    if right {
        anchor.max(head)
    } else {
        anchor.min(head)
    }
}

/// Where the caret at `index` goes with Left or Right in a row with
/// right-to-left text, moving by what is on screen. `None` leaves the key to
/// the usual logical movement.
pub(super) fn visual_step(
    galley: &Galley,
    bidi: &BidiRows,
    index: usize,
    right: bool,
) -> Option<usize> {
    let (row, column) = locate(galley, index);
    let dirs = bidi.row(row)?;
    let r = &galley.rows[row];
    let here = caret_x(r, Some(dirs), column);
    let candidates = caret_places(r, dirs).into_iter().filter_map(|(c, x)| {
        let ahead = if right {
            x > here + 0.5
        } else {
            x < here - 0.5
        };
        (c != column && ahead).then_some((c, (x - here).abs()))
    });
    let start = row_start(galley, row);
    match candidates.min_by(|a, b| a.1.total_cmp(&b.1)) {
        Some((c, _)) => Some(start + c),
        // At the edge of a right-to-left line, Right leaves through its start
        // and Left through its end; left-to-right lines move as usual.
        None if dirs.base_rtl && right => Some(start.saturating_sub(1)),
        None if dirs.base_rtl => {
            let end = start + r.char_count_including_newline().0;
            Some(end.min(galley.cursor_index().end.start))
        }
        None => None,
    }
}

/// Correct pure RTL AccessKit runs after TextEdit built its generic LTR nodes.
/// Positions are measured from the right edge when the run reads right to left.
#[cfg(target_os = "macos")]
pub(super) fn accessibility(ctx: &egui::Context, id: egui::Id, galley: &Galley, bidi: &BidiRows) {
    if ctx.accesskit_node_builder(id, |_| ()).is_none() {
        return;
    }
    for (index, dirs) in bidi.rows.iter().enumerate() {
        let Some(dirs) = dirs else {
            continue;
        };
        if dirs.rtl.is_empty() || !dirs.rtl.iter().all(|rtl| *rtl) {
            continue;
        }
        let row = &galley.rows[index];
        let mut positions: Vec<f32> = row
            .glyphs
            .iter()
            .map(|g| row.size.x - g.pos.x - g.advance_width)
            .collect();
        if row.ends_with_newline {
            positions.push(row.size.x);
        }
        // Match egui 0.37's fixed-size AccessKit text runs.
        for (part, positions) in positions.chunks(u8::MAX as usize).enumerate() {
            let origin = positions[0];
            ctx.accesskit_node_builder(id.with(index).with(part), |node| {
                node.set_text_direction(egui::accesskit::TextDirection::RightToLeft);
                node.set_character_positions(
                    positions
                        .iter()
                        .map(|pos| *pos - origin)
                        .collect::<Vec<_>>(),
                );
            });
        }
    }
}

/// How the editor draws its caret and selection.
pub(super) struct Look {
    pub caret: egui::Stroke,
    pub blink: bool,
    pub selection: egui::Color32,
}

/// After the editor ran, for a galley with right-to-left rows: correct where
/// clicks put the caret, then draw the selection (into `background`, below
/// the text) and the caret, which egui would place by character index.
pub(super) fn interact(
    ui: &egui::Ui,
    output: &mut egui::text_edit::TextEditOutput,
    bidi: &BidiRows,
    background: egui::layers::ShapeIdx,
    visible_rows: Range<usize>,
    look: Look,
) {
    let galley = Arc::clone(&output.galley);
    let origin = output.galley_pos;
    let response = &output.response;
    let ctx = ui.ctx();
    // Word and line selection by double and triple click stay egui's.
    let pointer = (response.is_pointer_button_down_on() || response.clicked())
        && !response.double_clicked()
        && !response.triple_clicked();
    if let (true, Some(at), Some(range)) = (
        pointer,
        response.interact_pointer_pos(),
        output.cursor_range,
    ) {
        if let Some(cursor) = hit_cursor(&galley, bidi, at - origin) {
            let (pressed, shift) = ctx.input(|i| (i.pointer.primary_pressed(), i.modifiers.shift));
            let anchor = if pressed && !shift {
                cursor
            } else {
                range.secondary
            };
            let range = egui::text::CCursorRange {
                primary: cursor,
                secondary: anchor,
                h_pos: None,
            };
            output.cursor_range = Some(range);
            output.state.cursor.set_char_range(Some(range));
        }
    }
    if !output.response.has_focus() {
        return;
    }
    let Some(range) = output.cursor_range else {
        return;
    };
    let (head, anchor) = (range.primary.index.0, range.secondary.index.0);
    let rects = range_rects_in_rows(
        &galley,
        bidi,
        head.min(anchor),
        head.max(anchor),
        visible_rows,
    );
    ui.painter().set(
        background,
        egui::Shape::Vec(
            rects
                .into_iter()
                .map(|r| {
                    egui::Shape::rect_filled(r.translate(origin.to_vec2()), 0.0, look.selection)
                })
                .collect(),
        ),
    );
    if look.blink {
        // Half a second on, half off, like egui's own caret.
        let time = ctx.input(|i| i.time);
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(0.5 - time % 0.5));
        if time % 1.0 >= 0.5 {
            return;
        }
    }
    let caret = cursor_rect(&galley, bidi, range.primary).translate(origin.to_vec2());
    ui.painter()
        .vline(caret.left(), caret.y_range(), look.caret);
    let cursor = galley.layout_from_cursor(range.primary);
    if let Some(x) = split_caret_x(
        &galley.rows[cursor.row],
        bidi.row(cursor.row),
        cursor.column.0,
    ) {
        let x = origin.x + x;
        let half = egui::Rangef::new(caret.center().y, caret.bottom());
        ui.painter().vline(
            x,
            half,
            egui::Stroke::new(look.caret.width * 0.6, look.caret.color),
        );
    }
}

/// A single-line text field that draws right-to-left text joined and in
/// visual order, with the caret, selection, and clicks to match. `build`
/// configures the field (id, width, hint), as with `TextEdit::singleline`.
pub(super) fn field(
    ui: &mut egui::Ui,
    text: &mut String,
    build: impl FnOnce(egui::TextEdit<'_>) -> egui::TextEdit<'_>,
) -> egui::Response {
    singleline(ui, text, Base::Ltr, build)
}

pub(super) fn prose_field(
    ui: &mut egui::Ui,
    text: &mut String,
    build: impl FnOnce(egui::TextEdit<'_>) -> egui::TextEdit<'_>,
) -> egui::Response {
    singleline(ui, text, Base::Auto, build)
}

fn singleline(
    ui: &mut egui::Ui,
    text: &mut String,
    base: Base,
    build: impl FnOnce(egui::TextEdit<'_>) -> egui::TextEdit<'_>,
) -> egui::Response {
    let key = ui.next_auto_id().with("singleline-bidi");
    let previous = ui.data_mut(|data| {
        data.remove_temp::<Option<(egui::Id, FieldLayout)>>(key)
            .flatten()
    });
    if let Some((id, (galley, dirs))) = previous {
        if galley.text() == text && ui.is_enabled() && ui.memory(|memory| memory.has_focus(id)) {
            move_field_cursor(ui.ctx(), id, &galley, &dirs);
        }
    }
    let rtl = bidi::has_rtl(text) || rtl_input(ui);
    let (response, layout) = edit_field(ui, text, egui::TextStyle::Body, base, rtl, true, |text| {
        build(egui::TextEdit::singleline(text))
    });
    if let Some(layout) = layout {
        ui.data_mut(|data| data.insert_temp(key, Some((response.id, layout))));
    }
    response
}

fn rtl_input(ui: &egui::Ui) -> bool {
    ui.input(|input| {
        input.events.iter().any(|event| match event {
            egui::Event::Text(text)
            | egui::Event::Paste(text)
            | egui::Event::Ime(egui::ImeEvent::Preedit { text, .. })
            | egui::Event::Ime(egui::ImeEvent::Commit(text)) => bidi::has_rtl(text),
            _ => false,
        })
    })
}

pub(super) fn multiline(
    ui: &mut egui::Ui,
    text: &mut String,
    id: egui::Id,
    style: egui::TextStyle,
    build: impl FnOnce(egui::TextEdit<'_>) -> egui::TextEdit<'_>,
) -> egui::Response {
    multiline_with_base(ui, text, id, style, Base::Auto, build)
}

pub(super) fn code_field(
    ui: &mut egui::Ui,
    text: &mut String,
    id: egui::Id,
    build: impl FnOnce(egui::TextEdit<'_>) -> egui::TextEdit<'_>,
) -> egui::Response {
    multiline_with_base(
        ui,
        text,
        id,
        egui::TextStyle::Monospace,
        Base::Ltr,
        |edit| build(edit.code_editor()),
    )
}

fn multiline_with_base(
    ui: &mut egui::Ui,
    text: &mut String,
    id: egui::Id,
    style: egui::TextStyle,
    base: Base,
    build: impl FnOnce(egui::TextEdit<'_>) -> egui::TextEdit<'_>,
) -> egui::Response {
    let key = id.with("bidi-layout");
    let mut field = ui
        .data_mut(|data| data.remove_temp::<MultilineField>(key))
        .unwrap_or_default();
    let response = field.show_with_base(ui, text, id, style, base, build);
    if field.layout.is_some() {
        ui.data_mut(|data| data.insert_temp(key, field));
    }
    response
}

/// A wrapped prose input with logical text and visual movement in RTL rows.
/// The previous layout is needed only for plain Left and Right keys.
#[derive(Clone, Default)]
pub(super) struct MultilineField {
    layout: Option<FieldLayout>,
}

pub(super) type FieldLayout = (Arc<Galley>, BidiRows);

impl MultilineField {
    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        text: &mut String,
        id: egui::Id,
        style: egui::TextStyle,
        build: impl FnOnce(egui::TextEdit<'_>) -> egui::TextEdit<'_>,
    ) -> egui::Response {
        self.show_with_base(ui, text, id, style, Base::Auto, build)
    }

    fn show_with_base(
        &mut self,
        ui: &mut egui::Ui,
        text: &mut String,
        id: egui::Id,
        style: egui::TextStyle,
        base: Base,
        build: impl FnOnce(egui::TextEdit<'_>) -> egui::TextEdit<'_>,
    ) -> egui::Response {
        let focused = ui.is_enabled() && ui.memory(|memory| memory.has_focus(id));
        let rtl = bidi::has_rtl(text) || focused && rtl_input(ui);
        if !rtl {
            self.layout = None;
            return ui.add(build(egui::TextEdit::multiline(text).id(id).font(style)));
        }
        if focused {
            if let Some((galley, bidi)) = self
                .layout
                .as_ref()
                .filter(|(g, _)| g.text() == text.as_str())
            {
                move_field_cursor(ui.ctx(), id, galley, bidi);
            }
        }
        let (response, layout) = edit_field(ui, text, style.clone(), base, rtl, false, |text| {
            build(egui::TextEdit::multiline(text).id(id).font(style))
        });
        self.layout = layout;
        response
    }
}

fn move_field_cursor(ctx: &egui::Context, id: egui::Id, galley: &Galley, bidi: &BidiRows) {
    let step = ctx.input(|input| {
        input.events.iter().find_map(|event| match event {
            egui::Event::Key {
                key: key @ (egui::Key::ArrowLeft | egui::Key::ArrowRight),
                pressed: true,
                modifiers,
                ..
            } if !modifiers.ctrl && !modifiers.alt && !modifiers.command => {
                Some((*key, *modifiers))
            }
            _ => None,
        })
    });
    let Some((key, modifiers)) = step else { return };
    let Some(mut state) = egui::TextEdit::load_state(ctx, id) else {
        return;
    };
    let Some(mut range) = state.cursor.char_range() else {
        return;
    };
    let right = key == egui::Key::ArrowRight;
    let head = range.primary.index.0;
    let next = if !modifiers.shift && !range.is_empty() {
        Some(visual_selection_edge(
            galley,
            bidi,
            range.secondary.index.0,
            head,
            right,
        ))
    } else {
        visual_step(galley, bidi, head, right)
    };
    if let Some(next) = next {
        ctx.input_mut(|input| input.consume_key(modifiers, key));
        range.primary = egui::text::CCursor::new(next);
        range.h_pos = None;
        if !modifiers.shift {
            range.secondary = range.primary;
        }
        state.cursor.set_char_range(Some(range));
        state.store(ctx, id);
    }
}

fn edit_field(
    ui: &mut egui::Ui,
    text: &mut String,
    style: egui::TextStyle,
    base: Base,
    rtl: bool,
    singleline: bool,
    build: impl FnOnce(&mut dyn egui::TextBuffer) -> egui::TextEdit<'_>,
) -> (egui::Response, Option<FieldLayout>) {
    let (output, layout) = show_field(ui, text, build, rtl, |ui, text, wrap_width| {
        let font = style.resolve(ui.style());
        let color = ui
            .visuals()
            .override_text_color
            .unwrap_or_else(|| ui.visuals().widgets.inactive.text_color());
        let content = text.as_str().to_owned();
        let mut job = if singleline {
            egui::text::LayoutJob::simple_singleline(content, font, color)
        } else {
            egui::text::LayoutJob::simple(content, font, color, wrap_width)
        };
        if base == Base::Auto {
            job.keep_trailing_whitespace = true;
        }
        ui.fonts_mut(|fonts| {
            let galley = fonts.layout_job(job);
            apply(fonts, galley, base)
        })
    });
    (output.response.response, layout)
}

/// Use an existing editor's syntax layouter without giving up bidi caret placement.
pub(super) fn multiline_with_layout(
    ui: &mut egui::Ui,
    text: &mut dyn egui::TextBuffer,
    id: egui::Id,
    base: Base,
    previous: &mut Option<FieldLayout>,
    mut layouter: impl FnMut(&egui::Ui, &dyn egui::TextBuffer, f32) -> Arc<Galley>,
    build: impl FnOnce(egui::TextEdit<'_>) -> egui::TextEdit<'_>,
) -> egui::text_edit::TextEditOutput {
    let focused = ui.is_enabled() && ui.memory(|memory| memory.has_focus(id));
    if focused {
        if let Some((galley, bidi)) = previous
            .as_ref()
            .filter(|(galley, _)| galley.text() == text.as_str())
        {
            move_field_cursor(ui.ctx(), id, galley, bidi);
        }
    }
    let rtl = bidi::has_rtl(text.as_str()) || focused && rtl_input(ui);
    if !rtl {
        *previous = None;
        return build(egui::TextEdit::multiline(text).id(id))
            .layouter(&mut layouter)
            .show(ui);
    }
    let (output, layout) = show_field(
        ui,
        text,
        |text| build(egui::TextEdit::multiline(text).id(id)),
        rtl,
        |ui, text, width| {
            let galley = layouter(ui, text, width);
            ui.fonts_mut(|fonts| apply(fonts, galley, base))
        },
    );
    *previous = if output.response.has_focus() {
        layout
    } else {
        None
    };
    output
}

fn show_field(
    ui: &mut egui::Ui,
    text: &mut dyn egui::TextBuffer,
    build: impl FnOnce(&mut dyn egui::TextBuffer) -> egui::TextEdit<'_>,
    rtl: bool,
    mut layout: impl FnMut(&egui::Ui, &dyn egui::TextBuffer, f32) -> FieldLayout,
) -> (egui::text_edit::TextEditOutput, Option<FieldLayout>) {
    let latest = std::cell::RefCell::new(BidiRows::default());
    let mut layouter = |ui: &egui::Ui, text: &dyn egui::TextBuffer, width: f32| {
        let (galley, bidi) = layout(ui, text, width);
        *latest.borrow_mut() = bidi;
        galley
    };
    ui.scope(|ui| {
        let look = Look {
            caret: ui.visuals().text_cursor.stroke,
            blink: ui.visuals().text_cursor.blink,
            selection: ui.visuals().selection.bg_fill,
        };
        if rtl {
            ui.visuals_mut().text_cursor.stroke.color = egui::Color32::TRANSPARENT;
        }
        let background = ui.painter().add(egui::Shape::Noop);
        let mut output = build(text)
            .paint_selection(!rtl)
            .layouter(&mut layouter)
            .show(ui);
        let bidi = latest.take();
        if rtl && !output.galley.rows.is_empty() {
            let rows = 0..output.galley.rows.len();
            interact(ui, &mut output, &bidi, background, rows, look);
            output.state.clone().store(ui.ctx(), output.response.id);
            #[cfg(target_os = "macos")]
            accessibility(ui.ctx(), output.response.id, &output.galley, &bidi);
        }
        let layout = bidi.any().then(|| (Arc::clone(&output.galley), bidi));
        (output, layout)
    })
    .inner
}

#[cfg(test)]
mod tests {
    use super::*;
    use hedit::syntax::{self, Language};

    #[test]
    fn singleline_arrows_follow_visual_order_after_an_arabic_paste() {
        let ctx = egui::Context::default();
        super::super::settings_store::set_editor_font(&ctx, None);
        let id = egui::Id::unique("arabic-singleline");
        let mut text = String::new();
        let mut frame = |events| {
            super::super::tests::run_pass(
                &ctx,
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ctx| {
                    ctx.root_ui(|ui| {
                        prose_field(ui, &mut text, |edit| edit.id(id));
                    });
                },
            )
        };
        ctx.memory_mut(|memory| memory.request_focus(id));
        frame(vec![]);
        let arabic = "\u{0628}\u{062a}\u{0645}";
        frame(vec![egui::Event::Paste(arabic.into())]);
        frame(vec![super::super::tests::key(
            egui::Key::ArrowRight,
            egui::Modifiers::NONE,
        )]);
        let state = egui::TextEdit::load_state(&ctx, id).unwrap();
        assert_eq!(state.cursor.char_range().unwrap().primary.index.0, 2);
        assert_eq!(text, arabic);
    }

    #[test]
    fn wrapped_multiline_input_keeps_arabic_edits_in_logical_order() {
        let ctx = egui::Context::default();
        super::super::settings_store::initialize_fallback_fonts();
        super::super::settings_store::set_editor_font(&ctx, None);
        let id = egui::Id::unique("wrapped-arabic-input");
        let mut field = MultilineField::default();
        let mut text = String::new();
        let frame = |field: &mut MultilineField, text: &mut String, events| {
            let input = egui::RawInput {
                focused: true,
                events,
                ..Default::default()
            };
            let _ = crate::app::tests::run_pass(&ctx, input, |ctx| {
                egui::CentralPanel::default().show_in_context(ctx, |ui| {
                    ui.memory_mut(|memory| memory.request_focus(id));
                    field.show(ui, text, id, egui::TextStyle::Monospace, |edit| {
                        edit.desired_width(80.0)
                    });
                });
            });
        };
        frame(&mut field, &mut text, vec![]);
        let arabic = "\u{0645}\u{0631}\u{062d}\u{0628}\u{0627}";
        let message = format!("{arabic} with a long English phrase\n\nBody with {arabic}");
        frame(
            &mut field,
            &mut text,
            vec![egui::Event::Paste(message.clone())],
        );
        let (galley, bidi) = field.layout.as_ref().expect("Arabic is laid out visually");
        assert_eq!(text, message);
        assert_eq!(galley.text(), message);
        assert!(galley.rows.len() > message.lines().count());
        assert!(bidi.row(0).unwrap().base_rtl);
        assert!(caret_rect(galley, bidi, 0).left() > caret_rect(galley, bidi, 1).left());

        let mut state = egui::TextEdit::load_state(&ctx, id).unwrap();
        state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::default()));
        state.store(&ctx, id);
        frame(
            &mut field,
            &mut text,
            vec![crate::app::tests::key(
                egui::Key::ArrowLeft,
                egui::Modifiers::NONE,
            )],
        );
        let cursor = egui::TextEdit::load_state(&ctx, id)
            .unwrap()
            .cursor
            .char_range()
            .unwrap()
            .primary;
        assert!(cursor.index.0 > 0 && cursor.index.0 < arabic.chars().count());
        let mut expected = message;
        let byte = expected.char_indices().nth(cursor.index.0).unwrap().0;
        expected.insert(byte, 'X');
        frame(&mut field, &mut text, vec![egui::Event::Text("X".into())]);
        assert_eq!(text, expected);
    }

    /// Lay out `text` in the editor's monospace font with system fallbacks.
    fn laid_out(text: &str) -> (egui::Context, Arc<Galley>, BidiRows) {
        let ctx = egui::Context::default();
        super::super::settings_store::initialize_fallback_fonts();
        super::super::settings_store::set_editor_font(&ctx, None);
        let mut out = None;
        // The first frame installs the fonts; the second lays out with them.
        for _ in 0..2 {
            let _ = crate::app::tests::run_pass(&ctx, egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show_in_context(ctx, |ui| {
                    let theme = hedit::theme::builtins()[0].clone();
                    let job = syntax::highlight_language(
                        text,
                        18.0,
                        f32::INFINITY,
                        Language::PlainText,
                        &theme,
                    );
                    out = Some(ui.fonts_mut(|fonts| {
                        let galley = fonts.layout_job(job);
                        apply(fonts, galley, Base::Auto)
                    }));
                });
            });
        }
        let (galley, bidi) = out.unwrap();
        (ctx, galley, bidi)
    }

    #[test]
    fn plain_text_is_left_alone() {
        let (_, galley, bidi) = laid_out("fn main() {}\nlet x = 1;");
        assert!(!bidi.any());
        let caret = caret_rect(&galley, &bidi, 3);
        assert_eq!(caret.left(), galley.rows[0].x_offset(CharIndex(3)));
    }

    #[test]
    fn arabic_tashkeel_stays_attached_without_duplicating_letters() {
        // Alef does not expand during shaping, while beh expands into a dot and a body.
        // Exercise both with single marks, stacked marks, and Latin text around the run.
        let text = "left \u{0627}\u{064e} \u{0628}\u{0651}\u{064e} \u{0645}\u{064f} right";
        let unmarked = "left \u{0627} \u{0628} \u{0645} right";
        let (_, galley, bidi) = laid_out(text);
        let (_, unmarked_galley, _) = laid_out(unmarked);
        let row = &galley.rows[0];
        let dirs = bidi.row(0);
        assert_eq!(galley.text(), text);
        assert!(row.glyphs.iter().map(|glyph| glyph.chr).eq(text.chars()));
        assert!((row.size.x - unmarked_galley.rows[0].size.x).abs() < 0.01);

        for (base, mark) in [(5, 6), (8, 9), (8, 10), (12, 13)] {
            let letter = &row.glyphs[base];
            let tashkeel = &row.glyphs[mark];
            assert!(letter.advance_width > 0.0);
            assert_eq!(tashkeel.advance_width, 0.0);
            assert_ne!(tashkeel.uv_rect, letter.uv_rect);
            assert!(!tashkeel.uv_rect.is_nothing());
            assert_eq!(tashkeel.pos.x, letter.pos.x);
            assert_eq!(caret_x(row, dirs, mark), caret_x(row, dirs, mark + 1));
        }
        assert!(row.glyphs[10].uv_rect.offset.y < row.glyphs[9].uv_rect.offset.y);
    }

    #[test]
    fn arabic_runs_read_right_to_left_with_carets_on_the_glyph_edges() {
        let (_, galley, bidi) = laid_out("ab سلام cd");
        assert!(bidi.any());
        let row = &galley.rows[0];
        let dirs = bidi.row(0).unwrap();
        assert!(!dirs.base_rtl);
        // س (index 3) is drawn to the right of م (index 6).
        assert!(row.glyphs[3].pos.x > row.glyphs[6].pos.x);
        // The Arabic word stays between "ab " and " cd".
        assert!(row.glyphs[6].pos.x >= row.glyphs[2].pos.x);
        assert!(
            row.glyphs[7].pos.x >= row.glyphs[3].pos.x,
            "{:?}",
            row.glyphs
                .iter()
                .map(|g| (g.chr, g.pos.x, g.advance_width))
                .collect::<Vec<_>>()
        );
        // The caret after س sits on its left edge; before it, on its right edge.
        assert_eq!(caret_x(row, Some(dirs), 4), row.glyphs[3].pos.x);
        let after_space = caret_x(row, Some(dirs), 3);
        assert_eq!(
            after_space,
            row.glyphs[2].pos.x + row.glyphs[2].advance_width
        );
        // Clicking just left of س's right edge puts the caret before it.
        let hit_x = row.glyphs[3].pos.x + row.glyphs[3].advance_width - 1.0;
        assert_eq!(
            hit(&galley, &bidi, egui::vec2(hit_x, row.rect().center().y)),
            Some(3)
        );
        // Right from after س (its left edge) goes to before it (its right edge).
        let next = visual_step(&galley, &bidi, 4, true).unwrap();
        assert_eq!(next, 3);
        // A selection of the whole word is one span.
        assert_eq!(range_rects(&galley, &bidi, 3, 7).len(), 1);
        // Selecting "b س" crosses a direction change: two spans.
        assert_eq!(range_rects(&galley, &bidi, 1, 4).len(), 2);
    }

    /// Paint the galley's glyph quads from the font atlas into a PNG, to see
    /// exactly what egui will draw.
    #[test]
    #[ignore = "writes an RTL rendering to HEDIT_PREVIEW_DIR"]
    fn export_rtl_rendering() {
        let output = std::path::PathBuf::from(
            std::env::var_os("HEDIT_PREVIEW_DIR").expect("set HEDIT_PREVIEW_DIR"),
        );
        let text = "مرحبا بالعالم\nسلام عليكم ورحمة الله\nEnglish then عربي (مع أقواس) and 123 numbers\nعدد 42 hello world.\nلا إله، فارسی: پگچژ\nשלום עולם\n你好世界 こんにちは\nplain line";
        let (ctx, galley, _) = laid_out(text);
        let atlas = ctx.fonts(|f| f.image());
        let (width, height) = (900usize, (galley.rect.height() as usize) + 20);
        let mut canvas = vec![255u8; width * height * 3];
        for row in &galley.rows {
            let mesh = &row.visuals.mesh;
            for quad in mesh.vertices[row.visuals.glyph_vertex_range.clone()].chunks(4) {
                let (lt, rb) = (quad[0], quad[3]);
                let (w, h) = ((rb.pos.x - lt.pos.x) as i64, (rb.pos.y - lt.pos.y) as i64);
                for dy in 0..h.max(0) {
                    for dx in 0..w.max(0) {
                        let u = lt.uv.x as usize + dx as usize;
                        let v = lt.uv.y as usize + dy as usize;
                        let coverage = atlas.pixels()[v * atlas.resolution()[0] + u];
                        let (x, y) = (lt.pos.x as i64 + dx + 10, lt.pos.y as i64 + dy + 10);
                        if x < 0 || y < 0 || x as usize >= width || y as usize >= height {
                            continue;
                        }
                        let p = (y as usize * width + x as usize) * 3;
                        for c in 0..3 {
                            let value =
                                canvas[p + c] as f32 * (1.0 - f32::from(coverage.a()) / 255.0);
                            canvas[p + c] = value as u8;
                        }
                    }
                }
            }
        }
        let mut ppm = format!("P6 {width} {height} 255\n").into_bytes();
        ppm.extend(canvas);
        std::fs::write(output.join("rtl.ppm"), ppm).unwrap();
    }
}
