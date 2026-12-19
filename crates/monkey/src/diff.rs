//! The diff viewer: a self-contained window component for unified patches.
//!
//! The module owns its own parsing, view state and Rune layout so a dispatch result or a pull
//! request can drop it in later without touching the transcript. It parses git-style unified
//! diffs into files, hunks and lines; renders unified or side-by-side rows; folds long context
//! runs that can be opened a step at a time; can hide whitespace-only changes; and reports file
//! and change statistics. Binary files, truncated large diffs and empty diffs are stated plainly
//! instead of being drawn as empty code.
//!
//! The approach follows opencode's MIT diff viewer (pinned in NOTICES): a flattened list of
//! keyed rows virtualized through Rune's own `El::virtual_rows`, per-file headers with add/delete
//! counts, collapsible context rows, split/unified modes and explicit binary/empty notes. No
//! opencode source is copied here; the parser, state machine and layout are Monkey's own.
//!
//! The component is generic over its host state through [`DiffHost`], so it can be rendered in a
//! small headless test (`Runtime<DiffState>`) or inside the window's fixture route (`State`).

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::hash::{Hash, Hasher};
use std::rc::Rc;

use rune::{Align, Cx, El, GrowthSpec, ScrollSpec, Span, col, el, row, text};

use crate::theme;

/// Unmodified lines kept next to a change before a longer context run is folded.
pub const CONTEXT_VISIBLE: usize = 3;
/// How many folded context lines one press reveals.
pub const CONTEXT_STEP: usize = 12;
/// The width of the file list column.
pub const FILE_LIST_W: f32 = 236.0;
/// A diff row's height before it has been mounted and measured.
const ROW_ESTIMATE: f32 = 22.0;
/// How much of the diff stays mounted beyond the viewport, in viewports: one viewport on each
/// side keeps scrolling smooth without laying out a long file.
const OVERSCAN: f32 = 1.0;
const OVERSCAN_EDGE: f32 = 0.5;
/// Monospace 12pt glyph width, used to reserve line-number gutters without reflow.
const NUM_CHAR_W: f32 = 7.2;
const NUM_PAD: f32 = 10.0;
/// The line-number gutter's sign column, kept constant whether a line has a sign or not.
const SIGN_W: f32 = 18.0;

// ---- model ------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DiffMode {
    #[default]
    Unified,
    SideBySide,
}

impl DiffMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Unified => "Unified",
            Self::SideBySide => "Side by side",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileStatus {
    Modified,
    Added,
    Deleted,
    Renamed,
    Copied,
}

impl FileStatus {
    pub fn letter(self) -> &'static str {
        match self {
            Self::Modified => "M",
            Self::Added => "A",
            Self::Deleted => "D",
            Self::Renamed => "R",
            Self::Copied => "C",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineKind {
    Context,
    Added,
    Removed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: LineKind,
    pub old: Option<u32>,
    pub new: Option<u32>,
    pub text: String,
    pub no_newline: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hunk {
    pub old_start: u32,
    pub old_count: u32,
    pub new_start: u32,
    pub new_count: u32,
    pub section: String,
    pub lines: Vec<DiffLine>,
}

impl Hunk {
    /// The header as a patch writes it.
    pub fn header(&self) -> String {
        let range = |start: u32, count: u32| {
            if count == 1 {
                format!("{start}")
            } else {
                format!("{start},{count}")
            }
        };
        let mut line = format!(
            "@@ -{} +{} @@",
            range(self.old_start, self.old_count),
            range(self.new_start, self.new_count)
        );
        if !self.section.is_empty() {
            line.push(' ');
            line.push_str(&self.section);
        }
        line
    }

    /// Flags lines whose change is only leading or trailing whitespace. Within one contiguous
    /// change block a removed line and an added line whose trimmed text matches pair up and can
    /// be hidden when the whitespace toggle is on. Interior whitespace still counts as a change.
    fn whitespace_hidden(&self) -> Vec<bool> {
        let mut hidden = vec![false; self.lines.len()];
        let mut index = 0;
        while index < self.lines.len() {
            if self.lines[index].kind == LineKind::Context {
                index += 1;
                continue;
            }
            let start = index;
            while index < self.lines.len() && self.lines[index].kind != LineKind::Context {
                index += 1;
            }
            let mut removed = Vec::new();
            let mut added: HashMap<&str, Vec<usize>> = HashMap::new();
            for (at, line) in self.lines.iter().enumerate().take(index).skip(start) {
                match line.kind {
                    LineKind::Removed => removed.push(at),
                    LineKind::Added => added
                        .entry(line.text.trim())
                        .or_default()
                        .push(at),
                    LineKind::Context => {}
                }
            }
            let mut used: HashMap<&str, usize> = HashMap::new();
            for at in removed {
                let key = self.lines[at].text.trim();
                let Some(candidates) = added.get(key) else {
                    continue;
                };
                let cursor = used.entry(key).or_insert(0);
                if let Some(&added_at) = candidates.get(*cursor) {
                    hidden[at] = true;
                    hidden[added_at] = true;
                    *cursor += 1;
                }
            }
        }
        hidden
    }

    /// The largest line number this hunk names on either side.
    fn max_line(&self) -> u32 {
        let mut max = self
            .old_start
            .saturating_add(self.old_count)
            .max(self.new_start.saturating_add(self.new_count));
        for line in &self.lines {
            if let Some(old) = line.old {
                max = max.max(old);
            }
            if let Some(new) = line.new {
                max = max.max(new);
            }
        }
        max
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffFile {
    pub old_path: Option<String>,
    pub new_path: Option<String>,
    pub status: FileStatus,
    pub similarity: Option<u8>,
    pub old_mode: Option<String>,
    pub new_mode: Option<String>,
    pub binary: bool,
    pub hunks: Vec<Hunk>,
}

impl DiffFile {
    /// The path the file has after the change, or its old path when it was deleted.
    pub fn path(&self) -> &str {
        self.new_path
            .as_deref()
            .or(self.old_path.as_deref())
            .unwrap_or("")
    }

    /// A display path: a rename names both sides.
    pub fn display_path(&self) -> String {
        match (&self.old_path, &self.new_path) {
            (Some(old), Some(new)) if old != new => format!("{old} → {new}"),
            _ => self.path().to_string(),
        }
    }

    /// Added lines, minus whitespace-only lines when the whitespace toggle is on.
    pub fn additions(&self, ignore_whitespace: bool) -> usize {
        if self.binary {
            return 0;
        }
        self.hunks
            .iter()
            .map(|hunk| {
                let hidden = ignore_whitespace.then(|| hunk.whitespace_hidden());
                hunk.lines
                    .iter()
                    .enumerate()
                    .filter(|(at, line)| {
                        line.kind == LineKind::Added
                            && !hidden.as_ref().is_some_and(|flags| flags[*at])
                    })
                    .count()
            })
            .sum()
    }

    /// Removed lines, minus whitespace-only lines when the whitespace toggle is on.
    pub fn deletions(&self, ignore_whitespace: bool) -> usize {
        if self.binary {
            return 0;
        }
        self.hunks
            .iter()
            .map(|hunk| {
                let hidden = ignore_whitespace.then(|| hunk.whitespace_hidden());
                hunk.lines
                    .iter()
                    .enumerate()
                    .filter(|(at, line)| {
                        line.kind == LineKind::Removed
                            && !hidden.as_ref().is_some_and(|flags| flags[*at])
                    })
                    .count()
            })
            .sum()
    }

    /// Honest notes for files a line diff cannot draw: binary content, mode-only changes and
    /// files with no textual changes.
    pub fn notes(&self) -> Vec<String> {
        let mut notes = Vec::new();
        if self.binary {
            notes.push("Binary file — diff not shown.".to_string());
        }
        if !self.binary && self.hunks.is_empty() {
            let mode_changed = match (&self.old_mode, &self.new_mode) {
                (Some(old), Some(new)) => old != new,
                _ => false,
            };
            if mode_changed {
                notes.push(format!(
                    "File mode changed from {} to {}; no line changes.",
                    self.old_mode.as_deref().unwrap_or("unknown"),
                    self.new_mode.as_deref().unwrap_or("unknown")
                ));
            } else {
                notes.push(match self.status {
                    FileStatus::Renamed => "Renamed without line changes.".to_string(),
                    FileStatus::Copied => "Copied without line changes.".to_string(),
                    FileStatus::Added => "Empty file added.".to_string(),
                    FileStatus::Deleted => "File deleted without line changes.".to_string(),
                    FileStatus::Modified => "No line changes.".to_string(),
                });
            }
        } else if !self.binary {
            let mode_changed = match (&self.old_mode, &self.new_mode) {
                (Some(old), Some(new)) => old != new,
                _ => false,
            };
            if mode_changed {
                notes.push(format!(
                    "File mode changed from {} to {}.",
                    self.old_mode.as_deref().unwrap_or("unknown"),
                    self.new_mode.as_deref().unwrap_or("unknown")
                ));
            }
        }
        notes
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DiffStats {
    pub files: usize,
    pub additions: usize,
    pub deletions: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DiffDoc {
    pub files: Vec<DiffFile>,
    /// The wire cut the diff off at its size limit; later changes are not present.
    pub truncated: bool,
    /// The input was not empty but held no unified diff this viewer could read.
    pub unrecognized: bool,
}

impl DiffDoc {
    pub fn parse(text: &str) -> Self {
        Self::parse_read(text, false)
    }

    /// Parse a unified diff, carrying the wire's `truncated` flag honestly.
    pub fn parse_read(text: &str, truncated: bool) -> Self {
        let mut doc = parse_files(text);
        doc.truncated |= truncated;
        if doc.files.is_empty() && !text.trim().is_empty() {
            doc.unrecognized = true;
        }
        doc
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    pub fn stats(&self, ignore_whitespace: bool) -> DiffStats {
        let mut stats = DiffStats {
            files: self.files.len(),
            ..DiffStats::default()
        };
        for file in &self.files {
            stats.additions += file.additions(ignore_whitespace);
            stats.deletions += file.deletions(ignore_whitespace);
        }
        stats
    }

    pub fn file_stats(&self, index: usize, ignore_whitespace: bool) -> (usize, usize) {
        self.files
            .get(index)
            .map(|file| (file.additions(ignore_whitespace), file.deletions(ignore_whitespace)))
            .unwrap_or((0, 0))
    }
}

// ---- parser -----------------------------------------------------------------------------

fn parse_range(raw: &str) -> Option<(u32, u32)> {
    if let Some((start, count)) = raw.split_once(',') {
        Some((start.trim().parse().ok()?, count.trim().parse().ok()?))
    } else {
        Some((raw.trim().parse().ok()?, 1))
    }
}

fn parse_hunk_header(line: &str) -> Option<(u32, u32, u32, u32, String)> {
    let rest = line.strip_prefix("@@ ")?;
    let end = rest.find(" @@")?;
    let (old, new) = rest[..end].split_once(' ')?;
    let (old_start, old_count) = parse_range(old.strip_prefix('-')?)?;
    let (new_start, new_count) = parse_range(new.strip_prefix('+')?)?;
    let section = rest[end + 3..].trim().to_string();
    Some((old_start, old_count, new_start, new_count, section))
}

fn unquote_git(raw: &str) -> String {
    if !(raw.starts_with('"') && raw.ends_with('"') && raw.len() >= 2) {
        return raw.to_string();
    }
    let inner = &raw[1..raw.len() - 1];
    let mut out = String::new();
    let mut chars = inner.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('"') => out.push('"'),
            Some('\\') => out.push('\\'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

fn split_two_quoted(rest: &str) -> Option<(String, String)> {
    let mut tokens = Vec::new();
    let mut chars = rest.char_indices().peekable();
    while let Some((start, ch)) = chars.next() {
        if ch.is_whitespace() {
            continue;
        }
        if ch != '"' {
            let end = rest[start..]
                .find(|c: char| c.is_whitespace())
                .map(|offset| start + offset)
                .unwrap_or(rest.len());
            tokens.push(rest[start..end].to_string());
            while let Some((at, next)) = chars.peek().copied() {
                if at < end {
                    chars.next();
                    let _ = next;
                } else {
                    break;
                }
            }
        } else {
            let mut end = None;
            let mut escaped = false;
            for (at, next) in chars.by_ref() {
                if escaped {
                    escaped = false;
                    continue;
                }
                if next == '\\' {
                    escaped = true;
                } else if next == '"' {
                    end = Some(at);
                    break;
                }
            }
            let end = end?;
            tokens.push(unquote_git(&rest[start..=end]));
        }
        if tokens.len() == 2 {
            break;
        }
    }
    if tokens.len() == 2 {
        Some((tokens.remove(0), tokens.remove(0)))
    } else {
        None
    }
}

fn decode_path(raw: &str) -> Option<String> {
    let raw = raw.trim_end();
    if raw == "/dev/null" {
        return None;
    }
    let text = if raw.starts_with('"') {
        unquote_git(raw)
    } else {
        raw.to_string()
    };
    let stripped = text
        .strip_prefix("a/")
        .or_else(|| text.strip_prefix("b/"))
        .map(str::to_owned)
        .unwrap_or(text);
    Some(stripped)
}

fn decode_plain_path(raw: &str) -> Option<String> {
    let raw = raw.trim_end();
    if raw == "/dev/null" {
        return None;
    }
    Some(if raw.starts_with('"') {
        unquote_git(raw)
    } else {
        raw.to_string()
    })
}

fn git_paths(rest: &str) -> (Option<String>, Option<String>) {
    let rest = rest.trim();
    if rest.starts_with('"')
        && let Some((old, new)) = split_two_quoted(rest)
    {
        return (decode_path(&old), decode_path(&new));
    }
    if let Some(rest) = rest.strip_prefix("a/")
        && let Some((old, new)) = rest.split_once(" b/")
    {
        return (Some(old.to_string()), Some(new.to_string()));
    }
    (None, None)
}

fn apply_header_line(file: &mut DiffFile, line: &str) {
    let value = |prefix: &str| line.strip_prefix(prefix).map(str::trim);
    if let Some(mode) = value("new file mode ") {
        file.status = FileStatus::Added;
        file.new_mode = Some(mode.to_string());
        file.old_path = None;
    } else if let Some(mode) = value("deleted file mode ") {
        file.status = FileStatus::Deleted;
        file.old_mode = Some(mode.to_string());
        file.new_path = None;
    } else if let Some(mode) = value("old mode ") {
        file.old_mode = Some(mode.to_string());
    } else if let Some(mode) = value("new mode ") {
        file.new_mode = Some(mode.to_string());
    } else if let Some(path) = value("rename from ") {
        file.status = FileStatus::Renamed;
        file.old_path = decode_plain_path(path);
    } else if let Some(path) = value("rename to ") {
        file.status = FileStatus::Renamed;
        file.new_path = decode_plain_path(path);
    } else if let Some(path) = value("copy from ") {
        file.status = FileStatus::Copied;
        file.old_path = decode_plain_path(path);
    } else if let Some(path) = value("copy to ") {
        file.status = FileStatus::Copied;
        file.new_path = decode_plain_path(path);
    } else if let Some(raw) = value("similarity index ") {
        file.similarity = raw.trim_end_matches('%').trim().parse().ok();
    } else if let Some(rest) = value("index ") {
        if let Some((_, mode)) = rest.split_once(' ') {
            if file.old_mode.is_none() {
                file.old_mode = Some(mode.trim().to_string());
            }
            if file.new_mode.is_none() {
                file.new_mode = Some(mode.trim().to_string());
            }
        }
    } else if line.starts_with("Binary files ") || line == "GIT binary patch" {
        file.binary = true;
    }
}

fn parse_files(text: &str) -> DiffDoc {
    let lines: Vec<&str> = text
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect();
    let mut files: Vec<DiffFile> = Vec::new();
    let mut current: Option<DiffFile> = None;
    let mut in_header = false;
    let mut binary_patch = false;
    let mut incomplete = false;
    let mut index = 0;

    while index < lines.len() {
        let line = lines[index];
        if let Some(rest) = line.strip_prefix("diff --git ") {
            files.extend(current.take());
            let (old_path, new_path) = git_paths(rest);
            current = Some(DiffFile {
                old_path,
                new_path,
                status: FileStatus::Modified,
                similarity: None,
                old_mode: None,
                new_mode: None,
                binary: false,
                hunks: Vec::new(),
            });
            in_header = true;
            binary_patch = false;
            index += 1;
            continue;
        }
        if binary_patch {
            index += 1;
            continue;
        }
        if line.starts_with("--- ") && lines.get(index + 1).is_some_and(|next| next.starts_with("+++ ")) {
            let old_path = decode_path(&line[4..]);
            let new_path = decode_path(&lines[index + 1][4..]);
            if let Some(file) = current.as_mut().filter(|_| in_header) {
                file.old_path = old_path;
                file.new_path = new_path;
            } else {
                files.extend(current.take());
                current = Some(DiffFile {
                    old_path,
                    new_path,
                    status: FileStatus::Modified,
                    similarity: None,
                    old_mode: None,
                    new_mode: None,
                    binary: false,
                    hunks: Vec::new(),
                });
                in_header = false;
            }
            index += 2;
            continue;
        }
        if let Some(file) = current.as_mut() {
            if line.starts_with("@@ ") {
                in_header = false;
                let Some((old_start, old_count, new_start, new_count, section)) = parse_hunk_header(line) else {
                    index += 1;
                    continue;
                };
                let mut hunk = Hunk {
                    old_start,
                    old_count,
                    new_start,
                    new_count,
                    section,
                    lines: Vec::new(),
                };
                let mut old_left = old_count;
                let mut new_left = new_count;
                let mut old_pos = if old_count == 0 {
                    old_start.saturating_add(1)
                } else {
                    old_start.max(1)
                };
                let mut new_pos = if new_count == 0 {
                    new_start.saturating_add(1)
                } else {
                    new_start.max(1)
                };
                index += 1;
                while old_left > 0 || new_left > 0 {
                    if index >= lines.len() {
                        incomplete = true;
                        break;
                    }
                    let body = lines[index];
                    if let Some(rest) = body.strip_prefix('\\') {
                        if rest.contains("No newline")
                            && let Some(last) = hunk.lines.last_mut()
                        {
                            last.no_newline = true;
                        }
                        index += 1;
                        continue;
                    }
                    let mut first = body.chars().next();
                    let mut text = body.get(1..).unwrap_or("");
                    if first.is_none() {
                        if old_left > 0 && new_left > 0 {
                            first = Some(' ');
                            text = "";
                        } else {
                            break;
                        }
                    }
                    match first {
                        Some(' ') if old_left > 0 && new_left > 0 => {
                            hunk.lines.push(DiffLine {
                                kind: LineKind::Context,
                                old: Some(old_pos),
                                new: Some(new_pos),
                                text: text.to_string(),
                                no_newline: false,
                            });
                            old_pos = old_pos.saturating_add(1);
                            new_pos = new_pos.saturating_add(1);
                            old_left -= 1;
                            new_left -= 1;
                            index += 1;
                        }
                        Some('-') if old_left > 0 => {
                            hunk.lines.push(DiffLine {
                                kind: LineKind::Removed,
                                old: Some(old_pos),
                                new: None,
                                text: text.to_string(),
                                no_newline: false,
                            });
                            old_pos = old_pos.saturating_add(1);
                            old_left -= 1;
                            index += 1;
                        }
                        Some('+') if new_left > 0 => {
                            hunk.lines.push(DiffLine {
                                kind: LineKind::Added,
                                old: None,
                                new: Some(new_pos),
                                text: text.to_string(),
                                no_newline: false,
                            });
                            new_pos = new_pos.saturating_add(1);
                            new_left -= 1;
                            index += 1;
                        }
                        _ => {
                            incomplete = true;
                            break;
                        }
                    }
                }
                while index < lines.len() && lines[index].starts_with('\\') {
                    if lines[index].contains("No newline")
                        && let Some(last) = hunk.lines.last_mut()
                    {
                        last.no_newline = true;
                    }
                    index += 1;
                }
                file.hunks.push(hunk);
                continue;
            }
            if in_header {
                if line == "GIT binary patch" {
                    binary_patch = true;
                }
                apply_header_line(file, line);
            }
        }
        index += 1;
    }
    files.extend(current.take());

    for file in &mut files {
        if file.status == FileStatus::Modified {
            file.status = match (&file.old_path, &file.new_path) {
                (None, Some(_)) => FileStatus::Added,
                (Some(_), None) => FileStatus::Deleted,
                (Some(old), Some(new)) if old != new => FileStatus::Renamed,
                _ => FileStatus::Modified,
            };
        }
    }
    DiffDoc {
        files,
        truncated: incomplete,
        unrecognized: false,
    }
}

// ---- state ------------------------------------------------------------------------------

/// The component's view state: the parsed document and every person-controlled toggle.
#[derive(Debug, Clone, PartialEq)]
pub struct DiffState {
    pub doc: DiffDoc,
    pub mode: DiffMode,
    pub ignore_whitespace: bool,
    pub selected_file: Option<usize>,
    /// Extra context lines revealed per fold, keyed by `(file, hunk, first hidden line)`.
    pub revealed: BTreeMap<(usize, usize, usize), usize>,
    rev: u64,
}

impl DiffState {
    pub fn new(doc: DiffDoc) -> Self {
        Self {
            doc,
            mode: DiffMode::Unified,
            ignore_whitespace: false,
            selected_file: None,
            revealed: BTreeMap::new(),
            rev: 0,
        }
    }

    fn bump(&mut self) {
        self.rev = self.rev.wrapping_add(1);
    }

    pub fn set_doc(&mut self, doc: DiffDoc) {
        self.doc = doc;
        self.selected_file = None;
        self.revealed.clear();
        self.bump();
    }

    pub fn mode(&self) -> DiffMode {
        self.mode
    }

    pub fn set_mode(&mut self, mode: DiffMode) {
        if self.mode != mode {
            self.mode = mode;
            self.bump();
        }
    }

    pub fn toggle_mode(&mut self) {
        self.set_mode(match self.mode {
            DiffMode::Unified => DiffMode::SideBySide,
            DiffMode::SideBySide => DiffMode::Unified,
        });
    }

    pub fn whitespace_ignored(&self) -> bool {
        self.ignore_whitespace
    }

    pub fn set_ignore_whitespace(&mut self, ignore: bool) {
        if self.ignore_whitespace != ignore {
            self.ignore_whitespace = ignore;
            self.bump();
        }
    }

    pub fn toggle_whitespace(&mut self) {
        self.set_ignore_whitespace(!self.ignore_whitespace);
    }

    pub fn selected_file(&self) -> Option<usize> {
        self.selected_file.filter(|index| *index < self.doc.files.len())
    }

    pub fn select_file(&mut self, index: Option<usize>) {
        let next = index.filter(|index| *index < self.doc.files.len());
        if self.selected_file != next {
            self.selected_file = next;
            self.bump();
        }
    }

    /// Select a file from the list, or return to all files when it is already selected.
    pub fn toggle_file(&mut self, index: usize) {
        if self.selected_file() == Some(index) {
            self.select_file(None);
        } else {
            self.select_file(Some(index));
        }
    }

    /// Reveal one more step of folded context. The fold's state is identified by the file, the
    /// hunk and the first hidden line, never by a row index.
    pub fn expand_gap(&mut self, file: usize, hunk: usize, start: usize) {
        let entry = self.revealed.entry((file, hunk, start)).or_insert(0);
        *entry = entry.saturating_add(CONTEXT_STEP);
        self.bump();
    }

    /// Reveal a bounded number of lines from a fold (used by fixture scenes and tests).
    pub fn reveal_gap(&mut self, file: usize, hunk: usize, start: usize, lines: usize) {
        let entry = self.revealed.entry((file, hunk, start)).or_insert(0);
        *entry = entry.saturating_add(lines);
        self.bump();
    }

    pub fn stats(&self) -> DiffStats {
        self.doc.stats(self.ignore_whitespace)
    }

    pub fn visible_files(&self) -> Vec<usize> {
        match self.selected_file() {
            Some(index) => vec![index],
            None => (0..self.doc.files.len()).collect(),
        }
    }

    /// The flattened rows the view draws. Built once per view and lazily mounted by Rune's
    /// virtual list; row keys are stable assertions of what sits at each position.
    fn build_rows(&self) -> Vec<ViewRow> {
        let mut rows = Vec::new();
        for file_index in self.visible_files() {
            let Some(file) = self.doc.files.get(file_index) else {
                continue;
            };
            let header_key = format!("df-{file_index}-header");
            rows.push(ViewRow {
                key: header_key.clone(),
                kind: RowKind::FileHeader { file: file_index },
            });
            for (note_index, note) in file.notes().into_iter().enumerate() {
                rows.push(ViewRow {
                    key: format!("df-{file_index}-note-{note_index}"),
                    kind: RowKind::FileNote {
                        file: file_index,
                        text: note,
                    },
                });
            }
            if file.binary {
                continue;
            }
            let mut previous_end: Option<(u32, u32)> = None;
            for (hunk_index, hunk) in file.hunks.iter().enumerate() {
                let (old_gap, new_gap) = match previous_end {
                    Some((old_end, new_end)) => (
                        hunk.old_start.saturating_sub(old_end) as usize,
                        hunk.new_start.saturating_sub(new_end) as usize,
                    ),
                    None => (
                        hunk.old_start.saturating_sub(1) as usize,
                        hunk.new_start.saturating_sub(1) as usize,
                    ),
                };
                if old_gap > 0 || new_gap > 0 {
                    rows.push(ViewRow {
                        key: format!("df-{file_index}-gap-{hunk_index}"),
                        kind: RowKind::OutsideGap {
                            file: file_index,
                            hunk: hunk_index,
                            old: old_gap,
                            new: new_gap,
                        },
                    });
                }
                rows.push(ViewRow {
                    key: format!("df-{file_index}-h{hunk_index}-hunk"),
                    kind: RowKind::HunkHeader {
                        file: file_index,
                        hunk: hunk_index,
                    },
                });
                let hidden = if self.ignore_whitespace {
                    hunk.whitespace_hidden()
                } else {
                    vec![false; hunk.lines.len()]
                };
                let mut at = 0;
                while at < hunk.lines.len() {
                    if hunk.lines[at].kind == LineKind::Context {
                        let start = at;
                        while at < hunk.lines.len() && hunk.lines[at].kind == LineKind::Context {
                            at += 1;
                        }
                        self.push_context_run(&mut rows, file_index, hunk_index, hunk, start, at);
                        continue;
                    }
                    let start = at;
                    while at < hunk.lines.len() && hunk.lines[at].kind != LineKind::Context {
                        at += 1;
                    }
                    let mut visible_order = Vec::new();
                    let mut removed = Vec::new();
                    let mut added = Vec::new();
                    let mut hidden_pairs = 0usize;
                    let mut first_hidden = None;
                    for (line_index, &is_hidden) in hidden
                        .iter()
                        .enumerate()
                        .take(at)
                        .skip(start)
                    {
                        let line = &hunk.lines[line_index];
                        if is_hidden {
                            if first_hidden.is_none() {
                                first_hidden = Some(line_index);
                            }
                            if line.kind == LineKind::Removed {
                                hidden_pairs += 1;
                            }
                            continue;
                        }
                        visible_order.push(line_index);
                        match line.kind {
                            LineKind::Removed => removed.push(line_index),
                            LineKind::Added => added.push(line_index),
                            LineKind::Context => {}
                        }
                    }
                    if hidden_pairs > 0 {
                        let first = first_hidden.unwrap_or(start);
                        rows.push(ViewRow {
                            key: format!("df-{file_index}-h{hunk_index}-ws-{first}"),
                            kind: RowKind::WhitespaceHidden {
                                file: file_index,
                                hunk: hunk_index,
                                pairs: hidden_pairs,
                            },
                        });
                    }
                    match self.mode {
                        DiffMode::Unified => {
                            for line_index in visible_order {
                                let line = &hunk.lines[line_index];
                                let line_key = format!(
                                    "df-{file_index}-h{hunk_index}-u{line_index}"
                                );
                                rows.push(ViewRow {
                                    key: line_key.clone(),
                                    kind: RowKind::Line {
                                        file: file_index,
                                        hunk: hunk_index,
                                        line: line_index,
                                    },
                                });
                                if line.no_newline {
                                    rows.push(ViewRow {
                                        key: format!("{line_key}-nl"),
                                        kind: RowKind::NoNewline {
                                            file: file_index,
                                            hunk: hunk_index,
                                        },
                                    });
                                }
                            }
                        }
                        DiffMode::SideBySide => {
                            let count = removed.len().max(added.len());
                            for pair in 0..count {
                                let left = removed.get(pair).copied();
                                let right = added.get(pair).copied();
                                let key = match left {
                                    Some(line_index) => {
                                        format!("df-{file_index}-h{hunk_index}-s{line_index}")
                                    }
                                    None => format!(
                                        "df-{file_index}-h{hunk_index}-sr{}",
                                        right.unwrap_or(pair)
                                    ),
                                };
                                rows.push(ViewRow {
                                    key: key.clone(),
                                    kind: RowKind::Split {
                                        file: file_index,
                                        hunk: hunk_index,
                                        left,
                                        right,
                                    },
                                });
                                let no_newline = left
                                    .is_some_and(|line| hunk.lines[line].no_newline)
                                    || right
                                        .is_some_and(|line| hunk.lines[line].no_newline);
                                if no_newline {
                                    rows.push(ViewRow {
                                        key: format!("{key}-nl"),
                                        kind: RowKind::NoNewline {
                                            file: file_index,
                                            hunk: hunk_index,
                                        },
                                    });
                                }
                            }
                        }
                    }
                }
                previous_end = Some((
                    hunk.old_start.saturating_add(hunk.old_count),
                    hunk.new_start.saturating_add(hunk.new_count),
                ));
            }
        }
        rows
    }

    fn push_context_run(
        &self,
        rows: &mut Vec<ViewRow>,
        file_index: usize,
        hunk_index: usize,
        hunk: &Hunk,
        start: usize,
        end: usize,
    ) {
        let run = end - start;
        let leading = start == 0;
        let trailing = end == hunk.lines.len();
        let mut visible_prefix_end = end;
        let mut visible_suffix_start = end;
        let mut fold: Option<(usize, usize, bool)> = None;

        if leading && run > CONTEXT_VISIBLE {
            let hidden_start = start;
            let hidden_len = run - CONTEXT_VISIBLE;
            visible_prefix_end = hidden_start;
            visible_suffix_start = hidden_start + hidden_len;
            fold = Some((hidden_start, hidden_len, true));
        } else if trailing && run > CONTEXT_VISIBLE {
            let hidden_start = start + CONTEXT_VISIBLE;
            let hidden_len = run - CONTEXT_VISIBLE;
            visible_prefix_end = hidden_start;
            fold = Some((hidden_start, hidden_len, false));
        } else if !leading && !trailing && run > CONTEXT_VISIBLE * 2 {
            let hidden_start = start + CONTEXT_VISIBLE;
            let hidden_len = run - CONTEXT_VISIBLE * 2;
            visible_prefix_end = hidden_start;
            visible_suffix_start = hidden_start + hidden_len;
            fold = Some((hidden_start, hidden_len, false));
        }

        if let Some((hidden_start, hidden_len, from_end)) = fold {
            let revealed = self
                .revealed
                .get(&(file_index, hunk_index, hidden_start))
                .copied()
                .unwrap_or(0)
                .min(hidden_len);
            let remaining = hidden_len - revealed;
            if from_end {
                if remaining > 0 {
                    rows.push(ViewRow {
                        key: format!("df-{file_index}-h{hunk_index}-fold-{hidden_start}"),
                        kind: RowKind::Fold {
                            file: file_index,
                            hunk: hunk_index,
                            start: hidden_start,
                            hidden: hidden_len,
                            revealed,
                            from_end,
                        },
                    });
                }
                let first_revealed = hidden_start + remaining;
                for line_index in first_revealed..hidden_start + hidden_len {
                    self.push_context_line(rows, file_index, hunk_index, hunk, line_index);
                }
                for line_index in visible_suffix_start..end {
                    self.push_context_line(rows, file_index, hunk_index, hunk, line_index);
                }
            } else {
                for line_index in start..visible_prefix_end {
                    self.push_context_line(rows, file_index, hunk_index, hunk, line_index);
                }
                for line_index in hidden_start..hidden_start + revealed {
                    self.push_context_line(rows, file_index, hunk_index, hunk, line_index);
                }
                if remaining > 0 {
                    rows.push(ViewRow {
                        key: format!("df-{file_index}-h{hunk_index}-fold-{hidden_start}"),
                        kind: RowKind::Fold {
                            file: file_index,
                            hunk: hunk_index,
                            start: hidden_start,
                            hidden: hidden_len,
                            revealed,
                            from_end,
                        },
                    });
                }
                if !trailing {
                    for line_index in visible_suffix_start..end {
                        self.push_context_line(rows, file_index, hunk_index, hunk, line_index);
                    }
                }
            }
        } else {
            for line_index in start..end {
                self.push_context_line(rows, file_index, hunk_index, hunk, line_index);
            }
        }
    }

    fn push_context_line(
        &self,
        rows: &mut Vec<ViewRow>,
        file_index: usize,
        hunk_index: usize,
        hunk: &Hunk,
        line_index: usize,
    ) {
        let line = &hunk.lines[line_index];
        let key = match self.mode {
            DiffMode::Unified => format!("df-{file_index}-h{hunk_index}-u{line_index}"),
            DiffMode::SideBySide => format!("df-{file_index}-h{hunk_index}-s{line_index}"),
        };
        let kind = match self.mode {
            DiffMode::Unified => RowKind::Line {
                file: file_index,
                hunk: hunk_index,
                line: line_index,
            },
            DiffMode::SideBySide => RowKind::Split {
                file: file_index,
                hunk: hunk_index,
                left: Some(line_index),
                right: Some(line_index),
            },
        };
        rows.push(ViewRow {
            key: key.clone(),
            kind,
        });
        if line.no_newline {
            rows.push(ViewRow {
                key: format!("{key}-nl"),
                kind: RowKind::NoNewline {
                    file: file_index,
                    hunk: hunk_index,
                },
            });
        }
    }
}

impl Default for DiffState {
    fn default() -> Self {
        Self::new(DiffDoc::default())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum RowKind {
    FileHeader {
        file: usize,
    },
    FileNote {
        file: usize,
        text: String,
    },
    HunkHeader {
        file: usize,
        hunk: usize,
    },
    OutsideGap {
        file: usize,
        hunk: usize,
        old: usize,
        new: usize,
    },
    Fold {
        file: usize,
        hunk: usize,
        start: usize,
        hidden: usize,
        revealed: usize,
        from_end: bool,
    },
    WhitespaceHidden {
        file: usize,
        hunk: usize,
        pairs: usize,
    },
    Line {
        file: usize,
        hunk: usize,
        line: usize,
    },
    Split {
        file: usize,
        hunk: usize,
        left: Option<usize>,
        right: Option<usize>,
    },
    NoNewline {
        file: usize,
        hunk: usize,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ViewRow {
    key: String,
    kind: RowKind,
}

// ---- host hook --------------------------------------------------------------------------

/// The host state the viewer acts on. The window's fixture `State` and a standalone
/// `DiffState` both implement it; later slices can add dispatch and PR hosts without touching
/// the component.
pub trait DiffHost: 'static {
    fn diff(&self) -> &DiffState;
    fn diff_mut(&mut self) -> &mut DiffState;
}

impl DiffHost for DiffState {
    fn diff(&self) -> &DiffState {
        self
    }

    fn diff_mut(&mut self) -> &mut DiffState {
        self
    }
}

impl DiffHost for crate::state::State {
    fn diff(&self) -> &DiffState {
        if let Some(diff) = self
            .dispatch_diff
            .as_ref()
            .and_then(|pane| pane.diff.as_ref())
        {
            return diff;
        }
        self.diff_fixture.as_ref().expect("the diff fixture route is active")
    }

    fn diff_mut(&mut self) -> &mut DiffState {
        if let Some(diff) = self
            .dispatch_diff
            .as_mut()
            .and_then(|pane| pane.diff.as_mut())
        {
            return diff;
        }
        self.diff_fixture.as_mut().expect("the diff fixture route is active")
    }
}

// ---- view -------------------------------------------------------------------------------

/// The component inside the window or a test runtime.
pub fn view<S: DiffHost>(s: &S, _: &mut Cx<S>) -> El {
    view_for(s)
}

/// Build the component's element tree for any host.
pub fn view_for<S: DiffHost>(s: &S) -> El {
    build(s)
}

fn activate<S: DiffHost>(element: El, action: impl Fn(&mut DiffState) + Clone + 'static) -> El {
    let press = action.clone();
    element
        .focusable(true)
        .tab_always(true)
        .focus_ring(1.0, 2.0, theme::accent())
        .on_press(move |s: &mut S| press(s.diff_mut()))
        .on_key(move |s: &mut S, event: &rune::KeyEvent, _: &mut rune::Tx| {
            if matches!(event.key, rune::Key::Enter)
                || matches!(&event.key, rune::Key::Text(value) if value == " ")
            {
                action(s.diff_mut());
                true
            } else {
                false
            }
        })
}

fn build<S: DiffHost>(s: &S) -> El {
    let diff = s.diff();
    let stats = diff.stats();
    let mut root = col()
        .key("diff-viewer")
        .w_full()
        .grow(1.0)
        .shrink()
        .min_h(0.0)
        .min_w(0.0)
        .fill(theme::ground());

    root = root.child(stats_row::<S>(diff, stats));
    if diff.doc.truncated {
        root = root.child(
            row()
                .key("diff-large-note")
                .w_full()
                .shrink()
                .px(16.0)
                .py(7.0)
                .fill(theme::panel())
                .border_sides([0.0, 0.0, 1.0, 0.0], theme::line())
                .child(
                    text("Large diff — truncated at 512 KiB; later changes are not shown.")
                        .key("diff-large-note-text")
                        .font(theme::SMALL)
                        .color(theme::muted())
                        .w_full()
                        .wrap(),
                ),
        );
    }

    if diff.doc.is_empty() {
        let note = if diff.doc.unrecognized {
            "The response did not contain a unified diff."
        } else {
            "Nothing differs from the base."
        };
        return root.child(
            col()
                .key("diff-empty-state")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .px(24.0)
                .pt(28.0)
                .gap(6.0)
                .child(
                    text("No changes to show.")
                        .key("diff-empty")
                        .font(theme::HEADING)
                        .color(theme::text()),
                )
                .child(
                    text(note)
                        .key("diff-empty-note")
                        .font(theme::BODY)
                        .color(theme::muted())
                        .w_full()
                        .wrap(),
                ),
        );
    }

    let body = row()
        .key("diff-body")
        .w_full()
        .grow(1.0)
        .shrink()
        .min_h(0.0)
        .min_w(0.0)
        .child(file_list::<S>(diff, stats))
        .child(diff_pane::<S>(diff));
    root.child(body)
}

fn stats_row<S: DiffHost>(diff: &DiffState, stats: DiffStats) -> El {
    let files_word = if stats.files == 1 { "file" } else { "files" };
    let summary = row()
        .key("diff-stats")
        .shrink()
        .gap(10.0)
        .center_y()
        .child(
            text(format!("{} {files_word} changed", stats.files))
                .key("diff-stat-files")
                .font(theme::SMALL)
                .color(theme::muted()),
        )
        .child(
            text(format!("+{}", stats.additions))
                .key("diff-stat-adds")
                .font(theme::CODE)
                .color(theme::success()),
        )
        .child(
            text(format!("-{}", stats.deletions))
                .key("diff-stat-dels")
                .font(theme::CODE)
                .color(theme::danger()),
        );

    let modes = row()
        .key("diff-mode-toggle")
        .shrink()
        .gap(2.0)
        .center_y()
        .role("tablist")
        .label("Diff view")
        .child(mode_tab::<S>(diff.mode, DiffMode::Unified, "Unified view"))
        .child(mode_tab::<S>(
            diff.mode,
            DiffMode::SideBySide,
            "Side-by-side view",
        ));

    let whitespace = activate::<S>(
        row()
            .key("diff-whitespace")
            .shrink()
            .px(10.0)
            .py(4.0)
            .center_y()
            .radius(theme::RADIUS_CONTROL)
            .fill(if diff.ignore_whitespace {
                theme::selected()
            } else {
                theme::clear()
            })
            .border_sides(
                [0.0, 0.0, 2.0, 0.0],
                if diff.ignore_whitespace {
                    theme::accent()
                } else {
                    theme::clear()
                },
            )
            .hover_fill(theme::hover())
            .role("button")
            .label("Ignore whitespace-only changes")
            .help("Ignore whitespace-only changes")
            .checked(diff.ignore_whitespace)
            .child(
                text("Ignore whitespace")
                    .key("diff-whitespace-label")
                    .font(theme::LABEL)
                    .color(if diff.ignore_whitespace {
                        theme::text()
                    } else {
                        theme::muted()
                    }),
            ),
        |d: &mut DiffState| d.toggle_whitespace(),
    );

    row()
        .key("diff-stats-row")
        .w_full()
        .h(44.0)
        .shrink()
        .px(16.0)
        .gap(12.0)
        .justify_between()
        .center_y()
        .fill(theme::ground())
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::line())
        .child(summary)
        .child(
            row()
                .key("diff-controls")
                .shrink()
                .gap(10.0)
                .center_y()
                .child(modes)
                .child(whitespace),
        )
}

fn mode_tab<S: DiffHost>(current: DiffMode, mode: DiffMode, label: &'static str) -> El {
    let selected = current == mode;
    let key = match mode {
        DiffMode::Unified => "diff-mode-unified",
        DiffMode::SideBySide => "diff-mode-side-by-side",
    };
    activate::<S>(
        row()
            .key(key)
            .shrink()
            .px(10.0)
            .py(4.0)
            .center_y()
            .radius(theme::RADIUS_CONTROL)
            .fill(if selected {
                theme::selected()
            } else {
                theme::clear()
            })
            .border_sides(
                [0.0, 0.0, 2.0, 0.0],
                if selected {
                    theme::accent()
                } else {
                    theme::clear()
                },
            )
            .hover_fill(theme::hover())
            .role("tab")
            .label(label)
            .checked(selected)
            .child(
                text(mode.label())
                    .key(format!("{key}-label"))
                    .font(theme::LABEL)
                    .color(if selected {
                        theme::text()
                    } else {
                        theme::muted()
                    }),
            ),
        move |d: &mut DiffState| d.set_mode(mode),
    )
}

fn file_list<S: DiffHost>(diff: &DiffState, stats: DiffStats) -> El {
    let mut list = col()
        .key("diff-file-list-rows")
        .w_full()
        .py(8.0)
        .gap(2.0)
        .child(
            row()
                .key("diff-files-caption")
                .w_full()
                .shrink()
                .px(14.0)
                .pt(2.0)
                .pb(4.0)
                .child(
                    text("FILES")
                        .key("diff-files-caption-label")
                        .font(theme::CAPTION)
                        .color(theme::muted()),
                ),
        );
    let selected = diff.selected_file().is_none();
    list = list.child(file_row::<S>(
        None,
        "All changes".to_string(),
        None,
        stats.additions,
        stats.deletions,
        false,
        selected,
        format!(
            "All changes, {} files, +{} -{}",
            stats.files, stats.additions, stats.deletions
        ),
    ));
    for file_index in 0..diff.doc.files.len() {
        let file = &diff.doc.files[file_index];
        let (adds, dels) = diff.doc.file_stats(file_index, diff.ignore_whitespace);
        let label = if file.binary {
            format!("{} {} binary", file.path(), file.status.letter())
        } else {
            format!(
                "{} {} +{} -{}",
                file.path(),
                file.status.letter(),
                adds,
                dels
            )
        };
        list = list.child(file_row::<S>(
            Some(file_index),
            file.display_path(),
            Some(file.status),
            adds,
            dels,
            file.binary,
            diff.selected_file() == Some(file_index),
            label,
        ));
    }
    col()
        .key("diff-file-list")
        .w(FILE_LIST_W)
        .shrink_by(0.0)
        .h_full()
        .min_h(0.0)
        .border_sides([0.0, 1.0, 0.0, 0.0], theme::line())
        .scroll(ScrollSpec { stick_bottom: false })
        .child(list)
}

#[allow(clippy::too_many_arguments)]
fn file_row<S: DiffHost>(
    index: Option<usize>,
    path: String,
    status: Option<FileStatus>,
    adds: usize,
    dels: usize,
    binary: bool,
    selected: bool,
    label: String,
) -> El {
    let key = match index {
        Some(index) => format!("diff-file-row-{index}"),
        None => "diff-file-all".to_string(),
    };
    let help_path = path.clone();
    let mut content = row()
        .grow(1.0)
        .min_w(0.0)
        .shrink()
        .gap(6.0)
        .center_y()
        .child(
            text(path)
                .key(format!("{key}-path"))
                .font(theme::SMALL)
                .color(theme::text())
                .grow(1.0)
                .min_w(0.0)
                .truncate()
                .help_when_truncated(help_path),
        );
    if binary {
        content = content.child(
            text("binary")
                .key(format!("{key}-binary"))
                .font(theme::SMALL)
                .color(theme::muted())
                .shrink_by(0.0),
        );
    } else {
        content = content.child(
            text(format!("+{adds}"))
                .key(format!("{key}-adds"))
                .font(theme::SMALL)
                .color(theme::success())
                .w(32.0)
                .shrink_by(0.0)
                .align(Align::End),
        );
        content = content.child(
            text(format!("-{dels}"))
                .key(format!("{key}-dels"))
                .font(theme::SMALL)
                .color(theme::danger())
                .w(30.0)
                .shrink_by(0.0)
                .align(Align::End),
        );
    }
    let mut row = row()
        .key(key.clone())
        .w_full()
        .px(10.0)
        .py(5.0)
        .gap(6.0)
        .center_y()
        .radius(theme::RADIUS_SM)
        .fill(if selected {
            theme::selected()
        } else {
            theme::clear()
        })
        .hover_fill(theme::hover())
        .border_sides(
            [0.0, 0.0, 0.0, 2.0],
            if selected {
                theme::accent()
            } else {
                theme::clear()
            },
        )
        .role("button")
        .label(label);
    if let Some(status) = status {
        row = row.child(
            text(status.letter())
                .key(format!("{key}-status"))
                .font(theme::SMALL)
                .color(file_status_color(status))
                .shrink_by(0.0),
        );
    }
    row.child(content)
        .on_press(move |s: &mut S| {
            let state = s.diff_mut();
            match index {
                Some(index) => state.toggle_file(index),
                None => state.select_file(None),
            }
        })
        .on_key(move |s: &mut S, event: &rune::KeyEvent, _: &mut rune::Tx| {
            if matches!(event.key, rune::Key::Enter)
                || matches!(&event.key, rune::Key::Text(value) if value == " ")
            {
                let state = s.diff_mut();
                match index {
                    Some(index) => state.toggle_file(index),
                    None => state.select_file(None),
                }
                true
            } else {
                false
            }
        })
        .focusable(true)
        .tab_always(true)
        .focus_ring(1.0, 2.0, theme::accent())
}

fn diff_pane<S: DiffHost>(diff: &DiffState) -> El {
    let rows = Rc::new(diff.build_rows());
    let keys: Rc<Vec<String>> = Rc::new(rows.iter().map(|row| row.key.clone()).collect());
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    diff.rev.hash(&mut hasher);
    keys.len().hash(&mut hasher);
    for key in keys.iter() {
        key.hash(&mut hasher);
    }
    let version = hasher.finish();
    let key_source = Rc::clone(&keys);
    let build_source = Rc::clone(&rows);
    let rows_el = col()
        .key("diff-rows")
        .w_full()
        .growth(GrowthSpec::default())
        .virtual_rows(
            keys.len(),
            ROW_ESTIMATE,
            move |_: &S, index| Cow::Owned(key_source.get(index).cloned().unwrap_or_default()),
            move |s: &S, index| {
                build_source
                    .get(index)
                    .map(|row| render_row(s, row))
                    .unwrap_or_else(col)
            },
        )
        .virtual_rows_version(version)
        .virtual_overscan(OVERSCAN, OVERSCAN_EDGE);
    col()
        .key("diff-pane")
        .grow(1.0)
        .shrink()
        .min_h(0.0)
        .min_w(0.0)
        .child(
            col()
                .key("diff-scroll")
                .w_full()
                .grow(1.0)
                .shrink()
                .min_h(0.0)
                .min_w(0.0)
                .scroll(ScrollSpec { stick_bottom: false })
                .child(rows_el),
        )
}

fn render_row<S: DiffHost>(s: &S, spec: &ViewRow) -> El {
    let diff = s.diff();
    let key = spec.key.as_str();
    match &spec.kind {
        RowKind::FileHeader { file } => match diff.doc.files.get(*file) {
            Some(file_data) => file_header(diff, *file, file_data, key),
            None => col().key(key),
        },
        RowKind::FileNote { text: note, .. } => row_note(key, note),
        RowKind::HunkHeader { file, hunk } => match diff
            .doc
            .files
            .get(*file)
            .and_then(|file| file.hunks.get(*hunk))
        {
            Some(hunk) => row()
                .key(key)
                .w_full()
                .px(16.0)
                .py(5.0)
                .fill(theme::raised())
                .border_sides([0.0, 0.0, 1.0, 0.0], theme::line())
                .child(
                    text(hunk.header())
                        .key(format!("{key}-text"))
                        .font(theme::CODE)
                        .color(theme::muted())
                        .w_full()
                        .wrap(),
                ),
            None => col().key(key),
        },
        RowKind::OutsideGap { old, new, .. } => {
            let words = if old == new {
                format!(
                    "⋯  {old} unmodified line{} not in this diff",
                    if *old == 1 { "" } else { "s" }
                )
            } else {
                format!("⋯  {old} old / {new} new unmodified lines not in this diff")
            };
            row()
                .key(key)
                .w_full()
                .px(16.0)
                .py(5.0)
                .fill(theme::panel())
                .child(
                    text(words)
                        .key(format!("{key}-text"))
                        .font(theme::SMALL)
                        .color(theme::muted())
                        .w_full()
                        .wrap(),
                )
        }
        RowKind::WhitespaceHidden { pairs, .. } => {
            let words = if *pairs == 1 {
                "Whitespace-only change ignored".to_string()
            } else {
                format!("{pairs} whitespace-only changes ignored")
            };
            row()
                .key(key)
                .w_full()
                .px(16.0)
                .py(5.0)
                .fill(theme::panel())
                .child(
                    text(words)
                        .key(format!("{key}-text"))
                        .font(theme::SMALL)
                        .color(theme::muted())
                        .w_full()
                        .wrap(),
                )
        }
        RowKind::Fold {
            file,
            hunk,
            start,
            hidden,
            revealed,
            ..
        } => {
            let remaining = hidden.saturating_sub(*revealed);
            if remaining == 0 {
                return col().key(key);
            }
            let step = remaining.min(CONTEXT_STEP);
            let words = if remaining > step {
                format!("Show {step} of {remaining} unmodified lines")
            } else {
                format!(
                    "Show {remaining} more unmodified line{}",
                    if remaining == 1 { "" } else { "s" }
                )
            };
            let (file, hunk, start) = (*file, *hunk, *start);
            activate::<S>(
                row()
                    .key(key)
                    .w_full()
                    .px(16.0)
                    .py(5.0)
                    .gap(6.0)
                    .center_y()
                    .fill(theme::panel())
                    .hover_fill(theme::hover())
                    .border_sides([0.0, 0.0, 1.0, 0.0], theme::line())
                    .role("button")
                    .label(words.clone())
                    .child(
                        text(format!("⋯  {words}"))
                            .key(format!("{key}-label"))
                            .font(theme::SMALL)
                            .color(theme::muted())
                            .w_full()
                            .wrap(),
                    ),
                move |d: &mut DiffState| d.expand_gap(file, hunk, start),
            )
        }
        RowKind::Line { file, hunk, line } => match diff.doc.files.get(*file).and_then(|file| {
            file.hunks
                .get(*hunk)
                .and_then(|hunk| hunk.lines.get(*line).map(|line| (file, hunk, line)))
        }) {
            Some((file_data, hunk_data, line_data)) => {
                unified_line_row(key, file_data, hunk_data, *line, line_data)
            }
            None => col().key(key),
        },
        RowKind::Split {
            file,
            hunk,
            left,
            right,
        } => match diff.doc.files.get(*file).and_then(|file| {
            file.hunks
                .get(*hunk)
                .map(|hunk| (file, hunk))
        }) {
            Some((file_data, hunk_data)) => {
                split_row(key, file_data, hunk_data, *left, *right)
            }
            None => col().key(key),
        },
        RowKind::NoNewline { .. } => row()
            .key(key)
            .w_full()
            .px(16.0)
            .py(3.0)
            .child(
                text("\\ No newline at end of file")
                    .key(format!("{key}-text"))
                    .font(theme::CODE)
                    .color(theme::muted())
                    .w_full()
                    .wrap(),
            ),
    }
}

fn row_note(key: &str, note: &str) -> El {
    row()
        .key(key)
        .w_full()
        .px(16.0)
        .py(8.0)
        .child(
            text(note.to_string())
                .key(format!("{key}-text"))
                .font(theme::BODY)
                .color(theme::muted())
                .w_full()
                .wrap(),
        )
}

fn num_width(file: &DiffFile) -> f32 {
    let max = file
        .hunks
        .iter()
        .map(Hunk::max_line)
        .max()
        .unwrap_or(1)
        .max(1);
    let digits = max.to_string().len().max(2) as f32;
    NUM_PAD + digits * NUM_CHAR_W
}

fn file_status_color(status: FileStatus) -> rune::Color {
    match status {
        FileStatus::Added => theme::success(),
        FileStatus::Deleted => theme::danger(),
        _ => theme::muted(),
    }
}

fn file_header(diff: &DiffState, file_index: usize, file: &DiffFile, key: &str) -> El {
    let (adds, dels) = diff.doc.file_stats(file_index, diff.ignore_whitespace);
    let mut header = row()
        .key(key)
        .w_full()
        .mt(8.0)
        .px(16.0)
        .py(8.0)
        .gap(8.0)
        .center_y()
        .fill(theme::raised())
        .border_sides([1.0, 0.0, 1.0, 0.0], theme::line())
        .child(
            row()
                .key(format!("{key}-status-pill"))
                .shrink()
                .min_w(20.0)
                .justify_center()
                .px(5.0)
                .py(1.0)
                .radius(theme::RADIUS_SM)
                .fill(theme::panel())
                .border(1.0, theme::line())
                .child(
                    text(file.status.letter())
                        .key(format!("{key}-status"))
                        .font(theme::CODE)
                        .color(file_status_color(file.status))
                        .shrink_by(0.0),
                ),
        )
        .child(
            text(file.display_path())
                .key(format!("{key}-path"))
                .font(theme::LABEL)
                .color(theme::text())
                .grow(1.0)
                .min_w(0.0)
                .wrap(),
        );
    if file.binary {
        header = header.child(
            text("Binary")
                .key(format!("{key}-binary"))
                .font(theme::SMALL)
                .color(theme::muted())
                .shrink_by(0.0),
        );
    } else {
        header = header
            .child(
                text(format!("+{adds}"))
                    .key(format!("{key}-adds"))
                    .font(theme::CODE)
                    .color(theme::success())
                    .shrink_by(0.0),
            )
            .child(
                text(format!("-{dels}"))
                    .key(format!("{key}-dels"))
                    .font(theme::CODE)
                    .color(theme::danger())
                    .shrink_by(0.0),
            );
    }
    header
}

fn line_fill(kind: LineKind) -> rune::Color {
    match kind {
        LineKind::Added => theme::diff_added(),
        LineKind::Removed => theme::diff_removed(),
        LineKind::Context => theme::clear(),
    }
}

fn line_bar(kind: LineKind) -> rune::Color {
    match kind {
        LineKind::Added => theme::diff_added_edge(),
        LineKind::Removed => theme::diff_removed_edge(),
        LineKind::Context => theme::clear(),
    }
}

fn code_color(kind: LineKind) -> rune::Color {
    match kind {
        LineKind::Context => theme::muted(),
        LineKind::Added | LineKind::Removed => theme::text(),
    }
}

fn sign(kind: LineKind) -> &'static str {
    match kind {
        LineKind::Added => "+",
        LineKind::Removed => "-",
        LineKind::Context => " ",
    }
}

fn sign_color(kind: LineKind) -> rune::Color {
    match kind {
        LineKind::Added => theme::diff_added_edge(),
        LineKind::Removed => theme::diff_removed_edge(),
        LineKind::Context => theme::muted(),
    }
}

fn is_keyword(word: &str) -> bool {
    matches!(
        word,
        "as" | "async" | "await" | "break" | "const" | "continue" | "crate" | "else" | "enum"
            | "false" | "fn" | "for" | "if" | "impl" | "in" | "let" | "loop" | "match" | "mod"
            | "move" | "mut" | "pub" | "ref" | "return" | "self" | "static" | "struct" | "super"
            | "trait" | "true" | "type" | "use" | "where" | "while" | "None" | "Some" | "Ok"
            | "Err"
    )
}

/// Syntax colour spans from the measured diff sample: comments muted, strings teal, keywords
/// pink, types/numbers violet. The base line colour supplies everything else.
fn syntax_spans(line: &str) -> Vec<Span> {
    let mut spans = Vec::new();
    let mut at = 0;
    let bytes = line.as_bytes();
    while at < bytes.len() {
        if bytes[at] == b'/' && bytes.get(at + 1) == Some(&b'/') {
            spans.push(Span::new(at, line.len()).color(theme::syntax_muted()));
            break;
        }
        if bytes[at] == b'"' {
            let start = at;
            at += 1;
            while at < bytes.len() {
                if bytes[at] == b'\\' {
                    at += 1;
                    if at < bytes.len() {
                        at += line[at..].chars().next().expect("cursor on char").len_utf8();
                    }
                    continue;
                }
                if bytes[at] == b'"' {
                    at += 1;
                    break;
                }
                at += 1;
            }
            spans.push(Span::new(start, at.min(line.len())).color(theme::syntax_teal()));
            continue;
        }
        let ch = line[at..].chars().next().expect("cursor on char");
        if ch.is_ascii_alphabetic() || ch == b'_' as char {
            let start = at;
            at += ch.len_utf8();
            while at < bytes.len() {
                let next = line[at..].chars().next().expect("cursor on char");
                if !(next.is_ascii_alphanumeric() || next == '_') {
                    break;
                }
                at += next.len_utf8();
            }
            let word = &line[start..at];
            let after = line[at..].trim_start().chars().next();
            if is_keyword(word) {
                spans.push(Span::new(start, at).color(theme::syntax_pink()));
            } else if word.chars().next().is_some_and(char::is_uppercase) || after == Some('(') {
                spans.push(Span::new(start, at).color(theme::syntax_violet()));
            }
            continue;
        }
        if ch.is_ascii_digit() {
            let start = at;
            at += ch.len_utf8();
            while at < bytes.len() && line[at..].chars().next().is_some_and(|c| c.is_ascii_alphanumeric() || c == '_') {
                at += line[at..].chars().next().expect("cursor on char").len_utf8();
            }
            spans.push(Span::new(start, at).color(theme::syntax_violet()));
            continue;
        }
        at += ch.len_utf8();
    }
    spans
}

fn unified_line_row(
    key: &str,
    file: &DiffFile,
    _hunk: &Hunk,
    _line_index: usize,
    line: &DiffLine,
) -> El {
    let width = num_width(file);
    let old = line.old.map(|number| number.to_string()).unwrap_or_default();
    let new = line.new.map(|number| number.to_string()).unwrap_or_default();
    row()
        .key(key)
        .w_full()
        .min_h(20.0)
        .items_start()
        .pl(8.0)
        .pr(12.0)
        .pt(1.0)
        .pb(1.0)
        .fill(line_fill(line.kind))
        .border_sides([0.0, 0.0, 0.0, 2.0], line_bar(line.kind))
        .child(
            text(old)
                .key(format!("{key}-old"))
                .font(theme::CODE)
                .color(theme::diff_number())
                .w(width)
                .shrink_by(0.0)
                .align(Align::End)
                .pr(6.0),
        )
        .child(
            text(new)
                .key(format!("{key}-new"))
                .font(theme::CODE)
                .color(theme::diff_number())
                .w(width)
                .shrink_by(0.0)
                .align(Align::End)
                .pr(6.0),
        )
        .child(
            text(sign(line.kind))
                .key(format!("{key}-sign"))
                .font(theme::CODE)
                .color(sign_color(line.kind))
                .w(SIGN_W)
                .shrink_by(0.0)
                .align(Align::Center),
        )
        .child({
            let mut code = text(line.text.clone())
                .key(format!("{key}-text"))
                .font(theme::CODE)
                .color(code_color(line.kind))
                .grow(1.0)
                .min_w(0.0)
                .wrap_anywhere();
            if line.kind != LineKind::Context {
                let spans = syntax_spans(&line.text);
                if !spans.is_empty() {
                    code = code.spans(spans);
                }
            }
            code
        })
}

fn split_cell(
    key: &str,
    side: &'static str,
    file: &DiffFile,
    line: Option<&DiffLine>,
    right_side: bool,
) -> El {
    let width = num_width(file);
    let kind = line.map(|line| line.kind).unwrap_or(LineKind::Context);
    let cell = row()
        .key(key)
        .grow(1.0)
        .min_w(0.0)
        .self_stretch()
        .min_h(20.0)
        .items_start()
        .pl(8.0)
        .pr(10.0)
        .pt(1.0)
        .pb(1.0)
        .fill(if line.is_some() {
            line_fill(kind)
        } else {
            theme::clear()
        })
        .border_sides(
            [0.0, 0.0, 0.0, 2.0],
            if line.is_some() { line_bar(kind) } else { theme::clear() },
        );
    let number = line
        .and_then(|line| if right_side { line.new } else { line.old })
        .map(|number| number.to_string())
        .unwrap_or_default();
    let words = line.map(|line| line.text.clone()).unwrap_or_default();
    cell.child(
        text(number)
            .key(format!("{key}-{side}-num"))
            .font(theme::CODE)
            .color(theme::diff_number())
            .w(width)
            .shrink_by(0.0)
            .align(Align::End)
            .pr(6.0),
    )
    .child(
        text(line.map(|line| sign(line.kind)).unwrap_or(" "))
            .key(format!("{key}-{side}-sign"))
            .font(theme::CODE)
            .color(line.map(|line| sign_color(line.kind)).unwrap_or_else(theme::muted))
            .w(SIGN_W)
            .shrink_by(0.0)
            .align(Align::Center),
    )
    .child({
        let ink = line.map(|line| code_color(line.kind)).unwrap_or_else(theme::muted);
        let mut code = text(words.clone())
            .key(format!("{key}-{side}-text"))
            .font(theme::CODE)
            .color(ink)
            .grow(1.0)
            .min_w(0.0)
            .wrap_anywhere();
        if let Some(line) = line && line.kind != LineKind::Context {
            let spans = syntax_spans(&words);
            if !spans.is_empty() {
                code = code.spans(spans);
            }
        }
        code
    })
}

fn split_row(
    key: &str,
    file: &DiffFile,
    hunk: &Hunk,
    left: Option<usize>,
    right: Option<usize>,
) -> El {
    let left_line = left.and_then(|index| hunk.lines.get(index));
    let right_line = right.and_then(|index| hunk.lines.get(index));
    row()
        .key(key)
        .w_full()
        .items_stretch()
        .child(split_cell(
            &format!("{key}-left"),
            "l",
            file,
            left_line,
            false,
        ))
        .child(
            el()
                .key(format!("{key}-divider"))
                .w(1.0)
                .shrink_by(0.0)
                .self_stretch()
                .fill(theme::line()),
        )
        .child(split_cell(
            &format!("{key}-right"),
            "r",
            file,
            right_line,
            true,
        ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PATCH: &str = r#"diff --git a/crates/monkey/src/diff.rs b/crates/monkey/src/diff.rs
index 1111111..2222222 100644
--- a/crates/monkey/src/diff.rs
+++ b/crates/monkey/src/diff.rs
@@ -10,7 +10,8 @@ impl DiffState {
 c1
 c2
 c3
-let width = 12;
+let width = 16;
+let height = 8;
 c4
 c5
 c6
diff --git a/docs/new.md b/docs/new.md
new file mode 100644
index 0000000..3333333
--- /dev/null
+++ b/docs/new.md
@@ -0,0 +1,2 @@
+first line
+second line
diff --git a/assets/logo.png b/assets/logo.png
index 4444444..5555555 100644
Binary files a/assets/logo.png and b/assets/logo.png differ
"#;

    #[test]
    fn parses_files_hunks_line_numbers_and_stats() {
        let doc = DiffDoc::parse(PATCH);
        assert_eq!(doc.files.len(), 3);
        assert!(!doc.truncated);
        assert!(!doc.unrecognized);
        let first = &doc.files[0];
        assert_eq!(first.path(), "crates/monkey/src/diff.rs");
        assert_eq!(first.status, FileStatus::Modified);
        assert_eq!(first.hunks.len(), 1);
        let hunk = &first.hunks[0];
        assert_eq!(hunk.header(), "@@ -10,7 +10,8 @@ impl DiffState {");
        assert_eq!(hunk.lines.len(), 9);
        let removed: Vec<_> = hunk.lines.iter().filter(|line| line.kind == LineKind::Removed).collect();
        assert_eq!(removed.len(), 1);
        assert_eq!(removed[0].old, Some(13));
        assert_eq!(removed[0].new, None);
        let added: Vec<_> = hunk.lines.iter().filter(|line| line.kind == LineKind::Added).collect();
        assert_eq!(added.len(), 2);
        assert_eq!(added[0].new, Some(13));
        assert_eq!(added[1].new, Some(14));
        assert_eq!(first.additions(false), 2);
        assert_eq!(first.deletions(false), 1);
        let second = &doc.files[1];
        assert_eq!(second.status, FileStatus::Added);
        assert_eq!(second.old_path, None);
        assert_eq!(second.additions(false), 2);
        assert_eq!(second.deletions(false), 0);
        let binary = &doc.files[2];
        assert!(binary.binary);
        assert_eq!(binary.notes(), vec!["Binary file — diff not shown.".to_string()]);
        let stats = doc.stats(false);
        assert_eq!(stats, DiffStats { files: 3, additions: 4, deletions: 1 });
    }

    #[test]
    fn parses_renames_modes_missing_newlines_and_truncation() {
        let patch = r#"diff --git a/old name.rs b/new name.rs
similarity index 90%
rename from old name.rs
rename to new name.rs
index 1111111..2222222 100644
--- a/old name.rs
+++ b/new name.rs
@@ -1,2 +1,2 @@
 first
-last
\ No newline at end of file
+last line
\ No newline at end of file
diff --git a/run.sh b/run.sh
old mode 100644
new mode 100755
"#;
        let doc = DiffDoc::parse(patch);
        assert_eq!(doc.files.len(), 2);
        assert_eq!(doc.files[0].status, FileStatus::Renamed);
        assert_eq!(doc.files[0].path(), "new name.rs");
        assert_eq!(doc.files[0].display_path(), "old name.rs → new name.rs");
        assert_eq!(doc.files[0].hunks[0].lines[1].old, Some(2));
        assert!(doc.files[0].hunks[0].lines[1].no_newline);
        assert!(doc.files[0].hunks[0].lines[2].no_newline);
        assert_eq!(doc.files[1].notes(), vec!["File mode changed from 100644 to 100755; no line changes.".to_string()]);

        let cut = "diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -1,3 +1,3 @@\n one\n-two\n";
        let truncated = DiffDoc::parse_read(cut, true);
        assert!(truncated.truncated);
        let natural = DiffDoc::parse(cut);
        assert!(natural.truncated, "a cut hunk is honestly marked incomplete");
    }

    #[test]
    fn mode_toggle_builds_unified_and_side_by_side_rows() {
        let mut state = DiffState::new(DiffDoc::parse(PATCH));
        let unified = state.build_rows();
        assert!(unified.iter().any(|row| matches!(&row.kind, RowKind::Line { line: 3, .. })));
        assert!(unified.iter().any(|row| matches!(&row.kind, RowKind::Line { line: 4, .. })));
        state.toggle_mode();
        assert_eq!(state.mode(), DiffMode::SideBySide);
        let split = state.build_rows();
        let pairs: Vec<_> = split
            .iter()
            .filter_map(|row| match &row.kind {
                RowKind::Split { hunk: 0, left, right, .. } if left.is_some() || right.is_some() => Some((*left, *right)),
                _ => None,
            })
            .collect();
        assert!(pairs.contains(&(Some(3), Some(4))), "removed and added lines pair on one split row: {pairs:?}");
        assert!(pairs.contains(&(None, Some(5))), "the extra added line gets its own half-empty row");
        assert!(split.iter().all(|row| !matches!(&row.kind, RowKind::Line { .. })));
        state.toggle_mode();
        assert_eq!(state.mode(), DiffMode::Unified);
    }

    #[test]
    fn whitespace_toggle_hides_only_edge_whitespace_pairs() {
        let patch = r#"diff --git a/a.txt b/a.txt
--- a/a.txt
+++ b/a.txt
@@ -1,4 +1,4 @@
 context
-    let ready = true;
-    let changed = 1;
+  let ready = true;
+    let changed = 2;
 tail
"#;
        let mut state = DiffState::new(DiffDoc::parse(patch));
        assert_eq!(state.stats(), DiffStats { files: 1, additions: 2, deletions: 2 });
        state.toggle_whitespace();
        assert!(state.whitespace_ignored());
        assert_eq!(state.stats(), DiffStats { files: 1, additions: 1, deletions: 1 });
        let rows = state.build_rows();
        assert!(rows.iter().any(|row| matches!(&row.kind, RowKind::WhitespaceHidden { pairs: 1, .. })));
        let unified_lines: Vec<_> = rows.iter().filter_map(|row| match &row.kind {
            RowKind::Line { line, .. } => Some(*line),
            _ => None,
        }).collect();
        assert!(unified_lines.contains(&2), "the real removal remains");
        assert!(unified_lines.contains(&4), "the real addition remains");
        assert!(!unified_lines.contains(&1), "the whitespace-only removal is hidden");
        assert!(!unified_lines.contains(&3), "the whitespace-only addition is hidden");
        state.toggle_whitespace();
        assert_eq!(state.stats(), DiffStats { files: 1, additions: 2, deletions: 2 });
        assert!(state.build_rows().iter().all(|row| !matches!(&row.kind, RowKind::WhitespaceHidden { .. })));
    }

    #[test]
    fn file_selection_filters_rows_and_returns_to_all() {
        let mut state = DiffState::new(DiffDoc::parse(PATCH));
        state.toggle_file(1);
        assert_eq!(state.selected_file(), Some(1));
        let rows = state.build_rows();
        assert!(rows.iter().all(|row| matches!(&row.kind, RowKind::FileHeader { file: 1 } | RowKind::HunkHeader { file: 1, .. } | RowKind::Line { file: 1, .. } | RowKind::NoNewline { file: 1, .. })));
        assert!(rows.iter().any(|row| row.key.starts_with("df-1-")));
        state.toggle_file(1);
        assert_eq!(state.selected_file(), None);
        assert!(state.build_rows().iter().any(|row| matches!(&row.kind, RowKind::FileHeader { file: 0 })));
    }

    #[test]
    fn long_context_runs_fold_and_expand_a_step_at_a_time() {
        let mut patch = String::from("diff --git a/long.rs b/long.rs\n--- a/long.rs\n+++ b/long.rs\n@@ -1,18 +1,18 @@\n");
        for number in 1..=8 {
            patch.push_str(&format!(" leading {number}\n"));
        }
        patch.push_str("-old\n+new\n");
        for number in 1..=9 {
            patch.push_str(&format!(" trailing {number}\n"));
        }
        patch.push('\n');
        let mut state = DiffState::new(DiffDoc::parse(&patch));
        let rows = state.build_rows();
        let folds: Vec<_> = rows.iter().filter_map(|row| match &row.kind {
            RowKind::Fold { start, hidden, revealed, .. } => Some((*start, *hidden, *revealed)),
            _ => None,
        }).collect();
        // Leading run keeps the last 3 of 8 (hides 5 via a leading fold); trailing run keeps the
        // first 3 of 9 (hides 6 via a trailing fold). Wait: 8 leading > 3 hides 5; 9 trailing > 3
        // hides 6.
        assert!(folds.iter().any(|(_, hidden, _)| *hidden == 5), "{folds:?}");
        assert!(folds.iter().any(|(_, hidden, _)| *hidden == 6), "{folds:?}");
        let (file, hunk, start) = rows
            .iter()
            .find_map(|row| match &row.kind {
                RowKind::Fold { file, hunk, start, hidden: 5, .. } => Some((*file, *hunk, *start)),
                _ => None,
            })
            .expect("the leading context folds");
        state.expand_gap(file, hunk, start);
        let after = state.build_rows();
        assert!(after.iter().all(|row| !matches!(&row.kind, RowKind::Fold { hidden: 5, .. })), "one step of 12 reveals all 5 hidden leading lines");
        let revealed_lines: Vec<_> = after.iter().filter_map(|row| match &row.kind {
            RowKind::Line { line, .. } => Some(*line),
            _ => None,
        }).collect();
        assert_eq!(revealed_lines, (0..13).collect::<Vec<_>>(), "lines through the change and the kept middle context are shown, trailing fold still closed");
        assert!(after.iter().any(|row| matches!(&row.kind, RowKind::Fold { hidden: 6, .. })));
    }

    #[test]
    fn empty_large_and_binary_states_are_honest() {
        let empty = DiffDoc::parse("");
        assert!(empty.is_empty());
        assert!(!empty.unrecognized);
        assert_eq!(empty.stats(false), DiffStats::default());
        assert!(DiffState::new(empty).build_rows().is_empty());

        let junk = DiffDoc::parse("this is not a diff\n");
        assert!(junk.is_empty());
        assert!(junk.unrecognized);

        let large = DiffDoc::parse_read(PATCH, true);
        assert!(large.truncated);
        let state = DiffState::new(large);
        let rows = state.build_rows();
        assert!(rows.iter().any(|row| matches!(&row.kind, RowKind::FileNote { file: 2, .. })));
        assert!(rows.iter().any(|row| matches!(&row.kind, RowKind::FileHeader { file: 2 })));
        assert!(rows.iter().all(|row| !matches!(&row.kind, RowKind::Line { file: 2, .. })));
    }

    #[test]
    fn a_long_file_builds_one_virtual_row_per_line() {
        let mut patch = String::from("diff --git a/long.rs b/long.rs\nnew file mode 100644\nindex 0000000..1111111\n--- /dev/null\n+++ b/long.rs\n@@ -0,0 +1,1500 @@\n");
        for number in 1..=1500 {
            patch.push_str(&format!("+line {number}\n"));
        }
        let state = DiffState::new(DiffDoc::parse(&patch));
        let rows = state.build_rows();
        assert_eq!(rows.len(), 1 + 1 + 1500);
        assert_eq!(rows[2].key, "df-0-h0-u0");
        assert_eq!(rows.last().unwrap().key, "df-0-h0-u1499");
    }
}
