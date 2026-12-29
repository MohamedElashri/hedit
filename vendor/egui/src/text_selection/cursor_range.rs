use epaint::{
    Galley,
    text::{
        CharIndex,
        cursor::{CCursor, LayoutCursor},
    },
};

use crate::{Event, Id, Key, Modifiers, os::OperatingSystem};

use super::text_cursor_state::{ccursor_next_word, ccursor_previous_word, slice_char_range};

/// A selected text range (could be a range of length zero).
///
/// The selection is based on character count (NOT byte count!).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub struct CCursorRange {
    /// When selecting with a mouse, this is where the mouse was released.
    /// When moving with e.g. shift+arrows, this is what moves.
    /// Note that the two ends can come in any order, and also be equal (no selection).
    pub primary: CCursor,

    /// When selecting with a mouse, this is where the mouse was first pressed.
    /// This part of the cursor does not move when shift is down.
    pub secondary: CCursor,

    /// Saved horizontal position of the cursor.
    pub h_pos: Option<f32>,
}

impl CCursorRange {
    /// The empty range.
    #[inline]
    pub fn one(ccursor: CCursor) -> Self {
        Self {
            primary: ccursor,
            secondary: ccursor,
            h_pos: None,
        }
    }

    #[inline]
    pub fn two(min: impl Into<CCursor>, max: impl Into<CCursor>) -> Self {
        Self {
            primary: max.into(),
            secondary: min.into(),
            h_pos: None,
        }
    }

    /// Select all the text in a galley
    pub fn select_all(galley: &Galley) -> Self {
        Self::two(galley.begin(), galley.end())
    }

    /// Select all of `text`, i.e. from the start to after its last character.
    #[inline]
    pub fn select_all_str(text: &str) -> Self {
        Self::two(CCursor::default(), CCursor::end_of_str(text))
    }

    /// The range of selected character indices.
    pub fn as_sorted_char_range(&self) -> core::ops::Range<CharIndex> {
        let [start, end] = self.sorted_cursors();
        core::ops::Range {
            start: start.index,
            end: end.index,
        }
    }

    /// True if the selected range contains no characters.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.primary == self.secondary
    }

    /// Is `self` a super-set of the other range?
    pub fn contains(&self, other: Self) -> bool {
        let [self_min, self_max] = self.sorted_cursors();
        let [other_min, other_max] = other.sorted_cursors();
        self_min.index <= other_min.index && other_max.index <= self_max.index
    }

    /// If there is a selection, None is returned.
    /// If the two ends are the same, that is returned.
    pub fn single(&self) -> Option<CCursor> {
        if self.is_empty() {
            Some(self.primary)
        } else {
            None
        }
    }

    #[inline]
    pub fn is_sorted(&self) -> bool {
        let p = self.primary;
        let s = self.secondary;
        (p.index, p.prefer_next_row) <= (s.index, s.prefer_next_row)
    }

    /// returns the two ends ordered
    #[inline]
    pub fn sorted_cursors(&self) -> [CCursor; 2] {
        if self.is_sorted() {
            [self.primary, self.secondary]
        } else {
            [self.secondary, self.primary]
        }
    }

    pub fn slice_str<'s>(&self, text: &'s str) -> &'s str {
        let [min, max] = self.sorted_cursors();
        slice_char_range(text, min.index..max.index)
    }

    /// Check for key presses that are moving the cursor.
    ///
    /// Returns `true` if we did mutate `self`.
    pub fn on_key_press(
        &mut self,
        os: OperatingSystem,
        galley: &Galley,
        modifiers: &Modifiers,
        key: Key,
    ) -> bool {
        match key {
            Key::A if modifiers.command => {
                *self = Self::select_all(galley);
                true
            }

            Key::ArrowLeft | Key::ArrowRight if modifiers.is_none() && !self.is_empty() => {
                *self = Self::one(horizontal_selection_edge(
                    galley,
                    self.sorted_cursors(),
                    key == Key::ArrowRight,
                ));
                true
            }

            Key::ArrowLeft
            | Key::ArrowRight
            | Key::ArrowUp
            | Key::ArrowDown
            | Key::Home
            | Key::End => {
                move_single_cursor(
                    os,
                    &mut self.primary,
                    &mut self.h_pos,
                    galley,
                    key,
                    modifiers,
                );
                if !modifiers.shift {
                    self.secondary = self.primary;
                }
                true
            }

            Key::P | Key::N | Key::B | Key::F | Key::A | Key::E
                if os == OperatingSystem::Mac && modifiers.ctrl && !modifiers.shift =>
            {
                move_single_cursor(
                    os,
                    &mut self.primary,
                    &mut self.h_pos,
                    galley,
                    key,
                    modifiers,
                );
                self.secondary = self.primary;
                true
            }

            _ => false,
        }
    }

    /// Check for events that modify the cursor range.
    ///
    /// Returns `true` if such an event was found and handled.
    pub fn on_event(
        &mut self,
        os: OperatingSystem,
        event: &Event,
        galley: &Galley,
        _widget_id: Id,
    ) -> bool {
        match event {
            Event::Key {
                modifiers,
                key,
                pressed: true,
                ..
            } => self.on_key_press(os, galley, modifiers, *key),

            Event::AccessKitActionRequest(accesskit::ActionRequest {
                action: accesskit::Action::SetTextSelection,
                target_node,
                target_tree,
                data: Some(accesskit::ActionData::SetTextSelection(selection)),
            }) => {
                if _widget_id.accesskit_id() == *target_node
                    && *target_tree == accesskit::TreeId::ROOT
                {
                    let primary =
                        ccursor_from_accesskit_text_position(_widget_id, galley, &selection.focus);
                    let secondary =
                        ccursor_from_accesskit_text_position(_widget_id, galley, &selection.anchor);
                    if let (Some(primary), Some(secondary)) = (primary, secondary) {
                        *self = Self {
                            primary,
                            secondary,
                            h_pos: None,
                        };
                        return true;
                    }
                }
                false
            }

            _ => false,
        }
    }
}

// ----------------------------------------------------------------------------

fn ccursor_from_accesskit_text_position(
    id: Id,
    galley: &Galley,
    position: &accesskit::TextPosition,
) -> Option<CCursor> {
    use super::accesskit_text::text_run_ranges;

    let mut total_length = 0usize;
    for (i, row) in galley.rows.iter().enumerate() {
        let row_chars = row.glyphs.len() + (row.ends_with_newline as usize);
        for (chunk_idx, (range, _)) in text_run_ranges(row).enumerate() {
            let run_id = id.with(i).with(chunk_idx);
            if run_id.accesskit_id() == position.node {
                if position.character_index > range.len() {
                    return None;
                }
                let column = range.start + position.character_index;
                return Some(CCursor {
                    index: CharIndex(total_length + column),
                    prefer_next_row: !(column == row.glyphs.len()
                        && !row.ends_with_newline
                        && (i + 1) < galley.rows.len()),
                    prefer_next_character: false,
                });
            }
        }

        total_length += row_chars;
    }
    None
}

// ----------------------------------------------------------------------------

fn horizontal_selection_edge(galley: &Galley, sorted: [CCursor; 2], right: bool) -> CCursor {
    let [start, end] = sorted.map(|cursor| galley.layout_from_cursor(cursor));
    if start.row == end.row
        && let Some(row) = galley.rows.get(start.row)
        && row.bidi().is_some()
        && galley.pos_from_cursor(sorted[0]).left() > galley.pos_from_cursor(sorted[1]).left()
    {
        return sorted[usize::from(!right)];
    }
    sorted[usize::from(right)]
}

fn visual_caret_step(galley: &Galley, cursor: &CCursor, right: bool) -> Option<CCursor> {
    let layout = galley.layout_from_cursor(*cursor);
    let row = galley.rows.get(layout.row)?;
    let bidi = row.bidi()?;
    let here = galley.pos_from_cursor(*cursor).left() - row.pos.x;
    let nearest = (0..=row.glyphs.len())
        .filter(|&column| row.is_cluster_boundary(column))
        .map(CharIndex)
        .flat_map(|column| {
            let split = row.split_caret_x(column).map(|x| (column, true, x));
            core::iter::once((column, false, row.x_offset(column))).chain(split)
        })
        .filter_map(|(column, next_character, x)| {
            let delta = x - here;
            let distance = if right { delta } else { -delta };
            if distance <= 0.1 {
                return None;
            }
            // At a shared screen edge, prefer the character on the side the caret came from.
            let from_left = if column == CharIndex::ZERO || next_character {
                bidi.rtl.get(column.0) == Some(&true)
            } else {
                !bidi.rtl[column.0 - 1]
            };
            let tie = (column == layout.column, from_left != right);
            Some((column, next_character, distance, tie))
        })
        .min_by(|a, b| a.2.total_cmp(&b.2).then(a.3.cmp(&b.3)));

    if let Some((column, next_character, ..)) = nearest {
        let mut next = galley.cursor_from_layout(LayoutCursor {
            row: layout.row,
            column,
        });
        next.prefer_next_character = next_character;
        return Some(next);
    }

    let forward = right != bidi.base_rtl;
    let adjacent = if forward {
        layout.row.checked_add(1)
    } else {
        layout.row.checked_sub(1)
    };
    Some(
        adjacent
            .and_then(|row| {
                let adjacent = galley.rows.get(row)?;
                Some(galley.cursor_from_layout(LayoutCursor {
                    row,
                    column: if forward {
                        CharIndex::ZERO
                    } else {
                        adjacent.char_count_excluding_newline()
                    },
                }))
            })
            .unwrap_or(*cursor),
    )
}

/// Move a text cursor based on keyboard
fn move_single_cursor(
    os: OperatingSystem,
    cursor: &mut CCursor,
    h_pos: &mut Option<f32>,
    galley: &Galley,
    key: Key,
    modifiers: &Modifiers,
) {
    let (new_cursor, new_h_pos) =
        if os == OperatingSystem::Mac && modifiers.ctrl && !modifiers.shift {
            match key {
                Key::A => (galley.cursor_begin_of_row(cursor), None),
                Key::E => (galley.cursor_end_of_row(cursor), None),
                Key::P => galley.cursor_up_one_row(cursor, *h_pos),
                Key::N => galley.cursor_down_one_row(cursor, *h_pos),
                Key::B => (galley.cursor_left_one_character(cursor), None),
                Key::F => (galley.cursor_right_one_character(cursor), None),
                _ => return,
            }
        } else {
            match key {
                Key::ArrowLeft => {
                    if modifiers.alt || modifiers.ctrl {
                        // alt on mac, ctrl on windows
                        (ccursor_previous_word(galley, *cursor), None)
                    } else if modifiers.mac_cmd {
                        (galley.cursor_begin_of_row(cursor), None)
                    } else {
                        (
                            visual_caret_step(galley, cursor, false)
                                .unwrap_or_else(|| galley.cursor_left_one_character(cursor)),
                            None,
                        )
                    }
                }
                Key::ArrowRight => {
                    if modifiers.alt || modifiers.ctrl {
                        // alt on mac, ctrl on windows
                        (ccursor_next_word(galley, *cursor), None)
                    } else if modifiers.mac_cmd {
                        (galley.cursor_end_of_row(cursor), None)
                    } else {
                        (
                            visual_caret_step(galley, cursor, true)
                                .unwrap_or_else(|| galley.cursor_right_one_character(cursor)),
                            None,
                        )
                    }
                }
                Key::ArrowUp => {
                    if modifiers.command {
                        // mac and windows behavior
                        (galley.begin(), None)
                    } else {
                        galley.cursor_up_one_row(cursor, *h_pos)
                    }
                }
                Key::ArrowDown => {
                    if modifiers.command {
                        // mac and windows behavior
                        (galley.end(), None)
                    } else {
                        galley.cursor_down_one_row(cursor, *h_pos)
                    }
                }

                Key::Home => {
                    if modifiers.ctrl {
                        // windows behavior
                        (galley.begin(), None)
                    } else {
                        (galley.cursor_begin_of_row(cursor), None)
                    }
                }
                Key::End => {
                    if modifiers.ctrl {
                        // windows behavior
                        (galley.end(), None)
                    } else {
                        (galley.cursor_end_of_row(cursor), None)
                    }
                }

                _ => unreachable!(),
            }
        };

    *cursor = new_cursor;
    *h_pos = new_h_pos;
}
