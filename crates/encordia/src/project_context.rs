//! Reads a project's Project context from disk (ADR 0058): `state.md`,
//! `tools.md` and the `*.md` files directly under `entries/` of
//! `.encordia/context/` at the project's root. Reads only, at each request.
//! Symbolic links are skipped and a file over [`MAX_FILE_BYTES`] is not read.

use std::fs;
use std::io::Read;
use std::path::Path;

use chrono::{DateTime, Utc};
use encordia_core::project_context::{
    self as parsing, ContextEntry, ContextFreshness, ProjectContext,
};

/// Files over this size are not read.
const MAX_FILE_BYTES: u64 = 1024 * 1024;

enum FileRead {
    Absent,
    TooLarge,
    Text(String),
}

/// A regular file, never a symbolic link, read whole unless it is too large.
fn read_file(path: &Path) -> FileRead {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return FileRead::Absent;
    };
    if !meta.is_file() {
        return FileRead::Absent;
    }
    if meta.len() > MAX_FILE_BYTES {
        return FileRead::TooLarge;
    }
    let Ok(file) = fs::File::open(path) else {
        return FileRead::Absent;
    };
    let mut bytes = Vec::new();
    if file
        .take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .is_err()
    {
        return FileRead::Absent;
    }
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return FileRead::TooLarge;
    }
    FileRead::Text(String::from_utf8_lossy(&bytes).into_owned())
}

fn not_installed() -> ProjectContext {
    ProjectContext {
        installed: false,
        state: None,
        tools: None,
        entries: Vec::new(),
        freshness: parsing::freshness(None, &[]),
    }
}

fn read_entries(dir: &Path) -> Vec<ContextEntry> {
    let is_dir = fs::symlink_metadata(dir).is_ok_and(|meta| meta.is_dir());
    let Ok(read_dir) = fs::read_dir(dir) else {
        return Vec::new();
    };
    if !is_dir {
        return Vec::new();
    }
    let mut entries = Vec::new();
    for item in read_dir.flatten() {
        let Some(name) = item.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if !name.ends_with(".md") {
            continue;
        }
        match read_file(&item.path()) {
            FileRead::Absent => {}
            FileRead::TooLarge => entries.push(parsing::too_large_entry(&name)),
            FileRead::Text(text) => entries.push(parsing::parse_entry(&name, &text)),
        }
    }
    parsing::sort_entries(&mut entries);
    entries
}

/// The Project context of the project rooted at `root` (`None`: no root).
/// `done_ended_at` are the end times of the project's done Workflows.
pub fn read(root: Option<&Path>, done_ended_at: &[DateTime<Utc>]) -> ProjectContext {
    let Some(root) = root else {
        return not_installed();
    };
    let dir = root.join(".encordia").join("context");
    if !fs::metadata(&dir).is_ok_and(|meta| meta.is_dir()) {
        return not_installed();
    }
    let text_of = |name: &str| match read_file(&dir.join(name)) {
        FileRead::Text(text) => Some(text),
        FileRead::Absent | FileRead::TooLarge => None,
    };
    let state = text_of("state.md");
    let generated = state.as_deref().and_then(parsing::parse_generated);
    let freshness: ContextFreshness = parsing::freshness(generated, done_ended_at);
    ProjectContext {
        installed: true,
        state: state.map(|text| parsing::state_body(&text).to_string()),
        tools: text_of("tools.md"),
        entries: read_entries(&dir.join("entries")),
        freshness,
    }
}
