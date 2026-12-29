//! Resolve directional runs before shaping and arrange wrapped rows before painting.
use alloc::sync::Arc;
use unicode_bidi::{BidiClass, BidiInfo, Level, bidi_class};

use super::{LayoutJob, PlacedRow, Row, RowBidi};

/// Bytes of leading marks that continue a preceding RTL grapheme.
pub(super) fn attached_mark_bytes(before: &str, text: &str) -> usize {
    let is_mark = |chr| bidi_class(chr) == BidiClass::NSM;
    if !text.chars().next().is_some_and(is_mark) {
        return 0;
    }
    let base = before.chars().rev().find(|&chr| !is_mark(chr));
    if !base.is_some_and(|chr| matches!(bidi_class(chr), BidiClass::R | BidiClass::AL)) {
        return 0;
    }
    text.chars()
        .take_while(|&chr| is_mark(chr))
        .map(char::len_utf8)
        .sum()
}

pub(super) fn resolve(job: &LayoutJob) -> Option<BidiInfo<'_>> {
    if job.text.is_ascii()
        || !job.text.chars().any(|c| {
            matches!(
                bidi_class(c),
                BidiClass::R
                    | BidiClass::AL
                    | BidiClass::AN
                    | BidiClass::RLE
                    | BidiClass::RLO
                    | BidiClass::RLI
            )
        })
    {
        return None;
    }
    Some(BidiInfo::new(&job.text, job.text_direction.level()))
}

pub(super) fn arrange_rows(
    job: &LayoutJob,
    info: &BidiInfo<'_>,
    rows: &mut [PlacedRow],
    pixels_per_point: f32,
) {
    let mut paragraph = 0;
    let mut source = info.text.char_indices().peekable();
    for placed in rows {
        let start = source.peek().map_or(info.text.len(), |&(byte, _)| byte);
        while info
            .paragraphs
            .get(paragraph)
            .is_some_and(|p| p.range.end <= start)
        {
            paragraph += 1;
        }
        let base = info
            .paragraphs
            .get(paragraph)
            .map_or_else(Level::ltr, |p| p.level);
        let row = Arc::make_mut(&mut placed.row);
        let levels = line_levels(
            base,
            row.glyphs.iter().map(|glyph| {
                source.next().map_or((BidiClass::ON, base), |(byte, chr)| {
                    if chr == glyph.chr {
                        (info.original_classes[byte], info.levels[byte])
                    } else {
                        // Elision replaces the last displayed character.
                        (BidiClass::ON, base)
                    }
                })
            }),
        );
        if placed.ends_with_newline {
            source.next();
        }
        if levels.is_empty() || (!base.is_rtl() && !levels.iter().any(Level::is_rtl)) {
            continue;
        }

        arrange_row(row, &levels, base);
        let width = job.wrap.max_width;
        if base.is_rtl() && job.align_rtl && job.halign == emath::Align::LEFT && width.is_finite() {
            let right = (width * pixels_per_point).floor() / pixels_per_point;
            placed.pos.x = placed.pos.x.max(right - row.size.x);
        }
    }
}

/// UAX #9 rule L1, applied to this line only, without cloning the paragraph.
fn line_levels(base: Level, chars: impl Iterator<Item = (BidiClass, Level)>) -> Vec<Level> {
    use BidiClass::*;
    let mut levels = Vec::new();
    let mut whitespace = 0;
    let mut previous = base;
    for (class, resolved) in chars {
        let level = match class {
            B | S => {
                levels[whitespace..].fill(base);
                whitespace = levels.len() + 1;
                base
            }
            WS | FSI | LRI | RLI | PDI => resolved,
            RLE | LRE | RLO | LRO | PDF | BN => previous,
            _ => {
                whitespace = levels.len() + 1;
                resolved
            }
        };
        levels.push(level);
        previous = level;
    }
    levels[whitespace..].fill(base);
    levels
}

fn arrange_row(row: &mut Row, levels: &[Level], base: Level) {
    let mut units = Vec::new();
    let mut cluster = row.clusters.iter().peekable();
    let mut i = 0;
    while i < row.glyphs.len() {
        let end = match cluster.peek() {
            Some(range) if range.start == i => cluster.next().unwrap().end,
            _ => i + 1,
        };
        units.push(i..end);
        i = end;
    }
    let order = BidiInfo::reorder_visual(
        &units
            .iter()
            .map(|unit| levels[unit.start])
            .collect::<Vec<_>>(),
    );
    let starts: Vec<_> = units
        .iter()
        .map(|unit| row.glyphs[unit.start].pos.x)
        .collect();
    // Keep the space reserved before the first glyph, such as the portion of a
    // Markdown line already occupied by an inline image.
    let mut x = starts[0];
    let mut visual = Vec::with_capacity(row.glyphs.len());
    for unit_index in order {
        let unit = units[unit_index].clone();
        let glyph = &row.glyphs[unit.start];
        let rtl = levels[unit.start].is_rtl();
        let width = starts.get(unit_index + 1).copied().unwrap_or(row.size.x) - starts[unit_index];
        let left = if rtl {
            x + width - glyph.advance_width
        } else {
            x
        };
        for i in unit {
            row.glyphs[i].pos.x = left;
            visual.push(i);
        }
        x += width;
    }
    row.bidi = Some(Box::new(RowBidi {
        rtl: levels.iter().map(Level::is_rtl).collect(),
        visual,
        base_rtl: base.is_rtl(),
    }));
}
