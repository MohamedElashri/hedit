//! Shared Unicode search and reviewable, guarded folder replacements.
use regex::{Regex, RegexBuilder};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::{
    borrow::Cow,
    ops::Range,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

pub const MATCH_LIMIT: usize = 20_000;
pub const FILE_LIMIT: u64 = 16 * 1024 * 1024;
const REPLACEMENT_LIMIT: usize = 64 * 1024 * 1024;
const REPLACEMENT_LIMIT_ERROR: &str =
    "Replacement exceeds the preview limit. Narrow the search or shorten the replacement.";
/// Memory reserved for one SSH task's immutable open-buffer snapshot.
#[derive(Default)]
pub struct RemoteOverlayBudget {
    bytes: usize,
    files: usize,
}

impl RemoteOverlayBudget {
    pub fn reserve(&mut self, path: &Path, text_bytes: usize) -> Result<(), String> {
        let bytes = self
            .bytes
            .saturating_add(path.as_os_str().len())
            .saturating_add(text_bytes);
        if self.files == 128 || bytes > FILE_LIMIT as usize {
            return Err("The SSH search snapshot exceeds 16 MiB or 128 files. Narrow the folders or save some edits and retry.".into());
        }
        self.bytes = bytes;
        self.files += 1;
        Ok(())
    }
}

pub fn remote_open_buffers<'a>(
    roots: &[PathBuf],
    filter: &str,
    open: impl IntoIterator<Item = (PathBuf, &'a str)>,
) -> Result<HashMap<PathBuf, String>, String> {
    let Some(root) = roots.first() else {
        return Ok(HashMap::new());
    };
    let remote = root
        .to_str()
        .ok_or("Invalid remote path.")?
        .replace('\\', "/");
    let workspace = remote
        .strip_prefix("hedit-ssh://")
        .ok_or("Invalid remote path.")?;
    let session = workspace.split('/').next().unwrap_or_default();
    let prefix = format!("hedit-ssh://{session}");
    let relative = |path: &Path| crate::backend::remote_relative_bytes(&prefix, path);
    let roots = roots
        .iter()
        .map(|root| relative(root))
        .collect::<Result<_, _>>()?;
    let filter = RemoteFilenameFilter::compile(roots, filter)?;
    let mut budget = RemoteOverlayBudget::default();
    let mut snapshot = HashMap::new();
    for (path, text) in open {
        if relative(&path).is_ok_and(|bytes| filter.matches(&bytes)) {
            budget.reserve(&path, text.len())?;
            snapshot.insert(path, text.to_owned());
        }
    }
    Ok(snapshot)
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Options {
    pub regex: bool,
    pub case_sensitive: bool,
    pub whole_word: bool,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            regex: false,
            case_sensitive: true,
            whole_word: false,
        }
    }
}
impl Options {
    pub fn compile(&self, query: &str) -> Result<Regex, String> {
        if query.is_empty() || query.len() > 4096 {
            return Err("Enter 1–4096 bytes to search.".into());
        }
        let pattern = if self.regex {
            query.to_owned()
        } else {
            regex::escape(query)
        };
        let compile = |pattern: &str| {
            RegexBuilder::new(pattern)
                .case_insensitive(!self.case_sensitive)
                .multi_line(true)
                .crlf(true)
                .size_limit(2 * 1024 * 1024)
                .dfa_size_limit(4 * 1024 * 1024)
                .build()
        };
        let wrap = |separator| format!(r"\b{{start-half}}(?:{pattern}{separator})\b{{end-half}}");
        let result = if self.whole_word {
            compile(&wrap("")).or_else(|error| {
                // In verbose mode a trailing comment hides the word-boundary
                // wrapper. End the comment if the original regex was valid.
                if self.regex && compile(&pattern).is_ok() {
                    compile(&wrap("\n"))
                } else {
                    Err(error)
                }
            })
        } else {
            compile(&pattern)
        };
        result.map_err(|e| e.to_string())
    }
}
pub fn matches(
    text: &str,
    query: &str,
    options: &Options,
    scope: Range<usize>,
) -> Result<Vec<Range<usize>>, String> {
    let re = options.compile(query)?;
    matching_ranges(&re, text, scope)
}

fn matching_ranges(
    re: &Regex,
    text: &str,
    scope: Range<usize>,
) -> Result<Vec<Range<usize>>, String> {
    if !text.is_char_boundary(scope.start)
        || !text.is_char_boundary(scope.end)
        || scope.start > scope.end
    {
        return Err("Invalid search selection.".into());
    }
    let mut found = Vec::new();
    for m in scoped_matches(re, text, scope) {
        if found.len() == MATCH_LIMIT {
            return Err("More than 20,000 matches; narrow the search.".into());
        }
        found.push(m.range());
    }
    Ok(found)
}

/// A scope limits which matches are accepted, while regex assertions still
/// see the surrounding text.
pub fn scoped_matches<'r, 'h>(
    regex: &'r Regex,
    text: &'h str,
    scope: Range<usize>,
) -> impl Iterator<Item = regex::Match<'h>> + use<'r, 'h> {
    scoped_hits(text, scope, |at| {
        regex.find_at(text, at).map(|hit| (hit, ()))
    })
    .map(|(hit, ())| hit)
}

fn scoped_hits<'h, T>(
    text: &'h str,
    scope: Range<usize>,
    mut find: impl FnMut(usize) -> Option<(regex::Match<'h>, T)>,
) -> impl Iterator<Item = (regex::Match<'h>, T)> {
    let mut at = scope.start;
    let mut previous_end = None;
    std::iter::from_fn(move || {
        while at <= scope.end.min(text.len()) {
            let (hit, data) = find(at)?;
            if hit.end() > scope.end {
                return None;
            }
            at = hit.end();
            if hit.is_empty() {
                at += text[at..].chars().next().map_or(1, char::len_utf8);
                if previous_end == Some(hit.end()) {
                    continue;
                }
            }
            previous_end = Some(hit.end());
            return Some((hit, data));
        }
        None
    })
}

pub fn replace(
    text: &str,
    query: &str,
    replacement: &str,
    options: &Options,
    scope: Range<usize>,
) -> Result<(String, usize), String> {
    replace_in_scope(text, query, replacement, options, scope, false)
}

pub fn replace_selection(
    text: &str,
    query: &str,
    replacement: &str,
    options: &Options,
    selection: Range<usize>,
) -> Result<(String, usize), String> {
    replace_in_scope(text, query, replacement, options, selection, true)
}

fn replace_in_scope(
    text: &str,
    query: &str,
    replacement: &str,
    options: &Options,
    scope: Range<usize>,
    exact: bool,
) -> Result<(String, usize), String> {
    let re = options.compile(query)?;
    if text.get(scope.clone()).is_none() {
        return Err("Invalid search selection.".into());
    }
    let mut found = scoped_hits(text, scope.clone(), |at| {
        if options.regex {
            let captures = re.captures_at(text, at)?;
            Some((captures.get_match(), Some(captures)))
        } else {
            Some((re.find_at(text, at)?, None))
        }
    })
    .peekable();
    if exact && found.peek().is_none_or(|(hit, _)| hit.range() != scope) {
        return Err("Find a matching selection before replacing.".into());
    }
    let found = found.enumerate().map(|(index, (hit, captures))| {
        if index == MATCH_LIMIT {
            return Err("More than 20,000 matches; narrow the search.".into());
        }
        Ok((hit.range(), captures))
    });
    if replacement.len() > REPLACEMENT_LIMIT {
        return Err(REPLACEMENT_LIMIT_ERROR.into());
    }
    write_replacement(
        text,
        replacement,
        options.regex.then_some(&re),
        found,
        REPLACEMENT_LIMIT,
    )
}

pub fn replace_matches(
    text: &str,
    replacement: &str,
    captures: Option<&Regex>,
    found: &[Range<usize>],
    limit: usize,
) -> Result<(String, usize), String> {
    if replacement.len() > limit {
        return Err(REPLACEMENT_LIMIT_ERROR.into());
    }
    render_replacement_matches(text, replacement, captures, found, limit)
}

fn render_replacement_matches(
    text: &str,
    replacement: &str,
    captures: Option<&Regex>,
    found: &[Range<usize>],
    limit: usize,
) -> Result<(String, usize), String> {
    let found = found.iter().map(|hit| {
        if text.get(hit.clone()).is_none() {
            return Err("Invalid search match.".into());
        }
        let values = captures
            .map(|regex| {
                regex
                    .captures_at(text, hit.start)
                    .filter(|values| values.get_match().range() == *hit)
                    .ok_or("Search match changed.")
            })
            .transpose()?;
        Ok((hit.clone(), values))
    });
    write_replacement(text, replacement, captures, found, limit)
}

/// Build a replacement preview only when at least one match changes the file.
pub fn changed_replacement(
    text: &str,
    replacement: &str,
    captures: Option<&Regex>,
    found: &[Range<usize>],
    limit: usize,
) -> Result<Option<String>, String> {
    if found.is_empty() {
        return Ok(None);
    }
    // A no-op needs at most one source-sized buffer and adds no replacement
    // payload. Keep both of the original limits for an actual edit.
    let (after, _) =
        render_replacement_matches(text, replacement, captures, found, limit.max(text.len()))?;
    if after == text {
        return Ok(None);
    }
    if after.len().max(replacement.len()) > limit {
        return Err(REPLACEMENT_LIMIT_ERROR.into());
    }
    Ok(Some(after))
}

fn write_replacement<'a>(
    text: &'a str,
    replacement: &str,
    regex: Option<&Regex>,
    found: impl Iterator<Item = Result<(Range<usize>, Option<regex::Captures<'a>>), String>>,
    limit: usize,
) -> Result<(String, usize), String> {
    let indices: HashMap<_, _> = regex
        .into_iter()
        .flat_map(Regex::capture_names)
        .enumerate()
        .filter_map(|(index, name)| Some((name?, index)))
        .collect();
    let mut out = String::with_capacity(text.len().min(limit));
    let mut at = 0;
    let mut count = 0;
    for hit in found {
        let (hit, captures) = hit?;
        let preceding = text.get(at..hit.start).ok_or("Invalid search match.")?;
        if hit.end < hit.start
            || !text.is_char_boundary(hit.end)
            || out.len().saturating_add(preceding.len()) > limit
        {
            return Err(REPLACEMENT_LIMIT_ERROR.into());
        }
        out.push_str(preceding);
        if let Some(captures) = captures {
            let mut overflow = false;
            regex_automata::util::interpolate::string(
                replacement,
                |index, out| {
                    if let Some(value) = captures.get(index) {
                        if out.len() + value.len() > limit {
                            overflow = true;
                        } else if !overflow {
                            out.push_str(value.as_str());
                        }
                    }
                },
                |name| indices.get(name).copied(),
                &mut out,
            );
            if overflow || out.len() > limit {
                return Err(REPLACEMENT_LIMIT_ERROR.into());
            }
        } else {
            if out.len() + replacement.len() > limit {
                return Err(REPLACEMENT_LIMIT_ERROR.into());
            }
            out.push_str(replacement);
        }
        at = hit.end;
        count += 1;
    }
    if out.len() + text.len() - at > limit {
        return Err(REPLACEMENT_LIMIT_ERROR.into());
    }
    out.push_str(&text[at..]);
    Ok((out, count))
}
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Hit {
    #[serde(with = "crate::wire_path")]
    pub path: PathBuf,
    pub line: usize,
    pub column: usize,
    pub text: String,
}
/// A line shown in the results: matching lines carry the column of their
/// first match, and the lines around them none.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ContextLine {
    pub line: usize,
    pub text: String,
    pub column: Option<usize>,
}
/// One file's matches, with a line of context around each.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct FileHits {
    #[serde(with = "crate::wire_path")]
    pub path: PathBuf,
    pub count: usize,
    pub lines: Vec<ContextLine>,
}
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct FilePlan {
    #[serde(with = "crate::wire_path")]
    pub path: PathBuf,
    /// The text came from a file open in the editor rather than from disk.
    pub open: bool,
    pub before: String,
    pub after: String,
    pub hash: [u8; 32],
    pub encoding: String,
    pub bom: bool,
    pub selected: bool,
}
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Results {
    pub hits: Vec<Hit>,
    pub files: Vec<FileHits>,
    pub plans: Vec<FilePlan>,
    pub skipped: usize,
    pub truncated: bool,
}

pub fn walk(roots: &[PathBuf], filter: &str, cancel: &AtomicBool) -> Result<Vec<PathBuf>, String> {
    walk_counting_skips(roots, filter, cancel).map(|(paths, _)| paths)
}

fn walk_counting_skips(
    roots: &[PathBuf],
    filter: &str,
    cancel: &AtomicBool,
) -> Result<(Vec<PathBuf>, usize), String> {
    let Some(first) = roots.first() else {
        return Err("Open a folder first.".into());
    };
    for root in roots {
        let metadata = std::fs::metadata(root)
            .map_err(|error| format!("Cannot search {}: {error}", root.display()))?;
        if !metadata.is_dir() {
            return Err(format!("{} is not a folder.", root.display()));
        }
    }
    let mut builder = ignore::WalkBuilder::new(first);
    for root in &roots[1..] {
        builder.add(root);
    }
    builder
        .hidden(false)
        .follow_links(false)
        .require_git(false)
        .filter_entry(|entry| {
            let name = entry.file_name().to_string_lossy();
            let directory = entry.file_type().is_some_and(|t| t.is_dir());
            (directory || !name.ends_with(".hedit-workspace"))
                && !crate::folder::excluded(&name, directory)
        });
    let patterns = filename_patterns(filter)?;
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    let mut skipped = 0;
    for entry in builder.build() {
        if cancel.load(Ordering::Relaxed) {
            return Err("Search cancelled.".into());
        }
        let Ok(entry) = entry else {
            skipped += 1;
            continue;
        };
        if !entry.file_type().is_some_and(|t| t.is_file()) {
            continue;
        }
        let path = entry.into_path();
        if !filename_matches(&path, roots, &patterns) {
            continue;
        }
        let Ok(path) = std::fs::canonicalize(&path) else {
            skipped += 1;
            continue;
        };
        if seen.insert(path.clone()) {
            out.push(path);
        }
        if out.len() > 50_000 {
            return Err("More than 50,000 files; narrow the folder or filter.".into());
        }
    }
    out.sort();
    Ok((out, skipped))
}

fn filename_globs(filter: &str, remote: bool) -> Result<Vec<globset::Glob>, String> {
    if filter.len() > 4096 {
        return Err("Filename filters are limited to 4096 bytes.".into());
    }
    let mut start = 0;
    let mut braces = 0usize;
    let mut class = false;
    let mut patterns = Vec::new();
    for (at, ch) in filter.char_indices() {
        match ch {
            '[' => class = true,
            ']' => class = false,
            '{' if !class => braces += 1,
            '}' if !class => braces = braces.saturating_sub(1),
            ',' if !class && braces == 0 => {
                patterns.push(&filter[start..at]);
                start = at + 1;
            }
            _ => (),
        }
    }
    patterns.push(&filter[start..]);
    patterns
        .into_iter()
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(|pattern| {
            let remote_pattern;
            let pattern = if remote {
                remote_pattern = pattern.replace('\\', "\\\\");
                remote_pattern.as_str()
            } else {
                pattern
            };
            globset::GlobBuilder::new(pattern)
                .literal_separator(true)
                .backslash_escape(remote)
                .build()
                .map_err(|e| e.to_string())
        })
        .collect()
}

fn filename_patterns(filter: &str) -> Result<Vec<globset::GlobMatcher>, String> {
    Ok(filename_globs(filter, false)?
        .iter()
        .map(globset::Glob::compile_matcher)
        .collect())
}

/// Match workspace-relative Unix path bytes on both the editor and SSH host.
pub struct RemoteFilenameFilter {
    roots: Vec<Vec<u8>>,
    patterns: regex::bytes::RegexSet,
}

impl RemoteFilenameFilter {
    pub fn compile(roots: Vec<Vec<u8>>, filter: &str) -> Result<Self, String> {
        let globs = filename_globs(filter, true)?;
        // GlobMatcher normalizes native separators. An SSH path always has
        // Unix separators, even when the editor runs on Windows.
        let patterns = regex::bytes::RegexSetBuilder::new(globs.iter().map(globset::Glob::regex))
            .dot_matches_new_line(true)
            .build()
            .map_err(|error| error.to_string())?;
        Ok(Self { roots, patterns })
    }

    pub fn matches(&self, path: &[u8]) -> bool {
        if path.is_empty() || path.starts_with(&[0]) {
            return false;
        }
        let mut relative = self.roots.iter().filter_map(|root| {
            if root.is_empty() {
                Some(path)
            } else {
                path.strip_prefix(root.as_slice())?.strip_prefix(b"/")
            }
        });
        let Some(first) = relative.next() else {
            return false;
        };
        self.patterns.is_empty()
            || self.patterns.is_match(path)
            || self
                .patterns
                .is_match(path.rsplit(|byte| *byte == b'/').next().unwrap_or(path))
            || self.patterns.is_match(first)
            || relative.any(|path| self.patterns.is_match(path))
    }
}

fn filename_matches(path: &Path, roots: &[PathBuf], patterns: &[globset::GlobMatcher]) -> bool {
    patterns.is_empty()
        || patterns.iter().any(|pattern| {
            pattern.is_match(path.file_name().unwrap_or_default())
                || pattern.is_match(path)
                || roots.iter().any(|root| {
                    path.strip_prefix(root)
                        .is_ok_and(|relative| pattern.is_match(relative))
                })
        })
}

pub fn path_is_ignored(path: &Path, root: &Path) -> bool {
    let relative = path.strip_prefix(root).unwrap_or(path);
    if relative.ancestors().any(|part| {
        part.file_name().is_some_and(|name| {
            let name = name.to_string_lossy();
            crate::folder::excluded(&name, part != relative)
                || (part == relative && name.ends_with(".hedit-workspace"))
        })
    }) {
        return true;
    }
    for filename in [".ignore", ".gitignore"] {
        for directory in path
            .ancestors()
            .skip(1)
            .take_while(|dir| dir.starts_with(root))
        {
            let rules = directory.join(filename);
            if rules.is_file() {
                let (matcher, _) = ignore::gitignore::Gitignore::new(rules);
                let matched = matcher.matched_path_or_any_parents(path, false);
                if !matched.is_none() {
                    return matched.is_ignore();
                }
            }
        }
    }
    if let Some(repo) = path
        .ancestors()
        .skip(1)
        .find(|dir| dir.join(".git").is_dir())
    {
        let rules = repo.join(".git/info/exclude");
        if rules.is_file() {
            let mut builder = ignore::gitignore::GitignoreBuilder::new(repo);
            builder.add(rules);
            if let Ok(matcher) = builder.build() {
                return matcher.matched_path_or_any_parents(path, false).is_ignore();
            }
        }
    }
    false
}
pub fn glob(pattern: &str, text: &str) -> bool {
    glob_matches(pattern, text, false)
}

pub fn glob_escaped(pattern: &str, text: &str) -> bool {
    glob_matches(pattern, text, true)
}

fn glob_matches(pattern: &str, text: &str, backslash_escape: bool) -> bool {
    globset::GlobBuilder::new(pattern)
        .literal_separator(true)
        .backslash_escape(backslash_escape)
        .build()
        .is_ok_and(|g| g.compile_matcher().is_match(text))
}
/// The lines to show for matches on `matched` lines (1-based, with the
/// column of the first match): each with the line before and after it.
fn context(text: &str, matched: &[(usize, usize, String)]) -> Vec<ContextLine> {
    let mut wanted: Vec<usize> = matched
        .iter()
        .flat_map(|(line, _, _)| line.saturating_sub(1).max(1)..=line + 1)
        .collect();
    wanted.sort_unstable();
    wanted.dedup();
    let mut lines = text.split('\n').enumerate();
    wanted
        .into_iter()
        .map_while(|line| {
            let (_, source) = lines.find(|(index, _)| *index + 1 == line)?;
            let hit = matched
                .binary_search_by_key(&line, |(number, _, _)| *number)
                .ok();
            Some(ContextLine {
                line,
                text: hit.map_or_else(
                    || source.trim_end_matches('\r').chars().take(240).collect(),
                    |index| matched[index].2.clone(),
                ),
                column: hit.map(|index| matched[index].1),
            })
        })
        .collect()
}

fn excerpt(line: &str, match_byte: usize) -> String {
    const LIMIT: usize = 240;
    let line = line.trim_end_matches('\r');
    if line.len() <= LIMIT || line.chars().nth(LIMIT).is_none() {
        return line.into();
    }
    let before = line[..match_byte.min(line.len())].chars().count();
    let skip = before.saturating_sub(LIMIT / 2);
    let mut text: String = (skip > 0).then_some('…').into_iter().collect();
    text.extend(line.chars().skip(skip).take(LIMIT - usize::from(skip > 0)));
    text
}
pub struct FileMatches {
    pub hits: Vec<Hit>,
    pub lines: Vec<ContextLine>,
    pub spans: Vec<Range<usize>>,
    pub truncated: bool,
}

pub fn file_matches(
    path: &Path,
    text: &str,
    regex: &Regex,
    limit: usize,
    for_replacement: bool,
) -> FileMatches {
    let mut hits = Vec::new();
    let mut truncated = false;
    let mut matched = Vec::new();
    let mut spans = Vec::new();
    let mut line = 1;
    let mut column = 1;
    let mut previous = 0;
    let mut line_start = 0;
    for hit in regex.find_iter(text) {
        if hits.len() == limit {
            truncated = true;
            break;
        }
        for newline in memchr::memchr_iter(b'\n', &text.as_bytes()[previous..hit.start()]) {
            line += 1;
            line_start = previous + newline + 1;
            column = 1;
        }
        column += text[line_start.max(previous)..hit.start()]
            .encode_utf16()
            .count();
        previous = hit.start();
        if matched.last().is_none_or(|(number, _, _)| *number != line) {
            let end = text[hit.start()..]
                .find('\n')
                .map_or(text.len(), |i| hit.start() + i);
            matched.push((
                line,
                column,
                excerpt(&text[line_start..end], hit.start() - line_start),
            ));
        }
        if for_replacement {
            spans.push(hit.range());
        }
        hits.push(Hit {
            path: path.to_owned(),
            line,
            column,
            text: matched.last().unwrap().2.clone(),
        });
    }
    FileMatches {
        hits,
        lines: context(text, &matched),
        spans,
        truncated,
    }
}

/// Search the files under `roots`, reading files open in the editor from
/// `open` (their current, possibly unsaved, text) instead of from disk, and
/// plan replacements when `replacement` is given.
pub fn folders(
    roots: &[PathBuf],
    filter: &str,
    query: &str,
    replacement: Option<&str>,
    options: &Options,
    open: &std::collections::HashMap<PathBuf, String>,
    cancel: &AtomicBool,
) -> Result<Results, String> {
    if roots
        .first()
        .is_some_and(|root| crate::backend::is_remote(root))
    {
        if let Some(result) = crate::backend::route(
            crate::backend::task::search(
                roots.to_vec(),
                filter.into(),
                query.into(),
                replacement.map(str::to_owned),
                options.clone(),
                remote_open_buffers(
                    roots,
                    filter,
                    open.iter()
                        .map(|(path, text)| (path.clone(), text.as_str())),
                )?,
            ),
            cancel,
        ) {
            return result;
        }
    }

    let regex = options.compile(query)?;
    let mut result = Results::default();
    let mut retained = 0;
    let (mut paths, skipped) = walk_counting_skips(roots, filter, cancel)?;
    result.skipped = skipped;
    let unsaved = open.keys().filter(|path| {
        path.is_absolute()
            && path
                .symlink_metadata()
                .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
    });
    if unsaved.clone().next().is_some() {
        let roots: Vec<_> = roots
            .iter()
            .filter_map(|root| root.canonicalize().ok())
            .collect();
        let patterns = filename_patterns(filter)?;
        paths.extend(
            unsaved
                .filter(|path| {
                    filename_matches(path, &roots, &patterns)
                        && roots
                            .iter()
                            .filter(|root| path.starts_with(root))
                            .max_by_key(|root| root.components().count())
                            .is_some_and(|root| !path_is_ignored(path, root))
                })
                .cloned(),
        );
        paths.sort();
        paths.dedup();
        if paths.len() > 50_000 {
            return Err("More than 50,000 files; narrow the folder or filter.".into());
        }
    }
    for path in paths {
        if cancel.load(Ordering::Relaxed) {
            return Err("Search cancelled.".into());
        }
        let in_editor = open.get(&path);
        let (text, bytes, encoding, bom) = if let Some(text) = in_editor {
            (Cow::Borrowed(text.as_str()), vec![], "", false)
        } else {
            let bytes = match crate::file_io::open_regular(&path)
                .and_then(|file| crate::file_io::read_bounded(file, FILE_LIMIT))
            {
                Ok(b) => b,
                Err(_) => {
                    result.skipped += 1;
                    continue;
                }
            };
            let encoding = crate::text_encoding::detect(&bytes);
            let (text, bom) = match crate::text_encoding::decode(&bytes, encoding) {
                Ok(t) => t,
                Err(_) => {
                    result.skipped += 1;
                    continue;
                }
            };
            (Cow::Owned(text), bytes, encoding, bom)
        };
        let FileMatches {
            hits,
            lines,
            spans,
            truncated,
        } = file_matches(
            &path,
            &text,
            &regex,
            MATCH_LIMIT - result.hits.len(),
            replacement.is_some(),
        );
        if !hits.is_empty() {
            result.files.push(FileHits {
                path: path.clone(),
                count: hits.len(),
                lines,
            });
            result.hits.extend(hits);
        }
        if truncated {
            result.truncated = true;
            break;
        }
        if let Some(replacement) = replacement {
            let Some(after) = changed_replacement(
                &text,
                replacement,
                options.regex.then_some(&regex),
                &spans,
                REPLACEMENT_LIMIT,
            )?
            else {
                continue;
            };
            retained += text.len() + after.len();
            if retained > REPLACEMENT_PREVIEW_LIMIT {
                return Err("Replacement preview exceeds 128 MiB; narrow the search.".into());
            }
            result.plans.push(FilePlan {
                path,
                open: in_editor.is_some(),
                before: text.into_owned(),
                after,
                hash: Sha256::digest(&bytes).into(),
                encoding: encoding.into(),
                bom,
                selected: true,
            });
        }
    }
    Ok(result)
}
/// What a replacement wrote to disk, to put the file back.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Restore {
    #[serde(with = "crate::wire_path")]
    pub path: PathBuf,
    pub before: String,
    /// The file's bytes after the replacement, to tell whether it changed since.
    pub written: [u8; 32],
}
/// Put back a file changed by `apply`, unless it has changed since.
pub fn restore(record: &Restore) -> Result<(), String> {
    if let Some(result) = crate::backend::route(
        crate::backend::task::restore(record.clone()),
        &AtomicBool::new(false),
    ) {
        return result;
    }

    verify_written(&record.path, &record.written)?;
    let mut doc = crate::document::Document::open(1, &record.path)?;
    doc.replace(
        0,
        doc.info().size,
        record.before.clone(),
        doc.info().revision,
    )?;
    doc.save_reviewed(&record.path, &record.written)?;
    Ok(())
}

pub fn verify_restore(record: &Restore) -> Result<(), String> {
    if let Some(result) = crate::backend::route(
        crate::backend::task::verify_restore(record.path.clone(), record.written),
        &AtomicBool::new(false),
    ) {
        return result;
    }
    verify_written(&record.path, &record.written)
}

pub(crate) fn verify_written(path: &Path, written: &[u8; 32]) -> Result<(), String> {
    if !has_disk_digest(path, written)? {
        return Err(format!(
            "{} changed after the replacement; it was left as it is.",
            path.display()
        ));
    }
    Ok(())
}

pub(crate) const REPLACEMENT_PREVIEW_LIMIT: usize = 128 * 1024 * 1024;

/// Keep reviewed replacement output within the bounds used to read its undo source.
pub fn check_undo_size(size: u64, limit: u64) -> Result<(), String> {
    if size > limit {
        return Err(format!(
            "The replacement would exceed the {}-byte workspace undo limit. Narrow the replacement.",
            limit
        ));
    }
    Ok(())
}

fn has_disk_digest(path: &Path, expected: &[u8; 32]) -> Result<bool, String> {
    crate::document::Document::recover_reviewed_save(path)?;
    let limit = crate::text_encoding::DECODE_LIMIT;
    let metadata = std::fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if !metadata.is_file() || metadata.len() > limit {
        return Ok(false);
    }
    let file = crate::file_io::open_regular(path).map_err(|e| e.to_string())?;
    let actual = crate::file_io::sha256(file, limit).map_err(|e| e.to_string())?;
    Ok(actual == *expected)
}
/// Apply a reviewed replacement and return how to undo it.
pub fn apply_recorded(plan: &FilePlan) -> Result<Restore, String> {
    if let Some(result) = crate::backend::route(
        crate::backend::task::replace(plan.clone()),
        &AtomicBool::new(false),
    ) {
        return result;
    }

    Ok(Restore {
        written: apply_local(plan)?,
        path: plan.path.clone(),
        before: plan.before.clone(),
    })
}
pub fn apply(plan: &FilePlan) -> Result<(), String> {
    apply_local(plan).map(|_| ())
}

fn apply_local(plan: &FilePlan) -> Result<[u8; 32], String> {
    if plan.open {
        return Err(format!(
            "{} is open; its replacement belongs in the editor.",
            plan.path.display()
        ));
    }
    if !has_disk_digest(&plan.path, &plan.hash)? {
        return Err(format!(
            "{} changed since preview; search again.",
            plan.path.display()
        ));
    }
    let mut doc = crate::document::Document::open(1, &plan.path)?;
    if doc.text(crate::text_encoding::DECODE_LIMIT)? != plan.before
        || doc.info().encoding != plan.encoding
        || doc.info().bom != plan.bom
    {
        return Err("The file changed while opening the reviewed replacement.".into());
    }
    doc.replace(0, doc.info().size, plan.after.clone(), doc.info().revision)?;
    doc.save_reviewed(&plan.path, &plan.hash)
}
pub fn diff(before: &str, after: &str, name: &Path) -> String {
    diff_with_labels(
        before,
        after,
        &format!("{} (before)", name.display()),
        &format!("{} (after)", name.display()),
    )
}

pub fn diff_with_labels(before: &str, after: &str, left: &str, right: &str) -> String {
    similar::TextDiff::configure()
        .timeout(std::time::Duration::from_millis(250))
        .diff_lines(before, after)
        .unified_diff()
        .context_radius(3)
        .header(left, right)
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replacement_budget_accounts_for_expanded_captures() {
        let regex = Regex::new("(abc)").unwrap();
        let hits: Vec<_> = regex.find_iter("abc").map(|hit| hit.range()).collect();
        assert_eq!(
            replace_matches("abc", "[$1$1]", Some(&regex), &hits, 8)
                .unwrap()
                .0,
            "[abcabc]"
        );
        assert!(replace_matches("abc", "[$1$1]", Some(&regex), &hits, 7).is_err());
    }

    #[test]
    fn unchanged_replacements_do_not_need_room_in_the_preview_budget() {
        let text = "fo";
        let regex = Regex::new("(?P<identity>fo)").unwrap();
        let hits: Vec<_> = regex.find_iter(text).map(|hit| hit.range()).collect();
        assert_eq!(
            changed_replacement(text, "fo", None, &hits, 0).unwrap(),
            None
        );
        assert_eq!(
            changed_replacement(text, "${identity}", Some(&regex), &hits, 0).unwrap(),
            None
        );
        assert_eq!(
            changed_replacement(text, "FO", None, &hits, 1).unwrap_err(),
            REPLACEMENT_LIMIT_ERROR
        );
        assert_eq!(
            changed_replacement(text, "${unknown}x", Some(&regex), &hits, 1).unwrap_err(),
            REPLACEMENT_LIMIT_ERROR
        );
    }

    #[test]
    fn a_scoped_regex_replacement_uses_captures_and_surrounding_boundaries() {
        let word = "\u{00c5}bc";
        let text = format!("before {word} then {word}");
        let start = "before ".len();
        let options = Options {
            regex: true,
            ..Default::default()
        };
        let query = r"\b(?P<head>\p{Lu})(?P<tail>bc)\b";
        let replacement = "${tail}-${head}";
        assert_eq!(
            replace_selection(
                &text,
                query,
                replacement,
                &options,
                start..start + word.len(),
            )
            .unwrap(),
            (format!("before bc-\u{00c5} then {word}"), 1)
        );
        assert!(replace_selection(
            &text,
            query,
            replacement,
            &options,
            start..start + word.len() - 1
        )
        .is_err());
    }

    #[test]
    fn ssh_open_snapshot_budget_is_scoped_and_filtered() {
        let roots = vec![PathBuf::from("hedit-ssh://session/source")];
        let oversized = "x".repeat(FILE_LIMIT as usize);
        let open = [
            (PathBuf::from("hedit-ssh://session/source/%FF.rs"), "draft"),
            (
                PathBuf::from("hedit-ssh://session/source/other.txt"),
                oversized.as_str(),
            ),
            (
                PathBuf::from("hedit-ssh://session/source-other/file.rs"),
                oversized.as_str(),
            ),
        ];
        let snapshot = remote_open_buffers(&roots, "*.rs,*.toml", open).unwrap();
        assert_eq!(snapshot.len(), 1);
        assert_eq!(
            snapshot[Path::new("hedit-ssh://session/source/%FF.rs")],
            "draft"
        );
        assert!(RemoteOverlayBudget::default()
            .reserve(Path::new("file"), FILE_LIMIT as usize)
            .is_err());
    }

    fn search_folder(root: &Path, replacement: Option<&str>) -> Result<Results, String> {
        folders(
            &[root.to_owned()],
            "",
            "needle",
            replacement,
            &Options::default(),
            &Default::default(),
            &AtomicBool::new(false),
        )
    }

    #[test]
    fn recorded_replacement_hashes_and_restores_the_encoded_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes.txt");
        let encode = |text| crate::text_encoding::encode(text, "UTF-16LE", true).unwrap();
        let original = encode("needle α\r\n");
        std::fs::write(&path, &original).unwrap();
        let results = search_folder(dir.path(), Some("found")).unwrap();
        let expected = encode("found α\r\n");

        let record = apply_recorded(&results.plans[0]).unwrap();
        assert_eq!(record.written, <[u8; 32]>::from(Sha256::digest(&expected)));
        assert_eq!(std::fs::read(&path).unwrap(), expected);
        restore(&record).unwrap();
        assert_eq!(std::fs::read(path).unwrap(), original);
    }

    #[test]
    fn replacement_checks_the_encoded_size_including_its_bom() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes.txt");
        let original = crate::text_encoding::encode("needle", "UTF-16LE", true).unwrap();
        std::fs::write(&path, &original).unwrap();
        let mut plan = search_folder(dir.path(), Some("found"))
            .unwrap()
            .plans
            .remove(0);
        let limit = crate::text_encoding::DECODE_LIMIT;
        // This decoded text fits comfortably. Its UTF-16 BOM puts the
        // encoded file over the undo reader's byte limit.
        plan.after = "a".repeat(limit as usize / 2);
        assert!(apply_recorded(&plan).unwrap_err().contains("undo limit"));
        assert_eq!(std::fs::read(&path).unwrap(), original);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);

        plan.after.pop();
        let record = apply_recorded(&plan).unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().len(), limit);
        verify_restore(&record).unwrap();
        restore(&record).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), original);
    }

    #[test]
    fn regression_folder_search_limits_dense_files_without_losing_results() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("dense.txt");
        std::fs::write(&file, "needle ".repeat(MATCH_LIMIT + 1)).unwrap();
        let excess = search_folder(dir.path(), None).unwrap();
        assert_eq!(excess.hits.len(), MATCH_LIMIT);
        assert!(excess.truncated);
        std::fs::write(file, "needle ".repeat(MATCH_LIMIT)).unwrap();
        let exact = search_folder(dir.path(), None).unwrap();
        assert_eq!(exact.hits.len(), MATCH_LIMIT);
        assert!(!exact.truncated);
    }

    #[test]
    fn regression_folder_search_omits_unchanged_replacement_plans() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("file.txt"), "needle\n").unwrap();
        let results = search_folder(dir.path(), Some("needle")).unwrap();
        assert_eq!(results.hits.len(), 1);
        assert!(results.plans.is_empty());
    }

    #[test]
    fn regression_regex_line_anchors_preserve_crlf_on_replacement() {
        let source = "needle\r\nnext\n";
        let options = Options {
            regex: true,
            ..Options::default()
        };
        let (result, count) =
            replace(source, "^needle$", "new", &options, 0..source.len()).unwrap();
        assert_eq!((result.as_str(), count), ("new\r\nnext\n", 1));
    }

    #[test]
    fn regression_folder_search_reports_a_missing_root() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing");
        let error = search_folder(&missing, None).expect_err("missing folder looked empty");
        assert!(error.contains("missing"));
    }

    #[test]
    fn regression_folder_search_snippet_shows_the_match_after_a_long_prefix() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("file.txt"),
            format!("{}needle tail\n", "🙂".repeat(280)),
        )
        .unwrap();
        let results = search_folder(dir.path(), None).unwrap();
        assert_eq!(results.hits[0].column, 561);
        assert!(results.files[0].lines[0].text.contains("needle tail"));
    }
}
