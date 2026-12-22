//! Explicit, lossless decoding and encoding. Legacy encodings are never guessed.
pub const LABELS: &[&str] = &[
    "UTF-8",
    "UTF-16LE",
    "UTF-16BE",
    "windows-1252",
    "ISO-8859-1",
    "Shift_JIS",
    "GBK",
];
pub fn canonical(label: &str) -> Result<&'static str, String> {
    let label = label.trim_ascii();
    const LATIN1: &[&str] = &[
        "ISO-8859-1",
        "ISO_8859-1",
        "ISO_8859-1:1987",
        "ISO8859-1",
        "ISO-IR-100",
        "Latin1",
        "L1",
        "IBM819",
        "CP819",
        "csISOLatin1",
    ];
    if LATIN1.iter().any(|alias| label.eq_ignore_ascii_case(alias)) {
        return Ok("ISO-8859-1");
    }
    encoding_rs::Encoding::for_label_no_replacement(label.as_bytes())
        .map(|e| e.name())
        .ok_or_else(|| "Unknown encoding.".into())
}
pub const DECODE_LIMIT: u64 = 32 * 1024 * 1024;
pub(crate) const UTF8_BOM: &[u8] = &[0xef, 0xbb, 0xbf];
pub(crate) const LEADING_MARK_ERROR: &str =
    "Enable the byte order mark to preserve the leading U+FEFF character when reopening.";

pub fn decode(bytes: &[u8], label: &str) -> Result<(String, bool), String> {
    if canonical(label)? == "ISO-8859-1" {
        if bytes.contains(&0) {
            return Err("This looks like a binary file.".into());
        }
        let text: String = bytes.iter().map(|&b| char::from(b)).collect();
        if text.len() as u64 > DECODE_LIMIT {
            return Err("Decoded text exceeds 32 MiB.".into());
        }
        return Ok((text, false));
    }
    let encoding = encoding_rs::Encoding::for_label(label.as_bytes()).ok_or("Unknown encoding.")?;
    let bom = (encoding == encoding_rs::UTF_8 && bytes.starts_with(UTF8_BOM))
        || (encoding == encoding_rs::UTF_16LE && bytes.starts_with(&[0xff, 0xfe]))
        || (encoding == encoding_rs::UTF_16BE && bytes.starts_with(&[0xfe, 0xff]));
    let prefix = if bom {
        if encoding == encoding_rs::UTF_8 {
            3
        } else {
            2
        }
    } else {
        0
    };
    let text = encoding
        .decode_without_bom_handling_and_without_replacement(&bytes[prefix..])
        .ok_or_else(|| format!("Invalid {label} text; choose the correct encoding."))?;
    if text.contains('\0') {
        return Err("This looks like a binary file.".into());
    }
    if text.len() as u64 > DECODE_LIMIT {
        return Err("Decoded text exceeds 32 MiB.".into());
    }
    Ok((text.into_owned(), bom))
}

pub fn detect(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(&[0xff, 0xfe]) {
        "UTF-16LE"
    } else if bytes.starts_with(&[0xfe, 0xff]) {
        "UTF-16BE"
    } else {
        "UTF-8"
    }
}

/// Read a regular source file within its byte budget and decode its detected encoding.
pub fn read_detected(path: &std::path::Path, limit: u64) -> Result<String, String> {
    let bytes = crate::file_io::open_regular(path)
        .and_then(|file| crate::file_io::read_bounded(file, limit))
        .map_err(|error| error.to_string())?;
    decode(&bytes, detect(&bytes)).map(|(text, _)| text)
}

pub fn encode(text: &str, label: &str, bom: bool) -> Result<Vec<u8>, String> {
    if text.contains('\0') {
        return Err("Text files cannot contain NUL characters.".into());
    }
    if canonical(label)? == "ISO-8859-1" {
        return text
            .chars()
            .map(|c| {
                u8::try_from(c as u32).map_err(|_| {
                    "Some characters cannot be represented in ISO-8859-1; choose UTF-8.".into()
                })
            })
            .collect();
    }
    let encoding = encoding_rs::Encoding::for_label(label.as_bytes()).ok_or("Unknown encoding.")?;
    let utf16 = encoding == encoding_rs::UTF_16LE || encoding == encoding_rs::UTF_16BE;
    if !bom && (encoding == encoding_rs::UTF_8 || utf16) && text.starts_with('\u{feff}') {
        return Err(LEADING_MARK_ERROR.into());
    }
    if utf16 {
        let mut out = Vec::with_capacity(text.len() * 2 + 2);
        if bom {
            out.extend_from_slice(if encoding == encoding_rs::UTF_16LE {
                &[0xff, 0xfe]
            } else {
                &[0xfe, 0xff]
            });
        }
        for ch in text.encode_utf16() {
            out.extend_from_slice(&if encoding == encoding_rs::UTF_16LE {
                ch.to_le_bytes()
            } else {
                ch.to_be_bytes()
            });
        }
        return Ok(out);
    }
    let (bytes, _, errors) = encoding.encode(text);
    if errors
        || (encoding != encoding_rs::UTF_8
            && encoding
                .decode_without_bom_handling_and_without_replacement(&bytes)
                .is_none_or(|decoded| decoded != text))
    {
        return Err(format!(
            "Some characters cannot be represented in {label}; choose UTF-8."
        ));
    }
    let mut out = Vec::new();
    if bom && encoding == encoding_rs::UTF_8 {
        out.extend_from_slice(UTF8_BOM);
    }
    out.extend_from_slice(&bytes);
    Ok(out)
}
