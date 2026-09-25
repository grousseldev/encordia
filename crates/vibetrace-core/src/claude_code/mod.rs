//! Claude Code adapter.
//!
//! Layout on disk (Claude Code 2.x):
//!
//! ```text
//! ~/.claude/projects/
//!   <encoded-project-path>/          e.g. -Users-me-code-my-app
//!     <sessionId>.jsonl              main agent transcript
//!     <sessionId>/subagents/
//!       agent-<agentId>.jsonl        one transcript per subagent
//!       agent-<agentId>.meta.json    type, description, spawning tool call
//! ```
//!
//! Older versions wrote `agent-<id>.jsonl` directly in the project folder;
//! those are skipped by `discover` for now.

mod parse;
pub mod raw;

use std::fs::{self, File};
use std::io::{BufReader, ErrorKind};
use std::path::{Path, PathBuf};

pub use parse::{ParsedFile, build_agent, parse_lines};

use crate::model::{ParseIssue, Session, SourceKind};
use crate::source::{SourceAdapter, SourceError};

use raw::{RawLine, RawSubagentMeta};

#[derive(Debug, Default, Clone, Copy)]
pub struct ClaudeCodeAdapter;

impl SourceAdapter for ClaudeCodeAdapter {
    fn name(&self) -> &'static str {
        "claude-code"
    }

    fn default_root(&self, home: &Path) -> PathBuf {
        home.join(".claude").join("projects")
    }

    fn discover(&self, root: &Path) -> Result<Vec<PathBuf>, SourceError> {
        let mut sessions = Vec::new();
        for project in read_dir(root)? {
            if !project.is_dir() {
                continue;
            }
            for file in read_dir(&project)? {
                let is_jsonl = file.extension().is_some_and(|ext| ext == "jsonl");
                let is_legacy_subagent = file_stem(&file).starts_with("agent-");
                if file.is_file() && is_jsonl && !is_legacy_subagent {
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
        let session_id = file_stem(path);
        let mut issues = Vec::new();

        // Main agent. Its id is the session id.
        let main = read_transcript(path)?;
        issues.extend(main.issues);
        let (main_agent, spawns) = build_agent(&session_id, None, &main.lines);
        let cwd = first_cwd(&main.lines);

        let mut agents = vec![main_agent];

        // Subagents. All of them sit side by side in `subagents/`, even when
        // a subagent spawned its own: the tree only exists in the meta files.
        for file in subagent_files(path)? {
            let agent_id = file_stem(&file).trim_start_matches("agent-").to_string();
            let transcript = read_transcript(&file)?;
            issues.extend(transcript.issues);

            // The meta file is written when the subagent starts, so we trust
            // it first. The main transcript only links a subagent once it has
            // finished (in the tool result), and a subagent's transcript
            // never does: for nested subagents, the meta file is the only link.
            let meta = read_meta(&file, &mut issues);
            // No `parentAgentId` means the main agent spawned it.
            let parent_id = meta.parent_agent_id.unwrap_or_else(|| session_id.clone());
            let (mut agent, _) = build_agent(&agent_id, Some(&parent_id), &transcript.lines);
            agent.spawned_by_tool_call = meta
                .tool_use_id
                .or_else(|| spawns.tool_call_by_agent.get(&agent_id).cloned());
            agent.agent_type = meta.agent_type.or_else(|| {
                agent
                    .spawned_by_tool_call
                    .as_ref()
                    .and_then(|call| spawns.agent_type_by_tool_call.get(call))
                    .cloned()
            });
            agent.description = meta.description;
            agents.push(agent);
        }

        Ok(Session {
            id: session_id,
            source: SourceKind::ClaudeCode,
            cwd,
            agents,
            issues,
        })
    }
}

fn read_transcript(path: &Path) -> Result<ParsedFile, SourceError> {
    let file = File::open(path).map_err(|source| SourceError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let label = path.file_name().unwrap_or_default().to_string_lossy();
    Ok(parse_lines(BufReader::new(file), &label))
}

/// Reads `agent-<id>.meta.json` next to a subagent transcript. A missing file
/// gives empty metadata; an unreadable or broken one is recorded as an issue
/// (never fatal).
fn read_meta(transcript: &Path, issues: &mut Vec<ParseIssue>) -> RawSubagentMeta {
    // `agent-x.jsonl` → `agent-x.meta.json`
    let path = transcript.with_extension("meta.json");
    let label = path.file_name().unwrap_or_default().to_string_lossy();
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(err) if err.kind() == ErrorKind::NotFound => return RawSubagentMeta::default(),
        Err(err) => {
            issues.push(ParseIssue {
                file: label.to_string(),
                line: 0,
                message: err.to_string(),
            });
            return RawSubagentMeta::default();
        }
    };
    // The whole file is one JSON object (not one object per line).
    match serde_json::from_str(&text) {
        Ok(meta) => meta,
        Err(err) => {
            issues.push(ParseIssue {
                file: label.to_string(),
                line: err.line(),
                message: err.to_string(),
            });
            RawSubagentMeta::default()
        }
    }
}

/// `<dir>/<sessionId>.jsonl` → files in `<dir>/<sessionId>/subagents/`.
fn subagent_files(session_path: &Path) -> Result<Vec<PathBuf>, SourceError> {
    let dir = session_path.with_extension("").join("subagents");
    if !dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut files: Vec<PathBuf> = read_dir(&dir)?
        .into_iter()
        .filter(|f| f.extension().is_some_and(|ext| ext == "jsonl"))
        .collect();
    files.sort();
    Ok(files)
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

fn file_stem(path: &Path) -> String {
    path.file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

fn first_cwd(lines: &[RawLine]) -> Option<String> {
    lines.iter().find_map(|line| match line {
        RawLine::User(entry) | RawLine::Assistant(entry) => entry.cwd.clone(),
        RawLine::Unknown => None,
    })
}
