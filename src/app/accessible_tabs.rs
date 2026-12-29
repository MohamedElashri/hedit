//! TextEdit sees expanded tabs. Present one character per tab to AccessKit,
//! preserving the display run IDs used by the layout and selection code.
use eframe::egui::{self, accesskit, epaint::text::CharIndex, Context, Galley, Id};
use egui::text_selection::accesskit_text::{text_run_position, text_run_ranges};
use hedit::advanced::Projection;

const CHUNK: usize = u8::MAX as usize;

#[derive(Clone, Copy, PartialEq)]
enum Cell {
    Text,
    Tab { end: usize, advance: f32 },
    Padding,
}

fn visit(
    id: Id,
    projection: &Projection,
    galley: &Galley,
    mut run: impl FnMut(Id, usize, usize, &[Cell]),
) {
    let mut tabs = projection.displayed_tabs(galley.text()).peekable();
    let mut start = 0;
    for (row_index, row) in galley.rows.iter().enumerate() {
        for (index, (range, _)) in text_run_ranges(row).enumerate() {
            let offset = range.start;
            let end = start + range.len();
            let Some(tab) = tabs.peek() else { return };
            if tab.start < end {
                let mut cells = [Cell::Text; CHUNK];
                while let Some(tab) = tabs.peek().filter(|t| t.start < end) {
                    let first = tab.start.saturating_sub(start);
                    cells[first..tab.end.min(end) - start].fill(Cell::Padding);
                    if tab.start >= start {
                        // A single tab may straddle two AccessKit chunks.
                        // Attribute the whole advance and right edge to its
                        // first cell, including cells in the next chunk.
                        let end = tab.end - start;
                        let advance = row.glyphs
                            [offset + first..(offset + end).min(row.glyphs.len())]
                            .iter()
                            .map(|g| g.advance_width)
                            .sum();
                        cells[first] = Cell::Tab { end, advance };
                    }
                    if tab.end > end {
                        break;
                    }
                    tabs.next();
                }
                run(
                    id.with(row_index).with(index),
                    row_index,
                    offset,
                    &cells[..range.len()],
                );
            }
            start = end;
        }
    }
}

pub(super) fn publish(ctx: &Context, id: Id, projection: &Projection, galley: &Galley) {
    if !ctx.has_accesskit_node(id) || projection.is_identity() {
        return;
    }
    let mut selection = ctx
        .accesskit_node_builder(id, |n| n.text_selection().copied())
        .flatten();
    visit(id, projection, galley, |run, _, _, cells| {
        let logical = |index: usize| {
            cells[..index.min(cells.len())]
                .iter()
                .filter(|c| **c != Cell::Padding)
                .count()
        };
        if let Some(s) = &mut selection {
            for pos in [&mut s.anchor, &mut s.focus] {
                if pos.node == run.accesskit_id() {
                    pos.character_index = logical(pos.character_index);
                }
            }
        }
        ctx.accesskit_node_builder(run, |node| {
            let Some(value) = node.value() else { return };
            let mut text = String::with_capacity(value.len());
            let mut positions = Vec::new();
            let mut widths = Vec::<f32>::new();
            let mut lengths = Vec::new();
            let (Some(xs), Some(advances)) = (node.character_positions(), node.character_widths())
            else {
                return;
            };
            for (i, (ch, cell)) in value.chars().zip(cells).enumerate() {
                let (ch, width) = match *cell {
                    Cell::Text => (ch, advances[i]),
                    Cell::Tab { advance, .. } => ('\t', advance),
                    Cell::Padding => continue,
                };
                text.push(ch);
                lengths.push(ch.len_utf8() as u8);
                positions.push(xs[i]);
                widths.push(width);
            }
            let words = node
                .word_starts()
                .iter()
                .map(|&i| logical(i as usize) as u8)
                .collect::<Vec<_>>();
            node.set_value(text);
            node.set_character_lengths(lengths);
            node.set_character_widths(widths);
            node.set_character_positions(positions);
            node.set_word_starts(words);
        });
    });
    if let Some(s) = selection {
        ctx.accesskit_node_builder(id, |n| n.set_text_selection(s));
    }
}

pub(super) fn input(ctx: &Context, id: Id, projection: &Projection, galley: &Galley) {
    if projection.is_identity() {
        return;
    }
    ctx.input_mut(|input| {
        for event in &mut input.events {
            let egui::Event::AccessKitActionRequest(request) = event else {
                continue;
            };
            if request.target_node != id.accesskit_id()
                || request.target_tree != accesskit::TreeId::ROOT
            {
                continue;
            }
            let Some(accesskit::ActionData::SetTextSelection(s)) = &mut request.data else {
                continue;
            };
            let mut display = [s.anchor, s.focus];
            visit(id, projection, galley, |run, row, offset, cells| {
                for (pos, out) in [s.anchor, s.focus].into_iter().zip(&mut display) {
                    if pos.node == run.accesskit_id() {
                        let mut visible = cells
                            .iter()
                            .enumerate()
                            .filter(|(_, c)| **c != Cell::Padding);
                        let column = if pos.character_index == 0 {
                            visible.next().map_or(cells.len(), |(i, _)| i)
                        } else {
                            match visible.nth(pos.character_index - 1) {
                                Some((_, Cell::Tab { end, .. })) => *end,
                                Some((i, _)) => i + 1,
                                None => cells.len(),
                            }
                        };
                        *out = text_run_position(id, galley, row, CharIndex(offset + column));
                    }
                }
            });
            [s.anchor, s.focus] = display;
        }
    });
}
