//! Snapshot tests on the omp fixtures.
//!
//! First run or intended change: `cargo insta review` to accept the new
//! snapshot (install once with `cargo install cargo-insta`).

use std::fs;
use std::path::{Path, PathBuf};

use vibetrace_core::SourceAdapter;
use vibetrace_core::claude_code::ClaudeCodeAdapter;
use vibetrace_core::omp::OmpAdapter;
use vibetrace_core::source::{SessionFile, SourceError};

fn fixtures_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/omp/sessions")
}

/// Reads every session file of `main` (main file first) into `SessionFile`s,
/// exactly as the default `load_session` would, so a test can feed them to
/// `parse_session` in a different order.
fn read_session_files(main: &Path) -> Vec<SessionFile> {
    let base = main.parent().unwrap();
    OmpAdapter
        .session_files(main)
        .unwrap()
        .into_iter()
        .map(|path| {
            let content = fs::read(&path).unwrap();
            let relative_path = path
                .strip_prefix(base)
                .unwrap()
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            SessionFile {
                relative_path,
                content,
            }
        })
        .collect()
}

#[test]
fn parse_session_is_independent_of_subagent_file_order() {
    for main_path in [
        fixtures_root().join(
            "-Users-demo-code-omp-app/2026-09-20T10-00-00-000Z_01a0d900-1a2b-7000-8000-0a0b0c0d0e0f.jsonl",
        ),
        fixtures_root().join(
            "-Users-demo-code-real-omp-session/2026-09-25T15-31-38-695Z_01a0d931-8e47-76b9-bc48-30070a3bd400.jsonl",
        ),
    ] {
        let expected = OmpAdapter.load_session(&main_path).unwrap();

        let mut files = read_session_files(&main_path);
        let main_file = files.remove(0);
        files.reverse();
        let mut reordered = vec![main_file];
        reordered.extend(files);

        let actual = OmpAdapter.parse_session(&reordered).unwrap();
        assert_eq!(
            actual, expected,
            "reordering the subagent files must not change the parsed session ({main_path:?})"
        );
    }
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
        [
            "2026-09-20T10-00-00-000Z_01a0d900-1a2b-7000-8000-0a0b0c0d0e0f.jsonl",
            "2026-09-25T15-31-38-695Z_01a0d931-8e47-76b9-bc48-30070a3bd400.jsonl",
        ]
    );
}

#[test]
fn loads_session_with_subagent_tree() {
    let path = fixtures_root().join(
        "-Users-demo-code-omp-app/2026-09-20T10-00-00-000Z_01a0d900-1a2b-7000-8000-0a0b0c0d0e0f.jsonl",
    );
    let session = OmpAdapter.load_session(&path).unwrap();

    insta::assert_yaml_snapshot!(session);
}

#[test]
fn loads_real_anonymized_session() {
    let path = fixtures_root().join(
        "-Users-demo-code-real-omp-session/2026-09-25T15-31-38-695Z_01a0d931-8e47-76b9-bc48-30070a3bd400.jsonl",
    );
    let session = OmpAdapter.load_session(&path).unwrap();

    assert!(
        session.issues.is_empty(),
        "expected no ParseIssue on the real fixture, got {:?}",
        session.issues
    );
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

#[test]
fn orphaned_subagent_attaches_to_the_main_agent_and_records_a_parse_issue() {
    let dir = std::env::temp_dir().join("vibetrace-omp-orphan-test");
    let _ = fs::remove_dir_all(&dir);
    let stem = "2026-09-21T10-00-00-000Z_orphan-test";
    let subagent_dir = dir.join(stem);
    fs::create_dir_all(&subagent_dir).unwrap();

    let main_path = dir.join(format!("{stem}.jsonl"));
    fs::write(
        &main_path,
        "{\"type\":\"session\",\"version\":3,\"id\":\"main-agent\",\"cwd\":\"/tmp\"}\n",
    )
    .unwrap();

    // "Ghost.Child" is a top-level file (directly under `<stem>/`) whose
    // computed parent, "Ghost", was never loaded: no `Ghost.jsonl` exists.
    fs::write(
        subagent_dir.join("Ghost.Child.jsonl"),
        "{\"type\":\"session\",\"version\":3,\"id\":\"whatever\"}\n\
         {\"type\":\"message\",\"id\":\"m1\",\"timestamp\":\"2026-09-21T10:00:01.000Z\",\"message\":{\"role\":\"assistant\",\"model\":\"m\",\"usage\":{\"input\":1,\"output\":1,\"cacheRead\":0,\"cacheWrite\":0}}}\n",
    )
    .unwrap();

    let session = OmpAdapter.load_session(&main_path).unwrap();
    fs::remove_dir_all(&dir).unwrap();

    let orphan = session
        .agents
        .iter()
        .find(|a| a.id == "Ghost.Child")
        .expect("orphaned subagent must still be loaded");
    assert_eq!(orphan.parent_id.as_deref(), Some("main-agent"));
    assert_eq!(orphan.description.as_deref(), Some("Child"));
    assert_eq!(session.issues.len(), 1);
    assert!(session.issues[0].message.contains("Ghost"));
}

#[test]
fn subagent_without_a_session_header_is_loaded_and_records_a_parse_issue() {
    let dir = std::env::temp_dir().join("vibetrace-omp-headerless-test");
    let _ = fs::remove_dir_all(&dir);
    let stem = "2026-09-21T11-00-00-000Z_headerless-test";
    let subagent_dir = dir.join(stem);
    fs::create_dir_all(&subagent_dir).unwrap();

    let main_path = dir.join(format!("{stem}.jsonl"));
    fs::write(
        &main_path,
        "{\"type\":\"session\",\"version\":3,\"id\":\"main-agent\",\"cwd\":\"/tmp\"}\n",
    )
    .unwrap();

    // A subagent file with a message but no `{"type":"session",...}` line.
    fs::write(
        subagent_dir.join("NoHeader.jsonl"),
        "{\"type\":\"message\",\"id\":\"m1\",\"timestamp\":\"2026-09-21T11:00:01.000Z\",\"message\":{\"role\":\"assistant\",\"model\":\"m\",\"usage\":{\"input\":1,\"output\":1,\"cacheRead\":0,\"cacheWrite\":0}}}\n",
    )
    .unwrap();

    let session = OmpAdapter.load_session(&main_path).unwrap();
    fs::remove_dir_all(&dir).unwrap();

    let agent = session
        .agents
        .iter()
        .find(|a| a.id == "NoHeader")
        .expect("a headerless subagent must still be loaded");
    assert_eq!(agent.parent_id.as_deref(), Some("main-agent"));
    assert_eq!(agent.llm_calls, 1);
    assert_eq!(session.issues.len(), 1);
    assert_eq!(session.issues[0].file, "NoHeader.jsonl");
}
