//! Snapshot tests on the Claude Code fixtures.
//!
//! First run or intended change: `cargo insta review` to accept the new
//! snapshot (install once with `cargo install cargo-insta`).

use std::path::PathBuf;

use vibetrace_core::SourceAdapter;
use vibetrace_core::claude_code::ClaudeCodeAdapter;

fn fixtures_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/claude-code/projects")
}

#[test]
fn discovers_sessions_but_not_subagent_files() {
    let sessions = ClaudeCodeAdapter.discover(&fixtures_root()).unwrap();
    let names: Vec<String> = sessions
        .iter()
        .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["0f6c2a4e-1111-4c2b-9d3e-5a6b7c8d9e0f.jsonl"]);
}

#[test]
fn loads_session_with_subagent() {
    let path = fixtures_root()
        .join("-Users-demo-code-demo-app/0f6c2a4e-1111-4c2b-9d3e-5a6b7c8d9e0f.jsonl");
    let session = ClaudeCodeAdapter.load_session(&path).unwrap();

    insta::assert_yaml_snapshot!(session);
}
