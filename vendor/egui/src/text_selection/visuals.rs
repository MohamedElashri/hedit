use alloc::sync::Arc;

use emath::Pos2;
use epaint::{
    Stroke,
    text::{
        CharIndex,
        cursor::{CCursor, LayoutCursor},
    },
};

use crate::{
    Galley, Painter, Rect, Ui, Visuals, pos2, text_selection::text_cursor_state::cursor_rect, vec2,
};

use super::CCursorRange;

#[derive(Clone, Copy, Debug)]
pub struct RowVertexIndices {
    pub row: usize,
    pub vertex_indices: [u32; 6],
}

/// Adds text selection rectangles to the galley.
pub fn paint_text_selection(
    galley: &mut Arc<Galley>,
    visuals: &Visuals,
    cursor_range: &CCursorRange,
    mut new_vertex_indices: Option<&mut Vec<RowVertexIndices>>,
) {
    if cursor_range.is_empty() {
        return;
    }

    // We need to modify the galley (add text selection painting to it),
    // and so we need to clone it if it is shared:
    let galley: &mut Galley = Arc::make_mut(galley);

    let background_color = visuals.selection.bg_fill;
    let text_color = visuals.selection.stroke.color;

    let [min, max] = cursor_range.sorted_cursors();
    let min = galley.layout_from_cursor(min);
    let max = galley.layout_from_cursor(max);

    for ri in min.row..=max.row {
        let placed_row = &mut galley.rows[ri];
        let row = Arc::make_mut(&mut placed_row.row);
        row.materialize_mesh(galley.pixels_per_point);

        let start = if ri == min.row { min.column.0 } else { 0 };
        let end = if ri == max.row {
            max.column.0
        } else {
            row.glyphs.len()
        };
        // The implicit newline belongs to the paragraph's base direction.
        let newline_size = if ri != max.row && placed_row.ends_with_newline {
            row.height() * 0.5
        } else {
            0.0
        };
        let bidi_spans = row.bidi().map(|bidi| {
            let mut spans = row.visual_spans(start, end);
            if newline_size > 0.0 {
                spans.push(if bidi.base_rtl {
                    -newline_size..0.0
                } else {
                    row.size.x..row.size.x + newline_size
                });
            }
            spans
        });
        let plain_span = bidi_spans.is_none().then(|| {
            let left = if ri == min.row {
                row.x_offset(min.column)
            } else {
                0.0
            };
            let right = if ri == max.row {
                row.x_offset(max.column)
            } else {
                row.size.x + newline_size
            };
            left..right
        });
        row.visuals.mesh_cache.invalidate();
        let mesh = &mut row.visuals.mesh;
        if !row.glyphs.is_empty() {
            // Glyph vertices remain in logical order even in bidirectional rows.
            let vertex = |column: usize| {
                row.glyphs
                    .get(column)
                    .map_or(row.visuals.glyph_vertex_range.end, |g| {
                        g.first_vertex as usize
                    })
            };
            for vi in vertex(start)..vertex(end) {
                mesh.vertices[vi].color = text_color;
            }
        }

        // Selection rectangles go above rich text backgrounds and behind glyphs.
        let num_indices_before = mesh.indices.len();
        for span in plain_span
            .into_iter()
            .chain(bidi_spans.into_iter().flatten())
        {
            let rect = Rect::from_min_max(pos2(span.start, 0.0), pos2(span.end, row.size.y));
            mesh.add_colored_rect(rect, background_color);
        }
        let num_selection_indices = mesh.indices.len() - num_indices_before;
        if let Some(new_vertex_indices) = &mut new_vertex_indices {
            new_vertex_indices.extend(mesh.indices[num_indices_before..].chunks_exact(6).map(
                |triangles| RowVertexIndices {
                    row: ri,
                    vertex_indices: triangles.try_into().unwrap(),
                },
            ));
        }
        mesh.indices[row.visuals.glyph_index_start..].rotate_right(num_selection_indices);
        row.visuals.mesh_bounds = mesh.calc_bounds();
    }
}

#[expect(clippy::too_many_arguments)]
pub(crate) fn paint_ime_preedit_text_visuals(
    pos: Pos2,
    ui: &Ui,
    painter: &Painter,
    galley: &Arc<Galley>,
    row_height: f32,
    preedit_range: core::ops::Range<CCursor>,
    mut relative_active_range: Option<core::ops::Range<CCursor>>,
    time_since_last_interaction: f64,
) {
    /// Instead of implementing [`PartialOrd`] and [`Ord`] for [`CCursor`] to
    /// make [`std::ops::Range::is_empty`] available, we use this helper
    /// function instead.
    ///
    /// These traits are intentionally not implemented because
    /// [`CCursor::prefer_next_row`] makes it difficult to define a clear
    /// ordering between two [`CCursor`]s.
    fn is_cursor_range_empty(range: &core::ops::Range<CCursor>) -> bool {
        range.start.index == range.end.index
    }

    if is_cursor_range_empty(&preedit_range) {
        return;
    }

    if let Some(relative_active_range) = &mut relative_active_range
        && relative_active_range.end.index > preedit_range.end.index - preedit_range.start.index
    {
        relative_active_range.end.index = preedit_range.end.index - preedit_range.start.index;
    }

    let visuals = ui.visuals();
    let active_underline_stroke = visuals.ime_composition.active_underline_stroke;
    let inactive_underline_stroke = visuals.ime_composition.inactive_underline_stroke;

    if let Some(relative_active_range) = &relative_active_range
        && !is_cursor_range_empty(relative_active_range)
    {
        if relative_active_range.start.index > CharIndex::ZERO {
            paint_underlines(
                pos,
                painter,
                galley,
                galley.layout_from_cursor(preedit_range.start),
                galley.layout_from_cursor(preedit_range.start + relative_active_range.start.index),
                inactive_underline_stroke,
            );
        }

        paint_underlines(
            pos,
            painter,
            galley,
            galley.layout_from_cursor(preedit_range.start + relative_active_range.start.index),
            galley.layout_from_cursor(preedit_range.start + relative_active_range.end.index),
            active_underline_stroke,
        );

        if !is_cursor_range_empty(
            &(relative_active_range.end..(preedit_range.end - preedit_range.start.index)),
        ) {
            paint_underlines(
                pos,
                painter,
                galley,
                galley.layout_from_cursor(preedit_range.start + relative_active_range.end.index),
                galley.layout_from_cursor(preedit_range.end),
                inactive_underline_stroke,
            );
        }
    } else {
        paint_underlines(
            pos,
            painter,
            galley,
            galley.layout_from_cursor(preedit_range.start),
            galley.layout_from_cursor(preedit_range.end),
            inactive_underline_stroke,
        );
    }

    if let Some(relative_active_range) = relative_active_range
        && is_cursor_range_empty(&relative_active_range)
    {
        let active_cursor = preedit_range.start + relative_active_range.start.index;
        let cursor_rect = cursor_rect(galley, &active_cursor, row_height);

        paint_text_cursor(
            ui,
            painter,
            cursor_rect.translate(pos.to_vec2()),
            time_since_last_interaction,
        );
    }
}

fn paint_underlines(
    pos: Pos2,
    painter: &Painter,
    galley: &Arc<Galley>,
    min: LayoutCursor,
    max: LayoutCursor,
    stroke: Stroke,
) {
    for ri in min.row..=max.row {
        let placed_row = &galley.rows[ri];
        let row = &placed_row.row;
        let offset_y = placed_row.pos.y + row.size.y;

        if row.bidi().is_some() {
            let start = if ri == min.row { min.column.0 } else { 0 };
            let end = if ri == max.row {
                max.column.0
            } else {
                row.glyphs.len()
            };
            let origin = pos + vec2(placed_row.pos.x, offset_y);
            for span in row.visual_spans(start, end) {
                painter.line_segment(
                    [origin + vec2(span.start, 0.0), origin + vec2(span.end, 0.0)],
                    stroke,
                );
            }
            continue;
        }

        let left = if ri == min.row {
            row.x_offset(min.column)
        } else {
            0.0
        };
        let right = if ri == max.row {
            row.x_offset(max.column)
        } else {
            row.size.x
        };

        painter.line_segment(
            [pos + vec2(left, offset_y), pos + vec2(right, offset_y)],
            stroke,
        );
    }
}

/// Paint one end of the selection, e.g. the primary cursor.
///
/// This will never blink.
pub fn paint_cursor_end(painter: &Painter, visuals: &Visuals, cursor_rect: Rect) {
    let stroke = visuals.text_cursor.stroke;

    let top = cursor_rect.center_top();
    let bottom = cursor_rect.center_bottom();

    painter.line_segment([top, bottom], stroke);

    if false {
        // Roof/floor:
        let extrusion = 3.0;
        let width = 1.0;
        painter.line_segment(
            [top - vec2(extrusion, 0.0), top + vec2(extrusion, 0.0)],
            (width, stroke.color),
        );
        painter.line_segment(
            [bottom - vec2(extrusion, 0.0), bottom + vec2(extrusion, 0.0)],
            (width, stroke.color),
        );
    }
}

/// Paint one end of the selection, e.g. the primary cursor, with blinking (if enabled).
pub fn paint_text_cursor(
    ui: &Ui,
    painter: &Painter,
    primary_cursor_rect: Rect,
    time_since_last_interaction: f64,
) {
    if ui.visuals().text_cursor.blink {
        let on_duration = ui.visuals().text_cursor.on_duration;
        let off_duration = ui.visuals().text_cursor.off_duration;
        let total_duration = on_duration + off_duration;

        let time_in_cycle = (time_since_last_interaction % (total_duration as f64)) as f32;

        let wake_in = if time_in_cycle < on_duration {
            // Cursor is visible
            paint_cursor_end(painter, ui.visuals(), primary_cursor_rect);
            on_duration - time_in_cycle
        } else {
            // Cursor is not visible
            total_duration - time_in_cycle
        };

        ui.request_repaint_after_secs(wake_in);
    } else {
        paint_cursor_end(painter, ui.visuals(), primary_cursor_rect);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Context, FontData, FontDefinitions, FontFamily, FontId, Key, Modifiers};

    fn arabic_galley(text: &str) -> Arc<Galley> {
        let context = Context::default();
        let mut fonts = FontDefinitions::default();
        fonts.font_data.insert(
            "Noto Sans Arabic".into(),
            Arc::new(FontData::from_static(include_bytes!(
                "../../../../assets/fonts/NotoSansArabic.ttf"
            ))),
        );
        fonts
            .families
            .entry(FontFamily::Proportional)
            .or_default()
            .push("Noto Sans Arabic".into());
        context.set_fonts(fonts);
        let mut galley = None;
        let output = context.run_pass(Default::default(), |ctx| {
            galley = Some(ctx.fonts_mut(|fonts| {
                fonts.layout_no_wrap(
                    text.into(),
                    FontId::proportional(16.0),
                    crate::Color32::WHITE,
                )
            }));
        });
        output.drop_without_applying_deltas();
        galley.unwrap()
    }

    #[test]
    fn mixed_selection_paints_disjoint_rectangles_and_keeps_logical_copy_order() {
        let text = "ab \u{0633}\u{064e}\u{0645} cd";
        let mut galley = arabic_galley(text);
        let selection = CCursorRange::two(CCursor::new(1), CCursor::new(5));
        assert_eq!(selection.slice_str(galley.text()), "b \u{0633}\u{064e}");

        let mut painted = Vec::new();
        paint_text_selection(
            &mut galley,
            &Visuals::dark(),
            &selection,
            Some(&mut painted),
        );
        assert_eq!(painted.len(), 2);
        let row = &galley.rows[0];
        let bounds: Vec<_> = painted
            .iter()
            .map(|entry| {
                entry
                    .vertex_indices
                    .iter()
                    .fold(Rect::NOTHING, |mut rect, &index| {
                        rect.extend_with(row.visuals.mesh.vertices[index as usize].pos);
                        rect
                    })
            })
            .collect();
        assert!(bounds[0].right() < bounds[1].left());
        let unselected = row.glyphs[5].logical_rect().center();
        assert!(!bounds.iter().any(|rect| rect.contains(unselected)));
        assert_eq!(
            super::super::accesskit_text::text_run_ranges(row).collect::<Vec<_>>(),
            [(0..3, false), (3..6, true), (6..9, false)]
        );
    }

    #[test]
    fn plain_arrows_follow_visual_order_in_native_arabic_rows() {
        let galley = arabic_galley("\u{0633}\u{064e}\u{0645}");
        let end = galley.end();
        let os = crate::os::OperatingSystem::Nix;
        let mut caret = CCursorRange::one(end);
        assert!(caret.on_key_press(os, &galley, &Modifiers::NONE, Key::ArrowRight));
        assert!(caret.primary.index < end.index);
        assert!(galley.pos_from_cursor(caret.primary).min.x > galley.pos_from_cursor(end).min.x);

        let mut selection = CCursorRange::select_all(&galley);
        assert!(selection.on_key_press(os, &galley, &Modifiers::NONE, Key::ArrowRight));
        assert_eq!(selection.single(), Some(galley.begin()));
    }
}
