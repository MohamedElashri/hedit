//! Lightweight text navigation and completion; does not require a language server.
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};
pub struct Symbol {
    pub path: PathBuf,
    pub name: String,
    pub line: usize,
}
fn symbol_locations(text: &str) -> impl Iterator<Item = (usize, &str, regex::Match<'_>)> {
    static DEFINITIONS: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let definitions = DEFINITIONS.get_or_init(|| regex::Regex::new(r#"(?x)^\s*(?:(?:pub(?:\([^)]*\))?|async|export|default|static|inline|virtual|const|unsafe|extern(?:\s+"[^"\n]*")?)\s+)*(?:(?:fn|def|class|struct|enum|trait|interface|function|type|mod|namespace)\s+([\pL_][\pL\pN_]*)|([\pL_][\pL\pN_:<>*&\s]*)\s+([\pL_][\pL\pN_]*)\s*\([^;]*\)\s*(?:const\s*)?\{)"#).unwrap());
    text.lines()
        .enumerate()
        .filter_map(|(line, text)| {
            if ["//", "#", "/*", "*", "if ", "for ", "while ", "switch "]
                .iter()
                .any(|p| text.trim_start().starts_with(p))
            {
                return None;
            }
            let captures = definitions.captures(text)?;
            Some((line, text, captures.get(1).or_else(|| captures.get(3))?))
        })
        .take(10_000)
}

pub fn symbols(text: &str, path: &Path) -> Vec<Symbol> {
    symbol_locations(text)
        .map(|(line, _, name)| Symbol {
            path: path.to_owned(),
            name: name.as_str().to_owned(),
            line: line + 1,
        })
        .collect()
}
/// A place in a file: 1-based line and column, and the line's text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub line: usize,
    pub column: usize,
    pub text: String,
}

fn place(line: usize, text: &str, byte: usize) -> Place {
    Place {
        line: line + 1,
        column: text[..byte].chars().count() + 1,
        text: text.trim().chars().take(160).collect(),
    }
}

/// Where `name` is defined: functions, types, and other symbols, plus
/// `#define`, `typedef`, and variable or constant declarations.
pub fn definitions(text: &str, name: &str, _path: &Path) -> Vec<Place> {
    let word = regex::escape(name);
    let Ok(other) = regex::Regex::new(&format!(
        r"^\s*(?:#\s*define\s+({word})\b|typedef\b.*\b({word})\s*;|(?:(?:pub(?:\([^)]*\))?|export|static|final|private|public|protected)\s+)*(?:const|let|var|val|static|macro_rules!|using|alias)\s+(?:mut\s+)?({word})\b|({word})\s*=[^=]|((?:[\pL_][\pL\pN_:<>]*[\s*&]+)+)({word})\s*(?:=[^=]|;|\[|,))"
    )) else {
        return vec![];
    };
    let mut symbols = symbol_locations(text)
        .filter(|(_, _, matched)| matched.as_str() == name)
        .peekable();
    text.lines()
        .enumerate()
        .filter_map(|(n, line)| {
            if symbols.peek().is_some_and(|(line, _, _)| *line == n) {
                let (_, _, matched) = symbols.next().unwrap();
                return Some(place(n, line, matched.start()));
            }
            let found = other.captures(line)?;
            // `type name = …;` declarations, but not `return name;`.
            if let Some(kind) = found.get(5) {
                let first = kind.as_str().split_whitespace().next().unwrap_or("");
                if matches!(
                    first,
                    "return"
                        | "use"
                        | "import"
                        | "from"
                        | "package"
                        | "export"
                        | "extern"
                        | "else"
                        | "case"
                        | "goto"
                        | "delete"
                        | "throw"
                        | "new"
                        | "yield"
                        | "await"
                        | "print"
                        | "echo"
                        | "assert"
                        | "del"
                        | "not"
                        | "and"
                        | "or"
                ) {
                    return None;
                }
            }
            let m = [1, 2, 3, 4, 6].into_iter().find_map(|g| found.get(g))?;
            Some(place(n, line, m.start()))
        })
        .take(1_000)
        .collect()
}

fn is_word(c: char) -> bool {
    crate::completion::is_word_char(c)
}

/// Lines that use `name` as a whole word, with the first use on each line.
pub fn references(text: &str, name: &str, limit: usize) -> Vec<Place> {
    if name.is_empty() {
        return vec![];
    }
    let mut found = vec![];
    for (n, line) in text.lines().enumerate() {
        if found.len() >= limit {
            break;
        }
        let first = line.match_indices(name).find(|(i, _)| {
            let before = line[..*i].chars().last();
            let after = line[i + name.len()..].chars().next();
            !before.is_some_and(is_word) && !after.is_some_and(is_word)
        });
        if let Some((i, _)) = first {
            found.push(place(n, line, i));
        }
    }
    found
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Snippet {
    pub trigger: String,
    pub description: String,
    pub body: String,
    pub language: Option<String>,
}
impl Snippet {
    /// An incomplete settings entry stays editable without appearing as an action.
    pub fn is_ready(&self) -> bool {
        !self.trigger.trim().is_empty() && !self.body.is_empty()
    }
}
/// A snippet body after expansion: its text, and its fields in the order Tab
/// visits them. Each field lists every place it appears as character ranges;
/// the last field is where the cursor ends (`$0`, or the end of the text).
#[derive(Debug, PartialEq, Eq)]
pub struct Expansion {
    pub text: String,
    pub fields: Vec<Vec<(usize, usize)>>,
}

/// Expand `$1`, `${1:default}` (fields may nest, and a number used again
/// mirrors the first one's text), `$0`, and `${SELECTION}`. `\$`, `\}`, and
/// `\\` are literal, as is a `$` that starts none of these.
pub fn expand_fields(body: &str, selection: &str) -> Expansion {
    expand_fields_bounded(body, selection, None, usize::MAX).unwrap_or_else(|| {
        let end = body.chars().count();
        Expansion {
            text: body.to_owned(),
            fields: vec![vec![(end, end)]],
        }
    })
}

/// Expand fields and literal variables with an output byte limit. Providing a
/// filename enables `${FILE_BASENAME}`; user snippets keep their original syntax.
pub fn expand_fields_bounded(
    body: &str,
    selection: &str,
    filename: Option<&str>,
    max_bytes: usize,
) -> Option<Expansion> {
    let chars: Vec<char> = body.chars().collect();
    let mut first = FieldParser {
        chars: &chars,
        selection,
        filename,
        max_bytes,
        defaults: Default::default(),
        templates: Default::default(),
        resolving: Default::default(),
        mode: FieldMode::Discover,
        depth: 0,
        defined: Default::default(),
        text: String::new(),
        count: 0,
        fields: Default::default(),
    };
    first.parse(&mut 0, false)?;
    // A bare `$1` before `${1:text}` still shows `text`.
    let mut parser = FieldParser {
        mode: FieldMode::Render,
        defined: Default::default(),
        text: String::new(),
        count: 0,
        fields: Default::default(),
        ..first
    };
    parser.parse(&mut 0, false)?;
    let FieldParser {
        text,
        count,
        fields,
        ..
    } = parser;
    let mut by_number = BTreeMap::<u32, Vec<_>>::new();
    for (number, range) in fields {
        by_number.entry(number).or_default().push(range);
    }
    let last = by_number.remove(&0).unwrap_or_else(|| vec![(count, count)]);
    let mut fields: Vec<_> = by_number.into_values().collect();
    fields.push(last);
    Some(Expansion { text, fields })
}

#[derive(Clone)]
enum FieldTemplate {
    Body(usize),
    Choice(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FieldMode {
    Discover,
    Render,
    Mirror,
}

struct FieldParser<'a> {
    chars: &'a [char],
    selection: &'a str,
    filename: Option<&'a str>,
    max_bytes: usize,
    defaults: std::collections::HashMap<u32, String>,
    templates: std::collections::HashMap<u32, FieldTemplate>,
    resolving: BTreeSet<u32>,
    mode: FieldMode,
    depth: usize,
    defined: BTreeSet<u32>,
    text: String,
    /// Characters in `text`.
    count: usize,
    fields: Vec<(u32, (usize, usize))>,
}

impl FieldParser<'_> {
    fn push(&mut self, text: &str) -> Option<()> {
        if text.len() > self.max_bytes.saturating_sub(self.text.len()) {
            return None;
        }
        self.text.push_str(text);
        self.count += text.chars().count();
        Some(())
    }
    fn number(&self, at: &mut usize) -> Option<u32> {
        let digits = self.chars[*at..]
            .iter()
            .take_while(|c| c.is_ascii_digit())
            .count();
        let number = self.chars[*at..*at + digits]
            .iter()
            .collect::<String>()
            .parse()
            .ok()?;
        *at += digits;
        Some(number)
    }
    fn field(&mut self, number: u32, start: usize) {
        if self.mode == FieldMode::Render {
            self.fields.push((number, (start, self.count)));
        }
    }

    fn mirror(&mut self, number: u32) -> Option<()> {
        if self.mode == FieldMode::Discover {
            return Some(());
        }
        if let Some(value) = self.defaults.get(&number).cloned() {
            return self.push(&value);
        }
        let Some(template) = self.templates.get(&number).cloned() else {
            return Some(());
        };
        if !self.resolving.insert(number) {
            return Some(());
        }
        let byte = self.text.len();
        let mode = std::mem::replace(&mut self.mode, FieldMode::Mirror);
        let emitted = match template {
            FieldTemplate::Body(mut start) => self.parse(&mut start, true),
            FieldTemplate::Choice(choice) => self.push(&choice),
        };
        self.mode = mode;
        self.resolving.remove(&number);
        emitted?;
        self.defaults.insert(number, self.text[byte..].to_owned());
        Some(())
    }
    // A choice starts with its first value selected for editing.
    fn choice(&self, mut at: usize) -> Option<(usize, String)> {
        let mut first = String::new();
        let mut picking_first = true;
        while let Some(&ch) = self.chars.get(at) {
            at += 1;
            match ch {
                '|' if self.chars.get(at) == Some(&'}') => return Some((at + 1, first)),
                ',' => picking_first = false,
                '\\' if matches!(self.chars.get(at), Some(',' | '|' | '\\' | '}' | '$')) => {
                    if picking_first {
                        first.push(self.chars[at]);
                    }
                    at += 1;
                }
                _ if picking_first => first.push(ch),
                _ => {}
            }
        }
        None
    }
    /// Skip a repeated default and any placeholders inside its unused text.
    fn skip_default(&self, at: &mut usize) -> bool {
        let mut depth = 1;
        while let Some(&ch) = self.chars.get(*at) {
            *at += 1;
            match ch {
                '\\' if matches!(self.chars.get(*at), Some('$' | '}' | '\\')) => *at += 1,
                '$' if self.chars.get(*at) == Some(&'{') => {
                    let mut inner = *at + 1;
                    if self.number(&mut inner).is_some() {
                        match self.chars.get(inner) {
                            Some(':') => {
                                depth += 1;
                                *at = inner + 1;
                            }
                            Some('}') => *at = inner + 1,
                            Some('|') => {
                                if let Some((end, _)) = self.choice(inner + 1) {
                                    *at = end;
                                }
                            }
                            _ => {}
                        }
                    } else if let Some(end) = ["{SELECTION}", "{FILE_BASENAME}"]
                        .into_iter()
                        .take(if self.filename.is_some() { 2 } else { 1 })
                        .find(|variable| {
                            self.chars[*at..]
                                .iter()
                                .copied()
                                .take(variable.len())
                                .eq(variable.chars())
                        })
                    {
                        *at += end.len();
                    }
                }
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        return true;
                    }
                }
                _ => {}
            }
        }
        false
    }
    /// Parse until the end, or until an unescaped `}` when `nested`.
    fn parse(&mut self, at: &mut usize, nested: bool) -> Option<()> {
        // Defaults can reference other defaults, even without lexical nesting.
        // Bound both kinds of recursion before processing user snippets.
        const MAX_DEPTH: usize = 64;
        if self.depth == MAX_DEPTH {
            return None;
        }
        self.depth += 1;
        let result = self.parse_fields(at, nested);
        self.depth -= 1;
        result
    }

    fn parse_fields(&mut self, at: &mut usize, nested: bool) -> Option<()> {
        let chars = self.chars;
        while *at < chars.len() {
            let c = chars[*at];
            match c {
                '\\' if matches!(chars.get(*at + 1), Some('$' | '}' | '\\')) => {
                    self.push(&chars[*at + 1].to_string())?;
                    *at += 2;
                }
                '}' if nested => {
                    *at += 1;
                    return Some(());
                }
                '$' => {
                    let mut next = *at + 1;
                    if let Some(number) = self.number(&mut next) {
                        let start = self.count;
                        self.mirror(number)?;
                        self.field(number, start);
                        *at = next;
                        continue;
                    }
                    if chars.get(next) == Some(&'{') {
                        let rest: String =
                            chars[next..].iter().take("{FILE_BASENAME}".len()).collect();
                        if rest.starts_with("{SELECTION}") {
                            let selection = self.selection;
                            self.push(selection)?;
                            *at = next + "{SELECTION}".len();
                            continue;
                        }
                        if let Some(filename) = self
                            .filename
                            .filter(|_| rest.starts_with("{FILE_BASENAME}"))
                        {
                            self.push(filename)?;
                            *at = next + "{FILE_BASENAME}".len();
                            continue;
                        }
                        let mut inner = next + 1;
                        if let Some(number) = self.number(&mut inner) {
                            match chars.get(inner) {
                                Some('}') => {
                                    let start = self.count;
                                    self.mirror(number)?;
                                    self.field(number, start);
                                    *at = inner + 1;
                                    continue;
                                }
                                Some(':') => {
                                    let start = self.count;
                                    let body = inner + 1;
                                    let mut after = body;
                                    if self.skip_default(&mut after) {
                                        if self.mode != FieldMode::Mirror
                                            && self.defined.insert(number)
                                        {
                                            if self.mode == FieldMode::Discover {
                                                self.templates
                                                    .insert(number, FieldTemplate::Body(body));
                                            }
                                            *at = body;
                                            self.parse(at, true)?;
                                        } else {
                                            *at = after;
                                            self.mirror(number)?;
                                        }
                                        self.field(number, start);
                                        continue;
                                    }
                                }
                                Some('|') => {
                                    if let Some((end, choice)) = self.choice(inner + 1) {
                                        let start = self.count;
                                        let first = self.mode != FieldMode::Mirror
                                            && self.defined.insert(number);
                                        if first && self.mode == FieldMode::Discover {
                                            self.templates
                                                .insert(number, FieldTemplate::Choice(choice));
                                        }
                                        self.mirror(number)?;
                                        self.field(number, start);
                                        *at = end;
                                        continue;
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    self.push("$")?;
                    *at += 1;
                }
                c => {
                    if c.len_utf8() > self.max_bytes.saturating_sub(self.text.len()) {
                        return None;
                    }
                    self.text.push(c);
                    self.count += 1;
                    *at += 1;
                }
            }
        }
        Some(())
    }
}
pub fn default_snippets() -> Vec<Snippet> {
    vec![
        Snippet {
            trigger: "todo".into(),
            description: "TODO note".into(),
            body: "TODO: $0".into(),
            language: None,
        },
        Snippet {
            trigger: "guard".into(),
            description: "C/C++ header guard".into(),
            body: "#pragma once\n\n${SELECTION}$0".into(),
            language: Some("cpp".into()),
        },
    ]
}

pub fn git_diff(path: &Path, text: &str) -> Result<String, String> {
    let base = git_base(path)?;
    Ok(crate::search::diff(&base, text, path))
}
/// The file's text in Git's HEAD commit.
pub fn git_base(path: &Path) -> Result<String, String> {
    let parent = path.parent().ok_or("No file directory.")?;
    let git = crate::git::Git::default();
    let root = git.discover(parent)?;
    // Git reports the real location; resolve symlinks (such as /var → /private/var
    // on macOS) in the file path too, so the repository prefix matches.
    let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    let relative = resolved.strip_prefix(&root).map_err(|e| e.to_string())?;
    let relative = relative.to_str().ok_or("Git paths must be UTF-8.")?;
    #[cfg(windows)]
    let relative = &relative.replace('\\', "/");
    let base = git.head_blob(&root, relative)?;
    Ok(base.strip_prefix('\u{feff}').unwrap_or(&base).to_owned())
}

/// A changed block: the bytes `bytes` of the current text, starting on 0-based
/// line `line` (empty where lines were only deleted), were `old` in the base.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub line: usize,
    pub bytes: std::ops::Range<usize>,
    pub old: String,
}

/// The changed blocks between `base` and `text`, line by line, in order.
pub fn changes(base: &str, text: &str) -> Vec<Change> {
    let diff = similar::TextDiff::configure()
        .timeout(std::time::Duration::from_millis(250))
        .diff_lines(base, text);
    // The diff's own lines, which also end at a lone carriage return.
    let old: Vec<&str> = (0..diff.old_len())
        .filter_map(|i| diff.old_slice(i))
        .collect();
    let mut offsets = Vec::with_capacity(diff.new_len() + 1);
    let mut at = 0;
    for line in (0..diff.new_len()).filter_map(|i| diff.new_slice(i)) {
        offsets.push(at);
        at += line.len();
    }
    offsets.push(at);
    diff.ops()
        .iter()
        .filter_map(|op| {
            let (_, old_range, new_range) = op.as_tag_tuple();
            (op.tag() != similar::DiffTag::Equal).then(|| {
                let start = offsets[new_range.start];
                Change {
                    line: memchr::memchr_iter(b'\n', &text.as_bytes()[..start]).count(),
                    bytes: start..offsets[new_range.end],
                    old: old[old_range].concat(),
                }
            })
        })
        .collect()
}
pub fn changed_lines(diff: &str) -> BTreeSet<usize> {
    let re = regex::Regex::new(r"^@@ -\d+(?:,\d+)? \+(\d+)(?:,(\d+))? @@").unwrap();
    let mut lines = BTreeSet::new();
    let mut current = None;
    for line in diff.lines() {
        if let Some(c) = re.captures(line) {
            current = c[1].parse::<usize>().ok();
            continue;
        }
        if let Some(n) = current.as_mut() {
            match line.as_bytes().first() {
                Some(b'+') => {
                    lines.insert((*n).max(1));
                    *n += 1;
                }
                Some(b'-') => {
                    lines.insert((*n).max(1));
                }
                Some(b' ') => *n += 1,
                _ => (),
            }
        }
    }
    lines
}
pub fn hunk_at(diff: &str, line: usize) -> String {
    let re = regex::Regex::new(r"^@@ -\d+(?:,\d+)? \+(\d+)(?:,(\d+))? @@").unwrap();
    let mut selected = false;
    let mut out = String::new();
    for text in diff.lines() {
        if let Some(c) = re.captures(text) {
            if selected {
                break;
            }
            let start = c[1].parse::<usize>().unwrap_or(1).max(1);
            let count = c
                .get(2)
                .map_or(1, |m| m.as_str().parse::<usize>().unwrap_or(1));
            selected = start <= line && line < start.saturating_add(count.max(1));
        }
        if selected {
            out.push_str(text);
            out.push('\n');
            if out.len() > 16 * 1024 {
                out.push('…');
                break;
            }
        }
    }
    out
}
