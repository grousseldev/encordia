//! The Step diff's shapes and the parsing of git's unified diff (milestone
//! 6e, spec #177, ADR 0014). Pure: text in, values out, no git and no disk.
//! The engine and the API produce the text; this module is the one place
//! that reads it, for live and frozen diffs alike.

use serde::{Deserialize, Serialize};

/// Where a Step diff stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ts_rs::TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum DiffState {
    /// Computed now, from the unit's Diff base: the unit still works.
    Live,
    /// Stored when the unit stopped working.
    Frozen,
    /// No diff can be given; the reason says why.
    Unavailable,
}

/// What happened to a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ts_rs::TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum FileStatus {
    Added,
    Modified,
    Deleted,
    Renamed,
}

/// One file of a Step diff.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct FileDiff {
    /// The new path (the old one for a deletion), as written, non-ASCII
    /// included.
    pub path: String,
    /// The path before a rename; null for any other status.
    pub old_path: Option<String>,
    pub status: FileStatus,
    /// The id of the file's new content, the `<new>` of the `index
    /// <old>..<new>` line, abbreviated as git wrote it (the Markdown
    /// preview reads it with `git cat-file blob`). Null for a deleted file
    /// and when the file has no `index` line (a pure rename, a change of
    /// mode only).
    pub new_blob: Option<String>,
    pub binary: bool,
    /// Lines the hunks add.
    pub additions: u32,
    /// Lines the hunks delete.
    pub deletions: u32,
    /// The hunks as git wrote them, from the first `@@` line, each line
    /// ended by a newline. Empty for a binary file, a pure rename or a
    /// change of mode only.
    pub patch: String,
}

/// A unit that worked in the same directory as the one asked about, during
/// the same time (`execution::diff_overlaps`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct DiffOverlap {
    pub step_id: String,
    /// Null for a step that does not repeat.
    pub item_id: Option<String>,
}

/// What `GET .../diff` answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct StepDiff {
    pub state: DiffState,
    /// Why there is no diff: set for `unavailable` only.
    pub reason: Option<String>,
    pub files: Vec<FileDiff>,
    /// The sum of the files' additions.
    pub additions: u32,
    /// The sum of the files' deletions.
    pub deletions: u32,
    pub overlaps: Vec<DiffOverlap>,
}

/// The base a Directory diff is read against (ADR 0030): a closed
/// enumeration, so that a request never names a ref; read from the request
/// by its serialized name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum DirectoryDiffBase {
    /// The merge-base of `HEAD` and the Default branch.
    Branch,
    /// `HEAD` itself: the Uncommitted files only.
    Head,
}

/// The base a Directory diff was read against.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct DirectoryDiffBaseUsed {
    pub kind: DirectoryDiffBase,
    /// The ref the base comes from: `HEAD`, or the Default branch.
    #[serde(rename = "ref")]
    #[ts(rename = "ref")]
    pub reference: String,
    /// The commit diffed against; null for an unborn `HEAD`, which has the
    /// empty tree.
    pub commit: Option<String>,
}

/// What `GET /api/sessions/{source}/{session_id}/diff` answers: the
/// changes of a session's whole git working tree as they are now (spec
/// #298, ADR 0030).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct DirectoryDiff {
    /// The working tree's root; the session's directory when none could be
    /// found.
    pub directory: String,
    /// The base the files were read against; null when there is no diff.
    pub base: Option<DirectoryDiffBaseUsed>,
    /// The bases that can be asked for, `branch` first.
    pub available_bases: Vec<DirectoryDiffBase>,
    /// Why the Branch base is not offered, when a diff exists without it.
    pub branch_unavailable: Option<String>,
    /// Why there is no diff at all.
    pub reason: Option<String>,
    /// The paths of the untracked files that are not ignored (`git ls-files
    /// --others --exclude-standard`), listed for both bases: the web front
    /// moves the `added` entries of `files` named here into a separate
    /// Untracked section. Empty when there is no diff.
    pub untracked: Vec<String>,
    pub files: Vec<FileDiff>,
    /// The sum of the files' additions.
    pub additions: u32,
    /// The sum of the files' deletions.
    pub deletions: u32,
}

/// A file being read: its result so far and the two names git gave it.
struct Reading {
    file: FileDiff,
    old: String,
    new: String,
}

impl Reading {
    fn finish(mut self) -> FileDiff {
        if self.file.status == FileStatus::Deleted {
            self.file.path = self.old;
        } else {
            self.file.path = self.new;
            if self.file.status == FileStatus::Renamed {
                self.file.old_path = Some(self.old);
            }
        }
        self.file
    }
}

/// The line diff of one file between two texts, as a unified patch in the
/// [`FileDiff`] shape. `None` is a file that does not exist (on that side);
/// two equal texts, or two missing ones, give `None`.
pub fn line_diff(path: &str, old: Option<&str>, new: Option<&str>) -> Option<FileDiff> {
    if old == new {
        return None;
    }
    let status = match (old, new) {
        (None, _) => FileStatus::Added,
        (_, None) => FileStatus::Deleted,
        _ => FileStatus::Modified,
    };
    let old_lines = split_lines(old.unwrap_or_default());
    let new_lines = split_lines(new.unwrap_or_default());
    let script = edit_script(&old_lines, &new_lines);
    let additions = script.iter().filter(|edit| **edit == Edit::Add).count();
    let deletions = script.iter().filter(|edit| **edit == Edit::Remove).count();
    Some(FileDiff {
        path: path.to_string(),
        old_path: None,
        status,
        new_blob: None,
        binary: false,
        additions: additions as u32,
        deletions: deletions as u32,
        patch: render_hunks(&script, &old_lines, &new_lines),
    })
}

/// How many unchanged lines a hunk shows around a change, as `git diff`.
const CONTEXT_LINES: usize = 3;

/// The most cells of the table the line diff builds (2000 lines against
/// 2000 lines). Past it the lines the two texts share only at their start
/// and end are kept: the rest is shown as removed then added.
const MAX_DIFF_CELLS: usize = 4_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Edit {
    Keep,
    Remove,
    Add,
}

/// The lines of `text`, each with its newline when it has one.
fn split_lines(text: &str) -> Vec<&str> {
    text.split_inclusive('\n').collect()
}

/// The edits that turn `old` into `new`: a longest common subsequence of
/// the lines between their common start and end.
fn edit_script(old: &[&str], new: &[&str]) -> Vec<Edit> {
    let start = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let shorter = old.len().min(new.len());
    let end = old
        .iter()
        .rev()
        .zip(new.iter().rev())
        .take_while(|(a, b)| a == b)
        .count()
        .min(shorter - start);
    let old_middle = &old[start..old.len() - end];
    let new_middle = &new[start..new.len() - end];

    let mut script = vec![Edit::Keep; start];
    script.extend(middle_script(old_middle, new_middle));
    script.extend(vec![Edit::Keep; end]);
    script
}

fn middle_script(old: &[&str], new: &[&str]) -> Vec<Edit> {
    let (rows, columns) = (old.len() + 1, new.len() + 1);
    if rows.saturating_mul(columns) > MAX_DIFF_CELLS {
        let mut script = vec![Edit::Remove; old.len()];
        script.extend(vec![Edit::Add; new.len()]);
        return script;
    }
    // `common[i][j]`: the longest common subsequence of old[i..] and
    // new[j..], in one flat table.
    let mut common = vec![0u32; rows * columns];
    for i in (0..old.len()).rev() {
        for j in (0..new.len()).rev() {
            common[i * columns + j] = if old[i] == new[j] {
                common[(i + 1) * columns + j + 1] + 1
            } else {
                common[(i + 1) * columns + j].max(common[i * columns + j + 1])
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    let mut script = Vec::new();
    while i < old.len() && j < new.len() {
        if old[i] == new[j] {
            script.push(Edit::Keep);
            i += 1;
            j += 1;
        } else if common[(i + 1) * columns + j] >= common[i * columns + j + 1] {
            script.push(Edit::Remove);
            i += 1;
        } else {
            script.push(Edit::Add);
            j += 1;
        }
    }
    script.extend(vec![Edit::Remove; old.len() - i]);
    script.extend(vec![Edit::Add; new.len() - j]);
    script
}

/// The hunks of `script`: each change with [`CONTEXT_LINES`] lines around
/// it, the ones whose context meets in one hunk, as `git diff` writes them.
fn render_hunks(script: &[Edit], old: &[&str], new: &[&str]) -> String {
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for (index, edit) in script.iter().enumerate() {
        if *edit == Edit::Keep {
            continue;
        }
        let from = index.saturating_sub(CONTEXT_LINES);
        let to = (index + CONTEXT_LINES + 1).min(script.len());
        match ranges.last_mut() {
            Some(last) if from <= last.1 => last.1 = to,
            _ => ranges.push((from, to)),
        }
    }

    let mut patch = String::new();
    let (mut old_before, mut new_before) = (0, 0);
    let mut at = 0;
    for (from, to) in ranges {
        for edit in &script[at..from] {
            if *edit != Edit::Add {
                old_before += 1;
            }
            if *edit != Edit::Remove {
                new_before += 1;
            }
        }
        let (old_start, new_start) = (old_before, new_before);
        let mut body = String::new();
        for edit in &script[from..to] {
            let (mark, line) = match edit {
                Edit::Keep => (' ', old[old_before]),
                Edit::Remove => ('-', old[old_before]),
                Edit::Add => ('+', new[new_before]),
            };
            if *edit != Edit::Add {
                old_before += 1;
            }
            if *edit != Edit::Remove {
                new_before += 1;
            }
            body.push(mark);
            body.push_str(line);
            if !line.ends_with('\n') {
                body.push_str("\n\\ No newline at end of file\n");
            }
        }
        patch.push_str(&format!(
            "@@ -{} +{} @@\n",
            hunk_range(old_start, old_before - old_start),
            hunk_range(new_start, new_before - new_start)
        ));
        patch.push_str(&body);
        at = to;
    }
    patch
}

/// A hunk header's range for the `count` lines after the `before` first
/// ones: `start,count`, with `,count` left out for one line and the start
/// being the line before for none.
fn hunk_range(before: usize, count: usize) -> String {
    match count {
        0 => format!("{before},0"),
        1 => format!("{}", before + 1),
        _ => format!("{},{count}", before + 1),
    }
}

/// The files of a unified diff as `git diff` writes it. Tolerant: a line it
/// does not know is skipped, never an error; text with no file gives none.
/// Paths come from the `diff --git`, `rename from`/`rename to` and
/// `---`/`+++` lines, the later ones winning (they are exact where the
/// first is ambiguous, for a path with a space).
pub fn parse(text: &str) -> Vec<FileDiff> {
    let mut files: Vec<FileDiff> = Vec::new();
    let mut current: Option<Reading> = None;
    let mut in_hunk = false;
    for raw in text.split_inclusive('\n') {
        // Not `lines()`: a `\r` ending a content line is part of it.
        let line = raw.trim_end_matches('\n');
        if let Some(names) = line.strip_prefix("diff --git ") {
            files.extend(current.take().map(Reading::finish));
            in_hunk = false;
            let (old, new) = header_paths(names);
            current = Some(Reading {
                file: FileDiff {
                    path: String::new(),
                    old_path: None,
                    status: FileStatus::Modified,
                    new_blob: None,
                    binary: false,
                    additions: 0,
                    deletions: 0,
                    patch: String::new(),
                },
                old,
                new,
            });
            continue;
        }
        let Some(reading) = current.as_mut() else {
            continue;
        };
        let file = &mut reading.file;
        if in_hunk {
            file.patch.push_str(raw);
            if line.starts_with('+') {
                file.additions += 1;
            } else if line.starts_with('-') {
                file.deletions += 1;
            }
        } else if line.starts_with("@@") {
            in_hunk = true;
            file.patch.push_str(raw);
        } else if let Some(ids) = line.strip_prefix("index ") {
            file.new_blob = new_blob(ids);
        } else if line.starts_with("new file mode") {
            file.status = FileStatus::Added;
        } else if line.starts_with("deleted file mode") {
            file.status = FileStatus::Deleted;
        } else if let Some(path) = line.strip_prefix("rename from ") {
            file.status = FileStatus::Renamed;
            reading.old = unquote(path);
        } else if let Some(path) = line.strip_prefix("rename to ") {
            file.status = FileStatus::Renamed;
            reading.new = unquote(path);
        } else if let Some(path) = line.strip_prefix("--- ") {
            if let Some(path) = side_path(path, "a/") {
                reading.old = path;
            }
        } else if let Some(path) = line.strip_prefix("+++ ") {
            if let Some(path) = side_path(path, "b/") {
                reading.new = path;
            }
        } else if line.starts_with("Binary files ") || line == "GIT binary patch" {
            file.binary = true;
        }
    }
    files.extend(current.map(Reading::finish));
    files
}

/// The `<new>` id of the text after `index ` (`<old>..<new>[ <mode>]`);
/// `None` when it is not hexadecimal or is the null id of a deletion.
fn new_blob(ids: &str) -> Option<String> {
    let range = ids.split(' ').next()?;
    let (_, new) = range.split_once("..")?;
    let is_hex = !new.is_empty() && new.bytes().all(|b| b.is_ascii_hexdigit());
    let is_null = new.bytes().all(|b| b == b'0');
    (is_hex && !is_null).then(|| new.to_string())
}

/// The old and new paths of a `diff --git a/<old> b/<new>` line, without
/// their `a/` and `b/`. The line is ambiguous when a path holds spaces: two
/// equal halves are taken apart exactly, anything else (a rename) splits at
/// the first ` b/`, which `rename from`/`rename to` then correct.
fn header_paths(names: &str) -> (String, String) {
    let (old, new) = if names.starts_with('"') {
        match read_quoted(names) {
            Some((old, end)) => {
                let rest = names.get(end..).unwrap_or_default().trim_start();
                (old, unquote(rest))
            }
            None => (names.to_string(), names.to_string()),
        }
    } else if let Some(index) = names.find(" \"b/") {
        (
            names.get(..index).unwrap_or_default().to_string(),
            unquote(names.get(index + 1..).unwrap_or_default()),
        )
    } else if let Some(path) = equal_halves(names) {
        (format!("a/{path}"), format!("b/{path}"))
    } else if let Some((old, new)) = names.split_once(" b/") {
        (old.to_string(), format!("b/{new}"))
    } else {
        (names.to_string(), names.to_string())
    };
    (strip_side(&old, "a/"), strip_side(&new, "b/"))
}

/// `P` for `a/P b/P`, `None` for any other text.
fn equal_halves(names: &str) -> Option<&str> {
    let rest = names.strip_prefix("a/")?;
    let half = rest.len().checked_sub(3)? / 2;
    let path = rest.get(..half)?;
    let tail = rest.get(half..)?;
    (tail.strip_prefix(" b/")? == path).then_some(path)
}

/// The path of a `---` or `+++` line; `None` for `/dev/null`.
fn side_path(text: &str, prefix: &str) -> Option<String> {
    let path = unquote(text);
    if path == "/dev/null" {
        None
    } else {
        Some(strip_side(&path, prefix))
    }
}

fn strip_side(path: &str, prefix: &str) -> String {
    path.strip_prefix(prefix).unwrap_or(path).to_string()
}

/// A path as git wrote it: decoded when quoted, else as is. For an unquoted
/// `---`/`+++` path git ends the line with a tab when the path holds a
/// space (a path ending in a tab is always quoted).
fn unquote(text: &str) -> String {
    match read_quoted(text) {
        Some((path, _)) => path,
        None => text.strip_suffix('\t').unwrap_or(text).to_string(),
    }
}

/// The C-style quoted string `text` starts with and the index just after
/// its closing quote; `None` when `text` does not start with a complete one.
fn read_quoted(text: &str) -> Option<(String, usize)> {
    let bytes = text.as_bytes();
    if bytes.first() != Some(&b'"') {
        return None;
    }
    let mut decoded: Vec<u8> = Vec::new();
    let mut index = 1;
    while index < bytes.len() {
        match bytes[index] {
            b'"' => {
                return Some((String::from_utf8_lossy(&decoded).into_owned(), index + 1));
            }
            b'\\' => {
                index += 1;
                let escaped = *bytes.get(index)?;
                match escaped {
                    b'a' => decoded.push(7),
                    b'b' => decoded.push(8),
                    b'f' => decoded.push(12),
                    b'n' => decoded.push(b'\n'),
                    b'r' => decoded.push(b'\r'),
                    b't' => decoded.push(b'\t'),
                    b'v' => decoded.push(11),
                    b'0'..=b'7' => {
                        // Up to three octal digits: one byte of the path.
                        let mut value = 0u32;
                        let mut digits = 0;
                        while digits < 3 && matches!(bytes.get(index), Some(b'0'..=b'7')) {
                            value = value * 8 + u32::from(bytes[index] - b'0');
                            index += 1;
                            digits += 1;
                        }
                        decoded.push((value & 0xff) as u8);
                        continue;
                    }
                    other => decoded.push(other),
                }
            }
            other => decoded.push(other),
        }
        index += 1;
    }
    None
}
