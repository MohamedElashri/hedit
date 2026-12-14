//! Bounded nbformat views and byte edits. The document owns the original JSON.
use serde::de::{Error as _, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::value::RawValue;
use sha2::{Digest, Sha256};
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    fmt,
    ops::Range,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

pub const MAX_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_CELLS: usize = 10_000;
pub const MAX_SOURCE_BYTES: usize = 512 * 1024;
pub const DIFF_PAGE_SIZE: usize = 24;
const MAX_HUNK_BYTES: usize = 768;

pub const EMPTY: &str =
    "{\n  \"cells\": [],\n  \"metadata\": {},\n  \"nbformat\": 4,\n  \"nbformat_minor\": 5\n}\n";

pub fn is_notebook(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("ipynb"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Code,
    Markdown,
    Raw,
    Unknown,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Code => "Code",
            Self::Markdown => "Markdown",
            Self::Raw => "Raw",
            Self::Unknown => "Unknown cell",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Cell {
    pub kind: Kind,
    pub id: Option<String>,
    pub source: String,
    pub outputs: Option<Range<usize>>,
    pub attachments: Option<Range<usize>>,
    pub execution_count: Option<u64>,
    span: Range<usize>,
    source_span: Range<usize>,
    source_array: bool,
    unknown_kind: Option<String>,
    metadata: Option<Range<usize>>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Notebook {
    pub cells: Vec<Cell>,
    pub language: Option<String>,
    pub minor: u64,
    size: usize,
    cells_span: Range<usize>,
    metadata: Option<Range<usize>>,
    crlf: bool,
    ids: HashMap<String, usize>,
    duplicate_ids: HashSet<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    raw_sources: Option<Vec<String>>,
}

#[derive(Debug)]
pub struct Edit {
    pub range: Range<usize>,
    pub text: String,
}

#[derive(Deserialize)]
struct FileFields<'a> {
    nbformat: u64,
    nbformat_minor: u64,
    #[serde(borrow)]
    cells: &'a RawValue,
    #[serde(borrow)]
    metadata: Option<&'a RawValue>,
}

#[derive(Deserialize)]
struct CellFields<'a> {
    cell_type: String,
    #[serde(borrow)]
    id: Option<&'a RawValue>,
    #[serde(borrow)]
    source: &'a RawValue,
    #[serde(borrow)]
    metadata: Option<&'a RawValue>,
    #[serde(borrow)]
    outputs: Option<&'a RawValue>,
    #[serde(borrow)]
    attachments: Option<&'a RawValue>,
    #[serde(borrow)]
    execution_count: Option<&'a RawValue>,
}

/// Count before growing a collection, including inputs with millions of tiny tokens.
struct RawList<'a, const LIMIT: usize>(Vec<&'a RawValue>);

impl<'de, const LIMIT: usize> Deserialize<'de> for RawList<'de, LIMIT> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct List<const LIMIT: usize>;
        impl<'de, const LIMIT: usize> Visitor<'de> for List<LIMIT> {
            type Value = RawList<'de, LIMIT>;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(formatter, "an array with at most {LIMIT} entries")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut values = Vec::new();
                while let Some(value) = seq.next_element()? {
                    if values.len() == LIMIT {
                        return Err(A::Error::custom("Notebook array exceeds the entry limit."));
                    }
                    values.push(value);
                }
                Ok(RawList(values))
            }
        }
        deserializer.deserialize_seq(List::<LIMIT>)
    }
}

fn decode<'a, T: Deserialize<'a>>(text: &'a str) -> Result<T, String> {
    serde_json::from_str(text).map_err(|error| error.to_string())
}

fn file_fields(text: &str) -> Result<FileFields<'_>, String> {
    if text.len() > MAX_BYTES {
        return Err("The notebook exceeds the 8 MiB cell view limit.".into());
    }
    check_depth(text)?;
    let fields: FileFields<'_> = decode(text.strip_prefix('\u{feff}').unwrap_or(text))?;
    if fields.nbformat != 4 {
        return Err("The cell view supports nbformat 4 notebooks.".into());
    }
    Ok(fields)
}

fn cell_kind(name: &str) -> Kind {
    match name {
        "code" => Kind::Code,
        "markdown" => Kind::Markdown,
        "raw" => Kind::Raw,
        _ => Kind::Unknown,
    }
}

struct CellSource(String);

impl<'de> Deserialize<'de> for CellSource {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Source;
        impl<'de> Visitor<'de> for Source {
            type Value = CellSource;

            fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
                out.write_str("a cell source string or array of strings")
            }

            fn visit_str<E: serde::de::Error>(self, source: &str) -> Result<CellSource, E> {
                Ok(CellSource(source.into()))
            }

            fn visit_string<E: serde::de::Error>(self, source: String) -> Result<CellSource, E> {
                Ok(CellSource(source))
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut lines: A) -> Result<CellSource, A::Error> {
                #[derive(Deserialize)]
                struct Line<'a>(#[serde(borrow)] Cow<'a, str>);

                let mut joined = String::new();
                let mut count = 0;
                while let Some(Line(line)) = lines.next_element()? {
                    if count == MAX_SOURCE_BYTES {
                        return Err(A::Error::custom("Cell source exceeds the line limit."));
                    }
                    joined.push_str(&line);
                    count += 1;
                }
                Ok(CellSource(joined))
            }
        }
        deserializer.deserialize_any(Source)
    }
}

fn span(text: &str, value: &RawValue) -> Range<usize> {
    // RawValue borrows this exact input, including JSON escape bytes.
    let raw = value.get();
    let start = raw.as_ptr() as usize - text.as_ptr() as usize;
    start..start + raw.len()
}

fn fingerprint(
    value: Option<&str>,
    normalize: impl FnOnce(&mut serde_json::Value),
) -> Option<[u8; 32]> {
    let raw = value?;
    // Keep large payloads borrowed, including inline image data. The small
    // values benefit from key ordering and normalization of known fields.
    if raw.len() <= 64 * 1024 {
        if let Ok(mut value) = decode::<serde_json::Value>(raw) {
            normalize(&mut value);
            if let Ok(encoded) = serde_json::to_vec(&value) {
                return Some(Sha256::digest(encoded).into());
            }
        }
    }
    let bytes = raw.as_bytes();
    let mut digest = Sha256::new();
    let (mut start, mut index) = (0, 0);
    while index < bytes.len() {
        match bytes[index] {
            b'"' => {
                // Skip string bodies in chunks. Large embedded images rarely
                // contain an escape and should be scanned only once here.
                index += 1;
                while let Some(next) = bytes
                    .get(index..)
                    .and_then(|tail| memchr::memchr2(b'"', b'\\', tail))
                {
                    index += next;
                    if bytes[index] == b'"' {
                        break;
                    }
                    index += 2;
                }
            }
            b' ' | b'\t' | b'\r' | b'\n' => {
                if start != index {
                    digest.update(&bytes[start..index]);
                }
                start = index + 1;
            }
            _ => {}
        }
        index += 1;
    }
    digest.update(&bytes[start..]);
    Some(digest.finalize().into())
}

fn normalize_multiline(value: &mut serde_json::Value) {
    if let Some(lines) = value.as_array() {
        if lines.iter().all(serde_json::Value::is_string) {
            *value = lines
                .iter()
                .filter_map(serde_json::Value::as_str)
                .collect::<String>()
                .into();
        }
    }
}

fn normalize_mime_bundle(value: &mut serde_json::Value) {
    if let Some(bundle) = value.as_object_mut() {
        for (mime, data) in bundle {
            if mime.starts_with("text/")
                || matches!(
                    mime.as_str(),
                    "image/svg+xml" | "image/png" | "image/jpeg" | "application/javascript"
                )
            {
                normalize_multiline(data);
            }
        }
    }
}

fn normalize_outputs(value: &mut serde_json::Value) {
    if let Some(outputs) = value.as_array_mut() {
        for output in outputs {
            if let Some(text) = output.get_mut("text") {
                normalize_multiline(text);
            }
            if let Some(data) = output.get_mut("data") {
                normalize_mime_bundle(data);
            }
        }
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
}

fn normalize_attachments(value: &mut serde_json::Value) {
    if let Some(attachments) = value.as_object_mut() {
        for bundle in attachments.values_mut() {
            normalize_mime_bundle(bundle);
        }
    }
}

fn field_changed(
    before: Option<&str>,
    after: Option<&str>,
    normalize: fn(&mut serde_json::Value),
) -> bool {
    // Image-heavy source edits normally leave these exact bytes unchanged.
    before != after && fingerprint(before, normalize) != fingerprint(after, normalize)
}

fn field<'a>(text: Option<&'a str>, range: Option<&Range<usize>>) -> Option<&'a str> {
    text.zip(range).map(|(text, range)| &text[range.clone()])
}

impl Notebook {
    pub fn parse(text: &str) -> Result<Self, String> {
        Self::parse_for(text, None)
    }

    fn parse_for(text: &str, review: Option<&AtomicBool>) -> Result<Self, String> {
        let fields = file_fields(text)?;
        let raw: RawList<'_, MAX_CELLS> = decode(fields.cells.get())?;
        let mut cells = Vec::with_capacity(raw.0.len());
        for value in raw.0 {
            if review.is_some_and(|stop| stop.load(Ordering::Relaxed)) {
                return Err("Notebook review cancelled.".into());
            }
            let cell: CellFields<'_> = decode(value.get())?;
            let kind = cell_kind(&cell.cell_type);
            let id = cell
                .id
                .and_then(|id| decode::<String>(id.get()).ok())
                .filter(|id| valid_id(id));
            let source_array = cell.source.get().starts_with('[');
            let CellSource(source) = decode(cell.source.get())?;
            cells.push(Cell {
                id,
                kind,
                source,
                source_array,
                unknown_kind: (kind == Kind::Unknown).then_some(cell.cell_type),
                span: span(text, value),
                source_span: span(text, cell.source),
                outputs: cell
                    .outputs
                    .filter(|value| {
                        value
                            .get()
                            .strip_prefix('[')
                            .and_then(|value| value.strip_suffix(']'))
                            .is_none_or(|contents| !contents.trim().is_empty())
                    })
                    .map(|value| span(text, value)),
                attachments: cell.attachments.map(|value| span(text, value)),
                execution_count: cell
                    .execution_count
                    .and_then(|count| decode(count.get()).ok()),
                metadata: cell.metadata.map(|value| span(text, value)),
            });
        }
        let mut ids = HashSet::new();
        let mut duplicates = HashSet::new();
        for id in cells.iter().filter_map(|cell| cell.id.as_deref()) {
            if !ids.insert(id) {
                duplicates.insert(id.to_owned());
            }
        }
        for cell in &mut cells {
            if cell.id.as_ref().is_some_and(|id| duplicates.contains(id)) {
                cell.id = None;
            }
        }
        let ids = cells
            .iter()
            .enumerate()
            .filter_map(|(index, cell)| Some((cell.id.clone()?, index)))
            .collect();
        #[derive(Deserialize)]
        struct Language {
            name: Option<String>,
            language: Option<String>,
        }
        #[derive(Deserialize)]
        struct Metadata {
            language_info: Option<Language>,
            kernelspec: Option<Language>,
        }
        let language = fields
            .metadata
            .and_then(|value| decode::<Metadata>(value.get()).ok())
            .and_then(|meta| {
                meta.language_info
                    .and_then(|info| info.name)
                    .or_else(|| meta.kernelspec.and_then(|kernel| kernel.language))
            });
        Ok(Self {
            cells,
            language,
            minor: fields.nbformat_minor,
            size: text.len(),
            cells_span: span(text, fields.cells),
            metadata: fields.metadata.map(|value| span(text, value)),
            crlf: text.contains("\r\n"),
            ids,
            duplicate_ids: duplicates,
            raw_sources: None,
        })
    }

    /// Send editable sources and byte ranges without transferring saved outputs.
    pub fn project(text: &str, cancel: &AtomicBool) -> Result<Self, String> {
        let mut notebook = Self::parse_for(text, Some(cancel))?;
        // A source-heavy file is better served by the regular JSON transfer.
        let mut remaining = 512 * 1024usize;
        let mut raw = Vec::with_capacity(notebook.cells.len());
        for cell in &notebook.cells {
            remaining = remaining
                .checked_sub(cell.source_span.len() + cell.source.len())
                .ok_or("Notebook sources exceed the compact view limit.")?;
            raw.push(text[cell.source_span.clone()].to_owned());
        }
        notebook.raw_sources = Some(raw);
        Ok(notebook)
    }

    pub fn validate_projection(&self, len: u64) -> Result<(), String> {
        let valid = |range: &Range<usize>, within: &Range<usize>| {
            within.start <= range.start && range.start <= range.end && range.end <= within.end
        };
        let bounds = 0..self.size;
        if self.size as u64 != len
            || self.size > MAX_BYTES
            || !valid(&self.cells_span, &bounds)
            || self.cells_span.len() < 2
            || self.cells.len() > MAX_CELLS
            || self
                .metadata
                .as_ref()
                .is_some_and(|span| !valid(span, &bounds))
            || self.ids.values().any(|&index| index >= self.cells.len())
        {
            return Err("Invalid SSH notebook projection.".into());
        }
        let raw = self
            .raw_sources
            .as_ref()
            .filter(|raw| raw.len() == self.cells.len())
            .ok_or("Missing SSH notebook sources.")?;
        let mut previous = self.cells_span.start + 1;
        for (cell, raw) in self.cells.iter().zip(raw) {
            if cell.span.start < previous
                || !valid(&cell.span, &self.cells_span)
                || !valid(&cell.source_span, &cell.span)
                || cell.source_span.len() != raw.len()
                || [&cell.outputs, &cell.attachments, &cell.metadata]
                    .into_iter()
                    .flatten()
                    .any(|span| !valid(span, &cell.span))
            {
                return Err("Invalid SSH notebook cell ranges.".into());
            }
            previous = cell.span.end;
        }
        Ok(())
    }

    pub fn projected_source(&self, index: usize) -> Option<&str> {
        self.raw_sources.as_ref()?.get(index).map(String::as_str)
    }

    pub fn source_range(&self, index: usize) -> Option<Range<usize>> {
        self.cells.get(index).map(|cell| cell.source_span.clone())
    }

    pub fn cell_index(&self, id: &str) -> Option<usize> {
        self.ids.get(id).copied()
    }

    pub fn edit_source(&self, index: usize, original: &str, source: &str) -> Result<Edit, String> {
        let cell = self.cells.get(index).ok_or("The cell was removed.")?;
        if cell.kind == Kind::Unknown
            || source.len() > MAX_SOURCE_BYTES
            || original.len() != cell.source_span.len()
        {
            return Err("This cell source cannot be edited in the notebook view.".into());
        }
        let current = if let Some(raw) = self.projected_source(index) {
            raw == original
        } else {
            let CellSource(current) = decode(original)?;
            original.starts_with('[') == cell.source_array && current == cell.source
        };
        if !current {
            return Err("The cell source changed. Reload the notebook and retry.".into());
        }
        if source == cell.source {
            return Ok(Edit {
                range: cell.source_span.end..cell.source_span.end,
                text: String::new(),
            });
        }
        let encoded = if cell.source_array {
            encode_lines(
                original,
                source,
                MAX_BYTES - (self.size - cell.source_span.len()),
            )?
        } else {
            serde_json::to_string(source).map_err(|error| error.to_string())?
        };
        let (prefix, suffix) = shared_edges(original, &encoded);
        self.checked(Edit {
            range: cell.source_span.start + prefix..cell.source_span.end - suffix,
            text: encoded[prefix..encoded.len() - suffix].into(),
        })
    }

    /// Advance the projection after the exact source splice was accepted.
    pub fn apply_source(&mut self, index: usize, edit: &Edit, source: String) {
        if let Some(raw) = &mut self.raw_sources {
            let start = self.cells[index].source_span.start;
            raw[index].replace_range(edit.range.start - start..edit.range.end - start, &edit.text);
        }
        self.cells[index].source = source;
        let delta = edit.text.len() as isize - edit.range.len() as isize;
        if delta == 0 {
            return;
        }
        self.size = self.size.saturating_add_signed(delta);
        self.cells_span.end = self.cells_span.end.saturating_add_signed(delta);
        let shift = |range: &mut Range<usize>| {
            if range.start >= edit.range.end {
                range.start = range.start.saturating_add_signed(delta);
                range.end = range.end.saturating_add_signed(delta);
            }
        };
        if let Some(range) = &mut self.metadata {
            shift(range);
        }
        for (i, cell) in self.cells.iter_mut().enumerate().skip(index) {
            cell.span.end = cell.span.end.saturating_add_signed(delta);
            cell.source_span.end = cell.source_span.end.saturating_add_signed(delta);
            if i != index {
                cell.span.start = cell.span.start.saturating_add_signed(delta);
                cell.source_span.start = cell.source_span.start.saturating_add_signed(delta);
            }
            for range in [&mut cell.outputs, &mut cell.attachments, &mut cell.metadata]
                .into_iter()
                .flatten()
            {
                shift(range);
            }
        }
    }

    pub fn add_cell(&self, after: Option<usize>, kind: Kind, id: &str) -> Result<Edit, String> {
        if self.cells.len() >= MAX_CELLS || kind == Kind::Unknown {
            return Err("The notebook cannot accept another cell.".into());
        }
        // The caller supplies a randomly generated ID. Check it again before writing.
        if self.minor >= 5
            && (!valid_id(id) || self.duplicate_ids.contains(id) || self.ids.contains_key(id))
        {
            return Err("The new cell needs a unique ID.".into());
        }
        let mut cell = serde_json::json!({"cell_type": kind.label().to_ascii_lowercase(), "metadata": {}, "source": []});
        if self.minor >= 5 {
            cell["id"] = id.into();
        }
        if kind == Kind::Code {
            cell["execution_count"] = serde_json::Value::Null;
            cell["outputs"] = serde_json::json!([]);
        }
        let anchor = match after {
            Some(index) => Some(
                self.cells
                    .get(index)
                    .ok_or("The insertion cell was removed.")?,
            ),
            None => self.cells.last(),
        };
        let (at, prefix) = match anchor {
            Some(cell) => (cell.span.end, if self.crlf { ",\r\n  " } else { ",\n  " }),
            None => (self.cells_span.start + 1, ""),
        };
        self.checked(Edit {
            range: at..at,
            text: format!("{prefix}{cell}"),
        })
    }

    pub fn delete_cell(&self, index: usize) -> Result<Edit, String> {
        let cell = self.cells.get(index).ok_or("The cell was removed.")?;
        let range = if let Some(next) = self.cells.get(index + 1) {
            cell.span.start..next.span.start
        } else if let Some(before) = index.checked_sub(1).and_then(|i| self.cells.get(i)) {
            before.span.end..cell.span.end
        } else {
            cell.span.clone()
        };
        Ok(Edit {
            range,
            text: String::new(),
        })
    }

    fn checked(&self, edit: Edit) -> Result<Edit, String> {
        if self.size - edit.range.len() + edit.text.len() > MAX_BYTES {
            return Err("This edit would exceed the notebook size limit.".into());
        }
        Ok(edit)
    }
}

fn check_depth(text: &str) -> Result<(), String> {
    let mut depth = 0usize;
    let mut tail = text.as_bytes();
    while let Some((&byte, rest)) = tail.split_first() {
        tail = rest;
        match byte {
            b'"' => loop {
                let end = memchr::memchr2(b'"', b'\\', tail)
                    .ok_or("The notebook contains an unterminated JSON string.")?;
                let quote = tail[end] == b'"';
                tail = tail
                    .get(end + if quote { 1 } else { 2 }..)
                    .ok_or("The notebook contains an unterminated JSON string.")?;
                if quote {
                    break;
                }
            },
            b'{' | b'[' => {
                depth += 1;
                if depth > 128 {
                    return Err("The notebook exceeds the JSON nesting limit.".into());
                }
            }
            b'}' | b']' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    Ok(())
}

fn append_encoded(text: &mut String, part: &str, limit: usize) -> Result<(), String> {
    if part.len() > limit.saturating_sub(text.len()) {
        return Err("This edit would exceed the notebook size limit.".into());
    }
    text.push_str(part);
    Ok(())
}

fn encode_lines(original: &str, source: &str, limit: usize) -> Result<String, String> {
    let raw: RawList<'_, MAX_SOURCE_BYTES> = decode(original)?;
    if source.is_empty() {
        return Ok("[]".into());
    }
    if raw.0.is_empty() {
        let mut encoded = "[".to_owned();
        for (index, line) in source.split_inclusive('\n').enumerate() {
            if index != 0 {
                append_encoded(&mut encoded, ",", limit)?;
            }
            append_encoded(
                &mut encoded,
                &serde_json::to_string(line).map_err(|error| error.to_string())?,
                limit,
            )?;
        }
        append_encoded(&mut encoded, "]", limit)?;
        return Ok(encoded);
    }
    let first = span(original, raw.0[0]);
    let last = span(original, raw.0[raw.0.len() - 1]);
    let lead = &original[..first.start];
    let tail = &original[last.end..];
    let separator = raw.0.get(1).map_or_else(
        || {
            if lead.contains('\n') {
                format!(",{}", &lead[1..])
            } else {
                ",".into()
            }
        },
        |next| original[first.end..span(original, next).start].into(),
    );
    let mut text = lead.to_owned();
    for (index, line) in source.split_inclusive('\n').enumerate() {
        if index != 0 {
            if let (Some(before), Some(next)) = (raw.0.get(index - 1), raw.0.get(index)) {
                append_encoded(
                    &mut text,
                    &original[span(original, before).end..span(original, next).start],
                    limit,
                )?;
            } else {
                append_encoded(&mut text, &separator, limit)?;
            }
        }
        if let Some(previous) = raw.0.get(index) {
            if decode::<String>(previous.get())? == line {
                append_encoded(&mut text, previous.get(), limit)?;
                continue;
            }
        }
        append_encoded(
            &mut text,
            &serde_json::to_string(line).map_err(|error| error.to_string())?,
            limit,
        )?;
    }
    append_encoded(&mut text, tail, limit)?;
    Ok(text)
}

fn shared_edges(before: &str, after: &str) -> (usize, usize) {
    let mut prefix = before
        .bytes()
        .zip(after.bytes())
        .take_while(|(a, b)| a == b)
        .count();
    while !before.is_char_boundary(prefix) || !after.is_char_boundary(prefix) {
        prefix -= 1;
    }
    let mut suffix = before[prefix..]
        .bytes()
        .rev()
        .zip(after[prefix..].bytes().rev())
        .take_while(|(a, b)| a == b)
        .count();
    while !before.is_char_boundary(before.len() - suffix)
        || !after.is_char_boundary(after.len() - suffix)
    {
        suffix -= 1;
    }
    (prefix, suffix)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChangeKind {
    Added,
    Removed,
    Modified,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CellChange {
    pub old: Option<usize>,
    pub new: Option<usize>,
    pub kind: Kind,
    pub change: ChangeKind,
    pub moved: bool,
    pub outputs: bool,
    pub metadata: bool,
    pub attachments: bool,
    pub execution: bool,
    pub source: bool,
    #[serde(default)]
    pub kind_changed: bool,
    pub before: String,
    pub after: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Review {
    pub identity: [u8; 32],
    pub total: usize,
    pub offset: usize,
    pub metadata: bool,
    #[serde(default)]
    pub raw_changed: bool,
    pub changes: Vec<CellChange>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Outline {
    pub total: usize,
    pub cells: Vec<(Kind, String)>,
}

pub fn outline(text: &str) -> Result<Outline, String> {
    let fields = file_fields(text)?;
    let raw: RawList<'_, MAX_CELLS> = decode(fields.cells.get())?;
    let total = raw.0.len();
    let cells = raw
        .0
        .into_iter()
        .take(24)
        .map(|value| {
            let cell: CellFields<'_> = decode(value.get())?;
            let CellSource(source) = decode(cell.source.get())?;
            let end = source.floor_char_boundary(source.len().min(160));
            Ok((
                cell_kind(&cell.cell_type),
                source[..end].lines().next().unwrap_or("").into(),
            ))
        })
        .collect::<Result<_, String>>()?;
    Ok(Outline { total, cells })
}

fn preview(text: &str) -> String {
    let end = text.floor_char_boundary(text.len().min(MAX_HUNK_BYTES));
    if text.len() == end {
        text.to_owned()
    } else {
        format!("{}\n…", &text[..end])
    }
}

fn source_previews(left: Option<&Cell>, right: Option<&Cell>) -> (String, String) {
    let before = left.map_or("", |cell| cell.source.as_str());
    let after = right.map_or("", |cell| cell.source.as_str());
    let (prefix, _) = shared_edges(before, after);
    let mut starts = before[..prefix].rmatch_indices('\n');
    let start = starts.nth(2).map_or(0, |(at, _)| at + 1);
    // An edit inside one huge line still gets a preview around the edit.
    let start = before.floor_char_boundary(start.max(prefix.saturating_sub(MAX_HUNK_BYTES / 3)));
    let excerpt = |text: &str| {
        if start > 0 {
            format!("…\n{}", preview(&text[start..]))
        } else {
            preview(text)
        }
    };
    (excerpt(before), excerpt(after))
}

/// Match cells before building the requested page. Preview text is bounded per cell.
pub fn review(
    before: Option<&str>,
    after: Option<&str>,
    offset: usize,
    cancel: &AtomicBool,
) -> Result<Review, String> {
    if cancel.load(Ordering::Relaxed) {
        return Err("Notebook review cancelled.".into());
    }
    let mut digest = Sha256::new();
    for side in [before, after] {
        digest.update([u8::from(side.is_some())]);
        digest.update((side.map_or(0, str::len) as u64).to_le_bytes());
        digest.update(side.unwrap_or_default().as_bytes());
    }
    let parse_side = |side: Option<&str>| {
        side.filter(|text| !text.trim_start_matches('\u{feff}').trim().is_empty())
            .map(|text| Notebook::parse_for(text, Some(cancel)))
            .transpose()
    };
    let left = parse_side(before)?;
    let right = parse_side(after)?;
    let old = left
        .as_ref()
        .map_or(&[][..], |notebook| notebook.cells.as_slice());
    let new = right
        .as_ref()
        .map_or(&[][..], |notebook| notebook.cells.as_slice());
    let changed = |a, b, normalize| field_changed(field(before, a), field(after, b), normalize);
    let mut pairs = vec![None; new.len()];
    let mut used = vec![false; old.len()];
    let ids: HashMap<_, _> = old
        .iter()
        .enumerate()
        .filter_map(|(i, cell)| Some((cell.id.as_deref()?, i)))
        .collect();
    for (i, cell) in new.iter().enumerate() {
        if let Some(&j) = cell.id.as_deref().and_then(|id| ids.get(id)) {
            pairs[i] = Some(j);
            used[j] = true;
        }
    }
    let mut exact = HashMap::new();
    for (i, cell) in old.iter().enumerate().filter(|(i, _)| !used[*i]) {
        exact
            .entry((cell.kind, cell.source.as_str()))
            .and_modify(|index| *index = None)
            .or_insert(Some(i));
    }
    let mut unmatched_new = HashMap::new();
    for (i, cell) in new.iter().enumerate().filter(|(i, _)| pairs[*i].is_none()) {
        unmatched_new
            .entry((cell.kind, cell.source.as_str()))
            .and_modify(|index| *index = None)
            .or_insert(Some(i));
    }
    for (key, i) in unmatched_new {
        if let (Some(i), Some(Some(j))) = (i, exact.get(&key)) {
            if new[i].id.is_none() || old[*j].id.is_none() {
                pairs[i] = Some(*j);
                used[*j] = true;
            }
        }
    }
    // At either end, unchanged legacy duplicates can keep their order even
    // when an insertion shifts every index between the anchors.
    let mut anchor = |i: usize, j: usize| {
        let a = &old[j];
        let b = &new[i];
        if pairs[i] == Some(j) {
            return true;
        }
        if pairs[i].is_some() || used[j] || a.id.is_some() || b.id.is_some() {
            return false;
        }
        if a.kind != b.kind
            || a.unknown_kind != b.unknown_kind
            || a.source != b.source
            || changed(a.metadata.as_ref(), b.metadata.as_ref(), |_| {})
            || changed(a.outputs.as_ref(), b.outputs.as_ref(), normalize_outputs)
            || changed(
                a.attachments.as_ref(),
                b.attachments.as_ref(),
                normalize_attachments,
            )
            || a.execution_count != b.execution_count
        {
            return false;
        }
        pairs[i] = Some(j);
        used[j] = true;
        true
    };
    let max = new.len().min(old.len());
    let prefix = (0..max).take_while(|&i| anchor(i, i)).count();
    for i in 0..max - prefix {
        if !anchor(new.len() - 1 - i, old.len() - 1 - i) {
            break;
        }
    }
    // Within a single-cell gap bounded by agreeing neighbors, pair edited legacy cells.
    for i in 0..pairs.len() {
        if pairs[i].is_some() || new[i].id.is_some() {
            continue;
        }
        let left = if i == 0 {
            Some(0)
        } else {
            pairs[i - 1].map(|j| j + 1)
        };
        let right = if i + 1 == pairs.len() {
            Some(old.len())
        } else {
            pairs[i + 1]
        };
        if let (Some(j), Some(end)) = (left, right) {
            if j < old.len()
                && end == j + 1
                && !used[j]
                && old[j].id.is_none()
                && old[j].kind == new[i].kind
            {
                pairs[i] = Some(j);
                used[j] = true;
            }
        }
    }
    let ordered = ordered_matches(&pairs);
    let mut result = Review {
        identity: digest.finalize().into(),
        total: 0,
        offset,
        metadata: changed(
            left.as_ref().and_then(|n| n.metadata.as_ref()),
            right.as_ref().and_then(|n| n.metadata.as_ref()),
            |_| {},
        ),
        raw_changed: before != after,
        changes: Vec::new(),
    };
    let mut add = |before: Option<usize>, after: Option<usize>, change, moved| {
        let a = before.map(|i| &old[i]);
        let b = after.map(|i| &new[i]);
        let source = a.map(|c| c.source.as_str()) != b.map(|c| c.source.as_str());
        let kind_changed = a
            .zip(b)
            .is_some_and(|(a, b)| a.kind != b.kind || a.unknown_kind != b.unknown_kind);
        let outputs = changed(
            a.and_then(|c| c.outputs.as_ref()),
            b.and_then(|c| c.outputs.as_ref()),
            normalize_outputs,
        );
        let metadata = changed(
            a.and_then(|c| c.metadata.as_ref()),
            b.and_then(|c| c.metadata.as_ref()),
            |_| {},
        );
        let attachments = changed(
            a.and_then(|c| c.attachments.as_ref()),
            b.and_then(|c| c.attachments.as_ref()),
            normalize_attachments,
        );
        let execution = a.and_then(|c| c.execution_count) != b.and_then(|c| c.execution_count);
        if source || kind_changed || moved || outputs || metadata || attachments || execution {
            if result.total >= offset && result.changes.len() < DIFF_PAGE_SIZE {
                let (before_text, after_text) = if source {
                    source_previews(a, b)
                } else {
                    (String::new(), String::new())
                };
                result.changes.push(CellChange {
                    old: before,
                    new: after,
                    kind: b.or(a).map_or(Kind::Unknown, |cell| cell.kind),
                    change,
                    moved,
                    outputs,
                    metadata,
                    attachments,
                    execution,
                    source,
                    kind_changed,
                    before: before_text,
                    after: after_text,
                });
            }
            result.total += 1;
        }
    };
    for (i, before) in pairs.into_iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            return Err("Notebook review cancelled.".into());
        }
        add(
            before,
            Some(i),
            if before.is_some() {
                ChangeKind::Modified
            } else {
                ChangeKind::Added
            },
            before.is_some() && !ordered.contains(&i),
        );
    }
    for (j, matched) in used.into_iter().enumerate() {
        if !matched {
            add(Some(j), None, ChangeKind::Removed, false);
        }
    }
    Ok(result)
}

/// Longest increasing subsequence of matched old positions. Insertions do not move neighbors.
fn ordered_matches(pairs: &[Option<usize>]) -> HashSet<usize> {
    let mut tails = Vec::<(usize, usize)>::new();
    let mut previous = vec![None; pairs.len()];
    for (i, old) in pairs
        .iter()
        .copied()
        .enumerate()
        .filter_map(|(i, old)| Some((i, old?)))
    {
        let position = tails.partition_point(|(value, _)| *value < old);
        previous[i] = position.checked_sub(1).map(|j| tails[j].1);
        if position == tails.len() {
            tails.push((old, i));
        } else {
            tails[position] = (old, i);
        }
    }
    let mut ordered = HashSet::new();
    let mut next = tails.last().map(|(_, i)| *i);
    while let Some(i) = next {
        ordered.insert(i);
        next = previous[i];
    }
    ordered
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notebook_source_edit_rejects_stale_raw_text_even_with_the_same_length() {
        let notebook = Notebook::parse(LEGACY).unwrap();
        let range = notebook.source_range(0).unwrap();
        let raw = LEGACY[range].replacen("before", "staler", 1);
        assert!(notebook.edit_source(0, &raw, "replacement").is_err());
    }

    #[test]
    fn notebook_add_cell_rejects_a_removed_insertion_anchor() {
        let notebook = Notebook::parse(LEGACY).unwrap();
        assert!(notebook.add_cell(Some(1), Kind::Markdown, "new").is_err());
    }

    #[test]
    fn cancelled_notebook_review_does_not_report_success_for_empty_inputs() {
        assert!(review(None, None, 0, &AtomicBool::new(true)).is_err());
    }

    const LEGACY: &str = r#"{"nbformat":4,"nbformat_minor":4,"metadata":{},"cells":[{"cell_type":"code","metadata":{},"source":["before\n", "print(\"🦀\")"],"outputs":[{"output_type":"display_data","data":{"image/png":"PAYLOAD"},"metadata":{}}],"execution_count":null}]}"#;

    #[test]
    fn compact_projection_supports_consecutive_edits_without_containing_output_bytes() {
        let payload = "image-only-sentinel".repeat(1 << 16);
        let mut source = LEGACY.replace("PAYLOAD", &payload);
        let projected = Notebook::project(&source, &AtomicBool::new(false)).unwrap();
        let wire = serde_json::to_string(&projected).unwrap();
        assert!(wire.len() < 2048);
        assert!(!wire.contains("image-only-sentinel"));
        let mut projected: Notebook = serde_json::from_str(&wire).unwrap();
        for replacement in ["longer value\nprint(\"🦀\")", "x\nprint(\"🦀\")"] {
            projected.validate_projection(source.len() as u64).unwrap();
            let raw = projected.projected_source(0).unwrap();
            let edit = projected.edit_source(0, raw, replacement).unwrap();
            source.replace_range(edit.range.clone(), &edit.text);
            projected.apply_source(0, &edit, replacement.to_owned());
            assert_eq!(
                projected.projected_source(0),
                source.get(projected.source_range(0).unwrap())
            );
            let outputs = projected.cells[0].outputs.clone().unwrap();
            assert!(source[outputs].contains(&payload));
        }
    }

    #[test]
    fn notebook_source_edit_preserves_large_outputs_and_undo_across_paging() {
        let source = LEGACY.replace("PAYLOAD", &"Z".repeat(6 * 1024 * 1024));
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("demo.ipynb");
        std::fs::write(&path, &source).unwrap();
        let mut document = crate::document::Document::open(1, &path).unwrap();
        assert!(document.info().paged);
        let mut parsed = Notebook::parse(&source).unwrap();
        let range = parsed.source_range(0).unwrap();
        let current = document
            .projection_text(range.start as u64..range.end as u64, MAX_BYTES, 0)
            .unwrap();
        let replacement = "after\nprint(\"🦀\")";
        let edit = parsed.edit_source(0, &current, replacement).unwrap();
        assert_eq!(edit.text, "after");
        assert!(edit.range.end < parsed.cells[0].outputs.as_ref().unwrap().start);
        let info = document
            .replace(
                edit.range.start as u64,
                edit.range.end as u64,
                edit.text.clone(),
                0,
            )
            .unwrap();
        parsed.apply_source(0, &edit, replacement.into());
        let expected = source.replacen("before", "after", 1);
        let updated = document
            .projection_text(0..info.size, MAX_BYTES, info.revision)
            .unwrap();
        assert_eq!(updated, expected);
        assert_eq!(
            Notebook::parse(&updated).unwrap().cells[0].outputs,
            parsed.cells[0].outputs
        );
        let page = document.history(false, 0, info.revision).unwrap();
        assert_eq!(
            document
                .projection_text(0..page.info.size, MAX_BYTES, page.info.revision)
                .unwrap(),
            source
        );
        document.history(true, 0, page.info.revision).unwrap();
        let saved = document.save(None).unwrap();
        assert!(!saved.dirty);
        assert_eq!(std::fs::read_to_string(path).unwrap(), expected);
    }

    #[test]
    fn notebook_cell_structure_retains_minor_version_and_rejects_duplicate_source_keys() {
        let parsed = Notebook::parse(EMPTY).unwrap();
        let edit = parsed.add_cell(None, Kind::Markdown, "first-cell").unwrap();
        let mut added = EMPTY.to_owned();
        added.replace_range(edit.range, &edit.text);
        let parsed = Notebook::parse(&added).unwrap();
        assert_eq!(parsed.cells[0].id.as_deref(), Some("first-cell"));
        let edit = parsed.delete_cell(0).unwrap();
        added.replace_range(edit.range, &edit.text);
        assert_eq!(added, EMPTY);
        let invalid = LEGACY.replace("\"source\":[", "\"source\":\"old\",\"source\":[");
        assert!(Notebook::parse(&invalid)
            .err()
            .unwrap()
            .contains("duplicate"));
    }

    #[test]
    fn notebook_diff_distinguishes_outputs_and_legacy_source_edits() {
        let no_cancel = AtomicBool::new(false);
        let changed = LEGACY.replace("before", "after");
        let diff = review(Some(LEGACY), Some(&changed), 0, &no_cancel).unwrap();
        assert_eq!(diff.total, 1);
        assert_eq!(diff.changes[0].change, ChangeKind::Modified);
        assert!(diff.changes[0].source);
        assert!(!diff.changes[0].outputs);
        let changed = LEGACY.replace("PAYLOAD", "OTHER");
        let diff = review(Some(LEGACY), Some(&changed), 0, &no_cancel).unwrap();
        assert_eq!(diff.total, 1);
        assert!(diff.changes[0].outputs);
        assert!(!diff.changes[0].source);
        assert!(diff.changes[0].before.is_empty());
    }

    #[test]
    fn notebook_source_rejects_repeated_json_indentation_before_growing_the_edit() {
        let padded = LEGACY.replace(", \"print", &format!(",{}\"print", " ".repeat(1024 * 1024)));
        let notebook = Notebook::parse(&padded).unwrap();
        let range = notebook.source_range(0).unwrap();
        let unchanged = notebook
            .edit_source(0, &padded[range.clone()], &notebook.cells[0].source)
            .unwrap();
        assert!(unchanged.range.is_empty() && unchanged.text.is_empty());
        let edited = notebook.edit_source(0, &padded[range], &"changed\n".repeat(32));
        assert!(edited.unwrap_err().contains("size limit"));
    }

    #[test]
    fn notebook_review_ignores_formatting_and_multiline_representation() {
        let before = r#"{"nbformat":4,"nbformat_minor":5,"metadata":{"z":1,"a":true},"cells":[{"id":"a","cell_type":"code","metadata":{"x":1,"a":2},"source":"before\n","outputs":[{"output_type":"stream","name":"stdout","text":"one\ntwo\n"}]}]}"#;
        let after = r#"{"nbformat":4,"nbformat_minor":5,"metadata":{"a":true,"z":1},"cells":[{"id":"a","cell_type":"code","metadata":{ "a":2, "x":1 },"source":["before\n"],"outputs":[{"text":["one\n","two\n"],"name":"stdout","output_type":"stream"}]}]}"#;
        let diff = review(Some(before), Some(after), 0, &AtomicBool::new(false)).unwrap();
        assert_eq!(diff.total, 0);
        assert!(!diff.metadata);
        assert!(diff.raw_changed);
        let changed = after.replace("two\\n", "two \\n");
        let diff = review(Some(before), Some(&changed), 0, &AtomicBool::new(false)).unwrap();
        assert!(diff.changes[0].outputs);
    }

    #[test]
    fn notebook_review_keeps_distinct_cell_ids_and_handles_empty_sides() {
        let empty = "\u{feff}\r\n";
        let initial = r#"{"nbformat":4,"nbformat_minor":5,"cells":[{"id":"a","cell_type":"raw","source":"same"}]}"#;
        let no_cancel = AtomicBool::new(false);
        assert_eq!(
            review(Some(empty), Some(initial), 0, &no_cancel)
                .unwrap()
                .changes[0]
                .change,
            ChangeKind::Added
        );
        let changed = initial.replace("\"id\":\"a\"", "\"id\":\"b\"");
        let diff = review(Some(initial), Some(&changed), 0, &no_cancel).unwrap();
        assert_eq!(diff.changes.len(), 2);
        assert_eq!(diff.changes[0].change, ChangeKind::Added);
        assert_eq!(diff.changes[1].change, ChangeKind::Removed);
    }

    #[test]
    fn notebook_review_keeps_unchanged_legacy_duplicates_after_an_insertion() {
        let repeated = r#"{"cell_type":"raw","source":"same"}"#;
        let before =
            format!(r#"{{"nbformat":4,"nbformat_minor":4,"cells":[{repeated},{repeated}]}}"#);
        let after = before.replace(
            "\"cells\":[",
            r#""cells":[{"cell_type":"markdown","source":"new"},"#,
        );
        let diff = review(Some(&before), Some(&after), 0, &AtomicBool::new(false)).unwrap();
        assert_eq!(diff.total, 1);
        assert_eq!(diff.changes[0].change, ChangeKind::Added);
        assert_eq!(diff.changes[0].new, Some(0));
    }

    #[test]
    fn notebook_outline_counts_all_cells_and_joins_escaped_source() {
        let raw = r#"{"cell_type":"code","source":["{escaped: \"","🦀\"}\n","second line"]}"#;
        let input = format!(
            r#"{{"nbformat":4,"nbformat_minor":4,"cells":[{}]}}"#,
            [raw; 30].join(",")
        );
        let outline = outline(&input).unwrap();
        assert_eq!(outline.total, 30);
        assert_eq!(outline.cells.len(), 24);
        assert_eq!(outline.cells[0].1, "{escaped: \"🦀\"}");
        assert_eq!(
            Notebook::parse(&input).unwrap().cells[29].source,
            "{escaped: \"🦀\"}\nsecond line"
        );
    }

    #[test]
    fn notebook_diff_does_not_move_shifted_neighbors_or_add_duplicate_legacy_cells() {
        let single = Notebook::parse(LEGACY).unwrap();
        let raw_cell = &LEGACY[single.cells[0].span.clone()];
        let mut duplicate = LEGACY.to_owned();
        duplicate.insert_str(single.cells[0].span.end, &format!(",{raw_cell}"));
        let none = AtomicBool::new(false);
        assert_eq!(
            review(Some(&duplicate), Some(&duplicate), 0, &none)
                .unwrap()
                .total,
            0
        );
        let with_ids = |ids: &[&str]| {
            serde_json::json!({"nbformat":4,"nbformat_minor":5,"metadata":{},
            "cells": ids.iter().map(|id| serde_json::json!({"id":id,"source":id,"cell_type":"raw","metadata":{}})).collect::<Vec<_>>(),
        }).to_string()
        };
        let base = with_ids(&["a", "b", "c"]);
        let inserted = with_ids(&["x", "a", "b", "c"]);
        let diff = review(Some(&base), Some(&inserted), 0, &none).unwrap();
        assert_eq!(diff.total, 1);
        assert_eq!(diff.changes[0].change, ChangeKind::Added);
        assert!(!diff.changes[0].moved);
        let reordered = with_ids(&["b", "a", "c"]);
        let diff = review(Some(&base), Some(&reordered), 0, &none).unwrap();
        assert_eq!(diff.total, 1);
        assert!(diff.changes[0].moved);
    }
}
