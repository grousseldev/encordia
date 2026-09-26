//! Snapshot tests on the omp fixtures.
//!
//! First run or intended change: `cargo insta review` to accept the new
//! snapshot (install once with `cargo install cargo-insta`).

use std::path::PathBuf;

use vibetrace_core::SourceAdapter;
use vibetrace_core::claude_code::ClaudeCodeAdapter;
use vibetrace_core::omp::OmpAdapter;
use vibetrace_core::source::SourceError;

fn fixtures_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/omp/sessions")
}

#[test]
fn discovers_the_top_level_session_but_not_the_subagent_directory() {
    let sessions = OmpAdapter.discover(&fixtures_root()).unwrap();
    let names: Vec<String> = sessions
        .iter()
        .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        names,
        ["2026-09-20T10-00-00-000Z_01a0d900-1a2b-7000-8000-0a0b0c0d0e0f.jsonl"]
    );
}

#[test]
fn loads_a_single_agent_session() {
    let path = fixtures_root().join(
        "-Users-demo-code-omp-app/2026-09-20T10-00-00-000Z_01a0d900-1a2b-7000-8000-0a0b0c0d0e0f.jsonl",
    );
    let session = OmpAdapter.load_session(&path).unwrap();

    insta::assert_yaml_snapshot!(session);
}

#[test]
fn omp_adapter_rejects_a_claude_code_file() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(
        "../../fixtures/claude-code/projects/-Users-demo-code-demo-app/0f6c2a4e-1111-4c2b-9d3e-5a6b7c8d9e0f.jsonl",
    );

    let err = OmpAdapter.load_session(&path).unwrap_err();

    assert!(matches!(err, SourceError::NotASession(rejected) if rejected == path));
}

#[test]
fn claude_code_adapter_rejects_an_omp_file() {
    let path = fixtures_root().join(
        "-Users-demo-code-omp-app/2026-09-20T10-00-00-000Z_01a0d900-1a2b-7000-8000-0a0b0c0d0e0f.jsonl",
    );

    let err = ClaudeCodeAdapter.load_session(&path).unwrap_err();

    assert!(matches!(err, SourceError::NotASession(rejected) if rejected == path));
}
