//! Indexed UTF-8/UTF-16 conversion with no surrogate or CRLF splits.
use crate::Error;
use hedit_protocol::text::{Encoding, Position, PositionIndex};

pub(crate) struct Positions(PositionIndex);

impl Positions {
    pub(crate) fn new(text: &str) -> Self {
        Self(PositionIndex::new(Encoding::Utf16, text))
    }
    pub(crate) fn position(&self, byte: usize) -> Result<(usize, usize), Error> {
        let position = self.0.position(byte).ok_or(Error::Request)?;
        Ok((position.line as usize, position.character as usize))
    }
    pub(crate) fn offset(&self, line: usize, column: usize) -> Result<usize, Error> {
        self.0
            .byte(Position {
                line: line.try_into().map_err(|_| Error::Request)?,
                character: column.try_into().map_err(|_| Error::Request)?,
            })
            .ok_or(Error::Request)
    }
}
pub fn utf16_position(text: &str, byte: usize) -> Result<(usize, usize), Error> {
    Positions::new(text).position(byte)
}
pub fn utf16_offset(text: &str, line: usize, column: usize) -> Result<usize, Error> {
    Positions::new(text).offset(line, column)
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::sdk;
    #[test]
    fn indexed_units_match_independent_slices_and_reject_split_pairs() {
        for text in ["", "λ\r\n東京🦀\n", "e\u{301}\r", "🦀\r\n\n"] {
            let index = Positions::new(text);
            for (byte, _) in text
                .char_indices()
                .chain(std::iter::once((text.len(), '\0')))
            {
                if !sdk::boundary(text, byte) {
                    assert!(index.position(byte).is_err());
                    continue;
                }
                let before = &text[..byte];
                let line = before.bytes().filter(|b| *b == b'\n').count();
                let start = before.rfind('\n').map_or(0, |n| n + 1);
                let column = text[start..byte].encode_utf16().count();
                assert_eq!(index.position(byte).unwrap(), (line, column));
                assert_eq!(index.offset(line, column).unwrap(), byte);
            }
        }
        assert!(utf16_offset("🦀", 0, 1).is_err());
        assert!(utf16_position("\r\n", 1).is_err());
        assert!(utf16_offset("x\r\n", 0, 2).is_err());
    }
}
