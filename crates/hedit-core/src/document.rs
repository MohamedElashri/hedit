//! Disk-backed piece table. Unchanged bytes stay in the source file; edits own
//! only their replacement bytes. Reads and saves have bounded working buffers.
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, Metadata},
    io::{self, Seek, Write},
    path::{Path, PathBuf},
    sync::{Arc, OnceLock, Weak},
    time::SystemTime,
};
use tempfile::NamedTempFile;

mod save_permissions;
mod save_target;
#[cfg(unix)]
pub fn copy_permissions(source: &File, destination: &File) -> io::Result<()> {
    save_permissions::copy_fd(source, destination)
}

pub const SMALL_LIMIT: u64 = 2 * 1024 * 1024;
pub const STDIN_LIMIT: u64 = 64 * 1024 * 1024;
pub const PAGE_SIZE: u64 = 256 * 1024;
const IO_SIZE: u64 = 1024 * 1024;

#[derive(Clone)]
enum Source {
    Disk(Arc<File>, Stamp),
    Edit(Arc<Vec<u8>>),
}
#[derive(Clone)]
struct Piece {
    source: Source,
    start: u64,
    len: u64,
}

// Each edit source in a paged draft needs its own durable file. Keep a short
// run of adjacent typing together, without mutating bytes shared with Undo
// or a checkpoint in progress. Never copy a large paste to append one key.
fn push_edit(pieces: &mut Vec<Piece>, bytes: Vec<u8>) {
    const RUN_LIMIT: u64 = 4096;
    let len = bytes.len() as u64;
    if let Some(last) = pieces.last_mut() {
        if let Source::Edit(prior) = &last.source {
            if last.len + len <= RUN_LIMIT {
                let prefix = &prior[last.start as usize..(last.start + last.len) as usize];
                last.source = Source::Edit(Arc::new([prefix, &bytes].concat()));
                last.start = 0;
                last.len += len;
                return;
            }
        }
    }
    pieces.push(Piece {
        source: Source::Edit(Arc::new(bytes)),
        start: 0,
        len,
    });
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Stamp {
    size: u64,
    modified: SystemTime,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    identity: Option<(u64, u64)>,
}

/// The disk version a full draft was originally based on.
#[derive(Clone, Serialize, Deserialize)]
pub struct DraftBaseline {
    stamp: Option<Stamp>,
}

/// A local file change check that can run without locking its document.
pub struct DiskChangeProbe {
    path: PathBuf,
    stamp: Stamp,
}

impl DiskChangeProbe {
    pub fn changed(&self) -> bool {
        !Stamp::read(&self.path).is_ok_and(|current| self.stamp.matches(&current))
    }

    pub fn is_current(&self, document: &Document) -> bool {
        document.path.as_ref() == Some(&self.path) && document.stamp.as_ref() == Some(&self.stamp)
    }
}

struct SaveReview<'a> {
    path: &'a Path,
    expected: &'a [u8; 32],
    written: [u8; 32],
}

impl Stamp {
    fn read(path: &Path) -> Result<Self, String> {
        Self::from_metadata(&fs::metadata(path).map_err(err)?)
    }
    fn from_metadata(meta: &Metadata) -> Result<Self, String> {
        #[cfg(unix)]
        let identity = {
            use std::os::unix::fs::MetadataExt;
            Some((meta.dev(), meta.ino()))
        };
        #[cfg(windows)]
        let identity = {
            use std::os::windows::fs::MetadataExt;
            Some((0, meta.creation_time()))
        };
        #[cfg(not(any(unix, windows)))]
        let identity = None;
        Ok(Self {
            size: meta.len(),
            modified: meta.modified().map_err(err)?,
            identity,
        })
    }
    fn matches(&self, current: &Self) -> bool {
        self.size == current.size
            && self.modified == current.modified
            && self.identity.is_none_or(|id| current.identity == Some(id))
    }
}

impl Source {
    fn disk(file: File) -> Result<Self, String> {
        let stamp = Stamp::from_metadata(&file.metadata().map_err(err)?)?;
        Ok(Self::Disk(Arc::new(file), stamp))
    }
}

/// How to remap byte positions when replaying one text edit.
#[derive(Clone, Copy, Serialize, Deserialize)]
pub struct HistorySplice {
    pub start: u64,
    pub removed: u64,
    pub inserted: u64,
}
impl HistorySplice {
    fn reverse(self) -> Self {
        Self {
            start: self.start,
            removed: self.inserted,
            inserted: self.removed,
        }
    }
}

#[derive(Clone)]
struct EditState {
    splice: Option<HistorySplice>,
    pieces: Vec<Piece>,
    size: u64,
    version: u64,
    offset: u64,
    recovered: bool,
    eol: &'static str,
    encoding: String,
    bom: bool,
}
fn utf8_encoding() -> String {
    "UTF-8".into()
}

// Keep recent targets and a sparse index of the scanned prefix. A jump far
// backwards should not have to read that prefix again after evicting a target.
#[derive(Clone, Default)]
struct LineStarts {
    revision: u64,
    entries: std::collections::VecDeque<(u64, u64)>,
    checkpoints: Vec<(u64, u64)>,
}

impl LineStarts {
    const LIMIT: usize = 64;
    const MAX_CHECKPOINTS: u64 = 1024;

    fn nearest(&mut self, revision: u64, line: u64) -> (u64, u64) {
        if self.revision != revision {
            self.entries.clear();
            self.checkpoints.clear();
            self.revision = revision;
        }
        let through = self.checkpoints.partition_point(|&(n, _)| n <= line);
        self.entries
            .iter()
            .copied()
            .filter(|&(number, _)| number <= line)
            .chain(self.checkpoints[..through].last().copied())
            .max_by_key(|&(number, _)| number)
            .unwrap_or((1, 0))
    }

    fn remember(&mut self, line: u64, byte: u64, size: u64) {
        let spacing = size.div_ceil(Self::MAX_CHECKPOINTS).max(IO_SIZE);
        let last = self.checkpoints.last().map_or(0, |&(_, at)| at);
        if byte.saturating_sub(last) >= spacing {
            self.checkpoints.push((line, byte));
        }
        if self.entries.len() == Self::LIMIT {
            self.entries.pop_front();
        }
        self.entries.push_back((line, byte));
    }
}

#[derive(Clone)]
pub struct Document {
    pub id: u64,
    ephemeral: bool,
    remote_unloaded: bool,
    remote_sequence: u64,
    workspace_lease: Option<u128>,
    path: Option<PathBuf>,
    stamp: Option<Stamp>,
    pieces: Vec<Piece>,
    size: u64,
    revision: u64,
    dirty: bool,
    paged: bool,
    bom: bool,
    eol: &'static str,
    encoding: String,
    recovered: bool,
    undo: Vec<EditState>,
    redo: Vec<EditState>,
    version: u64,
    saved_version: Option<u64>,
    line_starts: LineStarts,
    search_identity: SearchIdentity,
}

#[derive(Default)]
struct SearchIdentity(OnceLock<Arc<()>>);

impl Clone for SearchIdentity {
    fn clone(&self) -> Self {
        // Two clones can make different edits at the same revision number.
        Self::default()
    }
}
pub struct PatternSearch<'a> {
    pub regex: &'a regex::Regex,
    pub scope: Option<std::ops::Range<usize>>,
    pub anchor: u64,
    pub previous: bool,
    pub skip_zero: bool,
}

/// One private, immutable paged Find snapshot for a sequence of searches.
#[derive(Default)]
pub struct PatternSnapshotCache {
    entry: Option<PatternSnapshotEntry>,
}

struct PatternSnapshotEntry {
    document: Arc<()>,
    revision: u64,
    sources: Vec<PatternSource>,
    text: SnapshotText,
}

struct PatternSource {
    file: Weak<File>,
    changed: i128,
}

impl PartialEq for PatternSource {
    fn eq(&self, other: &Self) -> bool {
        Weak::ptr_eq(&self.file, &other.file) && self.changed == other.changed
    }
}

#[cfg(unix)]
fn pattern_change_time(file: &File) -> Option<i128> {
    use std::os::unix::fs::MetadataExt;
    let metadata = file.metadata().ok()?;
    let changed = i128::from(metadata.ctime()) * 1_000_000_000 + i128::from(metadata.ctime_nsec());
    (changed != 0).then_some(changed)
}

#[cfg(windows)]
fn pattern_change_time(file: &File) -> Option<i128> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        FileBasicInfo, GetFileInformationByHandleEx, FILE_BASIC_INFO,
    };
    let mut info = FILE_BASIC_INFO::default();
    // SAFETY: the live file handle and correctly sized output buffer are valid for this query.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileBasicInfo,
            (&mut info as *mut FILE_BASIC_INFO).cast(),
            std::mem::size_of::<FILE_BASIC_INFO>() as u32,
        )
    };
    (ok != 0 && info.ChangeTime > 0).then_some(i128::from(info.ChangeTime) * 100)
}

#[cfg(not(any(unix, windows)))]
fn pattern_change_time(_: &File) -> Option<i128> {
    None
}

/// A read-only mapping of a private file, validated as UTF-8 once.
struct SnapshotText(memmap2::Mmap);

impl SnapshotText {
    fn as_str(&self) -> &str {
        // SAFETY: build_search_snapshot validated all bytes in this mapping.
        // The anonymous file has no remaining writer or visible pathname.
        unsafe { std::str::from_utf8_unchecked(&self.0) }
    }
}

impl PatternSnapshotCache {
    const MAX_BYTES: u64 = 256 * 1024 * 1024;

    fn sources(doc: &Document) -> Option<Vec<PatternSource>> {
        let mut seen = std::collections::HashSet::new();
        let mut sources = Vec::new();
        for piece in &doc.pieces {
            if let Source::Disk(file, _) = &piece.source {
                if piece.len != 0 && seen.insert(Arc::as_ptr(file)) {
                    sources.push(PatternSource {
                        file: Arc::downgrade(file),
                        changed: pattern_change_time(file)?,
                    });
                }
            }
        }
        Some(sources)
    }

    fn scan<T>(
        &mut self,
        doc: &Document,
        cancelled: &impl Fn() -> bool,
        scan: impl FnOnce(&str) -> Result<T, String>,
    ) -> Result<T, String> {
        let Some(sources) = Self::sources(doc) else {
            // A source without a change time can still be searched transiently.
            self.entry = None;
            return scan(doc.build_search_snapshot(cancelled)?.as_str());
        };
        let document = doc.search_identity.0.get_or_init(|| Arc::new(()));
        let cached = self.entry.take().filter(|entry| {
            Arc::ptr_eq(&entry.document, document)
                && entry.revision == doc.revision
                && entry.sources == sources
        });
        let entry = if let Some(entry) = cached {
            entry
        } else {
            PatternSnapshotEntry {
                document: Arc::clone(document),
                revision: doc.revision,
                sources,
                text: doc.build_search_snapshot(cancelled)?,
            }
        };
        let result = scan(entry.text.as_str());
        if Self::sources(doc).as_deref() != Some(entry.sources.as_slice()) {
            return result.and(Err("A disk source changed during Find. Try again.".into()));
        }
        self.entry = Some(entry);
        result
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct SavedDocument {
    path: Option<PathBuf>,
    stamp: Option<Stamp>,
    size: u64,
    dirty: bool,
    paged: bool,
    bom: bool,
    eol: String,
    #[serde(default = "utf8_encoding")]
    encoding: String,
    pub buffer: Option<PathBuf>,
    #[serde(default)]
    pub pieces: Option<Vec<SavedPiece>>,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct SavedPiece {
    buffer: PathBuf,
    start: u64,
    len: u64,
}
impl SavedDocument {
    /// Older sessions also copied clean files to support persistent undo.
    /// Recompute their next checkpoint from the recovered document instead.
    pub fn has_unsaved_content(&self) -> bool {
        (self.dirty || self.path.is_none()) && (self.buffer.is_some() || self.pieces.is_some())
    }

    pub fn missing_source_file(&self) -> bool {
        !self.dirty
            && self.buffer.is_none()
            && self.pieces.is_none()
            && self.path.as_ref().is_some_and(|path| {
                fs::metadata(path).is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
            })
    }
    pub fn buffers(&self) -> impl Iterator<Item = &PathBuf> {
        self.buffer
            .iter()
            .chain(self.pieces.iter().flatten().map(|piece| &piece.buffer))
    }
}
#[derive(Clone, Default)]
pub struct SnapshotSources {
    // Pin the original allocation used as the key and identify its private copy.
    sources: std::collections::HashMap<usize, (Source, PathBuf, Stamp)>,
    protected: std::collections::HashMap<usize, Source>,
}
impl SnapshotSources {
    pub fn register_recovery(&mut self, doc: &Document, saved: &SavedDocument) {
        for (piece, path) in doc.pieces.iter().zip(saved.buffers()) {
            if let Source::Disk(file, stamp) = &piece.source {
                self.sources.insert(
                    Arc::as_ptr(file) as usize,
                    (piece.source.clone(), path.clone(), stamp.clone()),
                );
            }
        }
    }
    /// An open handle may still read the old bytes after a private file is
    /// replaced. Never point a fresh manifest at the replacement.
    pub fn revalidate(&mut self, directory: &Path) -> bool {
        let before = self.sources.len();
        self.sources.retain(|_, (_, path, stamp)| {
            fs::symlink_metadata(directory.join(path)).is_ok_and(|meta| {
                meta.is_file() && Stamp::from_metadata(&meta).is_ok_and(|now| stamp.matches(&now))
            })
        });
        self.protected
            .retain(|key, _| self.sources.contains_key(key));
        before == self.sources.len()
    }
    pub fn retain(&mut self, paths: &std::collections::HashSet<PathBuf>) {
        self.sources.retain(|_, (_, path, _)| paths.contains(path));
        self.protected
            .retain(|key, _| self.sources.contains_key(key));
    }
    /// Move live pieces and history onto completed, private recovery sources.
    /// This also covers edits made while the checkpoint was streaming.
    pub fn protect(&mut self, doc: &mut Document, directory: &Path) -> Result<(), String> {
        if self.sources.is_empty() {
            return Ok(());
        }
        // Open and validate each replacement before touching the document.
        // This keeps attachment atomic without cloning the whole undo stack.
        for piece in doc.pieces.iter().chain(
            doc.undo
                .iter()
                .chain(&doc.redo)
                .flat_map(|state| &state.pieces),
        ) {
            let Source::Disk(file, stamp) = &piece.source else {
                continue;
            };
            let key = Arc::as_ptr(file) as usize;
            if self.protected.contains_key(&key) {
                continue;
            }
            let Some((_, path, copied)) = self.sources.get(&key) else {
                continue;
            };
            let file = Arc::new(
                crate::file_io::open_regular_nofollow(&directory.join(path)).map_err(err)?,
            );
            let current = Stamp::from_metadata(&file.metadata().map_err(err)?)?;
            if copied.size != stamp.size || !copied.matches(&current) {
                return Err("A completed recovery source changed.".into());
            }
            let replacement_key = Arc::as_ptr(&file) as usize;
            let replacement = Source::Disk(file, current);
            self.sources.insert(
                replacement_key,
                (replacement.clone(), path.clone(), copied.clone()),
            );
            self.protected.insert(replacement_key, replacement.clone());
            self.protected.insert(key, replacement);
        }
        for (pieces, recovered) in std::iter::once((&mut doc.pieces, &mut doc.recovered)).chain(
            doc.undo
                .iter_mut()
                .chain(&mut doc.redo)
                .map(|state| (&mut state.pieces, &mut state.recovered)),
        ) {
            let mut independent = true;
            for piece in pieces {
                let Source::Disk(file, _) = &piece.source else {
                    continue;
                };
                let key = Arc::as_ptr(file) as usize;
                let Some(replacement) = self.protected.get(&key) else {
                    independent = false;
                    continue;
                };
                if let Source::Disk(other, _) = replacement {
                    if !Arc::ptr_eq(file, other) {
                        piece.source = replacement.clone();
                    }
                }
            }
            *recovered |= independent;
        }
        Ok(())
    }
    fn copy(
        &mut self,
        source: &Source,
        directory: &Path,
        relative: &Path,
    ) -> Result<PathBuf, String> {
        let key = match source {
            Source::Disk(file, _) => Arc::as_ptr(file) as usize,
            Source::Edit(bytes) => Arc::as_ptr(bytes) as usize,
        };
        if let Some((_, path, _)) = self.sources.get(&key) {
            return Ok(path.clone());
        }
        let name = format!("source-{}.bin", self.sources.len());
        let mut output = File::create(directory.join(&name)).map_err(err)?;
        match source {
            Source::Disk(file, stamp) => {
                if Stamp::from_metadata(&file.metadata().map_err(err)?)? != *stamp {
                    return Err(
                        "The disk source changed before it could be copied for recovery.".into(),
                    );
                }
                copy_snapshot_file(file, &mut output, stamp.size)?;
                if Stamp::from_metadata(&file.metadata().map_err(err)?)? != *stamp {
                    return Err(
                        "The disk source changed while it was being copied for recovery.".into(),
                    );
                }
            }
            Source::Edit(bytes) => {
                #[cfg(target_os = "linux")]
                reserve_output(&output, bytes.len() as u64);
                output.write_all(bytes).map_err(err)?;
            }
        }
        output.sync_all().map_err(err)?;
        let path = relative.join(name);
        let stamp = Stamp::from_metadata(&output.metadata().map_err(err)?)?;
        self.sources
            .insert(key, (source.clone(), path.clone(), stamp));
        Ok(path)
    }
}

// Best effort only. KEEP_SIZE leaves a failed write short even if all its
// blocks were reserved. Only use this for fresh files, after any clone attempt.
#[cfg(target_os = "linux")]
fn reserve_output(output: &File, length: u64) {
    if length > SMALL_LIMIT {
        let _ = rustix::fs::fallocate(output, rustix::fs::FallocateFlags::KEEP_SIZE, 0, length);
    }
}

/// Try a private copy-on-write clone before streaming a large disk source.
fn copy_snapshot_file(source: &File, output: &mut File, length: u64) -> Result<(), String> {
    #[cfg(all(
        target_os = "linux",
        not(any(target_arch = "sparc", target_arch = "sparc64"))
    ))]
    if length > SMALL_LIMIT {
        if rustix::fs::ioctl_ficlone(&*output, source).is_ok() {
            if output.metadata().map_err(err)?.len() != length {
                return Err("The cloned recovery source changed size.".into());
            }
            return Ok(());
        }
        // A failed clone may have written a prefix. Start the fallback cleanly.
        output.set_len(0).map_err(err)?;
        output.rewind().map_err(err)?;
    }
    #[cfg(target_os = "linux")]
    reserve_output(output, length);
    let mut buffer = vec![0; length.min(IO_SIZE) as usize];
    let mut offset = 0;
    while offset < length {
        let count = (length - offset).min(IO_SIZE) as usize;
        read_exact_at(source, &mut buffer[..count], offset)?;
        output.write_all(&buffer[..count]).map_err(err)?;
        offset += count as u64;
    }
    Ok(())
}

/// Resolve the file or its existing parent just as Save As does.
pub fn save_destination(requested: &Path) -> Result<PathBuf, String> {
    if crate::backend::is_remote(requested) {
        return Ok(requested.to_owned());
    }
    if requested.exists() {
        return fs::canonicalize(requested).map_err(err);
    }
    entry_in_existing_parent(requested)
}

fn entry_in_existing_parent(requested: &Path) -> Result<PathBuf, String> {
    let parent = requested
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    Ok(fs::canonicalize(parent)
        .map_err(err)?
        .join(requested.file_name().ok_or("Invalid filename.")?))
}

pub struct RemovalState {
    dirty: bool,
    saved_version: Option<u64>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Info {
    pub id: u64,
    pub path: Option<String>,
    pub name: String,
    pub size: u64,
    pub revision: u64,
    pub dirty: bool,
    pub paged: bool,
    pub bom: bool,
    pub eol: &'static str,
    pub encoding: String,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Page {
    pub text: String,
    pub start: u64,
    pub end: u64,
    pub info: Info,
}
/// Minimal UTF-8 byte range and replacement for a changed page.
pub fn splice<'a>(old: &str, new: &'a str) -> (usize, usize, &'a str) {
    // Comparing blocks lets the compiler use vectorized equality for the
    // unchanged region; scalar comparison only locates the differing byte.
    let matched = old
        .as_bytes()
        .as_chunks::<64>()
        .0
        .iter()
        .zip(new.as_bytes().as_chunks::<64>().0.iter())
        .take_while(|(a, b)| a == b)
        .count()
        * 64;
    let mut prefix = matched
        + old.as_bytes()[matched..]
            .iter()
            .zip(new.as_bytes()[matched..].iter())
            .take_while(|(a, b)| a == b)
            .count();
    while !old.is_char_boundary(prefix) || !new.is_char_boundary(prefix) {
        prefix -= 1;
    }
    let matched = old.as_bytes()[prefix..]
        .rchunks_exact(64)
        .zip(new.as_bytes()[prefix..].rchunks_exact(64))
        .take_while(|(a, b)| a == b)
        .count()
        * 64;
    let mut suffix = matched
        + old.as_bytes()[prefix..old.len() - matched]
            .iter()
            .rev()
            .zip(new.as_bytes()[prefix..new.len() - matched].iter().rev())
            .take_while(|(a, b)| a == b)
            .count();
    while !old.is_char_boundary(old.len() - suffix) || !new.is_char_boundary(new.len() - suffix) {
        suffix -= 1;
    }
    (prefix, old.len() - suffix, &new[prefix..new.len() - suffix])
}

impl Page {
    /// Convert a document byte offset to a character index within this page.
    pub fn cursor_at(&self, offset: u64) -> Result<usize, String> {
        offset
            .checked_sub(self.start)
            .and_then(|offset| usize::try_from(offset).ok())
            .and_then(|offset| self.text.get(..offset))
            .map(|prefix| prefix.chars().count())
            .ok_or_else(|| {
                "The requested position is outside the readable text on this page.".into()
            })
    }
}
impl<'de> Deserialize<'de> for Info {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Wire {
            id: u64,
            path: Option<String>,
            name: String,
            size: u64,
            revision: u64,
            dirty: bool,
            paged: bool,
            bom: bool,
            eol: String,
            encoding: String,
        }
        let v = Wire::deserialize(d)?;
        let eol = match v.eol.as_str() {
            "LF" => "LF",
            "CRLF" => "CRLF",
            "Unknown" => "Unknown",
            _ => return Err(serde::de::Error::custom("invalid line ending")),
        };
        Ok(Self {
            id: v.id,
            path: v.path,
            name: v.name,
            size: v.size,
            revision: v.revision,
            dirty: v.dirty,
            paged: v.paged,
            bom: v.bom,
            eol,
            encoding: v.encoding,
        })
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchScan {
    pub count: u64,
    pub next_offset: Option<u64>,
    pub previous_offset: Option<u64>,
    pub next_index: Option<u64>,
    pub previous_index: Option<u64>,
    pub scanned_through: u64,
    pub complete: bool,
    pub revision: u64,
}
fn reject_binary(bytes: &[u8]) -> Result<(), String> {
    if bytes.contains(&0) {
        return Err(
            "This looks like a binary file or text in another encoding. For a text file, try File → File encoding….".into(),
        );
    }
    Ok(())
}

fn detected_eol(bytes: &[u8]) -> &'static str {
    match memchr::memchr(b'\n', bytes) {
        Some(index) if index > 0 && bytes[index - 1] == b'\r' => "CRLF",
        Some(_) => "LF",
        None => "Unknown",
    }
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

#[cfg(unix)]
fn positioned_read(file: &File, buffer: &mut [u8], offset: u64) -> io::Result<usize> {
    use std::os::unix::fs::FileExt;
    file.read_at(buffer, offset)
}
#[cfg(windows)]
fn positioned_read(file: &File, buffer: &mut [u8], offset: u64) -> io::Result<usize> {
    use std::os::windows::fs::FileExt;
    file.seek_read(buffer, offset)
}
fn read_exact_at(file: &File, buffer: &mut [u8], mut offset: u64) -> Result<(), String> {
    let mut remaining = buffer;
    while !remaining.is_empty() {
        let count = positioned_read(file, remaining, offset).map_err(err)?;
        if count == 0 {
            return Err(
                "The source file changed or was truncated. Reopen it before continuing.".into(),
            );
        }
        offset += count as u64;
        remaining = &mut remaining[count..];
    }
    Ok(())
}

fn validate_buffer_path(path: &Path) -> Result<(), String> {
    if path.as_os_str().is_empty()
        || path.is_absolute()
        || !path
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
    {
        return Err("Invalid session buffer path.".into());
    }
    Ok(())
}

impl Document {
    /// A workspace commit freezes only affected clean buffers. No document mutex
    /// is retained while the broker performs filesystem or journal I/O.
    pub fn freeze_workspace(&mut self, revision: u64, lease: u128) -> Result<(), String> {
        self.ensure_workspace_writable()?;
        if self.revision != revision
            || self.dirty
            || self.paged
            || self.ephemeral
            || self.encoding != "UTF-8"
        {
            return Err("Workspace edits require matching clean, local UTF-8 buffers.".into());
        }
        self.workspace_lease = Some(lease);
        Ok(())
    }
    pub fn workspace_frozen(&self) -> bool {
        self.workspace_lease.is_some()
    }
    pub fn source_file(&self) -> Option<&File> {
        self.pieces.iter().find_map(|piece| match &piece.source {
            Source::Disk(file, _) => Some(file.as_ref()),
            Source::Edit(_) => None,
        })
    }
    pub fn local_path(&self) -> Option<&Path> {
        self.path.as_deref().filter(|_| !self.ephemeral)
    }
    /// Read-only workspace preflight shares the current pieces, without cloning
    /// potentially large Undo/Redo metadata that the preflight never uses.
    pub fn workspace_snapshot(&self) -> Self {
        Self {
            id: self.id,
            ephemeral: self.ephemeral,
            remote_unloaded: self.remote_unloaded,
            remote_sequence: self.remote_sequence,
            workspace_lease: self.workspace_lease,
            path: self.path.clone(),
            stamp: self.stamp.clone(),
            pieces: self.pieces.clone(),
            size: self.size,
            revision: self.revision,
            dirty: self.dirty,
            paged: self.paged,
            bom: self.bom,
            eol: self.eol,
            encoding: self.encoding.clone(),
            recovered: self.recovered,
            undo: Vec::new(),
            redo: Vec::new(),
            version: self.version,
            saved_version: self.saved_version,
            line_starts: LineStarts::default(),
            search_identity: SearchIdentity::default(),
        }
    }
    pub fn same_workspace_source(&self, other: &Self) -> bool {
        self.stamp == other.stamp && self.bom == other.bom && self.encoding == other.encoding
    }
    /// Make a bounded, independent recovery copy off the document mutex. The
    /// original buffer/history is retained if a preview or commit is cancelled
    /// without changing disk contents. This backup is used only on conflicts.
    pub fn workspace_backup(&self, limit: u64) -> Result<Self, String> {
        let text = self.text(limit)?;
        let mut backup = self.workspace_snapshot();
        backup.workspace_lease = None;
        backup.pieces = vec![Piece {
            start: 0,
            len: text.len() as u64,
            source: Source::Edit(Arc::new(text.into_bytes())),
        }];
        backup.undo.clear();
        backup.redo.clear();
        backup.preserve_as_unsaved()?;
        Ok(backup)
    }
    fn ensure_workspace_writable(&self) -> Result<(), String> {
        if self.workspace_frozen() {
            Err("This buffer is awaiting a workspace commit.".into())
        } else {
            Ok(())
        }
    }
    pub fn thaw_workspace(&mut self, lease: u128) {
        if self.workspace_lease == Some(lease) {
            self.workspace_lease = None;
        }
    }
    /// The caller prepared this disk copy off the document lock, then verified
    /// its complete contents against the accepted before/after plan. Revisions
    /// never restart at zero when replacing a live buffer.
    pub fn accept_workspace_copy(
        &mut self,
        lease: u128,
        mut replacement: Self,
    ) -> Result<(), String> {
        if self.workspace_lease != Some(lease)
            || replacement.id != self.id
            || replacement.path != self.path
            || replacement.workspace_frozen()
        {
            return Err("The workspace buffer lease changed.".into());
        }
        replacement.revision = self
            .revision
            .checked_add(1)
            .ok_or("Document revision exhausted.")?;
        *self = replacement;
        Ok(())
    }
    fn remote_reload(
        &mut self,
        offset: u64,
        discard: bool,
        expected: Option<crate::backend::DiskCheck<'_>>,
    ) -> Result<Page, String> {
        let path = self.path.clone().ok_or("Remote location missing.")?;
        let backend = crate::backend::lookup(&path)?.ok_or("Remote workspace unavailable.")?;
        if self.remote_unloaded && offset == 0 {
            let info = backend.reload_manifest(&path, discard, expected, self.remote_sequence)?;
            return self.install_remote_manifest(path, info);
        }
        let buffer = backend.reload(&path, discard, expected, self.remote_sequence)?;
        let next = self.revision.wrapping_add(1);
        let mut replacement = Self::remote_memory(
            self.id,
            path,
            buffer.text,
            next,
            buffer.dirty,
            buffer.encoding,
            buffer.bom,
        )?;
        replacement.remote_sequence = buffer.revision;
        let start = if offset == u64::MAX {
            replacement.size.saturating_sub(PAGE_SIZE)
        } else {
            offset
        };
        let page = replacement.page(start)?;
        *self = replacement;
        Ok(page)
    }
    fn install_remote_manifest(
        &mut self,
        path: PathBuf,
        info: crate::backend::RemoteManifest,
    ) -> Result<Page, String> {
        let mut document = Self::remote_manifest(
            self.id,
            path,
            info.bytes,
            self.revision.wrapping_add(1),
            info.dirty,
            info.encoding,
            info.bom,
        )?;
        document.remote_sequence = info.revision;
        let page = document
            .unloaded_page()
            .map_or_else(|| document.page(0), Ok)?;
        *self = document;
        Ok(page)
    }
    pub fn remote_location(&self) -> Option<&std::path::Path> {
        if self.ephemeral {
            self.path.as_deref()
        } else {
            None
        }
    }
    pub fn is_ephemeral(&self) -> bool {
        self.ephemeral
    }
    pub fn remote_memory(
        id: u64,
        path: PathBuf,
        text: String,
        revision: u64,
        dirty: bool,
        encoding: String,
        bom: bool,
    ) -> Result<Self, String> {
        if !crate::backend::is_remote(&path) {
            return Err("Invalid remote location.".into());
        }
        let mut doc = Self::empty(id);
        doc.ephemeral = true;
        doc.remote_sequence = revision;
        doc.size = text.len() as u64;
        doc.paged = doc.size > SMALL_LIMIT;
        doc.eol = detected_eol(text.as_bytes());
        doc.pieces = vec![Piece {
            source: Source::Edit(Arc::new(text.into_bytes())),
            start: 0,
            len: doc.size,
        }];
        doc.path = Some(path);
        doc.revision = revision;
        doc.version = revision;
        doc.dirty = dirty;
        doc.saved_version = (!dirty).then_some(revision);
        doc.encoding = encoding;
        doc.bom = bom;
        Ok(doc)
    }
    pub fn remote_manifest(
        id: u64,
        path: PathBuf,
        size: u64,
        revision: u64,
        dirty: bool,
        encoding: String,
        bom: bool,
    ) -> Result<Self, String> {
        let mut doc = Self::remote_memory(id, path, String::new(), revision, dirty, encoding, bom)?;
        doc.pieces.clear();
        doc.size = size;
        doc.paged = size > SMALL_LIMIT;
        doc.remote_unloaded = size != 0;
        Ok(doc)
    }

    pub fn load_remote_content(&mut self) -> Result<(), String> {
        if !self.remote_unloaded {
            return Ok(());
        }
        let path = self.path.clone().ok_or("Remote location missing.")?;
        let backend = crate::backend::lookup(&path)?.ok_or("Remote workspace unavailable.")?;
        let buffer = backend.load(&path, self.remote_sequence)?;
        if buffer.revision != self.remote_sequence
            || buffer.text.len() as u64 != self.size
            || buffer.encoding != self.encoding
            || buffer.bom != self.bom
            || buffer.dirty != self.dirty
        {
            return Err("The SSH document changed before its contents were loaded.".into());
        }
        let loaded = Self::remote_memory(
            self.id,
            path,
            buffer.text,
            buffer.revision,
            buffer.dirty,
            buffer.encoding,
            buffer.bom,
        )?;
        self.pieces = loaded.pieces;
        self.eol = loaded.eol;
        self.dirty = loaded.dirty;
        self.saved_version = (!self.dirty).then_some(self.version);
        self.remote_unloaded = false;
        Ok(())
    }

    pub fn unloaded_page(&self) -> Option<Page> {
        self.remote_unloaded.then(|| Page {
            text: String::new(),
            start: 0,
            end: 0,
            info: self.info(),
        })
    }

    pub fn notebook_projection_task(
        &self,
    ) -> Option<crate::backend::Task<Box<crate::notebook::Notebook>>> {
        let path = self.path.as_deref()?;
        (self.remote_unloaded && crate::notebook::is_notebook(path))
            .then(|| crate::backend::task::file::notebook_projection(path, self.remote_sequence))
    }

    pub fn notebook_range_task(
        &self,
        range: std::ops::Range<u64>,
        limit: usize,
        revision: u64,
    ) -> Result<Option<crate::backend::Task<String>>, String> {
        if revision != self.revision
            || range.end > self.size
            || !range
                .end
                .checked_sub(range.start)
                .is_some_and(|len| len <= limit as u64)
        {
            return Err("The notebook range changed or exceeds the preview limit.".into());
        }
        let Some(path) = self
            .path
            .as_deref()
            .filter(|path| crate::notebook::is_notebook(path))
        else {
            return Ok(None);
        };
        Ok(self.remote_unloaded.then(|| {
            crate::backend::task::file::notebook_range(
                path,
                self.remote_sequence,
                range.start,
                range.end,
            )
        }))
    }

    /// Apply a splice from a revision-bound projection. The SSH journal
    /// validates the byte boundaries against the original UTF-8 document.
    pub fn replace_projected_notebook(
        &mut self,
        edit: &crate::notebook::Edit,
        revision: u64,
    ) -> Result<Info, String> {
        let start = edit.range.start as u64;
        let end = edit.range.end as u64;
        if !self.remote_unloaded {
            return self.replace(start, end, edit.text.clone(), revision);
        }
        self.ensure_workspace_writable()?;
        if self.notebook_projection_task().is_none()
            || revision != self.revision
            || start > end
            || end > self.size
            || edit.text.contains('\0')
        {
            return Err("The notebook changed before this edit could be applied.".into());
        }
        self.send_remote_edit(start, end, &edit.text)?;
        self.size = self.size - (end - start) + edit.text.len() as u64;
        self.paged |= self.size > SMALL_LIMIT;
        self.finish_edit();
        Ok(self.info())
    }

    /// Install a worker-hydrated snapshot without holding the editor's
    /// document lock during the SSH transfer.
    pub fn finish_hydration(&mut self, loaded: Self) -> Result<(), String> {
        if loaded.remote_unloaded
            || !self.ephemeral
            || !loaded.ephemeral
            || self.id != loaded.id
            || self.path != loaded.path
            || self.revision != loaded.revision
            || self.remote_sequence != loaded.remote_sequence
            || self.size != loaded.size
            || self.encoding != loaded.encoding
            || self.bom != loaded.bom
            || self.dirty != loaded.dirty
        {
            return Err("The SSH document changed while loading its contents.".into());
        }
        if self.remote_unloaded {
            self.pieces = loaded.pieces;
            self.remote_unloaded = false;
            self.eol = loaded.eol;
        }
        Ok(())
    }

    pub fn confirm_remote_save(
        &mut self,
        from: &Path,
        target: &Path,
        sequence: u64,
    ) -> Option<Info> {
        if !self.ephemeral || self.path.as_deref() != Some(from) || self.remote_sequence != sequence
        {
            return None;
        }
        self.path = Some(target.to_owned());
        self.saved_version = Some(self.version);
        self.dirty = false;
        Some(self.info())
    }
    pub fn empty(id: u64) -> Self {
        Self {
            id,
            ephemeral: false,
            remote_unloaded: false,
            remote_sequence: 0,
            workspace_lease: None,
            path: None,
            stamp: None,
            pieces: vec![],
            size: 0,
            revision: 0,
            dirty: false,
            paged: false,
            bom: false,
            eol: "LF",
            encoding: utf8_encoding(),
            recovered: false,
            undo: vec![],
            redo: vec![],
            version: 0,
            saved_version: Some(0),
            line_starts: LineStarts::default(),
            search_identity: SearchIdentity::default(),
        }
    }

    pub fn draft_baseline(&self) -> Option<DraftBaseline> {
        self.local_path().map(|_| DraftBaseline {
            stamp: self.stamp.clone(),
        })
    }

    /// Restore saved text independently of the current file at its path.
    pub fn restore_draft(
        id: u64,
        path: Option<PathBuf>,
        text: String,
        encoding: &str,
        bom: Option<bool>,
        baseline: Option<DraftBaseline>,
    ) -> Result<Self, String> {
        let encoding = crate::text_encoding::canonical(encoding)?;
        if text.contains('\0') {
            return Err("Text files cannot contain NUL characters.".into());
        }
        if path.as_deref().is_some_and(crate::backend::is_remote) {
            return Err("Remote drafts must be restored by their workspace.".into());
        }
        let path = path.map(std::path::absolute).transpose().map_err(err)?;
        let mut doc = Self::empty(id);
        doc.path = path;
        doc.stamp = baseline.and_then(|baseline| baseline.stamp);
        doc.encoding = encoding.into();
        doc.bom = bom.unwrap_or_else(|| encoding.starts_with("UTF-16"));
        doc.dirty = true;
        doc.saved_version = None;
        doc.recovered = true;
        doc.size = text.len() as u64;
        doc.paged =
            doc.size > SMALL_LIMIT || text.lines().any(|line| line.len() > IO_SIZE as usize);
        doc.eol = detected_eol(text.as_bytes());
        if !text.is_empty() {
            doc.pieces.push(Piece {
                source: Source::Edit(Arc::new(text.into_bytes())),
                start: 0,
                len: doc.size,
            });
        }
        Ok(doc)
    }

    pub fn open(id: u64, path: &Path) -> Result<Self, String> {
        Self::recover_reviewed_save(path)?;
        Self::open_local(id, path, None)
    }

    pub fn open_with_encoding(id: u64, path: &Path, label: &str) -> Result<Self, String> {
        Self::recover_reviewed_save(path)?;
        Self::open_local(id, path, Some(label))
    }

    fn open_local(id: u64, path: &Path, label: Option<&str>) -> Result<Self, String> {
        let path = fs::canonicalize(path).map_err(err)?;
        let file = crate::file_io::open_regular(&path).map_err(err)?;
        if let Some(label) = label {
            return Self::from_encoded_file(id, path, file, label);
        }
        Self::open_verified_file(id, path, file)
    }

    /// Open using a regular descriptor supplied by a caller that verified the path.
    pub fn open_verified_file(id: u64, path: PathBuf, file: File) -> Result<Self, String> {
        let mut prefix = [0; 3];
        let count = file.metadata().map_err(err)?.len().min(3) as usize;
        read_exact_at(&file, &mut prefix[..count], 0)?;
        let label = crate::text_encoding::detect(&prefix[..count]);
        if label != "UTF-8" {
            return Self::from_encoded_file(id, path, file, label);
        }
        Self::from_file(id, file, Some(path))
    }
    pub(crate) fn recover_reviewed_save(path: &Path) -> Result<(), String> {
        if crate::backend::is_remote(path) {
            return Err("Remote files must be opened through their workspace.".into());
        }
        save_target::review::recover(&entry_in_existing_parent(path)?)
    }

    pub(crate) fn reviewed_save_artifact(name: &str) -> bool {
        save_target::review::is_artifact(name)
    }

    pub(crate) fn recover_reviewed_save_entry(path: PathBuf) -> Result<Option<PathBuf>, String> {
        save_target::review::recover_missing_entry(path)
    }
    fn from_encoded_file(
        id: u64,
        path: PathBuf,
        mut file: File,
        label: &str,
    ) -> Result<Self, String> {
        let metadata = file.metadata().map_err(err)?;
        if !metadata.is_file() || metadata.len() > crate::text_encoding::DECODE_LIMIT {
            return Err("Encoding conversion supports regular files up to 32 MiB.".into());
        }
        // Windows seek_read advances the file cursor during BOM detection.
        file.rewind().map_err(err)?;
        let bytes =
            crate::file_io::read_bounded(file, crate::text_encoding::DECODE_LIMIT).map_err(err)?;
        let (text, bom) = crate::text_encoding::decode(&bytes, label)?;
        let mut doc = Self::empty(id);
        doc.size = text.len() as u64;
        doc.eol = detected_eol(text.as_bytes());
        doc.pieces = vec![Piece {
            source: Source::Edit(Arc::new(text.into_bytes())),
            start: 0,
            len: doc.size,
        }];
        doc.path = Some(path);
        doc.stamp = Some(Stamp::from_metadata(&metadata)?);
        doc.encoding = crate::text_encoding::canonical(label)?.to_owned();
        doc.bom = bom;
        doc.paged = doc.size > SMALL_LIMIT;
        doc.check_original()?;
        Ok(doc)
    }
    pub fn text(&self, limit: u64) -> Result<String, String> {
        if self.size > limit {
            return Err(format!(
                "This operation supports files up to {} MiB.",
                limit / (1024 * 1024)
            ));
        }
        String::from_utf8(self.read_range(0, self.size)?).map_err(err)
    }
    /// Preserve text before deliberately removing its disk source.
    pub fn preserve_as_unsaved(&mut self) -> Result<(), String> {
        self.prepare_removal().map(|_| ())
    }
    pub fn prepare_removal(&mut self) -> Result<RemovalState, String> {
        self.ensure_workspace_writable()?;
        let state = RemovalState {
            dirty: self.dirty,
            saved_version: self.saved_version,
        };
        self.dirty = true;
        self.saved_version = None;
        self.revision += 1;
        Ok(state)
    }
    pub fn rollback_removal(&mut self, state: RemovalState) {
        self.dirty = state.dirty;
        self.saved_version = state.saved_version;
        // A checkpoint may already contain the temporary dirty revision.
        self.revision += 1;
    }
    pub fn set_encoding(&mut self, label: &str) -> Result<(), String> {
        self.ensure_workspace_writable()?;
        let label = crate::text_encoding::canonical(label)?;
        let text = self.text(crate::text_encoding::DECODE_LIMIT)?;
        let bom = if self.encoding == label || label == "UTF-8" {
            self.bom
        } else {
            label.starts_with("UTF-16")
        };
        crate::text_encoding::encode(&text, label, bom)?;
        if self.encoding != label {
            if self.ephemeral {
                let path = self.path.as_ref().ok_or("Remote location missing.")?;
                crate::backend::lookup(path)?
                    .ok_or("Remote workspace unavailable.")?
                    .document(
                        path,
                        crate::backend::DocumentChange::Format {
                            expected_revision: self.remote_sequence,
                            encoding: label.into(),
                            bom,
                        },
                    )?;
                self.remote_sequence += 1;
            }
            self.remember_edit(0);
            self.encoding = label.into();
            self.bom = bom;
            self.finish_edit();
        }
        Ok(())
    }
    pub fn set_bom(&mut self, bom: bool) -> Result<(), String> {
        self.ensure_workspace_writable()?;
        if self.bom != bom {
            if self.ephemeral {
                let path = self.path.as_ref().ok_or("Remote location missing.")?;
                crate::backend::lookup(path)?
                    .ok_or("Remote workspace unavailable.")?
                    .document(
                        path,
                        crate::backend::DocumentChange::Format {
                            expected_revision: self.remote_sequence,
                            encoding: self.encoding.clone(),
                            bom,
                        },
                    )?;
                self.remote_sequence += 1;
            }
            self.remember_edit(0);
            self.bom = bom;
            self.finish_edit();
        }
        Ok(())
    }
    pub fn accept_disk_version(&mut self, expected: &str) -> Result<(), String> {
        self.ensure_workspace_writable()?;
        if self.ephemeral {
            self.remote_reload(0, true, Some(crate::backend::DiskCheck::Text(expected)))?;
            return Ok(());
        }

        if self.paged {
            return Err("Resolve paged-file conflicts with Save As.".into());
        }
        let path = self.path.as_ref().ok_or("No disk file.")?;
        let disk = Self::open_with_encoding(self.id, path, &self.encoding)?;
        if disk.text(crate::text_encoding::DECODE_LIMIT)? != expected {
            return Err("The disk file changed again; compare it again.".into());
        }
        self.stamp = disk.stamp;
        Ok(())
    }
    pub fn take_disk_version(&mut self, expected: &str, revision: u64) -> Result<Page, String> {
        self.ensure_workspace_writable()?;
        if self.ephemeral {
            return self.remote_reload(0, true, Some(crate::backend::DiskCheck::Text(expected)));
        }

        if self.revision != revision {
            return Err("The buffer changed; compare it again.".into());
        }
        self.accept_disk_version(expected)?;
        let disk = Self::open_with_encoding(self.id, self.path.as_ref().unwrap(), &self.encoding)?;
        if disk.text(crate::text_encoding::DECODE_LIMIT)? != expected {
            return Err("The disk file changed again; compare it again.".into());
        }
        self.remember_edit(0);
        self.pieces = disk.pieces;
        self.size = disk.size;
        self.eol = disk.eol;
        self.bom = disk.bom;
        self.stamp = disk.stamp;
        self.finish_edit();
        self.saved_version = Some(self.version);
        self.dirty = false;
        self.page(0)
    }

    pub fn take_host_disk_version(&mut self, digest: [u8; 32]) -> Result<Page, String> {
        self.ensure_workspace_writable()?;
        self.remote_reload(0, true, Some(crate::backend::DiskCheck::Digest(digest)))
    }

    pub fn save_over_host_disk_version(&mut self, digest: [u8; 32]) -> Result<Info, String> {
        self.ensure_workspace_writable()?;
        self.save_remote(None, Some(digest))
    }
    /// Drop edits and undo history without writing to disk. Keep revisions
    /// increasing so recovery checkpoints cannot reuse an older buffer.
    pub fn discard_changes(&mut self) -> Result<Page, String> {
        self.ensure_workspace_writable()?;
        if self.ephemeral {
            return self.remote_reload(0, true, None);
        }

        self.reload(0)
    }
    /// Read a fresh disk copy and its requested page before replacing the
    /// current buffer. A failed read leaves the original text and history intact.
    pub fn reload(&mut self, offset: u64) -> Result<Page, String> {
        self.ensure_workspace_writable()?;
        if self.ephemeral {
            return self.remote_reload(offset, false, None);
        }

        let path = self
            .path
            .as_ref()
            .ok_or("This file has no disk copy to reload.")?;
        let mut replacement = if self.encoding == "UTF-8" {
            Self::open(self.id, path)?
        } else {
            Self::open_with_encoding(self.id, path, &self.encoding)?
        };
        replacement.revision = self.revision.wrapping_add(1);
        let offset = if offset == u64::MAX {
            replacement.size.saturating_sub(PAGE_SIZE)
        } else {
            offset
        };
        let page = replacement.load_page(offset)?;
        *self = replacement;
        Ok(page)
    }
    fn write_encoded_content(&self, output: &mut File) -> Result<(), String> {
        if self.encoding == "UTF-8" {
            let marker = crate::text_encoding::UTF8_BOM;
            if !self.bom
                && self.size >= marker.len() as u64
                && self.read_range(0, marker.len() as u64)? == marker
            {
                return Err(crate::text_encoding::LEADING_MARK_ERROR.into());
            }
            return self.write_content(output, true);
        }
        let text = self.text(crate::text_encoding::DECODE_LIMIT)?;
        let bytes = crate::text_encoding::encode(&text, &self.encoding, self.bom)?;
        output.write_all(&bytes).map_err(err)?;
        output.sync_all().map_err(err)
    }
    pub fn recover(id: u64, saved: &SavedDocument, directory: &Path) -> Result<Self, String> {
        crate::text_encoding::canonical(&saved.encoding)?;
        let mut doc = Self::recover_content(id, saved, directory)?;
        // Legacy clean buffers may be the only copy of a changed or deleted file.
        // Keep the original stamp so Save still detects a conflicting writer.
        if doc.recovered
            && !doc.dirty
            && doc.path.is_some()
            && (doc.stamp.is_none() || doc.check_original().is_err())
        {
            doc.dirty = true;
            doc.saved_version = None;
        }
        Ok(doc)
    }
    pub fn open_or_new(id: u64, path: &Path) -> Result<Self, String> {
        Self::open_or_new_with_encoding(id, path, "UTF-8")
    }
    /// Restore a named buffer using its selected encoding, including when the
    /// file has not been created yet. UTF-8 retains automatic BOM detection.
    pub fn open_or_new_with_encoding(id: u64, path: &Path, label: &str) -> Result<Self, String> {
        Self::recover_reviewed_save(path)?;
        let label = crate::text_encoding::canonical(label)?;
        match fs::symlink_metadata(path) {
            Ok(_) => Self::open_local(id, path, (label != "UTF-8").then_some(label)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let parent = fs::canonicalize(path.parent().ok_or("Invalid file directory.")?)
                    .map_err(err)?;
                if !parent.is_dir() {
                    return Err("Choose an existing directory for the new file.".into());
                }
                let mut doc = Self::empty(id);
                doc.encoding = label.into();
                doc.bom = label.starts_with("UTF-16");
                doc.path = Some(parent.join(path.file_name().ok_or("Invalid filename.")?));
                doc.dirty = true;
                doc.saved_version = None;
                Ok(doc)
            }
            Err(error) => Err(err(error)),
        }
    }
    pub fn from_stdin(id: u64, path: &Path) -> Result<Self, String> {
        // Legacy callers may supply a private spool in the system temp directory.
        if !path
            .file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with("hedit-stdin-"))
            || path.parent().and_then(|p| fs::canonicalize(p).ok())
                != fs::canonicalize(std::env::temp_dir()).ok()
            || !fs::symlink_metadata(path)
                .map_err(err)?
                .file_type()
                .is_file()
        {
            return Err("Invalid stdin handoff file.".into());
        }
        let input = crate::file_io::open_regular_nofollow(path).map_err(err)?;
        #[cfg(not(windows))]
        crate::private_io::verify(&input).map_err(err)?;
        #[cfg(windows)]
        crate::private_io::verify_state_file(&input).map_err(err)?;
        let cleanup = tempfile::TempPath::try_from_path(path).map_err(err)?;
        drop(cleanup);
        Self::from_stdin_file(id, input)
    }

    /// Adopt an already opened, private stdin spool after its handoff is taken.
    pub fn from_stdin_file(id: u64, file: File) -> Result<Self, String> {
        if file.metadata().map_err(err)?.len() > STDIN_LIMIT {
            return Err("Stdin exceeds the 64 MiB handoff limit.".into());
        }
        Self::from_file(id, file, None)
    }
    fn from_file(id: u64, file: File, path: Option<PathBuf>) -> Result<Self, String> {
        let metadata = file.metadata().map_err(err)?;
        if !metadata.is_file() {
            return Err("Choose a regular text file.".into());
        }
        // Preserve the upstream recovery format offset limit.
        if metadata.len() > 9_007_199_254_740_991 {
            return Err("This file exceeds the supported offset range.".into());
        }
        let mut sample = vec![0; metadata.len().min(IO_SIZE) as usize];
        read_exact_at(&file, &mut sample, 0)?;
        if sample.contains(&0)
            || sample.starts_with(&[0xff, 0xfe])
            || sample.starts_with(&[0xfe, 0xff])
        {
            return Err(
                "This looks like a binary file or text in another encoding. For a text file, try File → File encoding…."
                    .into(),
            );
        }
        let bom = sample.starts_with(&[0xef, 0xbb, 0xbf]);
        let start = if bom { 3 } else { 0 };
        let size = metadata.len() - start;
        let unsaved = path.is_none();
        let mut doc = Self {
            id,
            ephemeral: false,
            remote_unloaded: false,
            remote_sequence: 0,
            workspace_lease: None,
            path,
            stamp: if unsaved {
                None
            } else {
                Some(Stamp::from_metadata(&metadata)?)
            },
            pieces: vec![Piece {
                source: Source::disk(file)?,
                start,
                len: size,
            }],
            size,
            revision: 0,
            dirty: unsaved,
            paged: size > SMALL_LIMIT,
            recovered: false,
            undo: vec![],
            redo: vec![],
            version: 0,
            saved_version: if unsaved { None } else { Some(0) },
            line_starts: LineStarts::default(),
            search_identity: SearchIdentity::default(),
            bom,
            eol: detected_eol(&sample),
            encoding: utf8_encoding(),
        };
        if !doc.paged {
            let bytes = doc.read_range(0, size)?;
            reject_binary(&bytes)?;
            std::str::from_utf8(&bytes)
                .map_err(|_| "This file is not valid UTF-8 text.".to_string())?;
            doc.eol = detected_eol(&bytes);
            doc.paged = bytes
                .split(|b| *b == b'\n')
                .any(|line| line.len() > 1024 * 1024);
            if !doc.paged {
                // Fully loaded buffers remain rescuable with Save As after an external edit.
                doc.pieces = vec![Piece {
                    source: Source::Edit(Arc::new(bytes)),
                    start: 0,
                    len: size,
                }];
            }
        }
        doc.check_original()?;
        Ok(doc)
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn info(&self) -> Info {
        Info {
            id: self.id,
            path: self
                .path
                .as_ref()
                .filter(|p| !self.ephemeral || !p.to_string_lossy().contains("/~scratch/"))
                .map(|p| p.to_string_lossy().into_owned()),
            name: self
                .path
                .as_ref()
                .and_then(|p| p.file_name())
                .map(|p| p.to_string_lossy().into_owned())
                .map(|name| {
                    if self.ephemeral {
                        percent_encoding::percent_decode_str(&name)
                            .decode_utf8_lossy()
                            .into_owned()
                    } else {
                        name
                    }
                })
                .unwrap_or_else(|| "Untitled".into()),
            size: self.size,
            revision: self.revision,
            dirty: self.dirty,
            paged: self.paged,
            bom: self.bom,
            eol: if self.eol == "CRLF" { "CRLF" } else { "LF" },
            encoding: self.encoding.clone(),
        }
    }
    fn check_source(&self) -> Result<(), String> {
        // History can retain old open handles after Save As or atomic replacement.
        // Check each handle's own stamp, not just the current document pathname.
        let mut checked = std::collections::HashSet::new();
        for piece in &self.pieces {
            if let Source::Disk(file, stamp) = &piece.source {
                if piece.len > 0
                    && checked.insert(Arc::as_ptr(file) as usize)
                    && Stamp::from_metadata(&file.metadata().map_err(err)?)? != *stamp
                {
                    return Err("A disk source used by this buffer or undo history changed. Keep the current buffer; reload or use a completed recovery copy.".into());
                }
            }
        }
        if !self.recovered
            && self
                .pieces
                .iter()
                .any(|p| p.len > 0 && matches!(p.source, Source::Disk(..)))
        {
            self.check_original()?;
        }
        Ok(())
    }
    fn check_original(&self) -> Result<(), String> {
        if let Some(path) = &self.path {
            if let Some(stamp) = &self.stamp {
                if !stamp.matches(&Stamp::read(path)?) {
                    return Err("This file changed on disk. Keep your buffer and use Save As, or reload from disk. Disk-backed content cannot be read safely after an external change; copy visible pending edits before reloading.".into());
                }
            } else {
                match fs::symlink_metadata(path) {
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(err(error)),
                    Ok(_) => return Err("A file exists at this buffer's path and there is no saved disk version to compare. Use Compare with disk or Save As.".into()),
                }
            }
        }
        Ok(())
    }
    pub fn disk_change_probe(&self) -> Option<DiskChangeProbe> {
        if self.ephemeral {
            return None;
        }
        Some(DiskChangeProbe {
            path: self.path.clone()?,
            stamp: self.stamp.clone()?,
        })
    }

    pub fn external_change(&self) -> (bool, String) {
        if self.ephemeral {
            return self
                .path
                .as_ref()
                .and_then(|p| {
                    crate::backend::lookup(p)
                        .ok()
                        .flatten()
                        .map(|b| b.changed(p))
                })
                .unwrap_or((false, String::new()));
        }

        let (Some(path), Some(stamp)) = (&self.path, &self.stamp) else {
            return (false, String::new());
        };
        match Stamp::read(path) {
            Ok(current) => (
                !stamp.matches(&current),
                format!("{}:{:?}", current.size, current.modified),
            ),
            Err(error) => (true, error),
        }
    }
    pub fn checkpoint_key(&self) -> Result<(u64, bool), String> {
        if self.dirty || self.path.is_none() {
            self.check_source()?;
        }
        Ok((self.revision, self.dirty))
    }
    /// Point an open document at a renamed path. Content, history, and revision
    /// are untouched; only the save target and external-change guard move.
    pub fn retarget(&mut self, path: PathBuf) -> Result<Info, String> {
        self.ensure_workspace_writable()?;
        if self.ephemeral {
            let from = self.path.as_ref().ok_or("Missing remote path.")?;
            crate::backend::lookup(from)?
                .ok_or("Remote workspace unavailable.")?
                .retarget(from, &path)?;
            self.path = Some(path);
            return Ok(self.info());
        }

        let path = fs::canonicalize(&path).map_err(err)?;
        if !path.is_file() {
            return Err("The renamed file is no longer available.".into());
        }
        // Keep the original stamp: an external change before/during the move
        // must still prevent a later save from overwriting unseen bytes.
        self.path = Some(path);
        Ok(self.info())
    }
    fn edit_state(&self, offset: u64) -> EditState {
        EditState {
            splice: None,
            pieces: self.pieces.clone(),
            size: self.size,
            version: self.version,
            offset,
            recovered: self.recovered,
            eol: self.eol,
            encoding: self.encoding.clone(),
            bom: self.bom,
        }
    }
    fn remember_edit(&mut self, offset: u64) {
        if self.ephemeral {
            return;
        } // Host history owns remote undo; retain no second local copy.
        self.undo.push(self.edit_state(offset));
        // Bound history for unsaved files that stay open for days.
        if self.undo.len() > 256 {
            self.undo.remove(0);
        }
        self.redo.clear();
    }
    fn finish_edit(&mut self) {
        self.revision += 1;
        self.version = self.revision;
        self.dirty = true;
    }
    pub fn history_splice(&self, redo: bool) -> Option<HistorySplice> {
        let states = if redo { &self.redo } else { &self.undo };
        states.last().and_then(|state| state.splice)
    }

    pub fn history(&mut self, redo: bool, offset: u64, revision: u64) -> Result<Page, String> {
        self.history_at_cursor(redo, offset, revision, 0)
            .map(|(page, _)| page)
    }

    /// Restore a local view whose saved cursor is relative to the old page.
    /// Return the number of characters skipped before the restored page.
    pub fn history_at_cursor(
        &mut self,
        redo: bool,
        offset: u64,
        revision: u64,
        cursor: usize,
    ) -> Result<(Page, usize), String> {
        self.ensure_workspace_writable()?;
        if self.ephemeral {
            if revision != self.revision {
                return Err("The document changed before undo could be applied.".into());
            }
            let path = self.path.clone().ok_or("Remote location missing.")?;
            let backend = crate::backend::lookup(&path)?.ok_or("Remote workspace unavailable.")?;
            if self.remote_unloaded {
                let info = backend.history_manifest(&path, redo, self.remote_sequence)?;
                return self
                    .install_remote_manifest(path, info)
                    .map(|page| (page, 0));
            }
            let buffer = backend.history(&path, redo, self.remote_sequence)?;
            let next = self.revision.wrapping_add(1);
            *self = Self::remote_memory(
                self.id,
                path,
                buffer.text,
                next,
                buffer.dirty,
                buffer.encoding,
                buffer.bom,
            )?;
            self.remote_sequence = buffer.revision;
            return self.page(offset).map(|page| (page, 0));
        }

        if revision != self.revision {
            return Err("The document changed before undo could be applied.".into());
        }
        self.check_source()?;
        let saved = if redo {
            self.redo.last()
        } else {
            self.undo.last()
        };
        if let Some(saved) = saved.cloned() {
            let mut candidate = self.clone();
            candidate.pieces = saved.pieces;
            candidate.size = saved.size;
            candidate.version = saved.version;
            candidate.recovered = saved.recovered;
            candidate.eol = saved.eol;
            candidate.encoding = saved.encoding;
            candidate.bom = saved.bom;
            candidate.revision += 1;
            candidate.dirty = candidate.saved_version != Some(candidate.version);
            let mut page = candidate.page(saved.offset)?;
            let mut skipped = 0;
            // An edit can promote a full buffer to paged mode, or grow an
            // existing page. Find the caret before committing the history
            // change so a failed read leaves the current revision intact.
            while cursor > skipped
                && page.end < candidate.size
                && cursor - skipped > page.text.chars().count()
            {
                // Overlap to keep nearby selections and the preceding line.
                let next = candidate.page(page.start + PAGE_SIZE / 2)?;
                skipped += page.cursor_at(next.start)?;
                page = next;
            }
            let mut current = self.edit_state(offset);
            current.splice = saved.splice.map(HistorySplice::reverse);
            if redo {
                candidate.redo.pop();
                candidate.undo.push(current);
            } else {
                candidate.undo.pop();
                candidate.redo.push(current);
            }
            *self = candidate;
            return Ok((page, skipped));
        }
        self.page(offset).map(|page| (page, 0))
    }
    /// Read a bounded projection from a worker. Check disk-backed pieces on
    /// both sides of the read so callers can bind spans to this revision.
    pub fn projection_text(
        &mut self,
        range: std::ops::Range<u64>,
        limit: usize,
        revision: u64,
    ) -> Result<String, String> {
        let len = range
            .end
            .checked_sub(range.start)
            .ok_or("Invalid document range.")?;
        if revision != self.revision {
            return Err("The document changed before the content could be read.".into());
        }
        if len > limit as u64 {
            return Err(format!(
                "This content exceeds the {limit}-byte preview limit."
            ));
        }
        self.load_remote_content()?;
        self.check_source()?;
        let bytes = self.read_range(range.start, len)?;
        self.check_source()?;
        String::from_utf8(bytes).map_err(err)
    }

    fn read_range(&self, start: u64, len: u64) -> Result<Vec<u8>, String> {
        if self.remote_unloaded {
            return Err("Open the SSH document to load its text.".into());
        }
        if start > self.size || len > self.size - start {
            return Err("Invalid document range.".into());
        }
        let mut output = vec![0; len as usize];
        let mut logical = 0;
        let mut written = 0;
        for piece in &self.pieces {
            let piece_end = logical + piece.len;
            if piece_end > start && logical < start + len {
                let local_start = start.saturating_sub(logical);
                let count = (piece.len - local_start).min(len - written as u64) as usize;
                let dest = &mut output[written..written + count];
                match &piece.source {
                    Source::Disk(file, _) => read_exact_at(file, dest, piece.start + local_start)?,
                    Source::Edit(bytes) => dest.copy_from_slice(
                        &bytes[(piece.start + local_start) as usize
                            ..(piece.start + local_start) as usize + count],
                    ),
                }
                written += count;
            }
            logical = piece_end;
            if written == len as usize {
                break;
            }
        }
        Ok(output)
    }
    /// Open at a one-based line and UTF-16 column. Keep some context above a
    /// jump, but avoid the separate source checks for the common first page.
    pub fn page_at_location(&mut self, line: u64, column: u64) -> Result<(Page, usize), String> {
        if (line, column) == (1, 1) {
            return self.page(0).map(|page| (page, 0));
        }
        let offset = self.location_offset(line, column)?;
        let page = self.page(offset.saturating_sub(4096))?;
        let cursor = page.cursor_at(offset)?;
        Ok((page, cursor))
    }

    pub fn page(&mut self, offset: u64) -> Result<Page, String> {
        self.load_remote_content()?;
        self.check_source()?;
        let mut start = if self.paged { offset.min(self.size) } else { 0 };
        // A requested byte can be in the middle of a UTF-8 scalar or CRLF.
        if start > 0 && start < self.size {
            let prefix_start = start.saturating_sub(3);
            let around = self.read_range(prefix_start, (self.size - prefix_start).min(7))?;
            let requested = (start - prefix_start) as usize;
            if around[requested] & 0xc0 == 0x80 {
                let lead = around[..requested]
                    .iter()
                    .rposition(|byte| byte & 0xc0 != 0x80)
                    .ok_or("This section is not valid UTF-8 text.")?;
                let width = match around[lead] {
                    0xc2..=0xdf => 2,
                    0xe0..=0xef => 3,
                    0xf0..=0xf4 => 4,
                    _ => 0,
                };
                let end = lead + width;
                if requested >= end
                    || around
                        .get(lead..end)
                        .and_then(|b| std::str::from_utf8(b).ok())
                        .is_none()
                {
                    return Err("This section is not valid UTF-8 text.".into());
                }
                start = prefix_start + end as u64;
            }
        }
        if start > 0 && start < self.size && self.read_range(start - 1, 2)? == b"\r\n" {
            start += 1;
        }
        let limit = if self.paged { PAGE_SIZE } else { self.size };
        let mut bytes = self.read_range(start, (self.size - start).min(limit))?;
        reject_binary(&bytes)?;
        if self.eol == "Unknown" {
            self.eol = detected_eol(&bytes);
        }
        if start + (bytes.len() as u64) < self.size {
            // Back up at most 3 bytes for the last, incomplete scalar.
            match std::str::from_utf8(&bytes) {
                Ok(_) => (),
                Err(e) if e.error_len().is_none() => bytes.truncate(e.valid_up_to()),
                Err(_) => return Err("This section is not valid UTF-8 text.".into()),
            }
            if bytes.last() == Some(&b'\r') {
                bytes.pop();
            }
            // Prefer a complete line, without scanning/allocating an unbounded line.
            if let Some(last_newline) = bytes
                .iter()
                .enumerate()
                .rfind(|(index, byte)| {
                    **byte == b'\n'
                        && (self.eol != "CRLF" || (*index > 0 && bytes[*index - 1] == b'\r'))
                })
                .map(|(index, _)| index)
            {
                if bytes.len() - last_newline < 4096 {
                    bytes.truncate(last_newline + 1);
                }
            }
        }
        let end = start + bytes.len() as u64;
        let text = String::from_utf8(bytes)
            .map_err(|_| "This section is not valid UTF-8 text.".to_string())?;
        self.check_source()?;
        Ok(Page {
            text,
            start,
            end,
            info: self.info(),
        })
    }
    pub fn load_page(&mut self, offset: u64) -> Result<Page, String> {
        let page = self.page(offset)?;
        if !self.paged {
            self.pieces = vec![Piece {
                source: Source::Edit(Arc::new(page.text.as_bytes().to_vec())),
                start: 0,
                len: self.size,
            }];
        }
        Ok(page)
    }
    /// Find the one-based line and UTF-16 column of an absolute byte offset.
    pub fn navigation_position(&self, offset: u64) -> Result<(u64, u64), String> {
        self.check_source()?;
        let offset = offset.min(self.size);
        let (mut at, mut line, mut column, mut trailing_crs) = (0, 1, 1, 0);
        while at < offset {
            let bytes = self.read_range(at, (offset - at).min(IO_SIZE))?;
            let text = match std::str::from_utf8(&bytes) {
                Ok(text) => text,
                Err(error) if error.error_len().is_none() && at + (bytes.len() as u64) < offset => {
                    std::str::from_utf8(&bytes[..error.valid_up_to()]).map_err(err)?
                }
                Err(error) => return Err(err(error)),
            };
            let bytes = text.as_bytes();
            let suffix = if let Some(last) = memchr::memrchr(b'\n', bytes) {
                line += memchr::memchr_iter(b'\n', bytes).count() as u64;
                column = 1;
                trailing_crs = 0;
                &text[last + 1..]
            } else {
                text
            };
            column += if suffix.is_ascii() {
                suffix.len() as u64
            } else {
                suffix.encode_utf16().count() as u64
            };
            if !suffix.is_empty() {
                let crs = suffix.bytes().rev().take_while(|&b| b == b'\r').count() as u64;
                trailing_crs = if crs == suffix.len() as u64 {
                    trailing_crs + crs
                } else {
                    crs
                };
            }
            at += text.len() as u64;
        }
        self.check_source()?;
        Ok((line, column - trailing_crs))
    }

    /// Resolve a one-based line and UTF-16 column, counting LF and CRLF in mixed text.
    pub fn location_offset(&mut self, line: u64, col: u64) -> Result<u64, String> {
        if line == 0 || col == 0 {
            return Err("Line and column must be positive.".into());
        }
        self.load_remote_content()?;
        self.check_source()?;
        // Publish the new offsets only after the source passes its final check.
        let mut starts = std::mem::take(&mut self.line_starts);
        let (mut current_line, mut cursor) = starts.nearest(self.revision, line);
        let mut line_start = cursor;
        let mut previous_cr = false;
        while cursor < self.size && current_line < line {
            let bytes = self.read_range(cursor, (self.size - cursor).min(IO_SIZE))?;
            if self.eol == "Unknown" {
                if let Some(index) = memchr::memchr(b'\n', &bytes) {
                    let crlf = if index == 0 {
                        previous_cr
                    } else {
                        bytes[index - 1] == b'\r'
                    };
                    self.eol = if crlf { "CRLF" } else { "LF" };
                }
            }
            let count = memchr::memchr_iter(b'\n', &bytes).count() as u64;
            if count >= line - current_line {
                let index = memchr::memchr_iter(b'\n', &bytes)
                    .nth((line - current_line - 1) as usize)
                    .unwrap();
                line_start = cursor + index as u64 + 1;
                current_line = line;
            } else if count > 0 {
                current_line += count;
                if self.paged {
                    line_start = cursor + memchr::memrchr(b'\n', &bytes).unwrap() as u64 + 1;
                }
            }
            if self.paged && count > 0 {
                starts.remember(current_line, line_start, self.size);
            }
            previous_cr = bytes.last() == Some(&b'\r');
            cursor += bytes.len() as u64;
        }
        let offset = if current_line < line {
            self.size
        } else {
            self.column_offset(line_start, col)?
        };
        self.check_source()?;
        self.line_starts = starts;
        Ok(offset)
    }

    fn column_offset(&mut self, mut cursor: u64, col: u64) -> Result<u64, String> {
        let mut remaining = col - 1;
        while cursor < self.size && remaining > 0 {
            let mut bytes = self.read_range(cursor, (self.size - cursor).min(IO_SIZE))?;
            if cursor + (bytes.len() as u64) < self.size {
                if let Err(error) = std::str::from_utf8(&bytes) {
                    if error.error_len().is_some() {
                        return Err("This section is not valid UTF-8 text.".into());
                    }
                    bytes.truncate(error.valid_up_to());
                }
                if bytes.last() == Some(&b'\r') {
                    bytes.pop();
                }
            }
            let text = std::str::from_utf8(&bytes).map_err(err)?;
            if self.eol == "Unknown" {
                self.eol = detected_eol(&bytes);
            }
            let newline = text.find('\n');
            let end = newline.map_or(text.len(), |at| {
                at - usize::from(text[..at].ends_with('\r'))
            });
            for (index, character) in text[..end].char_indices() {
                let width = character.len_utf16() as u64;
                if remaining < width {
                    return Ok(cursor + index as u64);
                }
                remaining -= width;
                if remaining == 0 {
                    return Ok(cursor + index as u64 + character.len_utf8() as u64);
                }
            }
            cursor += end as u64;
            if newline.is_some() {
                break;
            }
        }
        Ok(cursor)
    }
    pub fn replace(
        &mut self,
        start: u64,
        end: u64,
        text: String,
        revision: u64,
    ) -> Result<Info, String> {
        self.replace_from_page(start, start..end, text, revision)
    }

    /// Replace an absolute byte range. Undo restores the original page because
    /// the editor's saved selection is relative to that page.
    pub fn replace_from_page(
        &mut self,
        page_start: u64,
        range: std::ops::Range<u64>,
        text: String,
        revision: u64,
    ) -> Result<Info, String> {
        let (start, end) = (range.start, range.end);
        self.ensure_workspace_writable()?;
        if self.remote_unloaded {
            return Err("Wait for the SSH document to finish loading before editing.".into());
        }
        if text.contains('\0') {
            return Err("Text files cannot contain NUL characters.".into());
        }
        if revision != self.revision {
            return Err("The document changed before this edit could be applied.".into());
        }
        self.check_source()?;
        if page_start > start || start > end || end > self.size {
            return Err("Invalid edit range.".into());
        }
        for boundary in [start, end] {
            if boundary > 0
                && boundary < self.size
                && self.read_range(boundary, 1)?[0] & 0xc0 == 0x80
            {
                return Err("An edit cannot split a UTF-8 character.".into());
            }
        }
        if self.ephemeral {
            self.send_remote_edit(start, end, &text)?;
        }
        let replacement_len = text.len() as u64;
        if self.eol == "Unknown" {
            // The view used LF while no separator was known. Keep that contract
            // when committing edits, including pasted CRLF represented literally.
            self.eol = "LF";
        }
        // Once promoted, retain backend history and bounded views across undo.
        self.paged |= self.size - (end - start) + replacement_len > SMALL_LIMIT
            || text.split('\n').any(|line| line.len() > IO_SIZE as usize);
        self.remember_edit(page_start);
        if let Some(state) = self.undo.last_mut() {
            state.splice = Some(HistorySplice {
                start,
                removed: replacement_len,
                inserted: end - start,
            });
        }
        let mut next = Vec::new();
        let mut logical = 0;
        let mut added = (!text.is_empty()).then(|| text.into_bytes());
        for piece in &self.pieces {
            let piece_end = logical + piece.len;
            if logical < start {
                let keep = (start - logical).min(piece.len);
                if keep > 0 {
                    next.push(Piece {
                        len: keep,
                        ..piece.clone()
                    });
                }
            }
            if piece_end >= start {
                if let Some(bytes) = added.take() {
                    push_edit(&mut next, bytes);
                }
            }
            if piece_end > end {
                let skip = end.saturating_sub(logical);
                next.push(Piece {
                    start: piece.start + skip,
                    len: piece.len - skip,
                    ..piece.clone()
                });
            }
            logical = piece_end;
        }
        if let Some(bytes) = added {
            push_edit(&mut next, bytes);
        }
        self.pieces = next;
        self.size = self.size - (end - start) + replacement_len;
        self.finish_edit();
        Ok(self.info())
    }

    fn send_remote_edit(&mut self, start: u64, end: u64, text: &str) -> Result<(), String> {
        if self.size - (end - start) + text.len() as u64 > crate::notebook::MAX_BYTES as u64 {
            return Err("Remote files are limited to 8 MiB of decoded text.".into());
        }
        let path = self.path.as_ref().ok_or("Remote location missing.")?;
        let backend = crate::backend::lookup(path)?.ok_or("Remote workspace unavailable.")?;
        backend.document(
            path,
            crate::backend::DocumentChange::Edit {
                expected_revision: self.remote_sequence,
                start,
                end,
                text: text.to_owned(),
            },
        )?;
        self.remote_sequence += 1;
        Ok(())
    }
    /// Commit text and its explicit newline policy as one undoable edit.
    pub fn replace_with_line_ending(
        &mut self,
        start: u64,
        end: u64,
        text: String,
        revision: u64,
        crlf: bool,
    ) -> Result<Info, String> {
        self.ensure_workspace_writable()?;
        if self.paged {
            return Err("Line-ending conversion requires a fully loaded file.".into());
        }
        self.replace(start, end, text, revision)?;
        self.eol = if crlf { "CRLF" } else { "LF" };
        Ok(self.info())
    }
    fn write_content(&self, output: &mut File, require_text: bool) -> Result<(), String> {
        self.check_source()?;
        #[cfg(target_os = "linux")]
        reserve_output(output, self.size + if self.bom { 3 } else { 0 });
        if self.bom {
            output.write_all(&[0xef, 0xbb, 0xbf]).map_err(err)?;
        }
        let mut write = |bytes: &[u8]| {
            if require_text && memchr::memchr(0, bytes).is_some() {
                return Err("Text files cannot contain NUL characters.".into());
            }
            output.write_all(bytes).map_err(err)
        };
        let mut buffer = None;
        for piece in &self.pieces {
            match &piece.source {
                Source::Edit(bytes) => {
                    write(&bytes[piece.start as usize..(piece.start + piece.len) as usize])?;
                }
                Source::Disk(file, _) => {
                    let buffer =
                        buffer.get_or_insert_with(|| vec![0; self.size.min(IO_SIZE) as usize]);
                    let mut local = 0;
                    while local < piece.len {
                        let count = (piece.len - local).min(IO_SIZE) as usize;
                        read_exact_at(file, &mut buffer[..count], piece.start + local)?;
                        write(&buffer[..count])?;
                        local += count as u64;
                    }
                }
            }
        }
        output.sync_all().map_err(err)?;
        self.check_source()?;
        Ok(())
    }
    pub fn snapshot(
        &self,
        directory: &Path,
        relative_directory: &Path,
        sources: &mut SnapshotSources,
    ) -> Result<SavedDocument, String> {
        if self.ephemeral {
            return Err("Remote content cannot use local disk storage.".into());
        }

        if self.dirty || self.path.is_none() {
            self.check_source()?;
        }
        let pieces = if self.paged && self.dirty {
            let pieces = self
                .pieces
                .iter()
                .map(|piece| {
                    Ok(SavedPiece {
                        buffer: sources.copy(&piece.source, directory, relative_directory)?,
                        start: piece.start,
                        len: piece.len,
                    })
                })
                .collect::<Result<Vec<_>, String>>()?;
            self.check_source()?;
            Some(pieces)
        } else {
            None
        };
        let buffer = if pieces.is_none() && (self.dirty || self.path.is_none()) {
            let name = format!("buffer-{}.txt", self.id);
            let mut file = File::create(directory.join(&name)).map_err(err)?;
            self.write_content(&mut file, false)?;
            Some(relative_directory.join(name))
        } else {
            None
        };
        Ok(SavedDocument {
            path: self.path.clone(),
            stamp: self.stamp.clone(),
            size: self.size,
            dirty: self.dirty,
            paged: self.paged,
            bom: self.bom,
            eol: self.eol.into(),
            encoding: self.encoding.clone(),
            buffer,
            pieces,
        })
    }
    fn recover_content(id: u64, saved: &SavedDocument, directory: &Path) -> Result<Self, String> {
        if saved.size > 9_007_199_254_740_991 {
            return Err("Invalid session buffer size.".into());
        }
        if let Some(saved_pieces) = &saved.pieces {
            let mut pieces = Vec::new();
            let mut size = 0u64;
            // Many disjoint pieces can refer to the same recovery file.
            // Use one handle and one consistent length and stamp per source.
            let mut files = std::collections::HashMap::new();
            for piece in saved_pieces {
                validate_buffer_path(&piece.buffer)?;
                let (file, stamp) = match files.entry(&piece.buffer) {
                    std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
                    std::collections::hash_map::Entry::Vacant(entry) => {
                        let file = Arc::new(
                            crate::file_io::open_regular(&directory.join(&piece.buffer))
                                .map_err(err)?,
                        );
                        let stamp = Stamp::from_metadata(&file.metadata().map_err(err)?)?;
                        entry.insert((file, stamp))
                    }
                };
                if piece
                    .start
                    .checked_add(piece.len)
                    .is_none_or(|end| end > stamp.size)
                {
                    return Err("A recovery source is truncated or invalid.".into());
                }
                size = size
                    .checked_add(piece.len)
                    .ok_or("Invalid recovery size.")?;
                pieces.push(Piece {
                    source: Source::Disk(Arc::clone(file), stamp.clone()),
                    start: piece.start,
                    len: piece.len,
                });
            }
            if size != saved.size {
                return Err("Invalid recovery piece lengths.".into());
            }
            return Ok(Self {
                id,
                ephemeral: false,
                remote_unloaded: false,
                remote_sequence: 0,
                workspace_lease: None,
                path: saved.path.clone(),
                stamp: saved.stamp.clone(),
                pieces,
                size,
                revision: 0,
                dirty: saved.dirty,
                paged: true,
                bom: saved.bom,
                eol: match saved.eol.as_str() {
                    "CRLF" => "CRLF",
                    "Unknown" => "Unknown",
                    _ => "LF",
                },
                encoding: saved.encoding.clone(),
                recovered: true,
                undo: vec![],
                redo: vec![],
                version: 0,
                saved_version: if saved.dirty { None } else { Some(0) },
                line_starts: LineStarts::default(),
                search_identity: SearchIdentity::default(),
            });
        }
        let Some(buffer) = &saved.buffer else {
            let path = saved
                .path
                .as_ref()
                .ok_or("The session has no file or buffer.")?;
            let mut doc = if saved.encoding == "UTF-8" {
                Self::open(id, path)?
            } else {
                Self::open_with_encoding(id, path, &saved.encoding)?
            };
            doc.paged |= saved.paged;
            return Ok(doc);
        };
        validate_buffer_path(buffer)?;
        let file = crate::file_io::open_regular(&directory.join(buffer)).map_err(err)?;
        let expected = saved
            .size
            .checked_add(if saved.bom { 3 } else { 0 })
            .ok_or("Invalid buffer size.")?;
        if file.metadata().map_err(err)?.len() != expected {
            return Err("The session buffer is truncated or was changed.".into());
        }
        Ok(Self {
            id,
            ephemeral: false,
            remote_unloaded: false,
            remote_sequence: 0,
            workspace_lease: None,
            path: saved.path.clone(),
            stamp: saved.stamp.clone(),
            pieces: vec![Piece {
                source: Source::disk(file)?,
                start: if saved.bom { 3 } else { 0 },
                len: saved.size,
            }],
            size: saved.size,
            revision: 0,
            dirty: saved.dirty,
            paged: saved.paged || saved.size > SMALL_LIMIT,
            bom: saved.bom,
            eol: match saved.eol.as_str() {
                "CRLF" => "CRLF",
                "Unknown" => "Unknown",
                _ => "LF",
            },
            encoding: saved.encoding.clone(),
            recovered: true,
            undo: vec![],
            redo: vec![],
            version: 0,
            saved_version: if saved.dirty { None } else { Some(0) },
            line_starts: LineStarts::default(),
            search_identity: SearchIdentity::default(),
        })
    }
    fn save_remote(
        &mut self,
        target: Option<&Path>,
        expected_digest: Option<[u8; 32]>,
    ) -> Result<Info, String> {
        self.save_remote_via(target, |path, target, sequence| {
            let backend = crate::backend::lookup(path)?.ok_or("Remote workspace unavailable.")?;
            backend.save(path, target, sequence, expected_digest)
        })
    }

    /// Apply a transport-specific save result while keeping the document's
    /// sequence and local acknowledgement in one place.
    pub fn save_remote_via<E: From<String>>(
        &mut self,
        target: Option<&Path>,
        save: impl FnOnce(&Path, Option<&Path>, u64) -> Result<PathBuf, E>,
    ) -> Result<Info, E> {
        self.ensure_workspace_writable()?;
        if !self.ephemeral {
            return Err("The file is not an SSH document.".to_owned().into());
        }
        let path = self
            .path
            .clone()
            .ok_or_else(|| "Remote location missing.".to_owned())?;
        let saved = save(&path, target, self.remote_sequence)?;
        self.confirm_remote_save(&path, &saved, self.remote_sequence)
            .ok_or_else(|| {
                "The SSH document changed before applying the save receipt."
                    .to_owned()
                    .into()
            })
    }

    pub fn save(&mut self, target: Option<PathBuf>) -> Result<Info, String> {
        self.ensure_workspace_writable()?;
        if self.ephemeral {
            return self.save_remote(target.as_deref(), None);
        }
        self.save_local(target, None)
    }

    pub(crate) fn save_reviewed(
        &mut self,
        path: &Path,
        expected_digest: &[u8; 32],
    ) -> Result<[u8; 32], String> {
        self.ensure_workspace_writable()?;
        if self.ephemeral {
            return Err("Remote replacements must be saved by their workspace.".into());
        }
        crate::search::check_undo_size(self.size, crate::text_encoding::DECODE_LIMIT)?;
        let mut review = SaveReview {
            path,
            expected: expected_digest,
            written: [0; 32],
        };
        self.save_local(None, Some(&mut review))?;
        Ok(review.written)
    }

    fn save_local(
        &mut self,
        target: Option<PathBuf>,
        mut review: Option<&mut SaveReview<'_>>,
    ) -> Result<Info, String> {
        let requested = target
            .or_else(|| self.path.clone())
            .ok_or("Choose a path using Save As.")?;
        let target = if let Some(review) = &review {
            entry_in_existing_parent(review.path)?
        } else {
            save_destination(&requested)?
        };
        save_target::review::recover(&target)?;
        self.check_source()?;
        if self
            .path
            .as_ref()
            .is_some_and(|path| path == &requested || path == &target)
        {
            self.check_original()?;
        }
        let metadata = if review.is_some() {
            fs::symlink_metadata(&target)
        } else {
            fs::metadata(&target)
        };
        let target_metadata = match metadata {
            Ok(meta) => Some(meta),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(err(error)),
        };
        if target_metadata
            .as_ref()
            .is_some_and(|meta| meta.permissions().readonly())
        {
            return Err("The file is read-only. Use Save As to choose another path.".into());
        }
        let target_stamp = target_metadata
            .as_ref()
            .map(Stamp::from_metadata)
            .transpose()?;
        if review.is_some()
            && (!target_metadata.as_ref().is_some_and(Metadata::is_file)
                || !self
                    .stamp
                    .as_ref()
                    .zip(target_stamp.as_ref())
                    .is_some_and(|(original, target)| original.matches(target)))
        {
            return Err("The reviewed replacement file changed before saving.".into());
        }
        let parent = target.parent().ok_or("Invalid save directory.")?;
        let staging = if review.is_some() {
            Some(save_target::review::staging_directory(parent).map_err(err)?)
        } else {
            target_stamp
                .as_ref()
                .map(|_| save_target::staging_directory(parent))
                .transpose()
                .map_err(err)?
        };
        let directory = staging.as_ref().map_or(parent, |dir| dir.path());
        let mut temp = if review.is_some() {
            save_target::review::candidate(directory)
        } else {
            NamedTempFile::new_in(directory)
        }
        .map_err(err)?;
        // Preserve access restrictions before any content reaches the temporary
        // file, as well as when it replaces the destination.
        if target_metadata.is_some() {
            save_permissions::copy(&target, &temp)
                .map_err(|error| format!("Could not preserve save permissions: {error}"))?;
        }
        self.write_encoded_content(temp.as_file_mut())?;
        if let Some(review) = review.as_mut() {
            let file = temp.as_file_mut();
            let size = file.metadata().map_err(err)?.len();
            crate::search::check_undo_size(size, crate::text_encoding::DECODE_LIMIT)?;
            file.rewind().map_err(err)?;
            review.written = crate::file_io::sha256(file, size).map_err(err)?;
        }
        self.check_source()?;
        if self.path.as_ref() == Some(&target) {
            self.check_original()?;
        }
        let now = if target.exists() {
            let meta = fs::metadata(&target).map_err(err)?;
            if meta.permissions().readonly() {
                return Err("The file is read-only. Use Save As to choose another path.".into());
            }
            save_permissions::copy(&target, &temp)
                .map_err(|error| format!("Could not preserve save permissions: {error}"))?;
            temp.as_file().sync_all().map_err(err)?;
            Some(Stamp::from_metadata(&meta)?)
        } else {
            None
        };
        if now != target_stamp {
            return Err("The destination changed while saving. Your edits are still available; retry or choose another path.".into());
        }
        // A destination checked as absent must still be absent at publication.
        let file = if let (Some(expected), Some(staging)) = (target_stamp, staging) {
            if let Some(review) = review {
                save_target::review::replace(
                    temp,
                    staging,
                    &target,
                    &expected,
                    *review.expected,
                    review.written,
                )
            } else {
                save_target::replace(temp, staging, &target, &expected)
            }
            .map_err(|error| format!("Could not publish the saved file: {error}"))?
        } else {
            save_target::create(temp, &target)?
        };
        self.stamp = Some(Stamp::from_metadata(&file.metadata().map_err(err)?)?);
        self.path = Some(target);
        if self.paged && self.encoding == "UTF-8" {
            self.pieces = vec![Piece {
                source: Source::disk(file)?,
                start: if self.bom { 3 } else { 0 },
                len: self.size,
            }];
        } else {
            let bytes = self.read_range(0, self.size)?;
            self.pieces = vec![Piece {
                source: Source::Edit(Arc::new(bytes)),
                start: 0,
                len: self.size,
            }];
        }
        self.dirty = false;
        self.saved_version = Some(self.version);
        self.revision += 1;
        self.recovered = false;
        Ok(self.info())
    }
    pub fn replace_all(
        &mut self,
        query: &str,
        replacement: &str,
        revision: u64,
        progress: impl Fn(u64, u64),
    ) -> Result<(Page, u64), String> {
        self.ensure_workspace_writable()?;
        if replacement.contains('\0') {
            return Err("Text files cannot contain NUL characters.".into());
        }
        if self.ephemeral {
            if revision != self.revision {
                return Err("The document changed before replacement.".into());
            }
            if query.is_empty() {
                return Err("Enter search text.".into());
            }
            let text = self.text(64 * 1024 * 1024)?;
            let count = text.matches(query).count() as u64;
            if count > 0 && query != replacement {
                let next = text.replace(query, replacement);
                if next.len() > 64 * 1024 * 1024 {
                    return Err("Replacement is too large.".into());
                }
                self.replace(0, self.size, next, self.revision)?;
            }
            return Ok((self.page(0)?, count));
        }

        if revision != self.revision {
            return Err("The document changed before replacement could start.".into());
        }
        if query.is_empty() || query.len() > 4096 {
            return Err("Enter between 1 and 4096 bytes to replace.".into());
        }
        self.check_source()?;
        let mut output = tempfile::tempfile().map_err(err)?;
        let mut writer = io::BufWriter::with_capacity(IO_SIZE as usize, &mut output);
        let finder = memchr::memmem::Finder::new(query.as_bytes());
        let mut cursor = 0;
        let mut count = 0;
        let mut size = 0;
        let mut last_progress = 0;
        while cursor < self.size {
            let bytes = self.read_range(
                cursor,
                (self.size - cursor).min(IO_SIZE + query.len() as u64),
            )?;
            let covered = IO_SIZE.min(self.size - cursor) as usize;
            let mut local = 0;
            while let Some(found) = finder.find(&bytes[local..]) {
                let position = local + found;
                if position >= covered {
                    break;
                }
                writer.write_all(&bytes[local..position]).map_err(err)?;
                writer.write_all(replacement.as_bytes()).map_err(err)?;
                size += (position - local + replacement.len()) as u64;
                count += 1;
                local = position + query.len();
            }
            let consumed = covered.max(local);
            if local < consumed {
                writer.write_all(&bytes[local..consumed]).map_err(err)?;
                size += (consumed - local) as u64;
            }
            cursor += consumed as u64;
            if cursor - last_progress >= 16 * IO_SIZE || cursor == self.size {
                progress(cursor, self.size);
                last_progress = cursor;
            }
        }
        writer.flush().map_err(err)?;
        drop(writer);
        output.sync_all().map_err(err)?;
        self.check_source()?;
        if count > 0 && query != replacement {
            self.paged |= size > SMALL_LIMIT;
            self.remember_edit(0);
            self.pieces = vec![Piece {
                source: Source::disk(output)?,
                start: 0,
                len: size,
            }];
            self.size = size;
            self.recovered = true;
            self.finish_edit();
        }
        Ok((self.page(0)?, count))
    }
    /// Search the logical UTF-8 document with full regex context and bounded
    /// heap use, including matches that cross an editor page boundary.
    pub fn find_pattern(
        &self,
        regex: &regex::Regex,
        scope: Option<std::ops::Range<usize>>,
        anchor: u64,
        previous: bool,
        skip_zero: bool,
        cancelled: impl Fn() -> bool,
    ) -> Result<Option<(std::ops::Range<usize>, usize)>, String> {
        self.find_pattern_inner(
            PatternSearch {
                regex,
                scope,
                anchor,
                previous,
                skip_zero,
            },
            None,
            cancelled,
        )
    }

    /// Reuse a validated snapshot for a subsequent search of the same revision.
    pub fn find_pattern_cached(
        &self,
        search: PatternSearch<'_>,
        cache: &mut PatternSnapshotCache,
        cancelled: impl Fn() -> bool,
    ) -> Result<Option<(std::ops::Range<usize>, usize)>, String> {
        self.find_pattern_inner(search, Some(cache), cancelled)
    }

    fn find_pattern_inner(
        &self,
        search: PatternSearch<'_>,
        cache: Option<&mut PatternSnapshotCache>,
        cancelled: impl Fn() -> bool,
    ) -> Result<Option<(std::ops::Range<usize>, usize)>, String> {
        self.check_source()?;
        if cancelled() {
            return Err("Search cancelled.".into());
        }
        let PatternSearch {
            regex,
            scope,
            anchor,
            previous,
            skip_zero,
        } = search;
        let scan = |text: &str| {
            let scope = scope.unwrap_or(0..text.len());
            if text.get(scope.clone()).is_none() {
                return Err("Invalid search selection.".into());
            }
            let mut first = None;
            let mut last = None;
            let mut selected = None;
            let mut count = 0;
            for hit in crate::search::scoped_matches(regex, text, scope) {
                if cancelled() {
                    return Err("Search cancelled.".into());
                }
                let at = hit.start() as u64;
                let range = hit.range();
                first.get_or_insert_with(|| range.clone());
                if (previous && at < anchor)
                    || (!previous
                        && selected.is_none()
                        && at >= anchor
                        && !(skip_zero && range.is_empty() && at == anchor))
                {
                    selected = Some(range.clone());
                }
                last = Some(range);
                count += 1;
            }
            if cancelled() {
                return Err("Search cancelled.".into());
            }
            Ok(selected
                .or(if previous { last } else { first })
                .map(|hit| (hit, count)))
        };
        let result = if self.size <= SMALL_LIMIT {
            scan(&self.text(SMALL_LIMIT)?)
        } else if let Some(cache) = cache.filter(|_| self.size <= PatternSnapshotCache::MAX_BYTES) {
            cache.scan(self, &cancelled, scan)
        } else {
            scan(self.build_search_snapshot(&cancelled)?.as_str())
        };
        self.check_source()?;
        result
    }

    fn build_search_snapshot(&self, cancelled: &impl Fn() -> bool) -> Result<SnapshotText, String> {
        let mut snapshot = tempfile::tempfile().map_err(err)?;
        let mut start = 0;
        while start < self.size {
            if cancelled() {
                return Err("Search cancelled.".into());
            }
            let len = IO_SIZE.min(self.size - start);
            let bytes = self.read_range(start, len)?;
            if bytes.iter().all(|&byte| byte == 0) {
                snapshot
                    .seek(io::SeekFrom::Current(len as i64))
                    .map_err(err)?;
            } else {
                snapshot.write_all(&bytes).map_err(err)?;
            }
            start += len;
        }
        // A trailing hole must still be readable up to the logical EOF.
        snapshot.set_len(self.size).map_err(err)?;
        self.check_source()?;
        // SAFETY: this is an anonymous private file with no other writers.
        let mapped = unsafe { memmap2::Mmap::map(&snapshot) }.map_err(err)?;
        std::str::from_utf8(&mapped).map_err(err)?;
        if cancelled() {
            return Err("Search cancelled.".into());
        }
        Ok(SnapshotText(mapped))
    }

    /// Find a non-overlapping literal match, wrapping at either end. The
    /// second value counts visited matches. Previous visits the whole file
    /// for the match counter, while Next stops as soon as it has an answer.
    pub fn find_literal(
        &self,
        query: &str,
        anchor: u64,
        previous: bool,
        cancelled: impl Fn() -> bool,
    ) -> Result<Option<(u64, usize)>, String> {
        let mut selected = None;
        let mut wrap = None;
        let mut count = 0;
        self.literal_offsets(query, 0..self.size, previous, cancelled, |at| {
            count += 1;
            if previous {
                wrap = Some(at);
                if at < anchor {
                    selected = Some(at);
                }
            } else {
                wrap.get_or_insert(at);
                if at >= anchor {
                    selected = Some(at);
                    return false;
                }
            }
            true
        })?;
        Ok(selected.or(wrap).map(|offset| (offset, count)))
    }

    // Count and locate adjacent matches without retaining an unbounded result list.
    pub fn scan_search(&self, query: &str, start: u64, anchor: u64) -> Result<SearchScan, String> {
        let start = start.min(self.size);
        let end = self.size.min(start.saturating_add(64 * 1024 * 1024));
        let mut result = SearchScan {
            count: 0,
            next_offset: None,
            previous_offset: None,
            next_index: None,
            previous_index: None,
            scanned_through: end,
            complete: false,
            revision: self.revision,
        };
        self.literal_offsets(
            query,
            start..end,
            false,
            || false,
            |offset| {
                if offset >= anchor && result.next_offset.is_none() {
                    result.next_offset = Some(offset);
                    result.next_index = Some(result.count);
                }
                if offset < anchor {
                    result.previous_offset = Some(offset);
                    result.previous_index = Some(result.count);
                }
                result.count += 1;
                result.scanned_through = end.max(offset + query.len() as u64);
                true
            },
        )?;
        result.complete = result.scanned_through == self.size;
        Ok(result)
    }

    // Read enough overlap to finish a match starting in this block, then
    // skip its consumed suffix. Keep the UTF-8 check of backwards regex Find.
    fn literal_offsets(
        &self,
        query: &str,
        range: std::ops::Range<u64>,
        validate_utf8: bool,
        cancelled: impl Fn() -> bool,
        mut visit: impl FnMut(u64) -> bool,
    ) -> Result<(), String> {
        if query.is_empty() || query.len() > 4096 {
            return Err("Enter between 1 and 4096 bytes to search.".into());
        }
        self.check_source()?;
        let finder = memchr::memmem::Finder::new(query.as_bytes());
        let mut cursor = range.start;
        'blocks: while cursor < range.end {
            if cancelled() {
                return Err("Search cancelled.".into());
            }
            let mut covered = IO_SIZE.min(range.end - cursor) as usize;
            let len = (covered + query.len() - 1) as u64;
            let bytes = self.read_range(cursor, len.min(self.size - cursor))?;
            if validate_utf8 {
                if let Err(error) = std::str::from_utf8(&bytes[..covered]) {
                    if error.error_len().is_some() || cursor + covered as u64 == self.size {
                        return Err(err(error));
                    }
                    covered = error.valid_up_to();
                }
            }
            let mut consumed = covered;
            for position in finder.find_iter(&bytes) {
                if position >= covered {
                    break;
                }
                if !visit(cursor + position as u64) {
                    break 'blocks;
                }
                consumed = covered.max(position + query.len());
            }
            cursor += consumed as u64;
        }
        if cancelled() {
            return Err("Search cancelled.".into());
        }
        self.check_source()
    }
}

#[cfg(test)]
mod persistence_tests;

#[cfg(test)]
mod snapshot_tests {
    use super::*;

    #[test]
    fn adjacent_typing_shares_a_recovery_piece_and_keeps_each_undo_step() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("large.log");
        fs::write(&path, "row\n".repeat(600_000)).unwrap();
        let mut doc = Document::open(1, &path).unwrap();
        let mut edits = String::new();
        for ch in "h\u{e9}\u{20000}".repeat(64).chars() {
            let at = edits.len() as u64;
            doc.replace_from_page(0, at..at, ch.to_string(), doc.revision())
                .unwrap();
            edits.push(ch);
        }
        let mut sources = SnapshotSources::default();
        let saved = doc
            .snapshot(dir.path(), Path::new(""), &mut sources)
            .unwrap();
        assert_eq!(saved.pieces.as_ref().unwrap().len(), 2);
        while edits.pop().is_some() {
            let page = doc.history(false, 0, doc.revision()).unwrap();
            assert_eq!(page.start, 0);
            assert!(page.text.strip_prefix(&edits).unwrap().starts_with("row\n"));
        }
        assert!(!doc.info().dirty);
        let mut recovered = Document::recover(2, &saved, dir.path()).unwrap();
        assert!(recovered
            .page(0)
            .unwrap()
            .text
            .starts_with(&"h\u{e9}\u{20000}".repeat(64)));
    }

    #[test]
    fn adjacent_typing_copies_only_the_kept_slice_and_bounds_large_pastes() {
        let mut doc = Document::empty(1);
        doc.replace(0, 0, "x".repeat(8192), 0).unwrap();
        doc.replace(8192, 8192, "a".into(), 1).unwrap();
        assert_eq!(doc.pieces.len(), 2);
        doc.replace(8192, 8193, "abcdef".into(), 2).unwrap();
        doc.replace(8192, 8195, String::new(), 3).unwrap();
        doc.replace(8194, 8194, "\u{e9}".into(), 4).unwrap();
        let text = doc.text(9000).unwrap();
        assert_eq!(text, format!("{}de\u{e9}f", "x".repeat(8192)));
        assert_eq!(doc.pieces.len(), 3);
        assert_eq!(
            doc.history(false, 0, 5).unwrap().text,
            format!("{}def", "x".repeat(8192))
        );
    }

    #[test]
    fn recovery_copy_is_independent_and_rejects_a_truncated_source() {
        // Cover the streaming path and the large-file clone where supported.
        for size in [IO_SIZE + 1, SMALL_LIMIT + 1] {
            let directory = tempfile::tempdir().unwrap();
            let path = directory.path().join("original");
            let copy = directory.path().join("copy");
            let bytes = vec![b'x'; size as usize];
            fs::write(&path, &bytes).unwrap();
            let source = File::open(&path).unwrap();
            copy_snapshot_file(&source, &mut File::create(&copy).unwrap(), size).unwrap();
            fs::write(&path, "changed").unwrap();
            assert_eq!(fs::read(&copy).unwrap(), bytes);
            assert!(copy_snapshot_file(&source, &mut File::create(&copy).unwrap(), size).is_err());
            assert!(copy.metadata().unwrap().len() < size);
        }
    }
}

#[cfg(test)]
mod location_tests {
    use super::*;

    #[test]
    fn paged_line_starts_resume_deep_jumps_and_keep_utf16_columns() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("deep.txt");
        // Split the first CRLF across read blocks. Each subsequent row is eight
        // bytes long and its second scalar takes two UTF-16 code units.
        let mut text = "x".repeat(IO_SIZE as usize - 1);
        text.push_str("\r\n");
        text.push_str(&"A\u{20000}z\r\n".repeat(220_000));
        fs::write(&path, text).unwrap();
        let mut doc = Document::open(1, &path).unwrap();
        let line = 200_000;
        let start = IO_SIZE + 1 + (line - 2) * 8;
        assert_eq!(doc.location_offset(line, 3).unwrap(), start + 1);
        assert_eq!(doc.line_starts.nearest(doc.revision, line), (line, start));
        let (nearby, byte) = doc.line_starts.nearest(doc.revision, line - 1);
        assert!(nearby > 1 && start - byte < IO_SIZE);
        assert_eq!(doc.location_offset(line - 1, 4).unwrap(), start - 8 + 5);
        assert_eq!(doc.location_offset(line, 99).unwrap(), start + 6);
        let (page, cursor) = doc.page_at_location(line, 4).unwrap();
        assert_eq!(cursor, page.cursor_at(start + 5).unwrap());
        assert_eq!(page.info.eol, "CRLF");
    }

    #[test]
    fn paged_line_starts_recheck_the_source_and_follow_edits_undo_and_reload() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("deep.txt");
        fs::write(&path, "row\n".repeat(600_000)).unwrap();
        let mut doc = Document::open(1, &path).unwrap();
        let line = 550_000;
        let start = (line - 1) * 4;
        assert_eq!(doc.location_offset(line, 1).unwrap(), start);
        doc.replace(0, 0, "added\n".into(), doc.revision()).unwrap();
        assert_eq!(doc.location_offset(line, 1).unwrap(), start + 2);
        doc.history(false, 0, doc.revision()).unwrap();
        assert_eq!(doc.location_offset(line, 1).unwrap(), start);
        fs::write(&path, "short\n").unwrap();
        assert!(doc.location_offset(line, 1).is_err());
        doc.reload(0).unwrap();
        assert_eq!(doc.location_offset(line, 1).unwrap(), 6);
    }

    #[test]
    fn paged_line_starts_evict_old_entries_and_never_seek_past_a_target() {
        let mut starts = LineStarts::default();
        for line in 2..=LineStarts::LIMIT as u64 + 2 {
            starts.remember(line, line * 10, 1024);
        }
        assert_eq!(starts.entries.len(), LineStarts::LIMIT);
        assert_eq!(starts.nearest(0, 2), (1, 0));
        assert_eq!(starts.nearest(0, 3), (3, 30));
    }

    #[test]
    fn distant_jumps_keep_a_bounded_index_until_the_next_revision() {
        let mut starts = LineStarts::default();
        let blocks = 4096;
        let size = blocks * IO_SIZE;
        for line in 2..=blocks + 1 {
            starts.remember(line, (line - 1) * IO_SIZE, size);
        }
        assert_eq!(starts.checkpoints.len() as u64, LineStarts::MAX_CHECKPOINTS);
        assert_eq!(starts.nearest(0, 1002), (1001, 1000 * IO_SIZE));
        starts.remember(1002, 1001 * IO_SIZE, size);
        assert_eq!(starts.nearest(0, 1002), (1002, 1001 * IO_SIZE));
        assert_eq!(starts.nearest(0, 1000), (997, 996 * IO_SIZE));
        assert_eq!(starts.nearest(1, 1002), (1, 0));
        assert!(starts.checkpoints.is_empty());
    }

    #[test]
    fn literal_navigation_matches_regex_across_blocks_and_edited_pieces() {
        let mut doc = Document::empty(1);
        let mut text = "a".repeat(IO_SIZE as usize - 1);
        text.push_str("\u{20000}ababa\r\n");
        text.push_str(&"x".repeat(IO_SIZE as usize));
        text.push_str("aba\u{20000}ababa");
        doc.replace(0, 0, text, 0).unwrap();
        doc.replace(IO_SIZE + 3, IO_SIZE + 4, "a".into(), 1)
            .unwrap();
        for query in ["\u{20000}a", "aba", "a\r\nx", "missing"] {
            let regex = crate::search::Options::default().compile(query).unwrap();
            for anchor in [0, IO_SIZE + 4, doc.size] {
                for previous in [false, true] {
                    let expected = doc
                        .find_pattern(&regex, None, anchor, previous, false, || false)
                        .unwrap();
                    let found = doc.find_literal(query, anchor, previous, || false).unwrap();
                    assert_eq!(
                        found.map(|hit| hit.0),
                        expected.as_ref().map(|hit| hit.0.start as u64)
                    );
                    if previous {
                        assert_eq!(found.map(|hit| hit.1), expected.map(|hit| hit.1));
                    }
                }
            }
        }
    }

    #[test]
    fn literal_navigation_stops_early_and_cancels_even_without_matches() {
        let mut doc = Document::empty(1);
        doc.replace(0, 0, "x".repeat(3 * IO_SIZE as usize), 0)
            .unwrap();
        let calls = std::cell::Cell::new(0);
        let cancel = || {
            calls.set(calls.get() + 1);
            calls.get() > 2
        };
        assert_eq!(
            doc.find_literal("x", 0, false, cancel).unwrap(),
            Some((0, 1))
        );
        calls.set(0);
        assert!(doc
            .find_literal("missing", 0, true, cancel)
            .unwrap_err()
            .contains("cancelled"));
        assert_eq!(calls.get(), 3);
    }

    #[test]
    fn backwards_literal_navigation_rejects_invalid_utf8_outside_the_match() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("bad.log");
        let mut bytes = vec![b'x'; SMALL_LIMIT as usize + 100];
        bytes.extend_from_slice(b"needle\xff");
        fs::write(&path, bytes).unwrap();
        let doc = Document::open(1, &path).unwrap();
        assert!(doc.find_literal("needle", 0, true, || false).is_err());
    }

    #[test]
    fn advanced_find_preserves_multiline_unicode_matches_beyond_32_mib() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("paged.txt");
        let mut file = File::create(&path).unwrap();
        let block = "x".repeat(1024 * 1024);
        for _ in 0..33 {
            file.write_all(block.as_bytes()).unwrap();
        }
        file.write_all("\r\nΣIGNAL\r\nDone".as_bytes()).unwrap();
        drop(file);
        let doc = Document::open(1, &path).unwrap();
        let regex = crate::search::Options {
            regex: true,
            case_sensitive: false,
            whole_word: false,
        }
        .compile("^σignal\\r?\\ndone$")
        .unwrap();
        let (range, count) = doc
            .find_pattern(&regex, None, 0, false, false, || false)
            .unwrap()
            .unwrap();
        assert_eq!(range.start, 33 * 1024 * 1024 + 2);
        assert_eq!(count, 1);
        assert_eq!(
            doc.read_range(range.start as u64, range.len() as u64)
                .unwrap(),
            "ΣIGNAL\r\nDone".as_bytes()
        );
    }

    #[test]
    fn advanced_find_reuses_paged_text_and_rechecks_edits_and_disk_changes() {
        use std::cell::Cell;

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("paged.txt");
        let mut text = "needle\n".to_owned();
        text.push_str(&"x".repeat(SMALL_LIMIT as usize));
        let last = text.len();
        text.push_str("needle");
        fs::write(&path, text).unwrap();
        let mut doc = Document::open(1, &path).unwrap();
        let regex = regex::Regex::new("needle").unwrap();
        let search = |scope, anchor, previous| PatternSearch {
            regex: &regex,
            scope,
            anchor,
            previous,
            skip_zero: false,
        };
        let mut cache = PatternSnapshotCache::default();
        let checks = Cell::new(0);
        let count_check = || {
            checks.set(checks.get() + 1);
            false
        };
        assert_eq!(
            doc.find_pattern_cached(search(None, 0, false), &mut cache, || {
                checks.set(checks.get() + 1);
                checks.get() > 2
            }),
            Err("Search cancelled.".into())
        );
        assert!(cache.entry.is_none());

        checks.set(0);
        assert_eq!(
            doc.find_pattern_cached(search(None, 0, false), &mut cache, count_check)
                .unwrap(),
            Some((0..6, 2))
        );
        let cold_checks = checks.replace(0);
        assert_eq!(
            doc.find_pattern_cached(search(None, 0, true), &mut cache, count_check)
                .unwrap(),
            Some((last..last + 6, 2))
        );
        assert!(checks.get() < cold_checks);
        assert_eq!(
            doc.find_pattern_cached(search(Some(last..last + 6), 0, false), &mut cache, || false)
                .unwrap(),
            Some((last..last + 6, 1))
        );
        assert_eq!(
            doc.find_pattern_cached(search(None, 0, true), &mut cache, || true),
            Err("Search cancelled.".into())
        );

        let mut other = doc.clone();
        doc.replace(last as u64, (last + 6) as u64, "edited".into(), 0)
            .unwrap();
        assert_eq!(
            doc.find_pattern_cached(search(None, 0, true), &mut cache, || false)
                .unwrap(),
            Some((0..6, 1))
        );
        other.replace(0, 6, "edited".into(), 0).unwrap();
        assert_eq!(other.revision(), doc.revision());
        assert_eq!(
            other
                .find_pattern_cached(search(None, 0, false), &mut cache, || false)
                .unwrap(),
            Some((last..last + 6, 1))
        );
        fs::write(&path, "externally replaced\n").unwrap();
        assert!(other
            .find_pattern_cached(search(None, 0, false), &mut cache, || false)
            .is_err());
    }

    #[cfg(unix)]
    #[test]
    fn advanced_find_rechecks_change_time_when_a_rewrite_preserves_mtime() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("paged.txt");
        fs::write(&path, format!("needle{}", "x".repeat(SMALL_LIMIT as usize))).unwrap();
        let doc = Document::open(1, &path).unwrap();
        let revision = doc.revision();
        let stamp = Stamp::read(&path).unwrap();
        let needle = regex::Regex::new("needle").unwrap();
        let edited = regex::Regex::new("edited").unwrap();
        let search = |regex| PatternSearch {
            regex,
            scope: None,
            anchor: 0,
            previous: false,
            skip_zero: false,
        };
        let mut cache = PatternSnapshotCache::default();
        assert_eq!(
            doc.find_pattern_cached(search(&needle), &mut cache, || false)
                .unwrap(),
            Some((0..6, 1))
        );

        let rewrite = |text: &[u8]| {
            let mut file = File::options().write(true).open(&path).unwrap();
            let changed = pattern_change_time(&file).unwrap();
            // The test changes metadata without waiting for a one-second timestamp tick.
            std::thread::sleep(std::time::Duration::from_millis(10));
            file.write_all(text).unwrap();
            file.set_times(fs::FileTimes::new().set_modified(stamp.modified))
                .unwrap();
            assert!(stamp.matches(&Stamp::read(&path).unwrap()));
            assert_ne!(pattern_change_time(&file).unwrap(), changed);
        };

        rewrite(b"edited");
        assert_eq!(doc.revision(), revision);
        assert!(doc.check_source().is_ok());
        assert_eq!(
            doc.find_pattern_cached(search(&needle), &mut cache, || false)
                .unwrap(),
            None
        );
        assert_eq!(
            doc.find_pattern_cached(search(&edited), &mut cache, || false)
                .unwrap(),
            Some((0..6, 1))
        );

        // Change the already-copied first block while a cold snapshot is building.
        cache = PatternSnapshotCache::default();
        let checks = std::cell::Cell::new(0);
        let result = doc.find_pattern_cached(search(&edited), &mut cache, || {
            checks.set(checks.get() + 1);
            if checks.get() == 3 {
                rewrite(b"needle");
            }
            false
        });
        assert_eq!(
            result,
            Err("A disk source changed during Find. Try again.".into())
        );
        assert!(cache.entry.is_none());
        assert_eq!(
            doc.find_pattern_cached(search(&needle), &mut cache, || false)
                .unwrap(),
            Some((0..6, 1))
        );
    }

    #[test]
    fn advanced_find_keeps_sparse_offsets_beyond_the_snapshot_budget() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("sparse.txt");
        let mut file = File::create(&path).unwrap();
        file.write_all(&vec![b'x'; IO_SIZE as usize]).unwrap();
        let marker = PatternSnapshotCache::MAX_BYTES + 2;
        file.seek(io::SeekFrom::Start(marker)).unwrap();
        file.write_all(b"needle").unwrap();
        let size = marker + IO_SIZE;
        file.set_len(size).unwrap();
        drop(file);

        let doc = Document::open(1, &path).unwrap();
        let regex = regex::Regex::new(r"needle|\x00\z").unwrap();
        let mut cache = PatternSnapshotCache::default();
        let found = doc
            .find_pattern_cached(
                PatternSearch {
                    regex: &regex,
                    scope: None,
                    anchor: marker + 1,
                    previous: false,
                    skip_zero: false,
                },
                &mut cache,
                || false,
            )
            .unwrap();
        assert_eq!(found, Some(((size - 1) as usize..size as usize, 2)));
        assert!(cache.entry.is_none());
    }

    #[test]
    fn regression_location_counts_every_newline_in_a_mixed_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mixed.txt");
        std::fs::write(&path, "one\r\ntwo\nthree\r\n").unwrap();
        let mut doc = Document::open(1, &path).unwrap();
        assert_eq!(doc.location_offset(2, 99).unwrap(), 8);
        assert_eq!(doc.location_offset(3, 1).unwrap(), 9);
    }

    #[test]
    fn regression_location_past_the_last_line_clamps_to_eof() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("file.txt");
        std::fs::write(&path, "one\ntwo").unwrap();
        let mut doc = Document::open(1, &path).unwrap();
        assert_eq!(doc.location_offset(10, 1).unwrap(), 7);
    }
}
