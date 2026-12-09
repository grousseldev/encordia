//! The Project context's shapes and the parsing of its files (milestone 13b,
//! spec #570). Pure: text in, values out, no disk. The API reads the files
//! under the project's root and hands their text to this module.

use chrono::{DateTime, NaiveDate, Utc};
use serde::Serialize;
use serde_json::Value;

/// What the Project context of one project holds.
#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct ProjectContext {
    /// False when the project has no `.encordia/context/` directory.
    pub installed: bool,
    /// The text of `state.md` after its front matter (`generated` is in
    /// `freshness`), the whole text when it has none; absent when missing or
    /// too large.
    pub state: Option<String>,
    /// The text of `tools.md`, absent when missing or too large.
    pub tools: Option<String>,
    /// Newest first, then by file name.
    pub entries: Vec<ContextEntry>,
    pub freshness: ContextFreshness,
}

/// One file of `entries/`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct ContextEntry {
    pub file_name: String,
    pub title: String,
    /// `YYYY-MM-DD`, from the front matter, else from the file name.
    pub date: Option<String>,
    pub kind: Option<String>,
    pub milestone: Option<String>,
    pub refs: Vec<String>,
    pub areas: Vec<String>,
    /// The Markdown after the front matter.
    pub body: String,
    /// False when the file has no readable front matter.
    pub front_matter: bool,
    /// The file is over the size limit and was not read.
    pub too_large: bool,
}

/// How stale `state.md` is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct ContextFreshness {
    pub generated: Option<DateTime<Utc>>,
    /// Workflows that ended `done` after `generated`; null when `generated`
    /// is unknown.
    pub workflows_done_since: Option<u32>,
}

/// The entry of a file over the size limit: nothing of it is read.
pub fn too_large_entry(file_name: &str) -> ContextEntry {
    bare_entry(file_name, String::new(), true)
}

/// Parses one entry. Never fails: no or unreadable front matter gives an
/// entry with `front_matter: false`, titled by its file name without its date
/// prefix and extension.
pub fn parse_entry(file_name: &str, text: &str) -> ContextEntry {
    let Some((front, body)) = split_front_matter(text) else {
        return bare_entry(file_name, text.to_string(), false);
    };
    let file_date = date_from_file_name(file_name);
    let title = body
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(|line| line.trim_start_matches('#').trim().to_string())
        .filter(|line| !line.is_empty())
        .unwrap_or_else(|| title_from_file_name(file_name));
    ContextEntry {
        file_name: file_name.to_string(),
        title,
        date: scalar(front.get("date"))
            .and_then(|d| normalize_date(&d))
            .or(file_date),
        kind: scalar(front.get("kind")),
        milestone: scalar(front.get("milestone")),
        refs: list(front.get("refs")),
        areas: list(front.get("areas")),
        body: body.to_string(),
        front_matter: true,
        too_large: false,
    }
}

fn bare_entry(file_name: &str, body: String, too_large: bool) -> ContextEntry {
    ContextEntry {
        file_name: file_name.to_string(),
        title: title_from_file_name(file_name),
        date: date_from_file_name(file_name),
        kind: None,
        milestone: None,
        refs: Vec::new(),
        areas: Vec::new(),
        body,
        front_matter: false,
        too_large,
    }
}

/// Reads `generated` from the front matter of `state.md`: RFC 3339, or a
/// date alone as midnight UTC.
pub fn parse_generated(state: &str) -> Option<DateTime<Utc>> {
    let (front, _) = split_front_matter(state)?;
    let text = scalar(front.get("generated"))?;
    if let Ok(at) = DateTime::parse_from_rfc3339(&text) {
        return Some(at.with_timezone(&Utc));
    }
    NaiveDate::parse_from_str(&text, "%Y-%m-%d")
        .ok()?
        .and_hms_opt(0, 0, 0)
        .map(|at| at.and_utc())
}

/// The text of `state.md` after its front matter; the whole text when it has
/// no readable front matter.
pub fn state_body(state: &str) -> &str {
    split_front_matter(state).map_or(state, |(_, body)| body)
}

/// The freshness rule: the done Workflows ended strictly after `generated`.
pub fn freshness(
    generated: Option<DateTime<Utc>>,
    done_ended_at: &[DateTime<Utc>],
) -> ContextFreshness {
    ContextFreshness {
        generated,
        workflows_done_since: generated.map(|at| {
            u32::try_from(done_ended_at.iter().filter(|ended| **ended > at).count())
                .unwrap_or(u32::MAX)
        }),
    }
}

/// Sorts entries newest first, then by file name.
pub fn sort_entries(entries: &mut [ContextEntry]) {
    entries.sort_by(|a, b| {
        b.date
            .cmp(&a.date)
            .then_with(|| a.file_name.cmp(&b.file_name))
    });
}

type Front = serde_json::Map<String, Value>;

/// The front matter as a map, and the text after it. None when the file has
/// no front matter, an unclosed one, or one that is not a YAML mapping.
fn split_front_matter(text: &str) -> Option<(Front, &str)> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let rest = text
        .strip_prefix("---\n")
        .or_else(|| text.strip_prefix("---\r\n"))?;
    let mut offset = 0;
    for line in rest.split_inclusive('\n') {
        if line.trim_end() == "---" {
            let front = serde_saphyr::from_str::<Value>(&rest[..offset]).ok()?;
            let Value::Object(map) = front else {
                return None;
            };
            return Some((map, &rest[offset + line.len()..]));
        }
        offset += line.len();
    }
    None
}

fn scalar(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(s) => Some(s.trim().to_string()).filter(|s| !s.is_empty()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

fn list(value: Option<&Value>) -> Vec<String> {
    match value {
        Some(Value::Array(items)) => items.iter().filter_map(|v| scalar(Some(v))).collect(),
        other => scalar(other).into_iter().collect(),
    }
}

fn normalize_date(text: &str) -> Option<String> {
    let date = text.get(..10).unwrap_or(text);
    NaiveDate::parse_from_str(date, "%Y-%m-%d")
        .ok()
        .map(|d| d.format("%Y-%m-%d").to_string())
}

fn date_from_file_name(file_name: &str) -> Option<String> {
    normalize_date(file_name.get(..10)?)
}

fn title_from_file_name(file_name: &str) -> String {
    let stem = file_name.strip_suffix(".md").unwrap_or(file_name);
    match date_from_file_name(file_name) {
        Some(_) => stem.get(11..).unwrap_or(stem).to_string(),
        None => stem.to_string(),
    }
}
