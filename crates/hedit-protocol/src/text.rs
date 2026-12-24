//! Text coordinates shared by built-in, brokered and extension language services.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Position {
    pub line: u32,
    pub character: u32,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Range {
    pub start: Position,
    pub end: Position,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Encoding {
    Utf8,
    #[default]
    Utf16,
    Utf32,
}
impl Encoding {
    pub fn parse(value: Option<&str>) -> Result<Self, String> {
        match value.unwrap_or("utf-16") {
            "utf-8" => Ok(Self::Utf8),
            "utf-16" => Ok(Self::Utf16),
            "utf-32" => Ok(Self::Utf32),
            other => Err(format!("Unsupported LSP position encoding: {other}")),
        }
    }
    pub fn width(self, ch: char) -> usize {
        match self {
            Self::Utf8 => ch.len_utf8(),
            Self::Utf16 => ch.len_utf16(),
            Self::Utf32 => 1,
        }
    }
    pub fn position(self, text: &str, scalar: usize) -> Result<Position, String> {
        let (byte, position) = points(self, text)
            .nth(scalar)
            .ok_or("Cursor is outside the document.")?;
        if !boundary(text, byte) {
            return Err("Cursor splits a CRLF line ending.".into());
        }
        Ok(position)
    }
    /// Reject split UTF-8 scalars, UTF-16 surrogates, and out-of-range positions.
    /// CRLF is one line break; its CR is never part of the content column.
    pub fn byte(self, text: &str, p: Position) -> Result<usize, String> {
        let mut start = 0;
        for _ in 0..p.line {
            start += text[start..]
                .find('\n')
                .ok_or("LSP line is outside the document.")?
                + 1;
        }
        let end = text[start..]
            .find('\n')
            .map_or(text.len(), |n| start + n + 1);
        self.byte_in_line(&text[start..end], p.character)
            .map(|byte| start + byte)
    }

    /// Convert a column within one line, including an optional line break.
    pub fn byte_in_line(self, line: &str, column: u32) -> Result<usize, String> {
        let line = line_content(line);
        let mut units = 0;
        for (at, ch) in line.char_indices() {
            if units == column as usize {
                return Ok(at);
            }
            units += self.width(ch);
            if units > column as usize {
                return Err("LSP position splits a Unicode character.".into());
            }
        }
        if units == column as usize {
            Ok(line.len())
        } else {
            Err("LSP column is outside the line.".into())
        }
    }
}

pub fn line_content(line: &str) -> &str {
    line.strip_suffix("\r\n")
        .or_else(|| line.strip_suffix('\n'))
        .unwrap_or(line)
}

/// A UTF-8 scalar boundary that also keeps CRLF line endings intact.
pub fn boundary(text: &str, byte: usize) -> bool {
    text.is_char_boundary(byte)
        && !(byte > 0 && text.as_bytes().get(byte - 1..=byte) == Some(b"\r\n"))
}

// Include the CRLF interior so the unindexed conversion can count every
// scalar. Consumers of the index exclude that interior coordinate.
fn points(encoding: Encoding, text: &str) -> impl Iterator<Item = (usize, Position)> + '_ {
    let mut position = Position::default();
    text.char_indices()
        .chain(std::iter::once((text.len(), '\0')))
        .map(move |(byte, ch)| {
            let at = position;
            if ch == '\n' {
                position.line += 1;
                position.character = 0;
            } else {
                position.character += encoding.width(ch) as u32;
            }
            (byte, at)
        })
}

pub struct PositionIndex {
    points: Vec<(usize, Position)>,
}

impl PositionIndex {
    pub fn new(encoding: Encoding, text: &str) -> Self {
        Self {
            points: points(encoding, text)
                .filter(|(byte, _)| boundary(text, *byte))
                .collect(),
        }
    }

    pub fn position(&self, byte: usize) -> Option<Position> {
        let at = self.points.binary_search_by_key(&byte, |p| p.0).ok()?;
        Some(self.points[at].1)
    }

    pub fn byte(&self, position: Position) -> Option<usize> {
        let key = (position.line, position.character);
        let at = self
            .points
            .binary_search_by_key(&key, |(_, p)| (p.line, p.character))
            .ok()?;
        Some(self.points[at].0)
    }
}
