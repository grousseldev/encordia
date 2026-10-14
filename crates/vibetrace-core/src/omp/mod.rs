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
//! files; `read_session` walks the subagent directory recursively, at any
//! depth, to list every file of the delegation tree oh-my-pi wrote: a
//! subagent's id is its file's dotted stem (e.g. `AgentName.ChildId`), its
//! parent is that id minus its last `.`-segment (see
//! `parent_from_dotted_id`), and `spawned_by_tool_call`/`agent_type` come
//! from the spawning parent's `task` tool result, collected across every
//! file (`parse::Spawns`).

mod parse;
pub mod raw;

use std::collections::HashSet;
use std::path::{Path, PathBuf};

pub use parse::{ParsedFile, build_agent, parse_lines};

use crate::fs_util::{read_dir, relative_file_name, stem_of_relative_path};
use crate::model::{ParseIssue, Session, SourceKind};
use crate::source::{
    DiscoveredSession, SessionFile, SessionRead, SourceAdapter, SourceError, UserDirs, WatchedPath,
    discover_files, read_files,
};

use raw::RawSession;

#[derive(Debug, Default, Clone, Copy)]
pub struct OmpAdapter;

impl SourceAdapter for OmpAdapter {
    fn name(&self) -> &'static str {
        "omp"
    }

    fn default_root(&self, dirs: &UserDirs) -> PathBuf {
        dirs.home.join(".omp").join("agent").join("sessions")
    }

    fn watched_paths(&self, root: &Path) -> Vec<WatchedPath> {
        vec![WatchedPath {
            path: root.to_path_buf(),
            recursive: true,
        }]
    }

    fn discover(&self, root: &Path) -> Result<Vec<DiscoveredSession>, SourceError> {
        let mut mains = Vec::new();
        for bucket in read_dir(root)? {
            if !bucket.is_dir() {
                continue;
            }
            for file in read_dir(&bucket)? {
                let is_jsonl = file.extension().is_some_and(|ext| ext == "jsonl");
                if file.is_file() && is_jsonl {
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
        let header = session_header(&sniff)
            .ok_or_else(|| SourceError::NotASession(PathBuf::from(main.relative_path.as_str())))?;

        let main_label = relative_file_name(&main.relative_path);
        let parsed = parse_lines(main.content.as_slice(), main_label);

        let session_id = header.id.unwrap_or_default();
        let mut issues = parsed.issues;
        let (main_agent, mut spawns) = build_agent(&session_id, None, &parsed.lines);

        // Subagents: every other file `read_session` gave, at any
        // depth. Identity and parent linkage are resolved only once every
        // file is read, so an orphan check below can see every id that
        // actually got loaded.
        let mut pending = Vec::new();
        for file in &files[1..] {
            let dotted_id = stem_of_relative_path(&file.relative_path);
            let file_label = relative_file_name(&file.relative_path).to_string();
            let sniff = String::from_utf8_lossy(&file.content);
            // Only the file given to `inspect` can fail as `NotASession`;
            // a subagent file without a valid header is reported but still
            // loaded, so no agent is ever dropped.
            if session_header(&sniff).is_none() {
                issues.push(ParseIssue {
                    file: file_label.clone(),
                    line: 0,
                    message: "no oh-my-pi session header (`{\"type\":\"session\",\"version\":<int>}`); loaded anyway".to_string(),
                });
            }
            let transcript = parse_lines(file.content.as_slice(), &file_label);
            issues.extend(transcript.issues);
            let (agent, child_spawns) = build_agent(&dotted_id, None, &transcript.lines);
            // Collected across every file, so a subagent's own `task`
            // result links its own children too (nested spawns).
            spawns.by_child_id.extend(child_spawns.by_child_id);
            pending.push((dotted_id, file_label, agent));
        }
        // Sorting by dotted id always lists a parent before its children: `P`
        // is a prefix of `P.Child`, so it sorts first. This makes the result
        // independent of the order `files` is given in.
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

/// Every file of the session whose main file is `main`: the main file
/// first, then every subagent transcript. Only lists directories.
fn files_of_session(main: &Path) -> Result<Vec<PathBuf>, SourceError> {
    let mut files = vec![main.to_path_buf()];
    files.extend(subagent_files(main)?);
    Ok(files)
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

#[cfg(test)]
mod tests {
    use super::*;

    /// The third transcript line is not valid UTF-8: it must become one
    /// `ParseIssue` for that file and line, while the valid lines before
    /// and after it still feed the agent (ADR 0003 tolerance).
    #[test]
    fn parse_session_tolerates_an_invalid_utf8_line_in_the_main_transcript() {
        let mut content = Vec::new();
        content.extend_from_slice(
            b"{\"type\":\"session\",\"version\":3,\"id\":\"sess-utf8\",\"cwd\":\"/tmp\"}\n",
        );
        content.extend_from_slice(
            b"{\"type\":\"message\",\"id\":\"m1\",\"timestamp\":\"2026-01-01T00:00:00Z\",\"message\":{\"role\":\"assistant\",\"model\":\"m\",\"usage\":{\"input\":10,\"output\":5,\"cacheRead\":0,\"cacheWrite\":0}}}\n",
        );
        content.extend_from_slice(&[b'{', 0xFF, 0xFE, b'}', b'\n']);
        content.extend_from_slice(
            b"{\"type\":\"message\",\"id\":\"m2\",\"timestamp\":\"2026-01-01T00:00:01Z\",\"message\":{\"role\":\"assistant\",\"model\":\"m\",\"usage\":{\"input\":3,\"output\":1,\"cacheRead\":0,\"cacheWrite\":0}}}\n",
        );

        let files = [SessionFile {
            relative_path: "sess-utf8.jsonl".to_string(),
            content,
            ..SessionFile::default()
        }];

        let session = OmpAdapter.parse_session(&files).unwrap();

        assert_eq!(session.issues.len(), 1);
        assert_eq!(session.issues[0].file, "sess-utf8.jsonl");
        assert_eq!(session.issues[0].line, 3);

        let main_agent = session.main_agent().expect("main agent");
        assert_eq!(main_agent.llm_calls, 2);
        assert_eq!(main_agent.usage.input, 13);
        assert_eq!(main_agent.usage.output, 6);
    }
}
