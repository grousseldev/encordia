//! Snapshot tests on the Copilot CLI fixtures.
//!
//! First run or intended change: `cargo insta review` to accept the new
//! snapshot (install once with `cargo install cargo-insta`).

use std::path::PathBuf;

use encordia_core::SourceAdapter;
use encordia_core::copilot::CopilotAdapter;
use encordia_core::model::SourceKind;
use encordia_core::source::{SessionFile, SourceError};

fn fixtures_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/copilot")
}

#[test]
fn loads_real_anonymized_session() {
    let main = fixtures_root().join("real-session/events.jsonl");
    let session = CopilotAdapter
        .read_session(&fixtures_root(), &main.to_string_lossy())
        .unwrap()
        .parse(&CopilotAdapter)
        .unwrap();

    assert!(
        session.issues.is_empty(),
        "expected no ParseIssue on the real fixture, got {:?}",
        session.issues
    );
    assert_eq!(session.source, SourceKind::Copilot);
    assert_eq!(session.agents.len(), 2);
    let sub = &session.agents[1];
    assert_eq!(
        sub.parent_id.as_deref(),
        Some(session.agents[0].id.as_str())
    );
    assert_eq!(
        sub.spawned_by_tool_call.as_deref(),
        Some("call_bbb02eea890745dead1c28807b46a7e8")
    );
    assert_eq!(sub.agent_type.as_deref(), Some("general-purpose"));
    assert_eq!(sub.llm_calls, 1);
    assert_eq!(sub.model.as_deref(), Some("mai-code-2-flash"));
    insta::assert_yaml_snapshot!(session);
}

#[test]
fn discovers_one_session_per_directory_with_an_events_file() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("a-session")).unwrap();
    std::fs::write(dir.path().join("a-session/events.jsonl"), "").unwrap();
    std::fs::create_dir_all(dir.path().join("stray")).unwrap();

    let sessions = CopilotAdapter.discover(dir.path()).unwrap();

    assert_eq!(sessions.len(), 1);
    assert!(sessions[0].reference.ends_with("a-session/events.jsonl"));
}

#[test]
fn a_file_whose_first_event_is_not_session_start_is_not_a_session() {
    let file = SessionFile {
        relative_path: "events.jsonl".to_string(),
        content: b"{\"type\":\"user.message\",\"data\":{\"content\":\"hi\"}}\n".to_vec(),
        ..SessionFile::default()
    };

    let err = CopilotAdapter.parse_session(&[file]).unwrap_err();

    assert!(matches!(err, SourceError::NotASession(_)), "{err:?}");
}

#[test]
fn a_missing_session_store_has_no_session_and_is_not_an_error() {
    let dir = tempfile::tempdir().unwrap();

    let sessions = CopilotAdapter
        .discover(&dir.path().join("nowhere"))
        .unwrap();

    assert!(sessions.is_empty());
}

fn load_synthetic(name: &str) -> encordia_core::model::Session {
    let main = fixtures_root().join(name).join("events.jsonl");
    CopilotAdapter
        .read_session(&fixtures_root(), &main.to_string_lossy())
        .unwrap()
        .parse(&CopilotAdapter)
        .unwrap()
}

#[test]
fn an_unknown_event_type_is_ignored_without_a_parse_issue() {
    let session = load_synthetic("synthetic-unknown-event");

    assert!(session.issues.is_empty(), "{:?}", session.issues);
    insta::assert_yaml_snapshot!(session);
}

#[test]
fn a_broken_line_is_a_parse_issue_and_the_rest_of_the_session_is_read() {
    let session = load_synthetic("synthetic-broken-line");

    assert_eq!(session.issues.len(), 1, "{:?}", session.issues);
    assert_eq!(session.issues[0].line, 3);
    insta::assert_yaml_snapshot!(session);
}

#[test]
fn a_model_unknown_to_litellm_is_kept_as_it_is() {
    let session = load_synthetic("synthetic-unknown-model");

    assert!(session.issues.is_empty(), "{:?}", session.issues);
    assert_eq!(
        session.agents[0].calls[0].model.as_deref(),
        Some("no-such-model-9")
    );
    insta::assert_yaml_snapshot!(session);
}

fn main_agent_turn(fixture: &str) -> Option<encordia_core::model::AgentTurn> {
    let main = fixtures_root().join(fixture).join("events.jsonl");
    let session = CopilotAdapter
        .read_session(&fixtures_root(), &main.to_string_lossy())
        .unwrap()
        .parse(&CopilotAdapter)
        .unwrap();
    session.main_agent().unwrap().turn
}

#[test]
fn the_agent_turn_follows_the_last_fact_of_the_session() {
    use encordia_core::model::AgentTurn::{Ended, InProgress};

    assert_eq!(
        main_agent_turn("synthetic-agent-turn-in-progress"),
        Some(InProgress)
    );
    assert_eq!(main_agent_turn("real-session"), Some(Ended));
    assert_eq!(main_agent_turn("synthetic-agent-turn-aborted"), Some(Ended));
    assert_eq!(main_agent_turn("synthetic-agent-turn-errored"), Some(Ended));
    assert_eq!(main_agent_turn("synthetic-agent-turn-unknown"), None);
}

#[test]
fn a_known_event_whose_data_does_not_read_is_a_parse_issue_on_its_line() {
    let session = load_synthetic("synthetic-unreadable-data");

    assert_eq!(session.issues.len(), 1, "{:?}", session.issues);
    assert_eq!(session.issues[0].line, 4);
    assert_eq!(session.agents[0].llm_calls, 1);
}
