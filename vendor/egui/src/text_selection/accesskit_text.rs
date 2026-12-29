use core::ops::Range;
use emath::TSTransform;
use epaint::text::{CharIndex, PlacedRow};

use crate::{Context, Galley, Id};

use super::{CCursorRange, text_cursor_state::is_word_char};

/// AccessKit's `word_starts` uses `u8` indices, so text runs cannot exceed this length.
pub(crate) const MAX_CHARS_PER_TEXT_RUN: usize = 255;

/// AccessKit text runs have a single direction and are indexed in logical order.
pub fn text_run_ranges(row: &PlacedRow) -> impl Iterator<Item = (Range<usize>, bool)> + '_ {
    let total_chars = row.char_count_including_newline().0;
    let mut start = 0;
    let mut done = false;
    core::iter::from_fn(move || {
        if done {
            return None;
        }
        let mut end = (start + MAX_CHARS_PER_TEXT_RUN).min(total_chars);
        let rtl = if let Some(bidi) = row.bidi() {
            // The implicit newline adopts its paragraph direction.
            let direction = |index| bidi.rtl.get(index).copied().unwrap_or(bidi.base_rtl);
            let rtl = direction(start);
            end = (start + 1..end)
                .find(|&index| direction(index) != rtl)
                .unwrap_or(end);
            rtl
        } else {
            false
        };
        let range = start..end;
        start = end;
        done = end == total_chars;
        Some((range, rtl))
    })
}

/// Convert a (row, column) layout cursor position to a text run node ID and character index,
/// accounting for rows that are split into multiple text runs.
pub fn text_run_position(
    parent_id: Id,
    galley: &Galley,
    row: usize,
    column: CharIndex,
) -> accesskit::TextPosition {
    let column = column.0;
    if let Some(row_data) = galley.rows.get(row).filter(|row| row.bidi().is_some())
        && let Some((chunk, (range, _))) = text_run_ranges(row_data)
            .enumerate()
            .find(|(_, (range, _))| column <= range.end)
    {
        return accesskit::TextPosition {
            node: parent_id.with(row).with(chunk).accesskit_id(),
            character_index: column - range.start,
        };
    }

    // When column lands exactly on a chunk boundary (e.g., 255), it refers to
    // the end of the previous chunk, not the start of a new one.
    let chunk_index = if column > 0 && column.is_multiple_of(MAX_CHARS_PER_TEXT_RUN) {
        column / MAX_CHARS_PER_TEXT_RUN - 1
    } else {
        column / MAX_CHARS_PER_TEXT_RUN
    };
    let character_index = column - chunk_index * MAX_CHARS_PER_TEXT_RUN;
    accesskit::TextPosition {
        node: parent_id.with(row).with(chunk_index).accesskit_id(),
        character_index,
    }
}

/// Update accesskit with the current text state.
///
/// This adds the [`accesskit::Role::TextRun`] children of the widget, and the
/// current text selection. It never touches the role of the widget itself: that
/// is set from the [`crate::WidgetInfo`] the widget reports, so a link stays a
/// link and a button stays a button.
pub fn update_accesskit_for_text_widget(
    ctx: &Context,
    widget_id: Id,
    cursor_range: Option<CCursorRange>,
    global_from_galley: TSTransform,
    galley: &Galley,
) {
    let parent_id = ctx.accesskit_node_builder(widget_id, |builder| {
        let parent_id = widget_id;

        if let Some(cursor_range) = &cursor_range {
            let anchor = galley.layout_from_cursor(cursor_range.secondary);
            let focus = galley.layout_from_cursor(cursor_range.primary);
            builder.set_text_selection(accesskit::TextSelection {
                anchor: text_run_position(parent_id, galley, anchor.row, anchor.column),
                focus: text_run_position(parent_id, galley, focus.row, focus.column),
            });
        }

        parent_id
    });

    let Some(parent_id) = parent_id else {
        return;
    };

    let mut runs = Vec::with_capacity(galley.rows.len());
    let mut prev_row_ended_with_newline = true;

    for (row_index, row) in galley.rows.iter().enumerate() {
        let total_chars = row.char_count_including_newline().0;
        let row_id = parent_id.with(row_index);
        let row_rect = row.rect_without_leading_space();
        let bidi = row.bidi();
        // A paragraph start is implicit. Mark a soft-wrapped continuation,
        // but carry word state across chunks within the same visual row.
        let mut was_at_word_end = !prev_row_ended_with_newline;

        for (chunk_idx, (Range { start, end }, rtl)) in text_run_ranges(row).enumerate() {
            let len = end - start;
            let mut value = String::with_capacity(len);
            let mut lengths = Vec::with_capacity(len);
            let mut positions = Vec::with_capacity(len);
            let mut widths = Vec::with_capacity(len);
            let mut word_starts = Vec::new();

            // Build each run directly. Filtering all word starts on the row
            // once per run would be quadratic on long lines of short words.
            for glyph in &row.glyphs[start..end.min(row.glyphs.len())] {
                let word_char = is_word_char(glyph.chr);
                if word_char && was_at_word_end {
                    word_starts.push(lengths.len() as u8);
                }
                // Zero-width marks and joining controls do not split words.
                if bidi.is_none() || word_char || glyph.advance_width > 0.0 {
                    was_at_word_end = !word_char;
                }
                value.push(glyph.chr);
                lengths.push(glyph.chr.len_utf8() as u8);
                positions.push(if bidi.is_some() {
                    glyph.pos.x
                } else {
                    glyph.pos.x - row.pos.x
                });
                widths.push(glyph.advance_width);
            }
            if end > row.glyphs.len() {
                value.push('\n');
                lengths.push(1);
                positions.push(if rtl { 0.0 } else { row.size.x });
                widths.push(0.0);
            }

            let mut builder = accesskit::Node::new(accesskit::Role::TextRun);
            builder.set_text_direction(if rtl {
                accesskit::TextDirection::RightToLeft
            } else {
                accesskit::TextDirection::LeftToRight
            });
            if chunk_idx > 0 {
                builder.set_previous_on_line(row_id.with(chunk_idx - 1).accesskit_id());
            }
            if end < total_chars {
                builder.set_next_on_line(row_id.with(chunk_idx + 1).accesskit_id());
            }

            let mut rect = row_rect;
            if bidi.is_some() {
                let min = positions.iter().copied().reduce(f32::min).unwrap_or(0.0);
                let max = positions
                    .iter()
                    .zip(&widths)
                    .map(|(pos, width)| pos + width)
                    .reduce(f32::max)
                    .unwrap_or(min);
                rect.min.x = row.pos.x + min;
                rect.max.x = row.pos.x + max;
                for (pos, width) in positions.iter_mut().zip(&widths) {
                    *pos = if rtl {
                        max - (*pos + *width)
                    } else {
                        *pos - min
                    };
                }
            } else if start > 0 || end < total_chars {
                rect.min.x = row.pos.x + positions[0];
                rect.max.x = row.pos.x + positions[len - 1] + widths[len - 1];
            }
            let rect = global_from_galley * rect;
            builder.set_bounds(accesskit::Rect {
                x0: rect.min.x.into(),
                y0: rect.min.y.into(),
                x1: rect.max.x.into(),
                y1: rect.max.y.into(),
            });
            let origin = positions.first().copied().unwrap_or_default();
            if bidi.is_none() && origin != 0.0 {
                for pos in &mut positions {
                    *pos -= origin;
                }
            }
            builder.set_value(value);
            builder.set_character_lengths(lengths);
            builder.set_character_positions(positions);
            builder.set_character_widths(widths);
            builder.set_word_starts(word_starts);
            runs.push((row_id.with(chunk_idx), builder));
        }

        prev_row_ended_with_newline = row.ends_with_newline;
    }

    ctx.pass_state_mut(|pass| {
        let Some(state) = &mut pass.accesskit_state else {
            return;
        };
        let Some(parent) = state.nodes.get_mut(&parent_id) else {
            return;
        };
        state.run_index.reserve(runs.len());
        state.text_runs.reserve(runs.len());
        for (id, node) in runs {
            let index = state.text_runs.len();
            let slot = *state.run_index.entry(id).or_insert(index);
            if slot == index {
                parent.push_child(id.accesskit_id());
                state.text_runs.push((id.accesskit_id(), node));
            } else {
                state.text_runs[slot].1 = node;
            }
        }
    });
}
