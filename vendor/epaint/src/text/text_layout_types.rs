use alloc::sync::Arc;
use core::{ops::Range, str::FromStr as _};

use super::{
    cursor::{CCursor, LayoutCursor},
    glyph_atlas::UvRect,
    index::{ByteIndex, ByteRange, ByteRangeExt as _, CharIndex},
};
use crate::{Color32, CornerRadius, FontId, Margin, Mesh, Stroke, text::FontsView};
use emath::{Align, GuiRounding as _, NumExt as _, OrderedFloat, Pos2, Rect, Vec2, pos2, vec2};
pub use font_types::Tag;
use smallvec::SmallVec;

/// Base direction of a paragraph. Both modes shape embedded RTL runs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub enum TextDirection {
    /// Keep code and interface labels left to right overall.
    #[default]
    LeftToRight,
    /// Use the paragraph's first strong character to determine direction.
    Auto,
}

impl TextDirection {
    pub(crate) fn level(self) -> Option<unicode_bidi::Level> {
        (self == Self::LeftToRight).then_some(unicode_bidi::Level::ltr())
    }

    /// Whether this text begins with a right-to-left paragraph.
    pub fn is_rtl(self, text: &str) -> bool {
        self == Self::Auto && Self::first_strong_is_rtl(text) == Some(true)
    }

    /// Direction of the first strong character outside a directional isolate.
    pub fn first_strong_is_rtl(text: &str) -> Option<bool> {
        use unicode_bidi::BidiClass::*;
        let mut depth = 0usize;
        for chr in text.chars() {
            match unicode_bidi::bidi_class(chr) {
                FSI | LRI | RLI => depth += 1,
                PDI => depth = depth.saturating_sub(1),
                B => break,
                L if depth == 0 => return Some(false),
                R | AL if depth == 0 => return Some(true),
                _ => {}
            }
        }
        None
    }
}

/// Describes the task of laying out text.
///
/// This supports mixing different fonts, color and formats (underline etc).
///
/// Pass this to [`crate::FontsView::layout_job`].
///
/// ## Example:
/// ```
/// use epaint::{Color32, text::{LayoutJob, TextFormat}, FontFamily, FontId};
///
/// let mut job = LayoutJob::default();
/// job.append(
///     "Hello ",
///     0.0,
///     TextFormat {
///         font_id: FontId::new(14.0, FontFamily::Proportional),
///         color: Color32::WHITE,
///         ..Default::default()
///     },
/// );
/// job.append(
///     "World!",
///     0.0,
///     TextFormat {
///         font_id: FontId::new(14.0, FontFamily::Monospace),
///         color: Color32::BLACK,
///         ..Default::default()
///     },
/// );
/// ```
///
/// As you can see, constructing a [`LayoutJob`] is currently a lot of work.
/// It would be nice to have a helper macro for it!
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub struct LayoutJob {
    /// The complete text of this job, referenced by [`LayoutSection`].
    pub text: String,

    /// The different section, which can have different fonts, colors, etc.
    ///
    /// Invariant: the sections are ordered by their `byte_range`,
    /// and together cover the whole of [`Self::text`] with no gaps and no overlaps.
    /// That is: the first section starts at byte 0, the last section ends at `text.len()`,
    /// and each section starts exactly where the previous one ended.
    /// This is checked by [`Self::debug_sanity_check`].
    pub sections: Vec<LayoutSection>,

    /// Controls the text wrapping and elision.
    pub wrap: TextWrapping,

    /// The first row must be at least this high.
    /// This is in case we lay out text that is the continuation
    /// of some earlier text (sharing the same row),
    /// in which case this will be the height of the earlier text.
    /// In other cases, set this to `0.0`.
    pub first_row_min_height: f32,

    /// If `true`, all `\n` characters will result in a new _paragraph_,
    /// starting on a new row.
    ///
    /// If `false`, all `\n` characters will be ignored
    /// and show up as the `.notdef` glyph ("tofu").
    ///
    /// Default: `true`.
    pub break_on_newline: bool,

    /// How to horizontally align the text (`Align::LEFT`, `Align::Center`, `Align::RIGHT`).
    pub halign: Align,

    /// Base direction used to resolve directional runs.
    #[cfg_attr(feature = "serde", serde(default))]
    pub text_direction: TextDirection,

    /// At a finite wrap width, place naturally RTL prose at the right edge.
    /// Explicit center or right alignment still takes precedence.
    #[cfg_attr(feature = "serde", serde(default))]
    pub align_rtl: bool,

    /// Justify text so that word-wrapped rows fill the whole [`TextWrapping::max_width`].
    pub justify: bool,

    /// Round output sizes using [`emath::GuiRounding`], to avoid rounding errors in layout code.
    pub round_output_to_gui: bool,

    /// Center glyphs within their explicit line height. Enabled by default.
    /// Disable to align to the font ascent before applying the section’s vertical alignment.
    pub center_text_in_line_height: bool,

    /// If `false` (default), trailing whitespace is ignored when computing
    /// horizontal alignment ([`Self::halign`]).
    /// This is desirable for labels so that e.g. "Hello " centers the same as "Hello".
    ///
    /// If `true`, trailing whitespace is included in the row width used for alignment.
    /// This is desirable for text editors where the user expects to see their spaces.
    pub keep_trailing_whitespace: bool,
}

impl Default for LayoutJob {
    #[inline]
    fn default() -> Self {
        Self {
            text: Default::default(),
            sections: Default::default(),
            wrap: Default::default(),
            first_row_min_height: 0.0,
            break_on_newline: true,
            halign: Align::LEFT,
            text_direction: TextDirection::default(),
            align_rtl: false,
            justify: false,
            round_output_to_gui: true,
            center_text_in_line_height: true,
            keep_trailing_whitespace: false,
        }
    }
}

impl LayoutJob {
    /// Clear the text and sections while preserving the layout settings.
    #[inline]
    pub fn clear(&mut self) {
        self.text.clear();
        self.sections.clear();
    }

    /// Break on `\n` and at the given wrap width.
    #[inline]
    pub fn simple(text: String, font_id: FontId, color: Color32, wrap_width: f32) -> Self {
        Self {
            sections: vec![LayoutSection::new(
                ByteRange::full(&text),
                TextFormat::simple(font_id, color),
            )],
            text,
            wrap: TextWrapping {
                max_width: wrap_width,
                ..Default::default()
            },
            break_on_newline: true,
            ..Default::default()
        }
    }

    /// Break on `\n`
    #[inline]
    pub fn simple_format(text: String, format: TextFormat) -> Self {
        Self {
            sections: vec![LayoutSection::new(ByteRange::full(&text), format)],
            text,
            break_on_newline: true,
            ..Default::default()
        }
    }

    /// Does not break on `\n`, but shows the `.notdef` glyph ("tofu") instead.
    #[inline]
    pub fn simple_singleline(text: String, font_id: FontId, color: Color32) -> Self {
        Self {
            sections: vec![LayoutSection::new(
                ByteRange::full(&text),
                TextFormat::simple(font_id, color),
            )],
            text,
            wrap: Default::default(),
            break_on_newline: false,
            ..Default::default()
        }
    }

    #[inline]
    pub fn single_section(text: String, format: TextFormat) -> Self {
        Self {
            sections: vec![LayoutSection::new(ByteRange::full(&text), format)],
            text,
            wrap: Default::default(),
            break_on_newline: true,
            ..Default::default()
        }
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.sections.is_empty()
    }

    /// Helper for adding a new section when building a [`LayoutJob`].
    ///
    /// If the appended text has the same [`TextFormat`] as the last section and no
    /// `leading_space`, it is merged into that section instead of adding a new one.
    /// This keeps the section count down and lets text shaping (e.g. kerning) work
    /// across the appended text, since shaping is done per [`LayoutSection`].
    /// Leading RTL marks also join a base in the previous section so the font
    /// can position the whole cluster together.
    pub fn append(&mut self, text: &str, leading_space: f32, format: TextFormat) {
        let start = self.text.len();
        self.text += text;
        let mut byte_range = ByteIndex(start)..ByteIndex(self.text.len());

        // Optimization: merge into the previous section if it has the same format
        // and this one adds no leading space.
        if leading_space == 0.0
            && let Some(last) = self.sections.last_mut()
            && last.format == format
        {
            last.byte_range.end = byte_range.end;
            return;
        }

        if leading_space == 0.0
            && let Some(last) = self.sections.last_mut()
            && !last.byte_range.is_empty()
        {
            let marks = super::bidi::attached_mark_bytes(&self.text[..start], text);
            if marks != 0 {
                byte_range.start.0 += marks;
                last.byte_range.end = byte_range.start;
                if byte_range.is_empty() {
                    return;
                }
            }
        }

        self.sections.push(LayoutSection {
            leading_space,
            ..LayoutSection::new(byte_range, format)
        });
    }

    /// The [`TextFormat`] of the section containing the character starting at the given byte index.
    ///
    /// If the index is past the end, the format of the last section is returned.
    ///
    /// Panics if the job has no sections.
    /// Assumes [`LayoutJob::sections`] are ordered by increasing `byte_range` (as produced by [`Self::append`]).
    pub fn format_at_byte(&self, byte_idx: ByteIndex) -> &TextFormat {
        self.debug_sanity_check();
        let last = self.sections.last().expect("LayoutJob has no sections");
        let idx = self
            .sections
            .partition_point(|section| section.byte_range.end <= byte_idx);
        let section = self.sections.get(idx).unwrap_or(last);
        &section.format
    }

    /// Check the [`Self::sections`] invariant: the sections are ordered and together
    /// cover the whole of [`Self::text`] with no gaps and no overlaps.
    ///
    /// Only does anything in debug builds.
    #[cfg_attr(not(debug_assertions), expect(clippy::unused_self))]
    pub fn debug_sanity_check(&self) {
        #[cfg(debug_assertions)]
        {
            if self.sections.is_empty() {
                assert!(
                    self.text.is_empty(),
                    "LayoutJob has text but no sections: {:?}",
                    self.text
                );
                return;
            }

            assert_eq!(
                self.sections
                    .first()
                    .expect("checked above")
                    .byte_range
                    .start,
                ByteIndex::ZERO,
                "First LayoutSection must start at byte 0"
            );
            assert_eq!(
                self.sections.last().expect("checked above").byte_range.end,
                ByteIndex(self.text.len()),
                "Last LayoutSection must end at the end of the text"
            );

            for section in &self.sections {
                let Range { start, end } = section.byte_range;
                assert!(start <= end, "LayoutSection has a reversed byte_range");
            }
            for (prev, next) in core::iter::zip(&self.sections, self.sections.iter().skip(1)) {
                assert_eq!(
                    prev.byte_range.end, next.byte_range.start,
                    "LayoutSections must be ordered with no gaps and no overlaps"
                );
            }
        }
    }

    /// The height of the tallest font used in the job.
    ///
    /// Returns a value rounded to [`emath::GUI_ROUNDING`].
    pub fn font_height(&self, fonts: &mut FontsView<'_>) -> f32 {
        let mut max_height = 0.0_f32;
        for section in &self.sections {
            max_height = max_height.max(fonts.row_height(&section.format.font_id));
        }
        max_height
    }

    /// The wrap with, with a small margin in some cases.
    pub fn effective_wrap_width(&self) -> f32 {
        if self.round_output_to_gui {
            // On a previous pass we may have rounded down by at most 0.5 and reported that as a width.
            // egui may then set that width as the max width for subsequent frames, and it is important
            // that we then don't wrap earlier.
            self.wrap.max_width + 0.5
        } else {
            self.wrap.max_width
        }
    }
}

impl core::hash::Hash for LayoutJob {
    #[inline]
    fn hash<H: core::hash::Hasher>(&self, state: &mut H) {
        let Self {
            text,
            sections,
            wrap,
            first_row_min_height,
            break_on_newline,
            halign,
            text_direction,
            align_rtl,
            justify,
            round_output_to_gui,
            center_text_in_line_height,
            keep_trailing_whitespace,
        } = self;

        text.hash(state);
        sections.hash(state);
        wrap.hash(state);
        emath::OrderedFloat(*first_row_min_height).hash(state);
        break_on_newline.hash(state);
        halign.hash(state);
        text_direction.hash(state);
        align_rtl.hash(state);
        justify.hash(state);
        round_output_to_gui.hash(state);
        center_text_in_line_height.hash(state);
        keep_trailing_whitespace.hash(state);
    }
}

// ----------------------------------------------------------------------------

/// A contiguous range of [`LayoutJob::text`] that shares the same [`TextFormat`].
///
/// The sections of a [`LayoutJob`] are ordered and together cover the whole text
/// with no gaps and no overlaps. See [`LayoutJob::sections`] for the full invariant.
///
/// Text is shaped on a per-section basis: each section is an independent shaping run.
/// This means kerning (and ligatures) are only correct _within_ a single section,
/// and not across the boundary between two adjacent sections.
/// For this reason [`LayoutJob::append`] merges consecutive sections when possible.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub struct LayoutSection {
    /// Can be used for first row indentation.
    pub leading_space: f32,

    /// Where the rows that a paragraph wraps onto start, in points.
    ///
    /// Use it for a hanging indent, e.g. so the wrapped rows of a list item line up
    /// with the text after its bullet instead of with the bullet.
    ///
    /// The value of the section that holds the first character of a paragraph applies
    /// to that whole paragraph. The first row of a paragraph is never indented by it:
    /// use [`Self::leading_space`] for that.
    ///
    /// Only applies to left-aligned text that is neither justified nor centered.
    pub wrap_indent: f32,

    /// Range into [`LayoutJob::text`].
    pub byte_range: ByteRange,

    /// How to format the text in this section (font, color, etc).
    pub format: TextFormat,
}

impl LayoutSection {
    /// A section with no [`Self::leading_space`] and no [`Self::wrap_indent`].
    #[inline]
    pub fn new(byte_range: ByteRange, format: TextFormat) -> Self {
        Self {
            leading_space: 0.0,
            wrap_indent: 0.0,
            byte_range,
            format,
        }
    }
}

impl core::hash::Hash for LayoutSection {
    #[inline]
    fn hash<H: core::hash::Hasher>(&self, state: &mut H) {
        let Self {
            leading_space,
            wrap_indent,
            byte_range,
            format,
        } = self;
        OrderedFloat(*leading_space).hash(state);
        OrderedFloat(*wrap_indent).hash(state);
        byte_range.hash(state);
        format.hash(state);
    }
}

// ----------------------------------------------------------------------------

/// Helper trait for all types that can be parsed as a [`font_types::Tag`].
pub trait IntoTag {
    fn into_tag(self) -> font_types::Tag;
}

impl IntoTag for font_types::Tag {
    #[inline(always)]
    fn into_tag(self) -> font_types::Tag {
        self
    }
}

impl IntoTag for u32 {
    #[inline(always)]
    fn into_tag(self) -> font_types::Tag {
        font_types::Tag::from_u32(self)
    }
}

impl IntoTag for [u8; 4] {
    #[inline(always)]
    fn into_tag(self) -> font_types::Tag {
        font_types::Tag::new_checked(&self).expect("Invalid variation axis tag")
    }
}

impl IntoTag for &[u8; 4] {
    #[inline(always)]
    fn into_tag(self) -> font_types::Tag {
        font_types::Tag::new_checked(self).expect("Invalid variation axis tag")
    }
}

impl IntoTag for &str {
    #[inline(always)]
    fn into_tag(self) -> font_types::Tag {
        font_types::Tag::from_str(self).expect("Invalid variation axis tag")
    }
}

/// List of font variation coordinates by axis tag. If more than one coordinate for a given axis is provided, the last
/// one added is used.
#[derive(Clone, Debug, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub struct VariationCoords(SmallVec<[(font_types::Tag, f32); 2]>);

impl VariationCoords {
    /// Create a list of variation coordinates from a sequence of (tag, value) pairs.
    ///
    /// ## Example:
    /// ```
    /// use epaint::text::VariationCoords;
    ///
    /// let coords = VariationCoords::new([
    ///     (b"wght", 500.0),
    ///     (b"wdth", 75.0),
    /// ]);
    /// ```
    pub fn new<T: IntoTag>(values: impl IntoIterator<Item = (T, f32)>) -> Self {
        Self(values.into_iter().map(|(t, c)| (t.into_tag(), c)).collect())
    }

    /// Add a variation coordinate to the list.
    #[inline(always)]
    pub fn push(&mut self, tag: impl IntoTag, coord: f32) {
        self.0.push((tag.into_tag(), coord));
    }

    /// Remove the coordinate at the given index.
    pub fn remove(&mut self, index: usize) {
        self.0.remove(index);
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }
}

impl AsRef<[(font_types::Tag, f32)]> for VariationCoords {
    #[inline(always)]
    fn as_ref(&self) -> &[(font_types::Tag, f32)] {
        &self.0
    }
}

impl AsMut<[(font_types::Tag, f32)]> for VariationCoords {
    fn as_mut(&mut self) -> &mut [(font_types::Tag, f32)] {
        &mut self.0
    }
}

impl core::hash::Hash for VariationCoords {
    fn hash<H: core::hash::Hasher>(&self, state: &mut H) {
        self.0.len().hash(state);
        for (tag, coord) in &self.0 {
            tag.hash(state);
            OrderedFloat(*coord).hash(state);
        }
    }
}

/// Formatting option for a section of text.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub struct TextFormat {
    pub font_id: FontId,

    /// Extra spacing between letters, in points.
    ///
    /// Default: 0.0.
    pub extra_letter_spacing: f32,

    /// Explicit line height of the text in points.
    ///
    /// This is the distance between the bottom row of two subsequent lines of text.
    ///
    /// If `None` (the default), the line height is determined by the font.
    ///
    /// If the line height differs from the height of the font,
    /// the text is vertically centered within the line height (like in CSS),
    /// regardless of [`Self::valign`].
    ///
    /// For even text it is recommended you round this to an even number of _pixels_.
    pub line_height: Option<f32>,

    /// Text color
    pub color: Color32,

    /// Background color. The background covers the font, not [`Self::line_height`].
    pub background: Color32,

    /// Amount to expand background fill by.
    ///
    /// This does not affect the layout, so the background may overlap neighboring text.
    ///
    /// Default: 1.0
    pub expand_bg: f32,

    /// Inner margin of the [`Self::background`]: the space between the text and the edges of
    /// the background. A positive margin makes the background bigger than the text.
    ///
    /// The left and right margins take up space in the layout, so the background never
    /// overlaps neighboring text.
    /// The top and bottom margins are only visual: they do not affect the layout,
    /// since that would change the row height.
    /// Use negative top and bottom margins to keep the backgrounds of adjacent rows apart.
    ///
    /// This is applied in addition to [`Self::expand_bg`].
    ///
    /// Default: [`Margin::ZERO`]
    pub background_margin: Margin,

    /// Corner radius of the [`Self::background`].
    ///
    /// Default: [`CornerRadius::ZERO`]
    pub background_corner_radius: CornerRadius,

    /// Outline of the [`Self::background`], painted inside its edge.
    ///
    /// Default: [`Stroke::NONE`]
    pub background_stroke: Stroke,

    pub coords: VariationCoords,

    pub italics: bool,

    /// Underline, at the bottom of the font, not of [`Self::line_height`].
    pub underline: Stroke,

    /// Strikethrough, at the middle of the font, not of [`Self::line_height`].
    pub strikethrough: Stroke,

    /// If you use a small font and [`Align::TOP`] you
    /// can get the effect of raised text.
    ///
    /// If you use a small font and [`Align::BOTTOM`]
    /// you get the effect of a subscript.
    ///
    /// If you use [`Align::Center`], you get text that is centered
    /// around a common center-line, which is nice when mixining emojis
    /// and normal text in e.g. a button.
    ///
    /// The alignment is applied to the difference between the height of the row
    /// and the [`Self::line_height`] of this section.
    /// Any extra space from an explicit [`Self::line_height`] is always split evenly
    /// above and below the text.
    ///
    /// Default: [`Align::BOTTOM`].
    pub valign: Align,
}

impl Default for TextFormat {
    #[inline]
    fn default() -> Self {
        Self {
            font_id: FontId::default(),
            extra_letter_spacing: 0.0,
            line_height: None,
            color: Color32::GRAY,
            background: Color32::TRANSPARENT,
            expand_bg: 1.0,
            background_margin: Margin::ZERO,
            background_corner_radius: CornerRadius::ZERO,
            background_stroke: Stroke::NONE,
            coords: VariationCoords::default(),
            italics: false,
            underline: Stroke::NONE,
            strikethrough: Stroke::NONE,
            valign: Align::BOTTOM,
        }
    }
}

impl core::hash::Hash for TextFormat {
    #[inline]
    fn hash<H: core::hash::Hasher>(&self, state: &mut H) {
        let Self {
            font_id,
            extra_letter_spacing,
            line_height,
            color,
            background,
            expand_bg,
            background_margin,
            background_corner_radius,
            background_stroke,
            coords,
            italics,
            underline,
            strikethrough,
            valign,
        } = self;
        font_id.hash(state);
        emath::OrderedFloat(*extra_letter_spacing).hash(state);
        if let Some(line_height) = *line_height {
            emath::OrderedFloat(line_height).hash(state);
        }
        color.hash(state);
        background.hash(state);
        emath::OrderedFloat(*expand_bg).hash(state);
        background_margin.hash(state);
        background_corner_radius.hash(state);
        background_stroke.hash(state);
        coords.hash(state);
        italics.hash(state);
        underline.hash(state);
        strikethrough.hash(state);
        valign.hash(state);
    }
}

impl TextFormat {
    #[inline]
    pub fn simple(font_id: FontId, color: Color32) -> Self {
        Self {
            font_id,
            color,
            ..Default::default()
        }
    }
}

// ----------------------------------------------------------------------------

/// How to wrap and elide text.
///
/// This enum is used in high-level APIs where providing a [`TextWrapping`] is too verbose.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub enum TextWrapMode {
    /// The text should expand the `Ui` size when reaching its boundary.
    Extend,

    /// The text should wrap to the next line when reaching the `Ui` boundary.
    Wrap,

    /// The text should be elided using "…" when reaching the `Ui` boundary.
    ///
    /// Note that using [`TextWrapping`] and [`LayoutJob`] offers more control over the elision.
    Truncate,
}

/// Controls the text wrapping and elision of a [`LayoutJob`].
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub struct TextWrapping {
    /// Wrap text so that no row is wider than this.
    ///
    /// If you would rather truncate text that doesn't fit, set [`Self::max_rows`] to `1`.
    ///
    /// Set `max_width` to [`f32::INFINITY`] to turn off wrapping and elision.
    ///
    /// Note that `\n` always produces a new row
    /// if [`LayoutJob::break_on_newline`] is `true`.
    pub max_width: f32,

    /// Maximum amount of rows the text galley should have.
    ///
    /// If this limit is reached, text will be truncated
    /// and [`Self::overflow_character`] appended to the final row.
    /// You can detect this by checking [`Galley::elided`].
    ///
    /// If set to `0`, no text will be outputted.
    ///
    /// If set to `1`, a single row will be outputted,
    /// eliding the text after [`Self::max_width`] is reached.
    /// When you set `max_rows = 1`, it is recommended you also set [`Self::break_anywhere`] to `true`.
    ///
    /// Default value: `usize::MAX`.
    pub max_rows: usize,

    /// If `true`: Allow breaking between any characters.
    /// If `false` (default): prefer breaking between words, etc.
    ///
    /// NOTE: Due to limitations in the current implementation,
    /// when truncating text using [`Self::max_rows`] the text may be truncated
    /// in the middle of a word even if [`Self::break_anywhere`] is `false`.
    /// Therefore it is recommended to set [`Self::break_anywhere`] to `true`
    /// whenever [`Self::max_rows`] is set to `1`.
    pub break_anywhere: bool,

    /// Character to use to represent elided text.
    ///
    /// The default is `…`.
    ///
    /// If not set, no character will be used (but the text will still be elided).
    pub overflow_character: Option<char>,
}

impl core::hash::Hash for TextWrapping {
    #[inline]
    fn hash<H: core::hash::Hasher>(&self, state: &mut H) {
        let Self {
            max_width,
            max_rows,
            break_anywhere,
            overflow_character,
        } = self;
        emath::OrderedFloat(*max_width).hash(state);
        max_rows.hash(state);
        break_anywhere.hash(state);
        overflow_character.hash(state);
    }
}

impl Default for TextWrapping {
    fn default() -> Self {
        Self {
            max_width: f32::INFINITY,
            max_rows: usize::MAX,
            break_anywhere: false,
            overflow_character: Some('…'),
        }
    }
}

impl TextWrapping {
    /// Create a [`TextWrapping`] from a [`TextWrapMode`] and an available width.
    pub fn from_wrap_mode_and_width(mode: TextWrapMode, max_width: f32) -> Self {
        match mode {
            TextWrapMode::Extend => Self::no_max_width(),
            TextWrapMode::Wrap => Self::wrap_at_width(max_width),
            TextWrapMode::Truncate => Self::truncate_at_width(max_width),
        }
    }

    /// A row can be as long as it need to be.
    pub fn no_max_width() -> Self {
        Self {
            max_width: f32::INFINITY,
            ..Default::default()
        }
    }

    /// A row can be at most `max_width` wide but can wrap in any number of lines.
    pub fn wrap_at_width(max_width: f32) -> Self {
        Self {
            max_width,
            ..Default::default()
        }
    }

    /// Elide text that doesn't fit within the given width, replaced with `…`.
    pub fn truncate_at_width(max_width: f32) -> Self {
        Self {
            max_width,
            max_rows: 1,
            break_anywhere: true,
            ..Default::default()
        }
    }
}

// ----------------------------------------------------------------------------

/// Text that has been laid out, ready for painting.
///
/// You can create a [`Galley`] using [`crate::FontsView::layout_job`];
///
/// Needs to be recreated if the underlying font atlas texture changes, which
/// happens under the following conditions:
/// - `pixels_per_point` or `max_texture_size` change. These parameters are set
///   in [`crate::text::Fonts::begin_pass`]. When using `egui` they are set
///   from `egui::InputState` and can change at any time.
/// - The atlas has become full. This can happen any time a new glyph is added
///   to the atlas, which in turn can happen any time new text is laid out.
///
/// The name comes from typography, where a "galley" is a metal tray
/// containing a column of set type, usually the size of a page of text.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub struct Galley {
    /// Cached row and character offsets.
    #[cfg_attr(feature = "serde", serde(skip))]
    pub cursor_cache: super::CursorIndexCache,
    /// The job that this galley is the result of.
    /// Contains the original string and style sections.
    pub job: Arc<LayoutJob>,

    /// Rows of text, from top to bottom, and their offsets.
    ///
    /// The number of characters in all rows sum up to `job.text.chars().count()`
    /// unless [`Self::elided`] is `true`.
    ///
    /// Note that a paragraph (a piece of text separated with `\n`)
    /// can be split up into multiple rows.
    pub rows: Vec<PlacedRow>,

    /// Set to true the text was truncated due to [`TextWrapping::max_rows`].
    pub elided: bool,

    /// Bounding rect.
    ///
    /// `rect.top()` is always 0.0.
    ///
    /// With [`LayoutJob::halign`]:
    /// * [`Align::LEFT`]: `rect.left() == 0.0`
    /// * [`Align::Center`]: `rect.center() == 0.0`
    /// * [`Align::RIGHT`]: `rect.right() == 0.0`
    pub rect: Rect,

    /// Tight bounding box around all the meshes in all the rows.
    /// Can be used for culling.
    pub mesh_bounds: Rect,

    /// Total number of vertices in all the row meshes.
    pub num_vertices: usize,

    /// Total number of indices in all the row meshes.
    pub num_indices: usize,

    /// The number of physical pixels for each logical point.
    /// Since this affects the layout, we keep track of it
    /// so that we can warn if this has changed once we get to
    /// tessellation.
    pub pixels_per_point: f32,

    pub(crate) intrinsic_size: Vec2,
}

#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub struct PlacedRow {
    /// The position of this [`Row`] relative to the galley.
    ///
    /// This is rounded to the closest _pixel_ in order to produce crisp, pixel-perfect text.
    pub pos: Pos2,

    /// The underlying unpositioned [`Row`].
    pub row: Arc<Row>,

    /// If true, this [`PlacedRow`] came from a paragraph ending with a `\n`.
    /// The `\n` itself is omitted from row's [`Row::glyphs`].
    /// A `\n` in the input text always creates a new [`PlacedRow`] below it,
    /// so that text that ends with `\n` has an empty [`PlacedRow`] last.
    /// This also implies that the last [`PlacedRow`] in a [`Galley`] always has `ends_with_newline == false`.
    pub ends_with_newline: bool,
}

impl PlacedRow {
    /// Logical bounding rectangle on font heights etc.
    ///
    /// This ignores / includes the `LayoutSection::leading_space`.
    pub fn rect(&self) -> Rect {
        Rect::from_min_size(self.pos, self.row.size)
    }

    /// Same as [`Self::rect`] but excluding the `LayoutSection::leading_space`.
    pub fn rect_without_leading_space(&self) -> Rect {
        let first = self
            .bidi()
            .and_then(|bidi| bidi.visual.first())
            .map_or_else(|| self.glyphs.first(), |&i| self.glyphs.get(i));
        let x = self.pos.x + first.map_or(0.0, |g| g.pos.x);
        let right = self.pos.x + self.size.x;
        Rect::from_min_max(
            Pos2::new(x, self.pos.y),
            Pos2::new(right, self.pos.y + self.size.y),
        )
    }
}

impl core::ops::Deref for PlacedRow {
    type Target = Row;

    fn deref(&self) -> &Self::Target {
        &self.row
    }
}

#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub struct Row {
    /// This is included in case there are no glyphs.
    ///
    /// Only used during layout, then set to an invalid value in order to
    /// enable the paragraph-concat optimization path without having to
    /// adjust `section_index` when concatting.
    pub(crate) section_index_at_start: u32,

    /// One for each `char`.
    pub glyphs: Vec<Glyph>,

    #[cfg_attr(feature = "serde", serde(default))]
    pub(crate) bidi: Option<Box<RowBidi>>,

    /// Additional outlines for clusters that expand into several glyphs.
    /// Consumed when building the mesh.
    #[cfg_attr(feature = "serde", serde(skip))]
    pub(crate) extra_glyphs: Vec<(usize, UvRect)>,

    /// Logical ranges of RTL shaping clusters, needed through wrapping and elision.
    #[cfg_attr(feature = "serde", serde(default))]
    pub(crate) clusters: Vec<Range<usize>>,

    /// Logical size based on font heights etc.
    /// Includes leading and trailing whitespace.
    pub size: Vec2,

    /// Glyph geometry, possibly deferred for plain editor rows.
    pub visuals: RowVisuals,
}

/// Direction and screen order of logical glyphs in a bidirectional row.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub struct RowBidi {
    pub rtl: Vec<bool>,
    pub visual: Vec<usize>,
    pub base_rtl: bool,
}

/// Bounds of consecutive glyph groups in a uniformly colored editor row.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub(crate) struct DeferredGlyphs {
    pub color: Color32,
    pub bounds: Vec<Rect>,
}

/// The tessellated output of a row.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub struct RowVisuals {
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub(crate) deferred: Option<Box<DeferredGlyphs>>,

    /// Cached geometry for large clipped rows. Clear after changing topology or glyph flags.
    #[cfg_attr(feature = "serde", serde(skip))]
    pub mesh_cache: super::TextMeshCache,

    /// The tessellated text, using non-normalized (texel) UV coordinates.
    /// That is, you need to divide the uv coordinates by the texture size.
    pub mesh: Mesh,

    /// Bounds of the mesh, and can be used for culling.
    /// Does NOT include leading or trailing whitespace glyphs!!
    pub mesh_bounds: Rect,

    /// The number of triangle indices added before the first glyph triangle.
    ///
    /// This can be used to insert more triangles after the background but before the glyphs,
    /// i.e. for text selection visualization.
    pub glyph_index_start: usize,

    /// The range of vertices in the mesh that contain glyphs (as opposed to background, underlines, strikethorugh, etc).
    ///
    /// The glyph vertices comes after backgrounds (if any), but before any underlines and strikethrough.
    pub glyph_vertex_range: Range<usize>,
}

impl RowVisuals {
    /// Heap use for culling data in addition to the mesh and shaped glyphs.
    pub fn geometry_index_bytes(&self) -> usize {
        self.mesh_cache.bytes()
            + self.deferred.as_ref().map_or(0, |d| {
                std::mem::size_of::<DeferredGlyphs>()
                    + d.bounds.capacity() * std::mem::size_of::<Rect>()
            })
    }

    /// Mutate mesh geometry and discard the derived bounds index.
    pub fn mesh_mut(&mut self) -> &mut Mesh {
        self.mesh_cache.invalidate();
        &mut self.mesh
    }
}

impl Default for RowVisuals {
    fn default() -> Self {
        Self {
            deferred: None,
            mesh_cache: Default::default(),
            mesh: Default::default(),
            mesh_bounds: Rect::NOTHING,
            glyph_index_start: 0,
            glyph_vertex_range: 0..0,
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub struct Glyph {
    /// The character this glyph represents.
    pub chr: char,

    /// Baseline position, relative to the row.
    /// Logical position: pos.y is the same for all chars of the same [`TextFormat`].
    pub pos: Pos2,

    /// Logical width of the glyph.
    pub advance_width: f32,

    /// Height of this row of text.
    ///
    /// Usually same as [`Self::font_height`],
    /// unless explicitly overridden by [`TextFormat::line_height`].
    pub line_height: f32,

    /// The ascent of this font.
    pub font_ascent: f32,

    /// The row/line height of this font.
    pub font_height: f32,

    /// The ascent of the sub-font within the font (`FontFace`).
    pub font_face_ascent: f32,

    /// The row/line height of the sub-font within the font (`FontFace`).
    pub font_face_height: f32,

    /// Position and size of the glyph in the font texture, in texels.
    pub uv_rect: UvRect,

    /// Whether this glyph carries its own color, e.g. a color emoji.
    pub is_color: bool,

    /// Index into [`LayoutJob::sections`]. Decides color etc.
    ///
    /// Only used during layout, then set to an invalid value in order to
    /// enable the paragraph-concat optimization path without having to
    /// adjust `section_index` when concatting.
    pub(crate) section_index: u32,

    /// Which is our first vertex in [`RowVisuals::mesh`].
    pub first_vertex: u32,
}

impl Glyph {
    #[inline]
    pub fn size(&self) -> Vec2 {
        Vec2::new(self.advance_width, self.line_height)
    }

    #[inline]
    pub fn max_x(&self) -> f32 {
        self.pos.x + self.advance_width
    }

    /// Same y range for all characters with the same [`TextFormat`].
    #[inline]
    pub fn logical_rect(&self) -> Rect {
        Rect::from_min_size(self.pos - vec2(0.0, self.font_ascent), self.size())
    }

    /// The rect of the font around this glyph, from the top to the bottom of the font.
    ///
    /// Unlike [`Self::logical_rect`], the height of this rect ignores [`TextFormat::line_height`].
    #[inline]
    pub fn font_rect(&self) -> Rect {
        Rect::from_min_size(
            self.pos - vec2(0.0, self.font_ascent),
            vec2(self.advance_width, self.font_height),
        )
    }
}

// ----------------------------------------------------------------------------

impl Row {
    /// The text on this row, excluding the implicit `\n` if any.
    pub fn text(&self) -> String {
        self.glyphs.iter().map(|g| g.chr).collect()
    }

    /// Excludes the implicit `\n` after the [`Row`], if any.
    #[inline]
    pub fn char_count_excluding_newline(&self) -> CharIndex {
        CharIndex(self.glyphs.len())
    }

    /// Closest char at the desired x coordinate in row-relative coordinates.
    /// Returns something in the range `[0, char_count_excluding_newline()]`.
    pub fn char_at(&self, desired_x: f32) -> CharIndex {
        self.caret_at(desired_x).0
    }

    fn caret_at(&self, desired_x: f32) -> (CharIndex, bool) {
        if let Some(bidi) = self.bidi() {
            let mut last = (CharIndex::ZERO, false);
            for &i in &bidi.visual {
                let glyph = &self.glyphs[i];
                if glyph.advance_width == 0.0 {
                    continue;
                }
                let cluster = self.clusters.partition_point(|range| range.start < i);
                let end = self
                    .clusters
                    .get(cluster)
                    .filter(|range| range.start == i)
                    .map_or(i + 1, |range| range.end);
                let leading = (CharIndex(i), true);
                let trailing = (CharIndex(end), false);
                let (left, right) = if bidi.rtl[i] {
                    (trailing, leading)
                } else {
                    (leading, trailing)
                };
                if desired_x < glyph.pos.x + glyph.advance_width * 0.5 {
                    return left;
                }
                if desired_x < glyph.max_x() {
                    return right;
                }
                last = right;
            }
            return last;
        }
        for (i, glyph) in self.glyphs.iter().enumerate() {
            if desired_x < glyph.logical_rect().center().x {
                return (CharIndex(i), false);
            }
        }
        (self.char_count_excluding_newline(), false)
    }

    /// The other row-relative x of a caret at a boundary between bidi runs.
    pub fn split_caret_x(&self, column: CharIndex) -> Option<f32> {
        let bidi = self.bidi()?;
        let i = column.0;
        if i == 0 || i >= bidi.rtl.len() || bidi.rtl[i - 1] == bidi.rtl[i] {
            return None;
        }
        let glyph = &self.glyphs[i];
        let x = if bidi.rtl[i] {
            glyph.max_x()
        } else {
            glyph.pos.x
        };
        ((x - self.x_offset(column)).abs() > 0.1).then_some(x)
    }

    pub fn x_offset(&self, column: CharIndex) -> f32 {
        if let Some(bidi) = self.bidi() {
            return match column.0.min(self.glyphs.len()) {
                0 => self.glyphs.first().map_or(0.0, |glyph| {
                    glyph.pos.x
                        + if bidi.rtl[0] {
                            glyph.advance_width
                        } else {
                            0.0
                        }
                }),
                column => {
                    let glyph = &self.glyphs[column - 1];
                    glyph.pos.x
                        + if bidi.rtl[column - 1] {
                            0.0
                        } else {
                            glyph.advance_width
                        }
                }
            };
        }
        if let Some(glyph) = self.glyphs.get(column.0) {
            glyph.pos.x
        } else {
            self.size.x
        }
    }

    pub fn bidi(&self) -> Option<&RowBidi> {
        self.bidi.as_deref()
    }

    /// True if this logical offset is outside the interior of a shaped cluster.
    pub fn is_cluster_boundary(&self, column: usize) -> bool {
        let next = self.clusters.partition_point(|range| range.end <= column);
        self.clusters
            .get(next)
            .is_none_or(|range| column <= range.start)
    }

    /// Row-relative visual spans for a logical range of characters.
    pub fn visual_spans(&self, start: usize, end: usize) -> Vec<Range<f32>> {
        let start = start.min(self.glyphs.len());
        let end = end.clamp(start, self.glyphs.len());
        let Some(bidi) = self.bidi() else {
            return vec![self.x_offset(CharIndex(start))..self.x_offset(CharIndex(end))];
        };
        let mut spans: Vec<Range<f32>> = Vec::new();
        for &i in &bidi.visual {
            if !(start..end).contains(&i) {
                continue;
            }
            let glyph = &self.glyphs[i];
            if glyph.advance_width <= 0.0 {
                continue;
            }
            if let Some(last) = spans
                .last_mut()
                .filter(|last| glyph.pos.x <= last.end + 0.5)
            {
                last.end = last.end.max(glyph.max_x());
            } else {
                spans.push(glyph.pos.x..glyph.max_x());
            }
        }
        spans
    }

    #[inline]
    pub fn height(&self) -> f32 {
        self.size.y
    }
}

impl PlacedRow {
    #[inline]
    pub fn min_y(&self) -> f32 {
        self.rect().top()
    }

    #[inline]
    pub fn max_y(&self) -> f32 {
        self.rect().bottom()
    }

    /// Includes the implicit `\n` after the [`PlacedRow`], if any.
    #[inline]
    pub fn char_count_including_newline(&self) -> CharIndex {
        CharIndex(self.row.glyphs.len() + (self.ends_with_newline as usize))
    }
}

impl Galley {
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.job.is_empty()
    }

    /// The full, non-elided text of the input job.
    #[inline]
    pub fn text(&self) -> &str {
        &self.job.text
    }

    #[inline]
    pub fn size(&self) -> Vec2 {
        self.rect.size()
    }

    /// This is the size that a non-wrapped, non-truncated, non-justified version of the text
    /// would have.
    ///
    /// Useful for advanced layouting.
    #[inline]
    pub fn intrinsic_size(&self) -> Vec2 {
        // We do the rounding here instead of in `round_output_to_gui` so that rounding
        // errors don't accumulate when concatenating multiple galleys.
        if self.job.round_output_to_gui {
            self.intrinsic_size.round_ui()
        } else {
            self.intrinsic_size
        }
    }

    pub(crate) fn round_output_to_gui(&mut self) {
        for placed_row in &mut self.rows {
            // Optimization: only call `make_mut` if necessary (can cause a deep clone)
            let rounded_size = placed_row.row.size.round_ui();
            if placed_row.row.size != rounded_size {
                Arc::make_mut(&mut placed_row.row).size = rounded_size;
            }
        }

        let rect = &mut self.rect;

        let did_exceed_wrap_width_by_a_lot = rect.width() > self.job.wrap.max_width + 1.0;

        *rect = rect.round_ui();

        if did_exceed_wrap_width_by_a_lot {
            // If the user picked a too aggressive wrap width (e.g. more narrow than any individual glyph),
            // we should let the user know by reporting that our width is wider than the wrap width.
        } else {
            // Make sure we don't report being wider than the wrap width the user picked:
            rect.max.x = rect
                .max
                .x
                .at_most(rect.min.x + self.job.wrap.max_width)
                .floor_ui();
        }
    }

    /// Append each galley under the previous one.
    pub fn concat(job: Arc<LayoutJob>, galleys: &[Arc<Self>], pixels_per_point: f32) -> Self {
        profiling::function_scope!();

        let mut merged_galley = Self {
            cursor_cache: Default::default(),
            job,
            rows: Vec::new(),
            elided: false,
            rect: Rect::ZERO,
            mesh_bounds: Rect::NOTHING,
            num_vertices: 0,
            num_indices: 0,
            pixels_per_point,
            intrinsic_size: Vec2::ZERO,
        };

        for (i, galley) in galleys.iter().enumerate() {
            let current_y_offset = merged_galley.rect.height();
            let is_last_galley = i + 1 == galleys.len();

            merged_galley
                .rows
                .extend(galley.rows.iter().enumerate().map(|(row_idx, placed_row)| {
                    let new_pos = placed_row.pos + current_y_offset * Vec2::Y;
                    let new_pos = new_pos.round_to_pixels(pixels_per_point);
                    merged_galley.mesh_bounds |=
                        placed_row.visuals.mesh_bounds.translate(new_pos.to_vec2());
                    merged_galley.rect |= Rect::from_min_size(new_pos, placed_row.size);

                    let mut ends_with_newline = placed_row.ends_with_newline;
                    let is_last_row_in_galley = row_idx + 1 == galley.rows.len();
                    // Since we remove the `\n` when splitting rows, we need to add it back here
                    ends_with_newline |= !is_last_galley && is_last_row_in_galley;
                    super::PlacedRow {
                        pos: new_pos,
                        row: Arc::clone(&placed_row.row),
                        ends_with_newline,
                    }
                }));

            merged_galley.num_vertices += galley.num_vertices;
            merged_galley.num_indices += galley.num_indices;
            // Note that if `galley.elided` is true this will be the last `Galley` in
            // the vector and the loop will end.
            merged_galley.elided |= galley.elided;
            merged_galley.intrinsic_size.x =
                f32::max(merged_galley.intrinsic_size.x, galley.intrinsic_size.x);
            merged_galley.intrinsic_size.y += galley.intrinsic_size.y;
        }

        if merged_galley.job.round_output_to_gui {
            merged_galley.round_output_to_gui();
        }

        merged_galley
    }
}

impl AsRef<str> for Galley {
    #[inline]
    fn as_ref(&self) -> &str {
        self.text()
    }
}

impl core::borrow::Borrow<str> for Galley {
    #[inline]
    fn borrow(&self) -> &str {
        self.text()
    }
}

impl core::ops::Deref for Galley {
    type Target = str;
    #[inline]
    fn deref(&self) -> &str {
        self.text()
    }
}

// ----------------------------------------------------------------------------

/// ## Physical positions
impl Galley {
    /// Zero-width rect past the last character.
    fn end_pos(&self) -> Rect {
        if let Some(row) = self.rows.last() {
            let x = row.rect().right();
            Rect::from_min_max(pos2(x, row.min_y()), pos2(x, row.max_y()))
        } else {
            // Empty galley
            Rect::from_min_max(pos2(0.0, 0.0), pos2(0.0, 0.0))
        }
    }

    /// Returns a 0-width Rect.
    pub fn pos_from_layout_cursor(&self, layout_cursor: &LayoutCursor) -> Rect {
        let Some(row) = self.rows.get(layout_cursor.row) else {
            return self.end_pos();
        };

        let x = row.x_offset(layout_cursor.column) + row.pos.x;
        Rect::from_min_max(pos2(x, row.min_y()), pos2(x, row.max_y()))
    }

    /// Returns a 0-width Rect.
    pub fn pos_from_cursor(&self, cursor: CCursor) -> Rect {
        let layout = self.layout_from_cursor(cursor);
        let mut rect = self.pos_from_layout_cursor(&layout);
        if cursor.prefer_next_character
            && let Some(row) = self.rows.get(layout.row)
            && let Some(x) = row.split_caret_x(layout.column)
        {
            rect.min.x = row.pos.x + x;
            rect.max.x = rect.min.x;
        }
        rect
    }

    /// Caret nearest `x` in galley coordinates on the given visual row.
    pub fn cursor_at_row_x(&self, row: usize, x: f32) -> CCursor {
        let placed = &self.rows[row];
        let x = x - placed.pos.x;
        let (column, next_character) = if placed.bidi().is_some() {
            placed.caret_at(x)
        } else {
            (CharIndex(self.column_at(row, x)), false)
        };
        let mut cursor = self.cursor_from_layout(LayoutCursor { row, column });
        cursor.prefer_next_character = next_character && placed.split_caret_x(column).is_some();
        cursor
    }

    /// Cursor at the given position within the galley.
    ///
    /// A cursor above the galley is considered
    /// same as a cursor at the start,
    /// and a cursor below the galley is considered
    /// same as a cursor at the end.
    /// This allows implementing text-selection by dragging above/below the galley.
    pub fn cursor_from_pos(&self, pos: Vec2) -> CCursor {
        // Vertical margin around galley improves text selection UX
        const VMARGIN: f32 = 5.0;

        if let Some(first_row) = self.rows.first()
            && pos.y < first_row.min_y() - VMARGIN
        {
            return self.begin();
        }
        if let Some(last_row) = self.rows.last()
            && last_row.max_y() + VMARGIN < pos.y
        {
            return self.end();
        }

        let hit = |i| self.cursor_at_row_x(i, pos.x);
        if self.cursor_index().disjoint && pos.y.is_finite() && !self.rows.is_empty() {
            let next = self.rows.partition_point(|row| row.max_y() < pos.y);
            let earliest_at_end = |row: usize| {
                let end = self.rows[row].max_y();
                self.rows.partition_point(|other| other.max_y() < end)
            };
            return match (next.checked_sub(1), self.rows.get(next)) {
                (Some(prev), Some(row))
                    if pos.y < row.min_y()
                        && pos.y - self.rows[prev].max_y() <= row.min_y() - pos.y =>
                {
                    hit(earliest_at_end(prev))
                }
                (_, Some(_)) => hit(next),
                (Some(prev), None) => hit(earliest_at_end(prev)),
                _ => CCursor::default(),
            };
        }
        let mut best = f32::INFINITY;
        let mut cursor = CCursor::default();
        for (i, row) in self.rows.iter().enumerate() {
            let within = row.min_y() <= pos.y && pos.y <= row.max_y();
            let distance = (row.min_y() - pos.y).abs().min((row.max_y() - pos.y).abs());
            if within {
                return hit(i);
            }
            if distance < best {
                best = distance;
                cursor = hit(i);
            }
        }
        cursor
    }
}

/// ## Cursor positions
impl Galley {
    /// Cursor to the first character.
    ///
    /// This is the same as [`CCursor::default`].
    #[inline]
    #[expect(clippy::unused_self)]
    pub fn begin(&self) -> CCursor {
        CCursor::default()
    }

    /// Cursor to one-past last character.
    pub fn end(&self) -> CCursor {
        CCursor {
            index: CharIndex(self.cursor_index().end.start),
            prefer_next_row: !self.rows.is_empty(),
            prefer_next_character: false,
        }
    }
}

/// ## Cursor conversions
impl Galley {
    // The returned cursor is clamped.
    pub fn layout_from_cursor(&self, cursor: CCursor) -> LayoutCursor {
        let index = self.cursor_index();
        let mut low = 0;
        let mut high = self.rows.len();
        while low < high {
            let row = low + (high - low) / 2;
            let end = index.rows[row].start + self.rows[row].glyphs.len();
            if end < cursor.index.0
                || (end == cursor.index.0
                    && cursor.prefer_next_row
                    && !self.rows[row].ends_with_newline)
            {
                low = row + 1;
            } else {
                high = row;
            }
        }
        if let Some(at) = index.rows.get(low) {
            LayoutCursor {
                row: low,
                column: CharIndex(cursor.index.0 - at.start),
            }
        } else if let Some(last_row) = self.rows.last() {
            LayoutCursor {
                row: self.rows.len() - 1,
                column: last_row.char_count_including_newline(),
            }
        } else {
            LayoutCursor::default()
        }
    }

    /// Convert a row-relative cursor to its logical character offset.
    pub fn cursor_from_layout(&self, layout_cursor: LayoutCursor) -> CCursor {
        let Some(row) = self.rows.get(layout_cursor.row) else {
            return self.end();
        };
        let count = row.char_count_excluding_newline();
        CCursor {
            index: CharIndex(self.row_start(layout_cursor.row)) + layout_cursor.column.min(count),
            prefer_next_row: layout_cursor.column < count,
            prefer_next_character: false,
        }
    }
}

/// ## Cursor positions
impl Galley {
    #[expect(clippy::unused_self)]
    pub fn cursor_left_one_character(&self, cursor: &CCursor) -> CCursor {
        if cursor.index == CharIndex::ZERO {
            Default::default()
        } else {
            CCursor {
                index: cursor.index - 1,
                prefer_next_row: true, // default to this when navigating. It is more often useful to put cursor at the beginning of a row than at the end.
                prefer_next_character: false,
            }
        }
    }

    pub fn cursor_right_one_character(&self, cursor: &CCursor) -> CCursor {
        CCursor {
            index: (cursor.index + 1).min(self.end().index),
            prefer_next_row: true, // default to this when navigating. It is more often useful to put cursor at the beginning of a row than at the end.
            prefer_next_character: false,
        }
    }

    pub fn clamp_cursor(&self, cursor: &CCursor) -> CCursor {
        let layout = self.layout_from_cursor(*cursor);
        let mut clamped = self.cursor_from_layout(layout);
        clamped.prefer_next_character =
            clamped.index == cursor.index && cursor.prefer_next_character;
        clamped
    }

    pub fn cursor_up_one_row(
        &self,
        cursor: &CCursor,
        h_pos: Option<f32>,
    ) -> (CCursor, Option<f32>) {
        let layout_cursor = self.layout_from_cursor(*cursor);
        let h_pos = h_pos.unwrap_or_else(|| self.pos_from_cursor(*cursor).center().x);
        if layout_cursor.row == 0 {
            (CCursor::default(), None)
        } else {
            let new_row = layout_cursor.row - 1;

            (self.cursor_at_row_x(new_row, h_pos), Some(h_pos))
        }
    }

    pub fn cursor_down_one_row(
        &self,
        cursor: &CCursor,
        h_pos: Option<f32>,
    ) -> (CCursor, Option<f32>) {
        let layout_cursor = self.layout_from_cursor(*cursor);
        let h_pos = h_pos.unwrap_or_else(|| self.pos_from_cursor(*cursor).center().x);
        if layout_cursor.row + 1 < self.rows.len() {
            let new_row = layout_cursor.row + 1;

            (self.cursor_at_row_x(new_row, h_pos), Some(h_pos))
        } else {
            (self.end(), None)
        }
    }

    pub fn cursor_begin_of_row(&self, cursor: &CCursor) -> CCursor {
        let layout_cursor = self.layout_from_cursor(*cursor);
        self.cursor_from_layout(LayoutCursor {
            row: layout_cursor.row,
            column: CharIndex::ZERO,
        })
    }

    pub fn cursor_end_of_row(&self, cursor: &CCursor) -> CCursor {
        let layout_cursor = self.layout_from_cursor(*cursor);
        self.cursor_from_layout(LayoutCursor {
            row: layout_cursor.row,
            column: self.rows[layout_cursor.row].char_count_excluding_newline(),
        })
    }

    pub fn cursor_begin_of_paragraph(&self, cursor: &CCursor) -> CCursor {
        let mut layout_cursor = self.layout_from_cursor(*cursor);
        layout_cursor.column = CharIndex::ZERO;

        loop {
            let prev_row = layout_cursor
                .row
                .checked_sub(1)
                .and_then(|row| self.rows.get(row));

            let Some(prev_row) = prev_row else {
                // This is the first row
                break;
            };

            if prev_row.ends_with_newline {
                break;
            }

            layout_cursor.row -= 1;
        }

        self.cursor_from_layout(layout_cursor)
    }

    pub fn cursor_end_of_paragraph(&self, cursor: &CCursor) -> CCursor {
        let mut layout_cursor = self.layout_from_cursor(*cursor);
        loop {
            let row = &self.rows[layout_cursor.row];
            if row.ends_with_newline || layout_cursor.row == self.rows.len() - 1 {
                layout_cursor.column = row.char_count_excluding_newline();
                break;
            }

            layout_cursor.row += 1;
        }

        self.cursor_from_layout(layout_cursor)
    }
}
