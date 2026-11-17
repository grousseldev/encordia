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

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

pub use parse::{ParsedFile, build_agent, parse_lines};

use crate::fs_util::{file_stem, read_dir, relative_file_name, stem_of_relative_path};
use crate::model::{ParseIssue, Session, SourceKind};
use crate::source::{
    DiscoveredSession, SessionFile, SessionRead, SourceAdapter, SourceError, UserDirs, WatchedPath,
    discover_files, read_files,
};

use raw::{RawLine, RawSubagentMeta};

#[derive(Debug, Default, Clone, Copy)]
pub struct ClaudeCodeAdapter;

impl SourceAdapter for ClaudeCodeAdapter {
    fn name(&self) -> &'static str {
        "claude-code"
    }

    fn default_root(&self, dirs: &UserDirs) -> PathBuf {
        dirs.home.join(".claude").join("projects")
    }

    fn watched_paths(&self, root: &Path) -> Vec<WatchedPath> {
        vec![WatchedPath {
            path: root.to_path_buf(),
            recursive: true,
        }]
    }

    fn discover(&self, root: &Path) -> Result<Vec<DiscoveredSession>, SourceError> {
        let mut mains = Vec::new();
        for project in read_dir(root)? {
            if !project.is_dir() {
                continue;
            }
            for file in read_dir(&project)? {
                let is_jsonl = file.extension().is_some_and(|ext| ext == "jsonl");
                let is_legacy_subagent = file_stem(&file).starts_with("agent-");
                if file.is_file() && is_jsonl && !is_legacy_subagent {
                    mains.push(file);
                }
            }
        }
        mains.sort();
        Ok(mains
            .iter()
            .map(|main| discover_files(main, files_of_session(main)))
            .collect())
    }

    fn read_session(&self, _root: &Path, reference: &str) -> Result<SessionRead, SourceError> {
        let main = Path::new(reference);
        read_files(main, files_of_session(main)?)
    }

    fn parse_session(&self, files: &[SessionFile]) -> Result<Session, SourceError> {
        let Some(main) = files.first() else {
            return Err(SourceError::NotASession(PathBuf::new()));
        };
        if Path::new(&main.relative_path)
            .extension()
            .is_none_or(|ext| ext != "jsonl")
        {
            return Err(SourceError::NotASession(PathBuf::from(
                main.relative_path.as_str(),
            )));
        }
        let sniff = String::from_utf8_lossy(&main.content);
        if !looks_like_claude_code_session(&sniff) {
            return Err(SourceError::NotASession(PathBuf::from(
                main.relative_path.as_str(),
            )));
        }
        let session_id = stem_of_relative_path(&main.relative_path);
        let mut issues = Vec::new();

        // Main agent. Its id is the session id.
        let main_label = relative_file_name(&main.relative_path);
        let main_parsed = parse_lines(main.content.as_slice(), main_label);
        issues.extend(main_parsed.issues);
        let (main_agent, spawns) = build_agent(&session_id, None, &main_parsed.lines);
        let cwd = first_cwd(&main_parsed.lines);

        let mut agents = vec![main_agent];

        // The other files, keyed by file stem: a transcript
        // (`agent-<id>.jsonl`) and, when present, its meta file
        // (`agent-<id>.meta.json`). A `BTreeMap` keeps the transcripts in
        // file name order, same as the sorted file listing — independent
        // of the order `files` is given in.
        let mut transcripts: BTreeMap<&str, &SessionFile> = BTreeMap::new();
        let mut metas: HashMap<&str, &SessionFile> = HashMap::new();
        for file in &files[1..] {
            let name = relative_file_name(&file.relative_path);
            if let Some(stem) = name.strip_suffix(".meta.json") {
                metas.insert(stem, file);
            } else if let Some(stem) = name.strip_suffix(".jsonl") {
                transcripts.insert(stem, file);
            }
        }

        // Subagents. All of them sit side by side in `subagents/`, even when
        // a subagent spawned its own: the tree only exists in the meta files.
        for (stem, transcript) in transcripts {
            let agent_id = stem.trim_start_matches("agent-").to_string();
            let transcript_label = relative_file_name(&transcript.relative_path);
            let parsed = parse_lines(transcript.content.as_slice(), transcript_label);
            issues.extend(parsed.issues);

            // The meta file is written when the subagent starts, so we trust
            // it first. The main transcript only links a subagent once it has
            // finished (in the tool result), and a subagent's transcript
            // never does: for nested subagents, the meta file is the only link.
            let meta = metas
                .get(stem)
                .map(|file| {
                    parse_meta(
                        &file.content,
                        relative_file_name(&file.relative_path),
                        &mut issues,
                    )
                })
                .unwrap_or_default();
            // No `parentAgentId` means the main agent spawned it.
            let parent_id = meta.parent_agent_id.unwrap_or_else(|| session_id.clone());
            let (mut agent, _) = build_agent(&agent_id, Some(&parent_id), &parsed.lines);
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

/// Parses `agent-<id>.meta.json` content. A file that is not valid UTF-8 or
/// not valid JSON gives empty metadata and a `ParseIssue`, never a failure.
fn parse_meta(content: &[u8], label: &str, issues: &mut Vec<ParseIssue>) -> RawSubagentMeta {
    let text = match std::str::from_utf8(content) {
        Ok(text) => text,
        Err(err) => {
            issues.push(ParseIssue {
                file: label.to_string(),
                line: 0,
                message: err.to_string(),
            });
            return RawSubagentMeta::default();
        }
    };
    match serde_json::from_str(text) {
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

/// Every file of the session whose main file is `main`: the main file
/// first, then the subagent transcripts and the `agent-<id>.meta.json`
/// files that exist, in file name order. Only lists directories.
fn files_of_session(main: &Path) -> Result<Vec<PathBuf>, SourceError> {
    let mut files = vec![main.to_path_buf()];
    for transcript in subagent_files(main)? {
        let meta_path = transcript.with_extension("meta.json");
        let has_meta = meta_path.is_file();
        files.push(transcript);
        if has_meta {
            files.push(meta_path);
        }
    }
    Ok(files)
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

fn first_cwd(lines: &[RawLine]) -> Option<String> {
    lines.iter().find_map(|line| match line {
        RawLine::User(entry) | RawLine::Assistant(entry) => entry.cwd.clone(),
        RawLine::System(_) | RawLine::Unknown => None,
    })
}

/// Mirrors `looks_like_claude_code_session` in
/// `.agents/skills/anonymise-trace/anonymise.py`: at least one non-blank
/// line must be a JSON object with a string `type` and a string
/// `sessionId`, the two fields every Claude Code line carries. This is what
/// tells a Claude Code transcript apart from an omp one.
fn looks_like_claude_code_session(text: &str) -> bool {
    text.lines().any(|line| {
        let line = line.trim();
        if line.is_empty() {
            return false;
        }
        let Ok(value) = serde_json::from_str::<serde_json::Value>(line) else {
            return false;
        };
        value.get("type").is_some_and(serde_json::Value::is_string)
            && value
                .get("sessionId")
                .is_some_and(serde_json::Value::is_string)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_a_claude_code_session_by_a_session_id_field() {
        let text = "{\"type\":\"user\",\"sessionId\":\"abc-123\",\"message\":{\"role\":\"user\",\"content\":\"hi\"}}";
        assert!(looks_like_claude_code_session(text));
    }

    #[test]
    fn rejects_a_file_with_no_session_id_anywhere() {
        // Shape of an omp file: a JSON object on every line, but never a
        // `sessionId` field.
        let text = "{\"type\":\"session\",\"version\":3,\"id\":\"s1\"}\n{\"type\":\"message\",\"id\":\"a1\"}";
        assert!(!looks_like_claude_code_session(text));
    }

    /// The third transcript line is not valid UTF-8: it must become one
    /// `ParseIssue` for that file and line, while the valid lines before
    /// and after it still feed the agent (ADR 0003 tolerance).
    #[test]
    fn parse_session_tolerates_an_invalid_utf8_line_in_the_main_transcript() {
        let mut content = Vec::new();
        content.extend_from_slice(
            b"{\"type\":\"user\",\"sessionId\":\"sess-utf8\",\"message\":{\"role\":\"user\",\"content\":\"hi\"}}\n",
        );
        content.extend_from_slice(
            b"{\"type\":\"assistant\",\"sessionId\":\"sess-utf8\",\"timestamp\":\"2026-01-01T00:00:00Z\",\"message\":{\"model\":\"m\",\"usage\":{\"input_tokens\":10,\"output_tokens\":5,\"cache_creation_input_tokens\":0,\"cache_read_input_tokens\":0}}}\n",
        );
        content.extend_from_slice(&[b'{', 0xFF, 0xFE, b'}', b'\n']);
        content.extend_from_slice(
            b"{\"type\":\"assistant\",\"sessionId\":\"sess-utf8\",\"timestamp\":\"2026-01-01T00:00:01Z\",\"message\":{\"model\":\"m\",\"usage\":{\"input_tokens\":3,\"output_tokens\":1,\"cache_creation_input_tokens\":0,\"cache_read_input_tokens\":0}}}\n",
        );

        let files = [SessionFile {
            relative_path: "sess-utf8.jsonl".to_string(),
            content,
            ..SessionFile::default()
        }];

        let session = ClaudeCodeAdapter.parse_session(&files).unwrap();

        assert_eq!(session.issues.len(), 1);
        assert_eq!(session.issues[0].file, "sess-utf8.jsonl");
        assert_eq!(session.issues[0].line, 3);

        let main_agent = session.main_agent().expect("main agent");
        assert_eq!(main_agent.llm_calls, 2);
        assert_eq!(main_agent.usage.input, 13);
        assert_eq!(main_agent.usage.output, 6);
    }

    /// A `subagents/` transcript without the `agent-` prefix is still a
    /// subagent, as with the loader before `parse_session`: its id is its
    /// file stem, and its meta file is the one with the same stem.
    #[test]
    fn parse_session_keeps_a_subagent_transcript_without_the_agent_prefix() {
        let line = |session: &str| {
            format!(
                "{{\"type\":\"assistant\",\"sessionId\":\"{session}\",\"timestamp\":\"2026-01-01T00:00:00Z\",\"message\":{{\"model\":\"m\",\"usage\":{{\"input_tokens\":1,\"output_tokens\":1,\"cache_creation_input_tokens\":0,\"cache_read_input_tokens\":0}}}}}}\n"
            )
            .into_bytes()
        };
        let files = [
            SessionFile {
                relative_path: "sess.jsonl".to_string(),
                content: line("sess"),
                ..SessionFile::default()
            },
            SessionFile {
                relative_path: "sess/subagents/helper.jsonl".to_string(),
                content: line("sess"),
                ..SessionFile::default()
            },
            SessionFile {
                relative_path: "sess/subagents/helper.meta.json".to_string(),
                content: b"{\"description\":\"Helper task\"}".to_vec(),
                ..SessionFile::default()
            },
        ];

        let session = ClaudeCodeAdapter.parse_session(&files).unwrap();

        let ids: Vec<&str> = session.agents.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ids, ["sess", "helper"]);
        assert_eq!(
            session.agents[1].description.as_deref(),
            Some("Helper task")
        );
        assert!(session.issues.is_empty(), "{:?}", session.issues);
    }
}
