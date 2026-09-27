//! Snapshot tests on the Claude Code fixtures.
//!
//! First run or intended change: `cargo insta review` to accept the new
//! snapshot (install once with `cargo install cargo-insta`).

use std::fs;
use std::path::Path;
use std::path::PathBuf;

use vibetrace_core::SourceAdapter;
use vibetrace_core::claude_code::ClaudeCodeAdapter;
use vibetrace_core::source::SessionFile;

fn fixtures_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/claude-code/projects")
}

/// Reads every session file of `main` (main file first) into `SessionFile`s,
/// exactly as the default `load_session` would, so a test can feed them to
/// `parse_session` in a different order.
fn read_session_files(main: &Path) -> Vec<SessionFile> {
    let base = main.parent().unwrap();
    ClaudeCodeAdapter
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
        fixtures_root()
            .join("-Users-demo-code-demo-app/0f6c2a4e-1111-4c2b-9d3e-5a6b7c8d9e0f.jsonl"),
        fixtures_root()
            .join("-Users-demo-code-real-session/91dd56c7-56fb-47d4-a6d2-90c6871099f8.jsonl"),
    ] {
        let expected = ClaudeCodeAdapter.load_session(&main_path).unwrap();

        let mut files = read_session_files(&main_path);
        let main_file = files.remove(0);
        files.reverse();
        let mut reordered = vec![main_file];
        reordered.extend(files);

        let actual = ClaudeCodeAdapter.parse_session(&reordered).unwrap();
        assert_eq!(
            actual, expected,
            "reordering the subagent files must not change the parsed session ({main_path:?})"
        );
    }
}

#[test]
fn discovers_sessions_but_not_subagent_files() {
    let sessions = ClaudeCodeAdapter.discover(&fixtures_root()).unwrap();
    let names: Vec<String> = sessions
        .iter()
        .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        names,
        [
            "0f6c2a4e-1111-4c2b-9d3e-5a6b7c8d9e0f.jsonl",
            "91dd56c7-56fb-47d4-a6d2-90c6871099f8.jsonl",
        ]
    );
}

#[test]
fn loads_session_with_subagent() {
    let path = fixtures_root()
        .join("-Users-demo-code-demo-app/0f6c2a4e-1111-4c2b-9d3e-5a6b7c8d9e0f.jsonl");
    let session = ClaudeCodeAdapter.load_session(&path).unwrap();

    insta::assert_yaml_snapshot!(session);
}

#[test]
fn loads_real_anonymized_session() {
    let path = fixtures_root()
        .join("-Users-demo-code-real-session/91dd56c7-56fb-47d4-a6d2-90c6871099f8.jsonl");
    let session = ClaudeCodeAdapter.load_session(&path).unwrap();

    assert!(
        session.issues.is_empty(),
        "expected no ParseIssue on the real fixture, got {:?}",
        session.issues
    );
    insta::assert_yaml_snapshot!(session);
}

/// Every file under `dir`, at any depth (subagents live one level deeper
/// than session files, hence the recursion instead of `discover`'s two
/// fixed levels).
fn collect_files(dir: &Path, files: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            collect_files(&path, files);
        } else {
            files.push(path);
        }
    }
}

/// A fixture must never contain a real home directory: only `demo` is
/// allowed as the user name under `/Users/…` or `/home/…`.
fn find_leaked_home_path(text: &str) -> Option<&str> {
    for prefix in ["/Users/", "/home/"] {
        let mut rest = text;
        while let Some(pos) = rest.find(prefix) {
            let after = &rest[pos + prefix.len()..];
            let name_len = after
                .find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '-'))
                .unwrap_or(after.len());
            let name = &after[..name_len];
            if !name.is_empty() && name != "demo" {
                let end = pos + prefix.len() + name_len;
                return Some(&rest[pos..end]);
            }
            rest = &rest[pos + prefix.len()..];
        }
    }
    None
}

#[test]
fn fixtures_never_leak_a_real_home_path() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures");
    let mut files = Vec::new();
    collect_files(&root, &mut files);
    assert!(!files.is_empty(), "expected fixture files under {root:?}");

    for file in files {
        let content = fs::read_to_string(&file).unwrap();
        if let Some(leaked) = find_leaked_home_path(&content) {
            panic!("{} leaks a real home path: {leaked:?}", file.display());
        }
    }
}
