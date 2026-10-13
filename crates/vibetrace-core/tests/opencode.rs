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
use vibetrace_core::model::{RecordedCost, Session, SourceKind, TimelineEntry, Usage};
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

    // `ses_orphan`'s parent does not exist: it is a root, so no session is lost.
    assert_eq!(
        references(&sessions),
        ["ses_root_priced", "ses_root_unpriced", "ses_orphan"]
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
    assert_eq!(session.agents.len(), 1, "descendants are not agents yet");
    assert_eq!(session.agents[0].id, "ses_root_priced");
    assert_eq!(session.agents[0].parent_id, None);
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
