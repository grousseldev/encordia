//! Snapshot tests on the omp fixtures.
//!
//! First run or intended change: `cargo insta review` to accept the new
//! snapshot (install once with `cargo install cargo-insta`).

use std::fs;
use std::path::{Path, PathBuf};

use vibetrace_core::SourceAdapter;
use vibetrace_core::claude_code::ClaudeCodeAdapter;
use vibetrace_core::model::{AgentTurn, Session, TimelineEntry, ToolResult};
use vibetrace_core::omp::OmpAdapter;
use vibetrace_core::source::{SessionFile, SourceError};

fn fixtures_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/omp/sessions")
}

/// Reads the session whose main file is `main` (read, then parse).
fn load(adapter: &dyn SourceAdapter, main: &Path) -> Result<Session, SourceError> {
    adapter
        .read_session(main.parent().unwrap(), &main.to_string_lossy())?
        .parse(adapter)
}

/// Reads every session file of `main` (main file first) into `SessionFile`s,
/// so a test can feed them to `parse_session` in a different order.
fn read_session_files(main: &Path) -> Vec<SessionFile> {
    OmpAdapter
        .read_session(main.parent().unwrap(), &main.to_string_lossy())
        .unwrap()
        .files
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
        let expected = load(&OmpAdapter, &main_path).unwrap();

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
        .map(|s| {
            let path = Path::new(&s.reference);
            path.file_name().unwrap().to_string_lossy().into_owned()
        })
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
    let session = load(&OmpAdapter, &path).unwrap();

    insta::assert_yaml_snapshot!(session);
}

#[test]
fn loads_real_anonymized_session() {
    let path = fixtures_root().join(
        "-Users-demo-code-real-omp-session/2026-09-25T15-31-38-695Z_01a0d931-8e47-76b9-bc48-30070a3bd400.jsonl",
    );
    let session = load(&OmpAdapter, &path).unwrap();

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

    let err = load(&OmpAdapter, &path).unwrap_err();

    assert!(matches!(err, SourceError::NotASession(rejected) if rejected == path));
}

#[test]
fn claude_code_adapter_rejects_an_omp_file() {
    let path = fixtures_root().join(
        "-Users-demo-code-omp-app/2026-09-20T10-00-00-000Z_01a0d900-1a2b-7000-8000-0a0b0c0d0e0f.jsonl",
    );

    let err = load(&ClaudeCodeAdapter, &path).unwrap_err();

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

    let session = load(&OmpAdapter, &main_path).unwrap();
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

    let session = load(&OmpAdapter, &main_path).unwrap();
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

/// Writes a small synthetic session file (no subagents) to a fresh
/// temporary directory and loads it, spec #54/#57. `name` must be unique
/// per test so tests running in parallel never share a directory.
fn load_synthetic_session(name: &str, lines: &str) -> Session {
    let dir = std::env::temp_dir().join(format!("vibetrace-omp-{name}"));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let main_path = dir.join("main.jsonl");
    fs::write(&main_path, lines).unwrap();
    let session = load(&OmpAdapter, &main_path).unwrap();
    fs::remove_dir_all(&dir).unwrap();
    session
}

#[test]
fn timeline_follows_file_order_across_prompt_reply_thinking_and_tool_call() {
    let session = load_synthetic_session(
        "order",
        "{\"type\":\"session\",\"version\":3,\"id\":\"main-agent\",\"cwd\":\"/tmp\"}\n\
         {\"type\":\"message\",\"id\":\"u1\",\"timestamp\":\"2026-01-01T00:00:00Z\",\"message\":{\"role\":\"user\",\"content\":\"do the thing\"}}\n\
         {\"type\":\"message\",\"id\":\"a1\",\"parentId\":\"u1\",\"timestamp\":\"2026-01-01T00:00:01Z\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"thinking\",\"thinking\":\"let me think\"},{\"type\":\"text\",\"text\":\"ok, doing it\"},{\"type\":\"toolCall\",\"id\":\"t1\",\"name\":\"bash\",\"arguments\":{\"command\":\"ls\"}}]}}\n\
         {\"type\":\"message\",\"id\":\"tr1\",\"parentId\":\"a1\",\"timestamp\":\"2026-01-01T00:00:02Z\",\"message\":{\"role\":\"toolResult\",\"toolCallId\":\"t1\",\"toolName\":\"bash\",\"content\":\"file1\\nfile2\"}}\n",
    );

    let timeline = &session.agents[0].timeline;
    assert_eq!(
        timeline,
        &[
            TimelineEntry::Prompt {
                timestamp: Some("2026-01-01T00:00:00Z".parse().unwrap()),
                text: "do the thing".to_string(),
            },
            TimelineEntry::Thinking {
                timestamp: Some("2026-01-01T00:00:01Z".parse().unwrap()),
                text: "let me think".to_string(),
            },
            TimelineEntry::Reply {
                timestamp: Some("2026-01-01T00:00:01Z".parse().unwrap()),
                text: "ok, doing it".to_string(),
            },
            TimelineEntry::ToolCall {
                timestamp: Some("2026-01-01T00:00:01Z".parse().unwrap()),
                id: "t1".to_string(),
                name: "bash".to_string(),
                arguments: serde_json::json!({"command": "ls"}),
                result: Some(ToolResult {
                    content: "file1\nfile2".to_string(),
                    is_error: false,
                }),
            },
        ]
    );
}

#[test]
fn empty_thinking_after_trim_is_excluded_from_the_timeline() {
    let session = load_synthetic_session(
        "empty-thinking",
        "{\"type\":\"session\",\"version\":3,\"id\":\"main-agent\",\"cwd\":\"/tmp\"}\n\
         {\"type\":\"message\",\"id\":\"a1\",\"timestamp\":\"2026-01-01T00:00:00Z\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"thinking\",\"thinking\":\"   \\n  \"},{\"type\":\"text\",\"text\":\"answer\"}]}}\n",
    );

    let timeline = &session.agents[0].timeline;
    assert_eq!(
        timeline,
        &[TimelineEntry::Reply {
            timestamp: Some("2026-01-01T00:00:00Z".parse().unwrap()),
            text: "answer".to_string(),
        }]
    );
}

#[test]
fn a_developer_message_gives_no_timeline_entry() {
    let session = load_synthetic_session(
        "developer",
        "{\"type\":\"session\",\"version\":3,\"id\":\"main-agent\",\"cwd\":\"/tmp\"}\n\
         {\"type\":\"message\",\"id\":\"d1\",\"timestamp\":\"2026-01-01T00:00:00Z\",\"message\":{\"role\":\"developer\",\"content\":\"synthetic notice, ignored\"}}\n\
         {\"type\":\"message\",\"id\":\"u1\",\"timestamp\":\"2026-01-01T00:00:01Z\",\"message\":{\"role\":\"user\",\"content\":\"kept\"}}\n",
    );

    let timeline = &session.agents[0].timeline;
    assert_eq!(
        timeline,
        &[TimelineEntry::Prompt {
            timestamp: Some("2026-01-01T00:00:01Z".parse().unwrap()),
            text: "kept".to_string(),
        }]
    );
}

#[test]
fn a_non_message_line_type_other_than_compaction_gives_no_timeline_entry() {
    let session = load_synthetic_session(
        "non-message-line",
        "{\"type\":\"session\",\"version\":3,\"id\":\"main-agent\",\"cwd\":\"/tmp\"}\n\
         {\"type\":\"custom_message\",\"id\":\"c1\",\"timestamp\":\"2026-01-01T00:00:00Z\",\"content\":\"ignored\"}\n\
         {\"type\":\"branch_summary\",\"id\":\"b1\",\"timestamp\":\"2026-01-01T00:00:00Z\"}\n\
         {\"type\":\"model_change\",\"id\":\"mc1\",\"timestamp\":\"2026-01-01T00:00:00Z\"}\n\
         {\"type\":\"message\",\"id\":\"u1\",\"timestamp\":\"2026-01-01T00:00:01Z\",\"message\":{\"role\":\"user\",\"content\":\"kept\"}}\n",
    );

    let timeline = &session.agents[0].timeline;
    assert_eq!(
        timeline,
        &[TimelineEntry::Prompt {
            timestamp: Some("2026-01-01T00:00:01Z".parse().unwrap()),
            text: "kept".to_string(),
        }]
    );
}

#[test]
fn a_compaction_line_gives_a_compaction_summary_entry() {
    let session = load_synthetic_session(
        "compaction",
        "{\"type\":\"session\",\"version\":3,\"id\":\"main-agent\",\"cwd\":\"/tmp\"}\n\
         {\"type\":\"compaction\",\"id\":\"comp1\",\"timestamp\":\"2026-01-01T00:00:00Z\",\"summary\":\"Compacted the exploration history.\"}\n",
    );

    let timeline = &session.agents[0].timeline;
    assert_eq!(
        timeline,
        &[TimelineEntry::CompactionSummary {
            timestamp: Some("2026-01-01T00:00:00Z".parse().unwrap()),
            text: "Compacted the exploration history.".to_string(),
        }]
    );
}

#[test]
fn tool_result_text_blocks_are_joined_with_an_image_placeholder() {
    let session = load_synthetic_session(
        "result-blocks",
        "{\"type\":\"session\",\"version\":3,\"id\":\"main-agent\",\"cwd\":\"/tmp\"}\n\
         {\"type\":\"message\",\"id\":\"a1\",\"timestamp\":\"2026-01-01T00:00:00Z\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"toolCall\",\"id\":\"t1\",\"name\":\"bash\",\"arguments\":{}}]}}\n\
         {\"type\":\"message\",\"id\":\"tr1\",\"parentId\":\"a1\",\"timestamp\":\"2026-01-01T00:00:01Z\",\"message\":{\"role\":\"toolResult\",\"toolCallId\":\"t1\",\"toolName\":\"bash\",\"content\":[{\"type\":\"text\",\"text\":\"first\"},{\"type\":\"image\",\"data\":\"abc\"},{\"type\":\"text\",\"text\":\"second\"}]}}\n",
    );

    let TimelineEntry::ToolCall { result, .. } = &session.agents[0].timeline[0] else {
        panic!("expected a tool_call entry");
    };
    assert_eq!(
        result,
        &Some(ToolResult {
            content: "first\n[image]\nsecond".to_string(),
            is_error: false,
        })
    );
}

#[test]
fn tool_result_plain_string_content_is_taken_as_is() {
    let session = load_synthetic_session(
        "result-string",
        "{\"type\":\"session\",\"version\":3,\"id\":\"main-agent\",\"cwd\":\"/tmp\"}\n\
         {\"type\":\"message\",\"id\":\"a1\",\"timestamp\":\"2026-01-01T00:00:00Z\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"toolCall\",\"id\":\"t1\",\"name\":\"bash\",\"arguments\":{}}]}}\n\
         {\"type\":\"message\",\"id\":\"tr1\",\"parentId\":\"a1\",\"timestamp\":\"2026-01-01T00:00:01Z\",\"message\":{\"role\":\"toolResult\",\"toolCallId\":\"t1\",\"toolName\":\"bash\",\"content\":\"just a string\"}}\n",
    );

    let TimelineEntry::ToolCall { result, .. } = &session.agents[0].timeline[0] else {
        panic!("expected a tool_call entry");
    };
    assert_eq!(
        result,
        &Some(ToolResult {
            content: "just a string".to_string(),
            is_error: false,
        })
    );
}

#[test]
fn an_error_result_carries_its_text() {
    let session = load_synthetic_session(
        "result-error",
        "{\"type\":\"session\",\"version\":3,\"id\":\"main-agent\",\"cwd\":\"/tmp\"}\n\
         {\"type\":\"message\",\"id\":\"a1\",\"timestamp\":\"2026-01-01T00:00:00Z\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"toolCall\",\"id\":\"t1\",\"name\":\"bash\",\"arguments\":{}}]}}\n\
         {\"type\":\"message\",\"id\":\"tr1\",\"parentId\":\"a1\",\"timestamp\":\"2026-01-01T00:00:01Z\",\"message\":{\"role\":\"toolResult\",\"toolCallId\":\"t1\",\"toolName\":\"bash\",\"isError\":true,\"content\":\"boom: command not found\"}}\n",
    );

    let agent = &session.agents[0];
    let TimelineEntry::ToolCall { result, .. } = &agent.timeline[0] else {
        panic!("expected a tool_call entry");
    };
    assert_eq!(
        result,
        &Some(ToolResult {
            content: "boom: command not found".to_string(),
            is_error: true,
        })
    );
    assert!(
        agent.tool_calls[0].is_error,
        "must agree with the tool_calls stats"
    );
}

#[test]
fn a_tool_call_with_no_result_has_none() {
    let session = load_synthetic_session(
        "result-none",
        "{\"type\":\"session\",\"version\":3,\"id\":\"main-agent\",\"cwd\":\"/tmp\"}\n\
         {\"type\":\"message\",\"id\":\"a1\",\"timestamp\":\"2026-01-01T00:00:00Z\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"toolCall\",\"id\":\"t1\",\"name\":\"bash\",\"arguments\":{}}]}}\n",
    );

    let TimelineEntry::ToolCall { result, .. } = &session.agents[0].timeline[0] else {
        panic!("expected a tool_call entry");
    };
    assert_eq!(result, &None);
}

#[test]
fn an_orphan_result_is_ignored() {
    let session = load_synthetic_session(
        "result-orphan",
        "{\"type\":\"session\",\"version\":3,\"id\":\"main-agent\",\"cwd\":\"/tmp\"}\n\
         {\"type\":\"message\",\"id\":\"tr1\",\"timestamp\":\"2026-01-01T00:00:00Z\",\"message\":{\"role\":\"toolResult\",\"toolCallId\":\"unknown\",\"toolName\":\"bash\",\"content\":\"whatever\"}}\n",
    );

    assert_eq!(session.agents[0].timeline, &[]);
}

#[test]
fn a_repeated_result_replaces_the_earlier_one() {
    let session = load_synthetic_session(
        "result-repeated",
        "{\"type\":\"session\",\"version\":3,\"id\":\"main-agent\",\"cwd\":\"/tmp\"}\n\
         {\"type\":\"message\",\"id\":\"a1\",\"timestamp\":\"2026-01-01T00:00:00Z\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"toolCall\",\"id\":\"t1\",\"name\":\"bash\",\"arguments\":{}}]}}\n\
         {\"type\":\"message\",\"id\":\"tr1\",\"parentId\":\"a1\",\"timestamp\":\"2026-01-01T00:00:01Z\",\"message\":{\"role\":\"toolResult\",\"toolCallId\":\"t1\",\"toolName\":\"bash\",\"content\":\"first\"}}\n\
         {\"type\":\"message\",\"id\":\"tr2\",\"parentId\":\"tr1\",\"timestamp\":\"2026-01-01T00:00:02Z\",\"message\":{\"role\":\"toolResult\",\"toolCallId\":\"t1\",\"toolName\":\"bash\",\"isError\":true,\"content\":\"second\"}}\n",
    );

    let agent = &session.agents[0];
    let TimelineEntry::ToolCall { result, .. } = &agent.timeline[0] else {
        panic!("expected a tool_call entry");
    };
    assert_eq!(
        result,
        &Some(ToolResult {
            content: "second".to_string(),
            is_error: true,
        })
    );
    assert!(
        agent.tool_calls[0].is_error,
        "the entry's is_error must equal the matching ToolCall's"
    );
}

/// A reshaped tool result `content` or a text block without `text` must
/// not cost the whole line (CLAUDE.md: parsing stays tolerant): the line
/// still counts its LLM call and its error flag.
#[test]
fn a_reshaped_result_content_or_text_block_keeps_the_rest_of_the_line() {
    let session = load_synthetic_session(
        "reshaped-content",
        "{\"type\":\"session\",\"version\":3,\"id\":\"main-agent\",\"cwd\":\"/tmp\"}\n\
         {\"type\":\"message\",\"id\":\"a1\",\"timestamp\":\"2026-01-01T00:00:00Z\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"text\"},{\"type\":\"toolCall\",\"id\":\"t1\",\"name\":\"bash\",\"arguments\":{}},{\"type\":\"toolCall\",\"id\":\"t2\",\"name\":\"read\",\"arguments\":{}}],\"usage\":{\"input\":5,\"output\":7,\"cacheRead\":0,\"cacheWrite\":0}}}\n\
         {\"type\":\"message\",\"id\":\"tr1\",\"parentId\":\"a1\",\"timestamp\":\"2026-01-01T00:00:01Z\",\"message\":{\"role\":\"toolResult\",\"toolCallId\":\"t1\",\"toolName\":\"bash\",\"isError\":true,\"content\":{\"unexpected\":\"shape\"}}}\n\
         {\"type\":\"message\",\"id\":\"tr2\",\"parentId\":\"tr1\",\"timestamp\":\"2026-01-01T00:00:02Z\",\"message\":{\"role\":\"toolResult\",\"toolCallId\":\"t2\",\"toolName\":\"read\",\"content\":[{\"text\":\"no type\"},{\"type\":\"image\"}]}}\n",
    );

    assert_eq!(session.issues, Vec::new());
    let agent = &session.agents[0];
    assert_eq!(agent.usage.output, 7);
    assert!(agent.tool_calls[0].is_error);
    let results: Vec<&Option<ToolResult>> = agent
        .timeline
        .iter()
        .filter_map(|entry| match entry {
            TimelineEntry::ToolCall { result, .. } => Some(result),
            _ => None,
        })
        .collect();
    assert_eq!(
        results,
        [
            &Some(ToolResult {
                content: String::new(),
                is_error: true,
            }),
            &Some(ToolResult {
                content: "[?]\n[image]".to_string(),
                is_error: false,
            }),
        ]
    );
}

#[test]
fn an_abandoned_branch_entry_is_still_present() {
    // Two assistant messages share the same `parentId` ("u1"): "a1b" sits on
    // a branch that was never continued. ADR 0001 (no `id`/`parentId` tree
    // walk) guarantees both still appear, in file order.
    let session = load_synthetic_session(
        "abandoned-branch",
        "{\"type\":\"session\",\"version\":3,\"id\":\"main-agent\",\"cwd\":\"/tmp\"}\n\
         {\"type\":\"message\",\"id\":\"u1\",\"timestamp\":\"2026-01-01T00:00:00Z\",\"message\":{\"role\":\"user\",\"content\":\"start\"}}\n\
         {\"type\":\"message\",\"id\":\"a1\",\"parentId\":\"u1\",\"timestamp\":\"2026-01-01T00:00:01Z\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"text\",\"text\":\"main branch reply\"}]}}\n\
         {\"type\":\"message\",\"id\":\"a1b\",\"parentId\":\"u1\",\"timestamp\":\"2026-01-01T00:00:02Z\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"text\",\"text\":\"abandoned branch reply\"}]}}\n",
    );

    let timeline = &session.agents[0].timeline;
    assert_eq!(
        timeline,
        &[
            TimelineEntry::Prompt {
                timestamp: Some("2026-01-01T00:00:00Z".parse().unwrap()),
                text: "start".to_string(),
            },
            TimelineEntry::Reply {
                timestamp: Some("2026-01-01T00:00:01Z".parse().unwrap()),
                text: "main branch reply".to_string(),
            },
            TimelineEntry::Reply {
                timestamp: Some("2026-01-01T00:00:02Z".parse().unwrap()),
                text: "abandoned branch reply".to_string(),
            },
        ]
    );
}

/// One assistant line of a synthetic session, with its model, provider and
/// prompt-side counters (output fixed at 7: it never counts in a Context
/// size).
fn assistant_line(id: &str, model: &str, provider: &str, input: u64, cache: (u64, u64)) -> String {
    format!(
        "{{\"type\":\"message\",\"id\":\"{id}\",\"timestamp\":\"2026-01-01T00:00:01Z\",\"message\":{{\"role\":\"assistant\",\"model\":\"{model}\",\"provider\":\"{provider}\",\"content\":[],\"usage\":{{\"input\":{input},\"output\":7,\"cacheRead\":{},\"cacheWrite\":{}}}}}}}\n",
        cache.0, cache.1
    )
}

const SESSION_HEADER: &str =
    "{\"type\":\"session\",\"version\":3,\"id\":\"main-agent\",\"cwd\":\"/tmp\"}\n";

#[test]
fn the_context_size_is_the_last_calls_input_and_cache_tokens() {
    let lines = format!(
        "{SESSION_HEADER}{}{}",
        assistant_line("a1", "m", "p", 100, (10, 1)),
        assistant_line("a2", "m", "p", 200, (20, 2)),
    );
    let session = load_synthetic_session("context-last-call", &lines);

    let context = session.agents[0].context.as_ref().unwrap();
    assert_eq!(context.tokens, 222);
}

#[test]
fn a_last_call_of_size_zero_is_skipped_and_the_call_before_it_counts() {
    let lines = format!(
        "{SESSION_HEADER}{}{}",
        assistant_line("a1", "good-model", "good-provider", 100, (10, 1)),
        assistant_line("a2", "bad-model", "bad-provider", 0, (0, 0)),
    );
    let session = load_synthetic_session("context-zero-call", &lines);

    let context = session.agents[0].context.as_ref().unwrap();
    assert_eq!(context.tokens, 111);
    assert_eq!(context.model.as_deref(), Some("good-model"));
    assert_eq!(context.provider.as_deref(), Some("good-provider"));
}

#[test]
fn a_model_switch_gives_the_last_calls_model_and_provider() {
    let lines = format!(
        "{SESSION_HEADER}{}{}",
        assistant_line("a1", "first-model", "first-provider", 100, (0, 0)),
        assistant_line("a2", "second-model", "second-provider", 50, (0, 0)),
    );
    let session = load_synthetic_session("context-model-switch", &lines);

    let agent = &session.agents[0];
    // The agent keeps the model of its first call: the Context size does not.
    assert_eq!(agent.model.as_deref(), Some("first-model"));
    let context = agent.context.as_ref().unwrap();
    assert_eq!(context.tokens, 50);
    assert_eq!(context.model.as_deref(), Some("second-model"));
    assert_eq!(context.provider.as_deref(), Some("second-provider"));
}

#[test]
fn a_compaction_after_the_last_call_changes_nothing() {
    let lines = format!(
        "{SESSION_HEADER}{}{{\"type\":\"compaction\",\"id\":\"c1\",\"timestamp\":\"2026-01-01T00:00:02Z\",\"summary\":\"short\"}}\n",
        assistant_line("a1", "m", "p", 900, (50, 0)),
    );
    let session = load_synthetic_session("context-compaction", &lines);

    let context = session.agents[0].context.as_ref().unwrap();
    assert_eq!(context.tokens, 950);
}

#[test]
fn an_agent_with_no_call_has_no_context_size() {
    let lines = format!(
        "{SESSION_HEADER}{{\"type\":\"message\",\"id\":\"u1\",\"timestamp\":\"2026-01-01T00:00:00Z\",\"message\":{{\"role\":\"user\",\"content\":\"hi\"}}}}\n",
    );
    let session = load_synthetic_session("context-no-call", &lines);

    assert_eq!(session.agents[0].context, None);
}

#[test]
fn a_missing_usage_field_counts_as_zero_in_the_context_size() {
    let lines = format!(
        "{SESSION_HEADER}{}",
        "{\"type\":\"message\",\"id\":\"a1\",\"message\":{\"role\":\"assistant\",\"model\":\"m\",\"provider\":\"p\",\"usage\":{\"input\":30,\"output\":5}}}\n",
    );
    let session = load_synthetic_session("context-missing-field", &lines);

    let context = session.agents[0].context.as_ref().unwrap();
    assert_eq!(context.tokens, 30);
}

#[test]
fn the_last_call_in_file_order_counts_even_on_an_abandoned_branch() {
    // "a2" has the same parent as "a1" and is never continued, but it is
    // the last prompt actually sent in the file.
    let lines = format!(
        "{SESSION_HEADER}{}{}",
        assistant_line("a1", "m", "p", 100, (0, 0)),
        assistant_line("a2", "m", "p", 40, (0, 0))
            .replace("\"id\":\"a2\"", "\"id\":\"a2\",\"parentId\":\"u1\""),
    );
    let session = load_synthetic_session("context-abandoned", &lines);

    let context = session.agents[0].context.as_ref().unwrap();
    assert_eq!(context.tokens, 40);
}

// --- Calls (spec #214, ticket #215) -------------------------------------

fn calls_fixture(name: &str) -> Session {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/calls/omp/sessions/-Users-demo-code-calls-app")
        .join(name);
    load(&OmpAdapter, &path).unwrap()
}

fn at(text: &str) -> Option<chrono::DateTime<chrono::Utc>> {
    Some(text.parse().unwrap())
}

#[test]
fn a_model_switch_inside_one_agent_gives_each_call_its_own_model_time_and_recorded_cost() {
    let session =
        calls_fixture("2026-10-01T09-00-00-000Z_01a0d9c1-0000-7000-8000-000000000001.jsonl");
    let agent = &session.agents[0];

    let models: Vec<_> = agent.calls.iter().map(|c| c.model.as_deref()).collect();
    assert_eq!(
        models,
        [
            Some("claude-opus-5-5"),
            Some("claude-opus-5-5"),
            Some("claude-sonnet-5")
        ]
    );
    // message.timestamp (epoch ms) then completedAt.
    assert_eq!(agent.calls[0].started_at, at("2026-10-01T09:00:03.200Z"));
    assert_eq!(agent.calls[0].ended_at, at("2026-10-01T09:00:04.900Z"));
    // message.timestamp then timestamp + duration (ms).
    assert_eq!(agent.calls[1].started_at, at("2026-10-01T09:00:09Z"));
    assert_eq!(agent.calls[1].ended_at, at("2026-10-01T09:00:11.500Z"));
    // Neither: the entry's timestamp gives both ends.
    assert_eq!(agent.calls[2].started_at, at("2026-10-01T09:00:40Z"));
    assert_eq!(agent.calls[2].ended_at, at("2026-10-01T09:00:40Z"));

    let cost = agent.calls[0].recorded_cost.expect("a recorded cost");
    assert_eq!(cost.total, 0.01405);
    let split = cost.by_kind.expect("oh-my-pi's own split");
    assert_eq!(
        (
            split.input,
            split.output,
            split.cache_read,
            split.cache_write
        ),
        (0.00005, 0.0015, 0.0, 0.0125)
    );

    // The agent's totals derive from its calls.
    assert_eq!(agent.llm_calls, 3);
    assert_eq!(agent.usage.input, 37);
    assert_eq!(agent.usage.output, 180);
    assert_eq!(agent.model.as_deref(), Some("claude-opus-5-5"));
    let recorded = agent.recorded_cost.expect("a recorded cost");
    assert!((recorded - 0.019785).abs() < 1e-12, "{recorded}");
    let context = agent.context.as_ref().unwrap();
    assert_eq!(context.tokens, 2615);
    assert_eq!(context.model.as_deref(), Some("claude-sonnet-5"));
}

#[test]
fn a_compaction_shows_as_a_drop_of_the_context_size_between_two_calls() {
    let session =
        calls_fixture("2026-10-01T10-00-00-000Z_01a0d9c2-0000-7000-8000-000000000002.jsonl");
    let agent = &session.agents[0];

    let sizes: Vec<u64> = agent
        .calls
        .iter()
        .map(|c| c.usage.prompt_tokens())
        .collect();
    assert_eq!(sizes, [150_020, 152_008, 9_006]);
    assert_eq!(agent.context.as_ref().unwrap().tokens, 9_006);
}

#[test]
fn a_subagent_woken_up_twice_keeps_both_bursts_of_calls_apart() {
    let session =
        calls_fixture("2026-10-01T11-00-00-000Z_01a0d9c3-0000-7000-8000-000000000003.jsonl");
    let sub = session
        .agents
        .iter()
        .find(|a| a.parent_id.is_some())
        .expect("a subagent");

    let spans: Vec<_> = sub
        .calls
        .iter()
        .map(|c| (c.started_at, c.ended_at))
        .collect();
    assert_eq!(
        spans,
        [
            (at("2026-10-01T11:00:07Z"), at("2026-10-01T11:00:10Z")),
            (at("2026-10-01T11:00:13Z"), at("2026-10-01T11:00:30Z")),
            (at("2026-10-01T14:00:06Z"), at("2026-10-01T14:00:20Z")),
            (at("2026-10-01T14:00:26Z"), at("2026-10-01T14:00:50Z")),
        ]
    );
    assert_eq!(sub.llm_calls, 4);
}

#[test]
fn a_call_with_no_timestamp_at_all_leaves_none_and_a_missing_counter_counts_as_zero() {
    let lines = format!(
        "{SESSION_HEADER}{}",
        "{\"type\":\"message\",\"id\":\"a1\",\"message\":{\"role\":\"assistant\",\"model\":\"m\",\"provider\":\"p\",\"usage\":{\"input\":30}}}\n",
    );
    let session = load_synthetic_session("calls-no-timestamp", &lines);

    let call = &session.agents[0].calls[0];
    assert_eq!((call.started_at, call.ended_at), (None, None));
    assert_eq!(call.usage.total(), 30);
    assert_eq!(call.recorded_cost, None);
}

#[test]
fn a_duration_ends_a_call_after_the_entry_timestamp_when_the_message_has_none() {
    let lines = format!(
        "{SESSION_HEADER}{}",
        "{\"type\":\"message\",\"id\":\"a1\",\"timestamp\":\"2026-10-01T09:00:00Z\",\"message\":{\"role\":\"assistant\",\"model\":\"m\",\"provider\":\"p\",\"duration\":2500.0,\"usage\":{\"input\":1}}}\n",
    );
    let session = load_synthetic_session("calls-duration-from-entry", &lines);

    let call = &session.agents[0].calls[0];
    assert_eq!(call.started_at, at("2026-10-01T09:00:00Z"));
    assert_eq!(call.ended_at, at("2026-10-01T09:00:02.500Z"));
}

#[test]
fn an_absurd_duration_never_stops_the_parse_and_the_call_ends_at_the_entry_timestamp() {
    let lines = format!(
        "{SESSION_HEADER}{}",
        "{\"type\":\"message\",\"id\":\"a1\",\"timestamp\":\"2026-10-01T09:00:00Z\",\"message\":{\"role\":\"assistant\",\"model\":\"m\",\"provider\":\"p\",\"duration\":1e300,\"usage\":{\"input\":1}}}\n",
    );
    let session = load_synthetic_session("calls-absurd-duration", &lines);

    let call = &session.agents[0].calls[0];
    assert_eq!(call.ended_at, at("2026-10-01T09:00:00Z"));
}

// --- Tool intervals (spec #214, ticket #221) ----------------------------

#[test]
fn a_tool_call_ends_at_the_entry_of_its_result() {
    let session =
        calls_fixture("2026-10-01T11-00-00-000Z_01a0d9c3-0000-7000-8000-000000000003.jsonl");
    let sub = session
        .agents
        .iter()
        .find(|a| a.parent_id.is_some())
        .expect("a subagent");

    let spans: Vec<_> = sub
        .tool_calls
        .iter()
        .map(|t| (t.started_at, t.ended_at))
        .collect();
    assert_eq!(
        spans,
        [
            (at("2026-10-01T11:00:10Z"), at("2026-10-01T11:00:12Z")),
            (at("2026-10-01T14:00:20Z"), at("2026-10-01T14:00:25Z")),
        ]
    );
}

#[test]
fn a_tool_call_with_no_result_has_no_end() {
    let session = load_synthetic_session(
        "tool-end-none",
        "{\"type\":\"session\",\"version\":3,\"id\":\"main-agent\",\"cwd\":\"/tmp\"}\n\
         {\"type\":\"message\",\"id\":\"a1\",\"timestamp\":\"2026-01-01T00:00:00Z\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"toolCall\",\"id\":\"t1\",\"name\":\"bash\",\"arguments\":{}},{\"type\":\"toolCall\",\"id\":\"t2\",\"name\":\"bash\",\"arguments\":{}}]}}\n\
         {\"type\":\"message\",\"id\":\"r1\",\"timestamp\":\"2026-01-01T00:00:03Z\",\"message\":{\"role\":\"toolResult\",\"toolCallId\":\"t1\",\"toolName\":\"bash\",\"content\":[],\"isError\":false}}\n",
    );

    let ends: Vec<_> = session.agents[0]
        .tool_calls
        .iter()
        .map(|t| t.ended_at)
        .collect();
    assert_eq!(ends, [at("2026-01-01T00:00:03Z"), None]);
}

fn turns_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/turns/omp/sessions/-Users-demo-code-turns-app")
}

fn load_turn_session(id: &str) -> Session {
    load(
        &OmpAdapter,
        &turns_root().join(format!("2026-10-05T09-00-00-000Z_{id}.jsonl")),
    )
    .unwrap()
}

#[test]
fn the_main_agent_turn_follows_the_last_fact_of_its_session() {
    let cases = [
        // A tool call, its result, then a `stop` message.
        (
            "7e010100-0000-7000-8000-000000000001",
            Some(AgentTurn::Ended),
        ),
        // A tool call with no result.
        (
            "7e010200-0000-7000-8000-000000000002",
            Some(AgentTurn::InProgress),
        ),
        // Text in the middle of a turn: `stopReason` is `toolUse`.
        (
            "7e010300-0000-7000-8000-000000000003",
            Some(AgentTurn::InProgress),
        ),
        // An aborted call after its tool result.
        (
            "7e010400-0000-7000-8000-000000000004",
            Some(AgentTurn::Ended),
        ),
        // A message that stopped on an `error`.
        (
            "7e010500-0000-7000-8000-000000000005",
            Some(AgentTurn::Ended),
        ),
        // A Prompt after a `stop`.
        (
            "7e010600-0000-7000-8000-000000000006",
            Some(AgentTurn::InProgress),
        ),
    ];

    for (id, expected) in cases {
        let session = load_turn_session(id);

        assert_eq!(session.issues, Vec::new(), "{id}");
        assert_eq!(session.main_agent().unwrap().turn, expected, "{id}");
    }
}

#[test]
fn loads_a_session_whose_turn_ended() {
    let session = load_turn_session("7e010100-0000-7000-8000-000000000001");

    insta::assert_yaml_snapshot!(session);
}

#[test]
fn loads_a_session_whose_turn_is_in_progress_on_a_tool_with_no_result() {
    let session = load_turn_session("7e010200-0000-7000-8000-000000000002");

    insta::assert_yaml_snapshot!(session);
}

#[test]
fn loads_a_session_with_text_in_the_middle_of_a_turn() {
    let session = load_turn_session("7e010300-0000-7000-8000-000000000003");

    insta::assert_yaml_snapshot!(session);
}

#[test]
fn loads_a_session_whose_turn_was_interrupted() {
    let session = load_turn_session("7e010400-0000-7000-8000-000000000004");

    insta::assert_yaml_snapshot!(session);
}

#[test]
fn loads_a_session_whose_turn_ended_on_an_error() {
    let session = load_turn_session("7e010500-0000-7000-8000-000000000005");

    insta::assert_yaml_snapshot!(session);
}

#[test]
fn loads_a_session_with_a_prompt_after_an_end_of_turn() {
    let session = load_turn_session("7e010600-0000-7000-8000-000000000006");

    insta::assert_yaml_snapshot!(session);
}
