//! oh-my-pi adapter.
//!
//! Layout on disk:
//!
//! ```text
//! ~/.omp/agent/sessions/
//!   <bucket>/                                    e.g. -Users-me-code-my-app
//!     <timestamp>_<id>.jsonl                     main agent transcript
//!     <timestamp>_<id>/
//!       <AgentName>.jsonl                        one transcript per subagent
//!       <AgentName>.jsonl.tombstone               marks a cancelled/retried run
//! ```
//!
//! `<bucket>` is the session's `cwd`, dash-encoded the same way as Claude
//! Code's project directory. Subagent directories are read by
//! `load_session` (ticket #10, not yet implemented): `discover` only lists
//! the top-level `.jsonl` files, never descending into them.

mod parse;
pub mod raw;

use std::fs;
use std::path::{Path, PathBuf};

pub use parse::{ParsedFile, build_agent, parse_lines};

use crate::model::{Session, SourceKind};
use crate::source::{SourceAdapter, SourceError};

use raw::RawSession;

#[derive(Debug, Default, Clone, Copy)]
pub struct OmpAdapter;

impl SourceAdapter for OmpAdapter {
    fn name(&self) -> &'static str {
        "omp"
    }

    fn default_root(&self, home: &Path) -> PathBuf {
        home.join(".omp").join("agent").join("sessions")
    }

    fn discover(&self, root: &Path) -> Result<Vec<PathBuf>, SourceError> {
        let mut sessions = Vec::new();
        for bucket in read_dir(root)? {
            if !bucket.is_dir() {
                continue;
            }
            for file in read_dir(&bucket)? {
                let is_jsonl = file.extension().is_some_and(|ext| ext == "jsonl");
                if file.is_file() && is_jsonl {
                    sessions.push(file);
                }
            }
        }
        sessions.sort();
        Ok(sessions)
    }

    fn load_session(&self, path: &Path) -> Result<Session, SourceError> {
        if path.extension().is_none_or(|ext| ext != "jsonl") {
            return Err(SourceError::NotASession(path.to_path_buf()));
        }
        let text = fs::read_to_string(path).map_err(|source| SourceError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        let header =
            session_header(&text).ok_or_else(|| SourceError::NotASession(path.to_path_buf()))?;

        let label = path.file_name().unwrap_or_default().to_string_lossy();
        let parsed = parse_lines(text.as_bytes(), &label);

        let session_id = header.id.unwrap_or_default();
        // Subagent directories (ticket #10) are not read yet: a single main
        // agent for now.
        let main_agent = build_agent(&session_id, None, &parsed.lines);

        Ok(Session {
            id: session_id,
            source: SourceKind::OhMyPi,
            cwd: header.cwd,
            agents: vec![main_agent],
            issues: parsed.issues,
        })
    }
}

/// Validates the file looks like an oh-my-pi session and returns its parsed
/// header: the first non-blank JSON line, after optionally skipping a
/// leading `{"type":"title",...}` slot line, must be
/// `{"type":"session","version":<integer>,...}`. The integer `version`
/// field is what tells an oh-my-pi file apart from a Claude Code one.
fn session_header(text: &str) -> Option<RawSession> {
    let mut lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
    let first: serde_json::Value = serde_json::from_str(lines.next()?).ok()?;
    let header = if is_type(&first, "title") {
        serde_json::from_str::<serde_json::Value>(lines.next()?).ok()?
    } else {
        first
    };
    if !is_type(&header, "session") || !header.get("version").is_some_and(serde_json::Value::is_i64)
    {
        return None;
    }
    serde_json::from_value(header).ok()
}

fn is_type(value: &serde_json::Value, expected: &str) -> bool {
    value.get("type").and_then(serde_json::Value::as_str) == Some(expected)
}

fn read_dir(dir: &Path) -> Result<Vec<PathBuf>, SourceError> {
    let io_error = |source| SourceError::Io {
        path: dir.to_path_buf(),
        source,
    };
    let mut paths = Vec::new();
    for entry in fs::read_dir(dir).map_err(io_error)? {
        paths.push(entry.map_err(io_error)?.path());
    }
    Ok(paths)
}
