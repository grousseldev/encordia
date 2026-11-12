//! Tests on the OpenCode adapter, against a database loaded from the SQL
//! fixture under `fixtures/opencode/` (no binary database is committed).
//!
//! First run or intended change: `cargo insta review` to accept the new
//! snapshot (install once with `cargo install cargo-insta`).

use std::fs;
use std::path::{Path, PathBuf};

use rusqlite::Connection;
use tempfile::TempDir;
use vibetrace_core::SourceAdapter;
use vibetrace_core::model::{
    AgentTurn, RecordedCost, Session, SourceKind, TimelineEntry, ToolResult, Usage,
};
use vibetrace_core::opencode::OpenCodeAdapter;
use vibetrace_core::source::{DiscoveredSession, FileKind, Fingerprint, SessionFile, SourceError};

fn fixture_sql(name: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/opencode")
        .join(name);
    fs::read_to_string(path).unwrap()
}

/// A data directory holding an `opencode.db` (WAL, as OpenCode's) filled
/// from a SQL fixture.
struct Store {
    dir: TempDir,
}

impl Store {
    fn from_sql(sql: &str) -> Self {
        let dir = TempDir::new().unwrap();
        let conn = Connection::open(dir.path().join("opencode.db")).unwrap();
        conn.pragma_update(None, "journal_mode", "wal").unwrap();
        conn.execute_batch(sql).unwrap();
        drop(conn);
        Self { dir }
    }

    fn fixture() -> Self {
        Self::from_sql(&fixture_sql("session-tree.sql"))
    }

    fn root(&self) -> &Path {
        self.dir.path()
    }

    fn db_path(&self) -> PathBuf {
        self.dir.path().join("opencode.db")
    }

    /// A writer, to change the store between two reads as OpenCode does.
    fn writer(&self) -> Connection {
        Connection::open(self.db_path()).unwrap()
    }

    fn discover(&self) -> Vec<DiscoveredSession> {
        OpenCodeAdapter.discover(self.root()).unwrap()
    }
}

fn references(sessions: &[DiscoveredSession]) -> Vec<&str> {
    sessions.iter().map(|s| s.reference.as_str()).collect()
}

fn fingerprints(session: &DiscoveredSession) -> Vec<(String, Fingerprint)> {
    session
        .files
        .as_ref()
        .unwrap()
        .iter()
        .map(|f| (f.relative_path.clone(), f.fingerprint))
        .collect()
}

fn session_named<'a>(sessions: &'a [DiscoveredSession], id: &str) -> &'a DiscoveredSession {
    sessions.iter().find(|s| s.reference == id).unwrap()
}

#[test]
fn discover_lists_the_roots_and_never_a_descendant() {
    let store = Store::fixture();

    let sessions = store.discover();

    // `ses_orphan`'s parent does not exist: it is a root, so no session is
    // lost. `ses_fork` is a fork: its own session, listed after the session
    // it was forked from.
    assert_eq!(
        references(&sessions),
        [
            "ses_root_priced",
            "ses_root_unpriced",
            "ses_orphan",
            "ses_root_tools",
            "ses_root_agents",
            "ses_fork"
        ]
    );
}

#[test]
fn a_session_fingerprints_its_root_then_each_descendant() {
    let store = Store::fixture();

    let sessions = store.discover();

    // Size: the number of message rows; version: the latest `time_updated`
    // of the rows and of the session's own row.
    assert_eq!(
        fingerprints(session_named(&sessions, "ses_root_priced")),
        [
            (
                "ses_root_priced".to_string(),
                Fingerprint {
                    size: 12,
                    version: 1790000020000
                }
            ),
            (
                "ses_child".to_string(),
                Fingerprint {
                    size: 2,
                    version: 1790000009000
                }
            ),
        ]
    );
}

#[test]
fn a_session_without_message_has_a_size_of_zero() {
    let store = Store::fixture();
    store
        .writer()
        .execute_batch(
            "INSERT INTO session_v2 (id, project_id, slug, directory, version, time_created, time_updated)
             VALUES ('ses_empty', 'prj_demo', 'x', '/Users/demo/code/x', '2.0.28', 1790000300000, 1790000300500)",
        )
        .unwrap();

    let sessions = store.discover();

    assert_eq!(
        fingerprints(session_named(&sessions, "ses_empty")),
        [(
            "ses_empty".to_string(),
            Fingerprint {
                size: 0,
                version: 1790000300500
            }
        )]
    );
}

#[test]
fn an_unchanged_store_gives_the_same_fingerprints() {
    let store = Store::fixture();

    let first: Vec<_> = store.discover().iter().map(fingerprints).collect();
    let second: Vec<_> = store.discover().iter().map(fingerprints).collect();

    assert_eq!(first, second);
}

#[test]
fn updating_a_message_row_changes_its_sessions_fingerprint_only() {
    let store = Store::fixture();
    let before = store.discover();

    store
        .writer()
        .execute(
            "UPDATE session_message SET time_updated = 1790000500000 WHERE id = 'msg_u02'",
            [],
        )
        .unwrap();
    let after = store.discover();

    assert_ne!(
        fingerprints(session_named(&before, "ses_root_unpriced")),
        fingerprints(session_named(&after, "ses_root_unpriced"))
    );
    assert_eq!(
        fingerprints(session_named(&before, "ses_root_priced")),
        fingerprints(session_named(&after, "ses_root_priced"))
    );
}

#[test]
fn adding_a_message_changes_the_fingerprint() {
    let store = Store::fixture();
    let before = store.discover();

    store
        .writer()
        .execute(
            "INSERT INTO session_message (id, session_id, type, seq, time_created, time_updated, data)
             VALUES ('msg_o02', 'ses_orphan', 'user', 2, 1790000100, 1790000100, '{}')",
            [],
        )
        .unwrap();
    let after = store.discover();

    assert_ne!(
        fingerprints(session_named(&before, "ses_orphan")),
        fingerprints(session_named(&after, "ses_orphan"))
    );
}

#[test]
fn a_descendant_joining_a_tree_changes_the_fingerprints_of_its_session() {
    let store = Store::fixture();
    let before = store.discover();

    store
        .writer()
        .execute_batch(
            "INSERT INTO session_v2 (id, project_id, parent_id, slug, directory, version, time_created, time_updated)
             VALUES ('ses_grandchild', 'prj_demo', 'ses_child', 'y', '/Users/demo/code/opencode-app', '2.0.28', 1790000008000, 1790000008000)",
        )
        .unwrap();
    let after = store.discover();

    let ids = |sessions: &[DiscoveredSession]| {
        fingerprints(session_named(sessions, "ses_root_priced"))
            .into_iter()
            .map(|(id, _)| id)
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(&before), ["ses_root_priced", "ses_child"]);
    assert_eq!(
        ids(&after),
        ["ses_root_priced", "ses_child", "ses_grandchild"]
    );
    assert!(!references(&after).contains(&"ses_grandchild"));
}

#[test]
fn no_database_is_no_session_and_no_error() {
    let dir = TempDir::new().unwrap();

    let sessions = OpenCodeAdapter.discover(dir.path()).unwrap();

    assert!(sessions.is_empty());
}

#[test]
fn a_database_without_the_v2_table_is_a_store_error_naming_it() {
    let store = Store::from_sql("CREATE TABLE session (id text PRIMARY KEY);");

    let err = OpenCodeAdapter.discover(store.root()).unwrap_err();

    match err {
        SourceError::Store { path, reason } => {
            assert_eq!(path, store.db_path());
            assert!(reason.contains("session_v2"), "reason: {reason}");
        }
        other => panic!("expected a store error, got {other:?}"),
    }
}

#[test]
fn a_file_that_is_not_a_database_is_a_store_error() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("opencode.db"), "not a database at all").unwrap();

    let err = OpenCodeAdapter.discover(dir.path()).unwrap_err();

    assert!(matches!(err, SourceError::Store { .. }), "{err:?}");
}

#[test]
fn reading_a_session_gives_one_rewritten_file_per_session_root_first() {
    let store = Store::fixture();

    let read = OpenCodeAdapter
        .read_session(store.root(), "ses_root_priced")
        .unwrap();

    let summary: Vec<_> = read
        .files
        .iter()
        .map(|f| (f.relative_path.as_str(), f.kind, f.fingerprint))
        .collect();
    assert_eq!(
        summary,
        [
            (
                "ses_root_priced",
                FileKind::Rewritten,
                Fingerprint {
                    size: 12,
                    version: 1790000020000
                }
            ),
            (
                "ses_child",
                FileKind::Rewritten,
                Fingerprint {
                    size: 2,
                    version: 1790000009000
                }
            ),
        ]
    );
}

#[test]
fn every_discovered_session_reads_back_the_files_it_was_discovered_with() {
    // A parent cycle no root reaches (each row is the other's parent), with
    // a child under it, next to the fixture's roots, orphan and nesting.
    let store = Store::fixture();
    store
        .writer()
        .execute_batch(
            "INSERT INTO session_v2 (id, project_id, parent_id, slug, directory, version, time_created, time_updated) VALUES
             ('ses_loop_a', 'prj_demo', 'ses_loop_b', 'a', '/Users/demo/code/loop', '2.0.28', 1790000700000, 1790000700000),
             ('ses_loop_b', 'prj_demo', 'ses_loop_a', 'b', '/Users/demo/code/loop', '2.0.28', 1790000701000, 1790000701000),
             ('ses_loop_child', 'prj_demo', 'ses_loop_b', 'c', '/Users/demo/code/loop', '2.0.28', 1790000702000, 1790000702000)",
        )
        .unwrap();

    let discovered = store.discover();

    assert!(references(&discovered).contains(&"ses_loop_a"));
    for session in &discovered {
        let read = OpenCodeAdapter
            .read_session(store.root(), &session.reference)
            .unwrap();
        let read: Vec<_> = read
            .files
            .iter()
            .map(|file| (file.relative_path.clone(), file.fingerprint))
            .collect();
        assert_eq!(read, fingerprints(session), "{}", session.reference);
    }
}

#[test]
fn a_session_file_is_one_json_record_per_line_in_table_order() {
    let store = Store::fixture();

    let read = OpenCodeAdapter
        .read_session(store.root(), "ses_root_priced")
        .unwrap();

    let content = String::from_utf8(read.files[1].content.clone()).unwrap();
    let lines: Vec<&str> = content.lines().collect();
    assert!(content.ends_with('\n'));
    assert_eq!(lines.len(), 3, "the session row, then its two messages");
    // The session row: the table name, then every column as stored.
    assert!(
        lines[0].starts_with(
            r#"{"table":"session_v2","id":"ses_child","project_id":"prj_demo","workspace_id":null,"parent_id":"ses_root_priced","fork_session_id":null,"#
        ),
        "{}",
        lines[0]
    );
    // A message: `data` stays OpenCode's own text, as a JSON string.
    assert_eq!(
        lines[1],
        r#"{"table":"session_message","id":"msg_c01","session_id":"ses_child","type":"user","seq":1,"time_created":1790000006100,"time_updated":1790000006100,"data":"{\"time\":{\"created\":1790000006100},\"text\":\"List the routes.\",\"files\":[],\"agents\":[]}"}"#
    );
}

#[test]
fn the_same_rows_always_give_the_same_bytes() {
    let store = Store::fixture();

    let first = OpenCodeAdapter
        .read_session(store.root(), "ses_root_priced")
        .unwrap();
    let second = OpenCodeAdapter
        .read_session(store.root(), "ses_root_priced")
        .unwrap();

    assert_eq!(first.files, second.files);
}

#[test]
fn reading_never_changes_the_database_file() {
    let store = Store::fixture();
    let before = fs::read(store.db_path()).unwrap();

    let sessions = store.discover();
    for session in &sessions {
        OpenCodeAdapter
            .read_session(store.root(), &session.reference)
            .unwrap();
    }

    assert_eq!(fs::read(store.db_path()).unwrap(), before);
}

/// Reads and parses the session `reference` of `store`.
fn load(store: &Store, reference: &str) -> Session {
    OpenCodeAdapter
        .read_session(store.root(), reference)
        .unwrap()
        .parse(&OpenCodeAdapter)
        .unwrap()
}

#[test]
fn loads_the_sessions_of_the_fixture_database() {
    let store = Store::fixture();

    let sessions: Vec<Session> = store
        .discover()
        .iter()
        .map(|found| load(&store, &found.reference))
        .collect();

    insta::assert_yaml_snapshot!(sessions);
}

#[test]
fn a_session_is_its_root_with_the_directory_of_the_root() {
    let store = Store::fixture();

    let session = load(&store, "ses_root_priced");

    assert_eq!(session.id, "ses_root_priced");
    assert_eq!(session.source, SourceKind::OpenCode);
    assert_eq!(
        session.cwd.as_deref(),
        Some("/Users/demo/code/opencode-app")
    );
    // Its one descendant, `ses_child`, is a Subagent of the root.
    assert_eq!(session.agents.len(), 2);
    assert_eq!(session.agents[0].id, "ses_root_priced");
    assert_eq!(session.agents[0].parent_id, None);
}

#[test]
fn the_descendants_of_a_session_are_its_subagents_nested_ones_under_their_own_parent() {
    let store = Store::fixture();

    let session = load(&store, "ses_root_agents");

    // Root first, then each descendant depth first; the Agent id is the
    // `ses_…` id, whole.
    let graph: Vec<(&str, Option<&str>)> = session
        .agents
        .iter()
        .map(|agent| (agent.id.as_str(), agent.parent_id.as_deref()))
        .collect();
    assert_eq!(
        graph,
        [
            ("ses_root_agents", None),
            ("ses_agent_explore", Some("ses_root_agents")),
            ("ses_agent_reader", Some("ses_agent_explore")),
            ("ses_agent_loose", Some("ses_root_agents")),
        ]
    );
}

#[test]
fn a_subagent_is_linked_to_the_subagent_tool_call_that_spawned_it_with_its_type_and_description() {
    let store = Store::fixture();

    let session = load(&store, "ses_root_agents");

    let agent = |id: &str| session.agents.iter().find(|a| a.id == id).unwrap();
    let explore = agent("ses_agent_explore");
    assert_eq!(
        explore.spawned_by_tool_call.as_deref(),
        Some("toolu_sub_explore")
    );
    assert_eq!(explore.agent_type.as_deref(), Some("explore"));
    assert_eq!(explore.description.as_deref(), Some("Map the modules"));
    // The nested one is spawned by a call of its own parent, not the root's.
    let reader = agent("ses_agent_reader");
    assert_eq!(
        reader.spawned_by_tool_call.as_deref(),
        Some("toolu_sub_reader")
    );
    assert_eq!(reader.agent_type.as_deref(), Some("general"));
    assert_eq!(reader.description.as_deref(), Some("Read the manifest"));
}

#[test]
fn a_subagent_no_tool_call_names_keeps_its_parent_and_has_no_call_type_or_description() {
    let store = Store::fixture();

    let session = load(&store, "ses_root_agents");

    let loose = session
        .agents
        .iter()
        .find(|agent| agent.id == "ses_agent_loose")
        .unwrap();
    assert_eq!(loose.parent_id.as_deref(), Some("ses_root_agents"));
    assert_eq!(loose.spawned_by_tool_call, None);
    assert_eq!(loose.agent_type, None);
    assert_eq!(loose.description, None);
    // The root is no subagent: nothing spawned it.
    assert_eq!(session.agents[0].spawned_by_tool_call, None);
}

#[test]
fn a_subagent_has_its_own_calls_usage_timeline_and_cost() {
    let store = Store::fixture();

    let session = load(&store, "ses_root_agents");

    let reader = session
        .agents
        .iter()
        .find(|agent| agent.id == "ses_agent_reader")
        .unwrap();
    assert_eq!(reader.llm_calls, 1);
    assert_eq!(
        reader.usage,
        Usage {
            input: 40,
            output: 10,
            cache_read: 100,
            cache_write: 0
        }
    );
    assert_eq!(reader.recorded_cost, Some(0.001));
    assert_eq!(reader.model.as_deref(), Some("claude-haiku-5-5"));
    assert_eq!(reader.context.as_ref().map(|c| c.tokens), Some(140));
    assert!(matches!(
        reader.timeline.as_slice(),
        [
            TimelineEntry::Prompt { text, .. },
            TimelineEntry::Reply { .. }
        ] if text == "Read Cargo.toml."
    ));
    // The root's figures do not include its subagents'.
    assert_eq!(session.agents[0].recorded_cost, Some(0.02));
}

#[test]
fn a_session_with_a_missing_parent_is_loaded_as_a_root() {
    let store = Store::fixture();

    let session = load(&store, "ses_orphan");

    assert_eq!(session.id, "ses_orphan");
    assert_eq!(session.agents[0].parent_id, None);
    assert_eq!(session.cwd.as_deref(), Some("/Users/demo/code/other-app"));
}

#[test]
fn reasoning_tokens_count_as_output() {
    let store = Store::fixture();

    let agent = &load(&store, "ses_root_priced").agents[0];

    // The row says output 80 and reasoning 40.
    assert_eq!(
        agent.calls[0].usage,
        Usage {
            input: 120,
            output: 120,
            cache_read: 4000,
            cache_write: 300
        }
    );
}

#[test]
fn every_assistant_row_is_one_llm_call_with_its_own_model_and_dates() {
    let store = Store::fixture();

    let calls = &load(&store, "ses_root_priced").agents[0].calls;

    let summary: Vec<_> = calls
        .iter()
        .map(|c| {
            (
                c.model.as_deref().unwrap(),
                c.provider.as_deref().unwrap(),
                c.started_at.unwrap().timestamp_millis(),
                c.ended_at.map(|t| t.timestamp_millis()),
            )
        })
        .collect();
    assert_eq!(
        summary,
        [
            (
                "claude-sonnet-5-5",
                "anthropic",
                1790000002000,
                Some(1790000005000)
            ),
            (
                "claude-haiku-5-5",
                "anthropic",
                1790000009000,
                Some(1790000012000)
            ),
            // The row of a message still streaming: no end yet. The
            // unreadable row between them is not a call.
            ("claude-haiku-5-5", "anthropic", 1790000017000, None),
        ]
    );
}

#[test]
fn a_recorded_cost_of_zero_is_a_recorded_cost() {
    let store = Store::fixture();

    let agent = &load(&store, "ses_root_priced").agents[0];

    assert_eq!(
        agent.calls[1].recorded_cost,
        Some(RecordedCost {
            total: 0.0,
            by_kind: None
        })
    );
    // Every call that used a token has a cost: the agent's is complete.
    assert_eq!(agent.recorded_cost, Some(0.0123));
}

#[test]
fn an_agent_with_a_call_that_has_tokens_and_no_cost_is_not_recorded() {
    let store = Store::fixture();

    let agent = &load(&store, "ses_root_unpriced").agents[0];

    assert_eq!(agent.calls[0].recorded_cost, None);
    assert_eq!(
        agent.calls[1].recorded_cost,
        Some(RecordedCost {
            total: 0.0004,
            by_kind: None
        })
    );
    assert_eq!(
        agent.recorded_cost, None,
        "one unpriced call makes the whole agent estimated"
    );
}

#[test]
fn the_timeline_follows_the_message_rows_in_seq_order() {
    let store = Store::fixture();

    let timeline = &load(&store, "ses_root_priced").agents[0].timeline;

    let texts: Vec<(&str, &str)> = timeline
        .iter()
        .map(|entry| match entry {
            TimelineEntry::Prompt { text, .. } => ("prompt", text.as_str()),
            TimelineEntry::Reply { text, .. } => ("reply", text.as_str()),
            TimelineEntry::Thinking { text, .. } => ("thinking", text.as_str()),
            other => panic!("unexpected {other:?}"),
        })
        .collect();
    // The reasoning block with no text, the `idle`, `model-switched` and
    // unknown-type rows give nothing.
    assert_eq!(
        texts,
        [
            ("prompt", "Add a health endpoint."),
            ("thinking", "Plan the endpoint first."),
            ("reply", "I will add it to the router."),
            ("prompt", "Remember to run the tests."),
            ("prompt", "The date is Monday."),
            ("prompt", "Review the diff before answering."),
            ("reply", "Done."),
            ("prompt", "Now stream something."),
            ("reply", "Streaming"),
        ]
    );
}

#[test]
fn a_record_that_is_not_json_is_a_parse_issue_of_its_session_and_never_fatal() {
    let store = Store::fixture();

    let session = load(&store, "ses_root_priced");

    // The assistant row `msg_r10` holds `this data is not json`: line 11 of
    // the file (the session row, then its ten first messages).
    assert_eq!(session.issues.len(), 1, "{:?}", session.issues);
    assert_eq!(session.issues[0].file, "ses_root_priced");
    assert_eq!(session.issues[0].line, 11);
    assert_eq!(session.agents[0].llm_calls, 3);
}

#[test]
fn a_line_that_is_not_json_is_a_parse_issue_and_the_rest_is_read() {
    let session_row = r#"{"table":"session_v2","id":"ses_x","parent_id":null,"directory":"/Users/demo/x","time_created":1,"time_updated":1}"#;
    let message = r#"{"table":"session_message","id":"m1","session_id":"ses_x","type":"user","seq":1,"time_created":2,"time_updated":2,"data":"{\"time\":{\"created\":2},\"text\":\"hi\"}"}"#;
    let content = format!("{session_row}\n{{broken\n{message}\n");
    let file = SessionFile {
        relative_path: "ses_x".to_string(),
        content: content.into_bytes(),
        ..SessionFile::default()
    };

    let session = OpenCodeAdapter.parse_session(&[file]).unwrap();

    assert_eq!(session.issues.len(), 1);
    assert_eq!(session.issues[0].line, 2);
    assert_eq!(session.agents[0].timeline.len(), 1);
}

#[test]
fn a_file_that_does_not_start_with_a_session_row_is_not_a_session() {
    let message = r#"{"table":"session_message","id":"m1","session_id":"ses_x","type":"user","seq":1,"time_created":2,"time_updated":2,"data":"{}"}"#;
    let file = SessionFile {
        relative_path: "ses_x".to_string(),
        content: format!("{message}\n").into_bytes(),
        ..SessionFile::default()
    };

    let err = OpenCodeAdapter.parse_session(&[file]).unwrap_err();

    assert!(matches!(err, SourceError::NotASession(path) if path == Path::new("ses_x")));
}

/// The main agent of the fixture's tools session.
fn tools_agent(store: &Store) -> vibetrace_core::model::Agent {
    load(store, "ses_root_tools").agents.remove(0)
}

/// The Tool call entries of a Timeline: id, name, arguments, result.
fn timeline_tools(
    timeline: &[TimelineEntry],
) -> Vec<(&str, &str, &serde_json::Value, Option<&ToolResult>)> {
    timeline
        .iter()
        .filter_map(|entry| match entry {
            TimelineEntry::ToolCall {
                id,
                name,
                arguments,
                result,
                ..
            } => Some((id.as_str(), name.as_str(), arguments, result.as_ref())),
            _ => None,
        })
        .collect()
}

fn ms(date: Option<chrono::DateTime<chrono::Utc>>) -> Option<i64> {
    date.map(|d| d.timestamp_millis())
}

#[test]
fn a_completed_tool_shows_its_arguments_and_its_result() {
    let store = Store::fixture();

    let agent = tools_agent(&store);

    let tools = timeline_tools(&agent.timeline);
    let (id, name, arguments, result) = tools[0];
    assert_eq!((id, name), ("toolu_read1", "read"));
    assert_eq!(arguments, &serde_json::json!({"path": "Cargo.toml"}));
    assert_eq!(
        result,
        Some(&ToolResult {
            content: "[workspace]\nmembers = [\"crates/*\"]".to_string(),
            is_error: false
        })
    );
}

#[test]
fn a_failed_tool_shows_its_error_text_as_an_error_result() {
    let store = Store::fixture();

    let agent = tools_agent(&store);

    let tools = timeline_tools(&agent.timeline);
    let (id, name, arguments, result) = tools[1];
    assert_eq!((id, name), ("toolu_bash1", "bash"));
    assert_eq!(arguments, &serde_json::json!({"command": "cargo build"}));
    assert_eq!(
        result,
        Some(&ToolResult {
            content: "bash: cargo: command not found".to_string(),
            is_error: true
        })
    );
    assert!(agent.tool_calls[1].is_error);
    assert!(!agent.tool_calls[0].is_error);
}

#[test]
fn a_running_or_streaming_tool_has_no_result_yet() {
    let store = Store::fixture();

    let agent = tools_agent(&store);

    let tools = timeline_tools(&agent.timeline);
    let running = tools.iter().find(|t| t.0 == "toolu_grep1").unwrap();
    assert_eq!(running.2, &serde_json::json!({"pattern": "TODO"}));
    assert_eq!(running.3, None);
    // A streaming tool has only the text of its input so far.
    let streaming = tools.iter().find(|t| t.0 == "toolu_write1").unwrap();
    assert_eq!(streaming.2, &serde_json::json!("{\"path\":\"notes.t"));
    assert_eq!(streaming.3, None);
}

#[test]
fn a_tool_call_ends_when_its_tool_completed() {
    let store = Store::fixture();

    let agent = tools_agent(&store);

    let tools: Vec<_> = agent
        .tool_calls
        .iter()
        .map(|t| (t.id.as_str(), ms(t.started_at), ms(t.ended_at)))
        .collect();
    assert_eq!(
        tools,
        [
            ("toolu_read1", Some(1790000401500), Some(1790000402000)),
            ("toolu_bash1", Some(1790000402500), Some(1790000403000)),
            // The user's `shell` commands come next in file order.
            ("sh_status", Some(1790000406000), Some(1790000406500)),
            ("sh_watch", Some(1790000407000), None),
            // Not completed: no end yet.
            ("toolu_grep1", Some(1790000410100), None),
            ("toolu_write1", Some(1790000410300), None),
        ]
    );
}

#[test]
fn a_shell_command_the_user_ran_is_a_shell_tool_call_with_its_output() {
    let store = Store::fixture();

    let agent = tools_agent(&store);

    let tools = timeline_tools(&agent.timeline);
    let done = tools.iter().find(|t| t.0 == "sh_status").unwrap();
    assert_eq!(done.1, "shell");
    assert_eq!(
        done.2,
        &serde_json::json!({"command": "git status --short"})
    );
    assert_eq!(
        done.3,
        Some(&ToolResult {
            content: " M Cargo.toml\n".to_string(),
            is_error: false
        })
    );
    // Still running: no result yet.
    let running = tools.iter().find(|t| t.0 == "sh_watch").unwrap();
    assert_eq!(running.1, "shell");
    assert_eq!(running.3, None);
}

#[test]
fn a_completed_compaction_is_a_summary_and_a_running_or_failed_one_adds_nothing() {
    let store = Store::fixture();

    let agent = tools_agent(&store);

    let summaries: Vec<_> = agent
        .timeline
        .iter()
        .filter_map(|entry| match entry {
            TimelineEntry::CompactionSummary { timestamp, text } => {
                Some((ms(*timestamp), text.as_str()))
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        summaries,
        [(
            Some(1790000409000),
            "The user asked to check the build; cargo is missing."
        )]
    );
}

#[test]
fn a_completed_compaction_with_tokens_is_an_llm_call_with_its_model_and_cost() {
    let store = Store::fixture();

    let agent = tools_agent(&store);

    // The assistant row, the completed compaction, the streaming assistant
    // row; the failed compaction, which has tokens too, is not a call.
    assert_eq!(agent.llm_calls, 3);
    let compaction = &agent.calls[1];
    assert_eq!(compaction.model.as_deref(), Some("claude-haiku-5-5"));
    assert_eq!(compaction.provider.as_deref(), Some("anthropic"));
    assert_eq!(ms(compaction.started_at), Some(1790000409000));
    // Reasoning tokens count as output here too.
    assert_eq!(
        compaction.usage,
        Usage {
            input: 900,
            output: 160,
            cache_read: 0,
            cache_write: 0
        }
    );
    assert_eq!(
        compaction.recorded_cost,
        Some(RecordedCost {
            total: 0.003,
            by_kind: None
        })
    );
}

#[test]
fn a_completed_compaction_without_tokens_is_no_llm_call() {
    let session_row = r#"{"table":"session_v2","id":"ses_x","parent_id":null,"directory":"/Users/demo/x","time_created":1,"time_updated":1}"#;
    let message = r#"{"table":"session_message","id":"m1","session_id":"ses_x","type":"compaction","seq":1,"time_created":2,"time_updated":2,"data":"{\"time\":{\"created\":2},\"status\":\"completed\",\"reason\":\"manual\",\"summary\":\"Short.\",\"recent\":\"\"}"}"#;
    let file = SessionFile {
        relative_path: "ses_x".to_string(),
        content: format!("{session_row}\n{message}\n").into_bytes(),
        ..SessionFile::default()
    };

    let session = OpenCodeAdapter.parse_session(&[file]).unwrap();

    assert!(session.issues.is_empty(), "{:?}", session.issues);
    assert_eq!(session.agents[0].llm_calls, 0);
    assert_eq!(session.agents[0].timeline.len(), 1);
}

fn fork_agent(store: &Store) -> vibetrace_core::model::Agent {
    load(store, "ses_fork").agents.remove(0)
}

#[test]
fn a_fork_is_its_own_session() {
    let store = Store::fixture();

    let session = load(&store, "ses_fork");

    assert_eq!(session.id, "ses_fork");
    assert_eq!(session.agents.len(), 1);
    assert_eq!(session.agents[0].id, "ses_fork");
    assert_eq!(session.agents[0].parent_id, None);
    assert_eq!(
        session.cwd.as_deref(),
        Some("/Users/demo/code/opencode-app")
    );
}

#[test]
fn rows_copied_by_a_fork_are_not_llm_calls_and_add_no_cost() {
    let store = Store::fixture();

    let agent = fork_agent(&store);

    // The fork copied an assistant row of 0.0123 USD and 4 500 tokens; only
    // its own reply counts.
    assert_eq!(agent.llm_calls, 1);
    assert_eq!(agent.calls.len(), 1);
    assert_eq!(ms(agent.calls[0].started_at), Some(1790000602000));
    assert_eq!(
        agent.usage,
        Usage {
            input: 50,
            output: 25,
            cache_read: 4300,
            cache_write: 0
        }
    );
    assert_eq!(agent.recorded_cost, Some(0.002));
}

#[test]
fn the_timeline_of_a_fork_starts_at_the_fork() {
    let store = Store::fixture();

    let agent = fork_agent(&store);

    let texts: Vec<(&str, &str)> = agent
        .timeline
        .iter()
        .map(|entry| match entry {
            TimelineEntry::Prompt { text, .. } => ("prompt", text.as_str()),
            TimelineEntry::Reply { text, .. } => ("reply", text.as_str()),
            other => panic!("unexpected {other:?}"),
        })
        .collect();
    // The copied prompt, reply, thinking and `shell` command are left out.
    assert_eq!(
        texts,
        [
            ("prompt", "Use a JSON body instead."),
            ("reply", "The endpoint now answers with JSON.")
        ]
    );
    assert!(agent.tool_calls.is_empty());
    assert_eq!(ms(agent.started_at), Some(1790000601000));
}

#[test]
fn rows_copied_by_a_fork_stay_in_its_raw_lines() {
    let store = Store::fixture();

    let read = OpenCodeAdapter
        .read_session(store.root(), "ses_fork")
        .unwrap();

    let content = String::from_utf8(read.files[0].content.clone()).unwrap();
    for id in ["msg_f01", "msg_f02", "msg_f03", "msg_f04", "msg_f05"] {
        assert!(content.contains(id), "{id} is missing from the raw lines");
    }
    assert_eq!(read.files[0].fingerprint.size, 5);
}

#[test]
fn a_row_created_at_the_session_creation_is_not_a_copy() {
    let session_row = r#"{"table":"session_v2","id":"ses_x","parent_id":null,"directory":"/Users/demo/x","time_created":1000,"time_updated":1000}"#;
    let message = |id: &str, created: i64, text: &str| {
        format!(
            r#"{{"table":"session_message","id":"{id}","session_id":"ses_x","type":"user","seq":1,"time_created":{created},"time_updated":{created},"data":"{{\"time\":{{\"created\":{created}}},\"text\":\"{text}\"}}"}}"#
        )
    };
    let content = format!(
        "{session_row}\n{}\n{}\n",
        message("m1", 999, "copied"),
        message("m2", 1000, "own")
    );
    let file = SessionFile {
        relative_path: "ses_x".to_string(),
        content: content.into_bytes(),
        ..SessionFile::default()
    };

    let session = OpenCodeAdapter.parse_session(&[file]).unwrap();

    let texts: Vec<&str> = session.agents[0]
        .timeline
        .iter()
        .map(|entry| match entry {
            TimelineEntry::Prompt { text, .. } => text.as_str(),
            other => panic!("unexpected {other:?}"),
        })
        .collect();
    assert_eq!(texts, ["own"]);
}

// --- The Agent turn (ADR 0048): the synthetic sessions of
// `fixtures/turns/opencode/turns.sql`, one per end or continuation fact ---

fn turns_store() -> Store {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/turns/opencode/turns.sql");
    Store::from_sql(&fs::read_to_string(path).unwrap())
}

#[test]
fn the_main_agent_turn_follows_the_last_fact_of_its_session() {
    let store = turns_store();
    let cases = [
        // `finish` of `stop`, then an `idle` row.
        ("ses_turn_ended", Some(AgentTurn::Ended)),
        // A message with no `completed`, after a `tool-calls` one.
        ("ses_turn_in_progress", Some(AgentTurn::InProgress)),
        // Text in the middle of a turn: `finish` of `tool-calls`.
        ("ses_turn_mid_text", Some(AgentTurn::InProgress)),
        // `finish` of `error`.
        ("ses_turn_error", Some(AgentTurn::Ended)),
        // An interruption: `finish` of `error`, an `aborted` error.
        ("ses_turn_interrupted", Some(AgentTurn::Ended)),
        // A Prompt after an end of turn.
        ("ses_turn_prompt", Some(AgentTurn::InProgress)),
    ];

    for (reference, expected) in cases {
        let session = load(&store, reference);

        assert_eq!(session.issues, Vec::new(), "{reference}");
        assert_eq!(session.main_agent().unwrap().turn, expected, "{reference}");
    }
}

#[test]
fn an_idle_row_ends_the_turn_and_one_with_an_unknown_outcome_does_not() {
    let session_row = r#"{"table":"session_v2","id":"ses_x","parent_id":null,"directory":"/Users/demo/x","time_created":1,"time_updated":1}"#;
    let user = r#"{"table":"session_message","id":"m1","session_id":"ses_x","type":"user","seq":1,"time_created":2,"time_updated":2,"data":"{\"time\":{\"created\":2},\"text\":\"hi\"}"}"#;
    let idle = |outcome: &str| {
        format!(
            r#"{{"table":"session_message","id":"m2","session_id":"ses_x","type":"idle","seq":2,"time_created":3,"time_updated":3,"data":"{{\"time\":{{\"created\":3}},\"outcome\":\"{outcome}\"}}"}}"#
        )
    };
    let turn_after = |outcome: &str| {
        let file = SessionFile {
            relative_path: "ses_x".to_string(),
            content: format!("{session_row}\n{user}\n{}\n", idle(outcome)).into_bytes(),
            ..SessionFile::default()
        };
        OpenCodeAdapter.parse_session(&[file]).unwrap().agents[0].turn
    };

    assert_eq!(turn_after("succeeded"), Some(AgentTurn::Ended));
    assert_eq!(turn_after("failed"), Some(AgentTurn::Ended));
    // A value this adapter does not know is no fact: the Prompt stands.
    assert_eq!(turn_after("a-future-outcome"), Some(AgentTurn::InProgress));
}

#[test]
fn loads_the_sessions_of_the_agent_turn() {
    let store = turns_store();

    let sessions: Vec<Session> = store
        .discover()
        .iter()
        .map(|found| load(&store, &found.reference))
        .collect();

    insta::assert_yaml_snapshot!(sessions);
}

// --- The real fixture (anonymised from a session of the maintainer's own
// `opencode.db` by the `anonymise-trace` skill) ---

fn real_store() -> Store {
    Store::from_sql(&fixture_sql("real-session.sql"))
}

#[test]
fn loads_the_real_fixture_database() {
    let store = real_store();

    let sessions: Vec<Session> = store
        .discover()
        .iter()
        .map(|found| load(&store, &found.reference))
        .collect();

    insta::assert_yaml_snapshot!(sessions);
}

#[test]
fn the_real_fixture_is_one_session_with_one_subagent_spawned_by_its_subagent_tool_call() {
    let store = real_store();

    let found = store.discover();
    let session = load(&store, "ses_eca9d340dffeYAQbLGdj5EybWf");

    // The child session is a Subagent, never a session of its own.
    assert_eq!(references(&found), ["ses_eca9d340dffeYAQbLGdj5EybWf"]);
    assert_eq!(session.agents.len(), 2);
    let child = &session.agents[1];
    assert_eq!(child.id, "ses_eca9c6154ffefqdgXyNN3ObI5i");
    assert_eq!(
        child.parent_id.as_deref(),
        Some("ses_eca9d340dffeYAQbLGdj5EybWf")
    );
    assert_eq!(
        child.spawned_by_tool_call.as_deref(),
        Some("toolu_01Hd83hT1PzpkZDEZSbUkUWh")
    );
    assert_eq!(child.agent_type.as_deref(), Some("general"));
}

#[test]
fn the_real_fixtures_calls_carry_the_tokens_and_costs_opencode_recorded() {
    let store = real_store();

    let session = load(&store, "ses_eca9d340dffeYAQbLGdj5EybWf");

    // Sums of the real rows (`json_extract` over `session_message` in the
    // original database), reasoning added to output; the root used two
    // models, the subagent one.
    let main = &session.agents[0];
    let models: Vec<_> = main.calls.iter().map(|c| c.model.as_deref()).collect();
    assert_eq!(
        models,
        [
            Some("claude-sonnet-5-5"),
            Some("claude-haiku-5-5"),
            Some("claude-haiku-5-5")
        ]
    );
    assert_eq!(
        main.calls
            .iter()
            .map(|c| c.usage)
            .fold(Usage::default(), sum),
        Usage {
            input: 10,
            output: 1113,
            cache_read: 56111,
            cache_write: 69824
        }
    );
    assert_eq!(main.recorded_cost, Some(0.040679335));
    let child = &session.agents[1];
    assert_eq!(
        child
            .calls
            .iter()
            .map(|c| c.usage)
            .fold(Usage::default(), sum),
        Usage {
            input: 14,
            output: 1480,
            cache_read: 195921,
            cache_write: 61552
        }
    );
    assert_eq!(child.recorded_cost, Some(0.01039461));
}

fn sum(total: Usage, usage: Usage) -> Usage {
    Usage {
        input: total.input + usage.input,
        output: total.output + usage.output,
        cache_read: total.cache_read + usage.cache_read,
        cache_write: total.cache_write + usage.cache_write,
    }
}
