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
