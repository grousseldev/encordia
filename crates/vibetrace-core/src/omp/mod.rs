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
//!       <ParentAgentId>/
//!         <ParentAgentId>.<ChildId>.jsonl         a subagent spawned by a subagent
//! ```
//!
//! `<bucket>` is the session's `cwd`, dash-encoded the same way as Claude
//! Code's project directory. `discover` only lists the top-level `.jsonl`
//! files; `load_session` walks the subagent directory recursively, at any
//! depth, to rebuild the delegation tree oh-my-pi wrote: a subagent's id is
//! its file's dotted stem (e.g. `AgentName.ChildId`), its parent is that id
//! minus its last `.`-segment (see `parent_from_dotted_id`), and
//! `spawned_by_tool_call`/`agent_type` come from the spawning parent's
//! `task` tool result, collected across every loaded file
//! (`parse::Spawns`).

mod parse;
pub mod raw;

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

pub use parse::{ParsedFile, build_agent, parse_lines};

use crate::fs_util::{file_stem, read_dir};
use crate::model::{ParseIssue, Session, SourceKind};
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
        let mut issues = parsed.issues;
        let (main_agent, mut spawns) = build_agent(&session_id, None, &parsed.lines);

        // Subagents: every `*.jsonl` found recursively under the directory
        // named after this file's stem, at any depth (nested subagents live
        // in `<stem>/<ParentId>/<ParentId>.<ChildId>.jsonl`). Identity and
        // parent linkage are resolved only once every file is read, so an
        // orphan check below can see every id that actually got loaded.
        let mut pending = Vec::new();
        for file in subagent_files(path)? {
            let dotted_id = file_stem(&file);
            let file_label = file
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let text = fs::read_to_string(&file).map_err(|source| SourceError::Io {
                path: file.clone(),
                source,
            })?;
            // Only the file given to `inspect` can fail as `NotASession`;
            // a subagent file without a valid header is reported but still
            // loaded, so no agent is ever dropped.
            if session_header(&text).is_none() {
                issues.push(ParseIssue {
                    file: file_label.clone(),
                    line: 0,
                    message: "no oh-my-pi session header (`{\"type\":\"session\",\"version\":<int>}`); loaded anyway".to_string(),
                });
            }
            let transcript = parse_lines(text.as_bytes(), &file_label);
            issues.extend(transcript.issues);
            let (agent, child_spawns) = build_agent(&dotted_id, None, &transcript.lines);
            // Collected across every file, so a subagent's own `task`
            // result links its own children too (nested spawns).
            spawns.by_child_id.extend(child_spawns.by_child_id);
            pending.push((dotted_id, file_label, agent));
        }
        // Files come sorted by path, which puts a nested child's directory
        // (`Parent/`) before its parent's file (`Parent.jsonl`). Sorting by
        // dotted id instead always lists a parent before its children: `P`
        // is a prefix of `P.Child`, so it sorts first.
        pending.sort_by(|a, b| a.0.cmp(&b.0));

        let mut loaded_ids: HashSet<String> = pending.iter().map(|(id, ..)| id.clone()).collect();
        loaded_ids.insert(session_id.clone());

        let mut agents = vec![main_agent];
        for (dotted_id, file_label, mut agent) in pending {
            let description = description_from_dotted_id(&dotted_id).to_string();
            let parent_id = match parent_from_dotted_id(&dotted_id) {
                Some(parent) if loaded_ids.contains(parent) => parent.to_string(),
                Some(parent) => {
                    issues.push(ParseIssue {
                        file: file_label,
                        line: 0,
                        message: format!(
                            "subagent `{dotted_id}` refers to parent `{parent}`, which was never loaded; attached to the main agent instead"
                        ),
                    });
                    session_id.clone()
                }
                None => session_id.clone(),
            };
            agent.parent_id = Some(parent_id);
            agent.description = Some(description);
            if let Some((tool_call_id, agent_type)) = spawns.by_child_id.get(&dotted_id) {
                agent.spawned_by_tool_call = Some(tool_call_id.clone());
                agent.agent_type = Some(agent_type.clone());
            }
            agents.push(agent);
        }

        Ok(Session {
            id: session_id,
            source: SourceKind::OhMyPi,
            cwd: header.cwd,
            agents,
            issues,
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

/// `<sessionDir>/<stem>.jsonl` → every `*.jsonl` found recursively under
/// `<sessionDir>/<stem>/`, at any depth (nested subagents live in
/// `<stem>/<ParentId>/<ParentId>.<ChildId>.jsonl`). Every other file
/// (`.md`, `.json`, `.log`, `.tombstone`, `.lock.os`, including hidden
/// dotfiles like `.<name>.jsonl.lock.os`) is skipped: `Path::extension`
/// only matches a real trailing `.jsonl`, never a `.jsonl` sitting in the
/// middle of a longer file name.
fn subagent_files(session_path: &Path) -> Result<Vec<PathBuf>, SourceError> {
    let dir = session_path.with_extension("");
    if !dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut files = Vec::new();
    collect_jsonl_files(&dir, &mut files)?;
    files.sort();
    Ok(files)
}

fn collect_jsonl_files(dir: &Path, files: &mut Vec<PathBuf>) -> Result<(), SourceError> {
    for entry in read_dir(dir)? {
        if entry.is_dir() {
            collect_jsonl_files(&entry, files)?;
        } else if entry.extension().is_some_and(|ext| ext == "jsonl") {
            files.push(entry);
        }
    }
    Ok(())
}

/// A subagent's dotted id (its file stem, e.g. `DemoSubagent.NestedChild`)
/// minus its last `.`-segment, or `None` when there is no dot: a top-level
/// subagent, spawned directly by the main agent.
fn parent_from_dotted_id(dotted_id: &str) -> Option<&str> {
    dotted_id.rsplit_once('.').map(|(parent, _)| parent)
}

/// The last `.`-segment of a dotted id, or the whole id when there is no dot.
fn description_from_dotted_id(dotted_id: &str) -> &str {
    dotted_id
        .rsplit_once('.')
        .map_or(dotted_id, |(_, description)| description)
}
