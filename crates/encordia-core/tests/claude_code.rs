//! Snapshot tests on the Claude Code fixtures.
//!
//! First run or intended change: `cargo insta review` to accept the new
//! snapshot (install once with `cargo install cargo-insta`).

use std::fs;
use std::path::Path;
use std::path::PathBuf;
use std::time::UNIX_EPOCH;

use encordia_core::SourceAdapter;
use encordia_core::claude_code::ClaudeCodeAdapter;
use encordia_core::model::{AgentTurn, ContextSize, Session, TimelineEntry, ToolResult};
use encordia_core::source::{SessionFile, SourceError};

fn fixtures_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/claude-code/projects")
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
    ClaudeCodeAdapter
        .read_session(main.parent().unwrap(), &main.to_string_lossy())
        .unwrap()
        .files
}

#[test]
fn parse_session_is_independent_of_subagent_file_order() {
    for main_path in [
        fixtures_root()
            .join("-Users-demo-code-demo-app/0f6c2a4e-1111-4c2b-9d3e-5a6b7c8d9e0f.jsonl"),
        fixtures_root()
            .join("-Users-demo-code-real-session/91dd56c7-56fb-47d4-a6d2-90c6871099f8.jsonl"),
    ] {
        let expected = load(&ClaudeCodeAdapter, &main_path).unwrap();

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
        .map(|s| {
            let path = Path::new(&s.reference);
            path.file_name().unwrap().to_string_lossy().into_owned()
        })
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
fn discover_gives_each_session_reference_with_the_fingerprint_of_every_file() {
    let sessions = ClaudeCodeAdapter.discover(&fixtures_root()).unwrap();

    let demo = &sessions[0];
    let main = fixtures_root()
        .join("-Users-demo-code-demo-app/0f6c2a4e-1111-4c2b-9d3e-5a6b7c8d9e0f.jsonl");
    assert_eq!(demo.reference, main.to_string_lossy());
    let files = demo.files.as_ref().unwrap();
    let names: Vec<&str> = files.iter().map(|f| f.relative_path.as_str()).collect();
    assert_eq!(
        names,
        [
            "0f6c2a4e-1111-4c2b-9d3e-5a6b7c8d9e0f.jsonl",
            "0f6c2a4e-1111-4c2b-9d3e-5a6b7c8d9e0f/subagents/agent-a1b2c3d4.jsonl",
            "0f6c2a4e-1111-4c2b-9d3e-5a6b7c8d9e0f/subagents/agent-a1b2c3d4.meta.json",
            "0f6c2a4e-1111-4c2b-9d3e-5a6b7c8d9e0f/subagents/agent-e5f6a7b8.jsonl",
            "0f6c2a4e-1111-4c2b-9d3e-5a6b7c8d9e0f/subagents/agent-e5f6a7b8.meta.json",
        ]
    );
    // A fingerprint is today's file stat: the size in bytes and the
    // modification time in nanoseconds since the epoch.
    let stat = fs::metadata(&main).unwrap();
    let modified = stat.modified().unwrap().duration_since(UNIX_EPOCH).unwrap();
    assert_eq!(files[0].fingerprint.size, stat.len() as i64);
    assert_eq!(files[0].fingerprint.version, modified.as_nanos() as i64);
}

#[test]
fn read_session_gives_the_contents_with_the_fingerprints_discover_gave() {
    let sessions = ClaudeCodeAdapter.discover(&fixtures_root()).unwrap();
    let demo = &sessions[0];

    let read = ClaudeCodeAdapter
        .read_session(&fixtures_root(), &demo.reference)
        .unwrap();

    assert!(read.issues.is_empty());
    let discovered = demo.files.as_ref().unwrap();
    assert_eq!(read.files.len(), discovered.len());
    for (file, expected) in read.files.iter().zip(discovered) {
        assert_eq!(file.relative_path, expected.relative_path);
        assert_eq!(file.fingerprint, expected.fingerprint);
        assert_eq!(file.content.len() as i64, file.fingerprint.size);
    }
}

#[test]
fn a_subagent_file_that_fails_to_read_is_left_out_and_recorded_as_a_parse_issue() {
    let dir = tempfile::TempDir::new().unwrap();
    let main = dir.path().join("proj").join("sess.jsonl");
    let subagents = dir.path().join("proj/sess/subagents");
    fs::create_dir_all(&subagents).unwrap();
    fs::write(
        &main,
        "{\"type\":\"user\",\"sessionId\":\"sess\",\"message\":{\"role\":\"user\",\"content\":\"hi\"}}\n",
    )
    .unwrap();
    // Listed as a transcript, but a directory cannot be read as a file.
    fs::create_dir(subagents.join("agent-broken.jsonl")).unwrap();

    let read = ClaudeCodeAdapter
        .read_session(dir.path(), &main.to_string_lossy())
        .unwrap();

    assert_eq!(read.files.len(), 1);
    assert_eq!(read.issues.len(), 1);
    assert_eq!(read.issues[0].file, "agent-broken.jsonl");
    let issues = read.issues.clone();
    let session = read.parse(&ClaudeCodeAdapter).unwrap();
    assert_eq!(session.agents.len(), 1);
    assert_eq!(session.issues, issues);
}

#[test]
fn loads_session_with_subagent() {
    let path = fixtures_root()
        .join("-Users-demo-code-demo-app/0f6c2a4e-1111-4c2b-9d3e-5a6b7c8d9e0f.jsonl");
    let session = load(&ClaudeCodeAdapter, &path).unwrap();

    insta::assert_yaml_snapshot!(session);
}

#[test]
fn loads_real_anonymized_session() {
    let path = fixtures_root()
        .join("-Users-demo-code-real-session/91dd56c7-56fb-47d4-a6d2-90c6871099f8.jsonl");
    let session = load(&ClaudeCodeAdapter, &path).unwrap();

    assert!(
        session.issues.is_empty(),
        "expected no ParseIssue on the real fixture, got {:?}",
        session.issues
    );
    insta::assert_yaml_snapshot!(session);
}

/// Writes a small synthetic session file (no subagents) to a fresh
/// temporary directory and loads it, spec #54/#56. `name` must be unique
/// per test so tests running in parallel never share a directory.
fn load_synthetic_session(name: &str, lines: &str) -> Session {
    let dir = std::env::temp_dir().join(format!("encordia-claude-code-{name}"));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let main_path = dir.join("main.jsonl");
    fs::write(&main_path, lines).unwrap();
    let session = load(&ClaudeCodeAdapter, &main_path).unwrap();
    fs::remove_dir_all(&dir).unwrap();
    session
}

#[test]
fn timeline_follows_file_order_across_prompt_reply_thinking_and_tool_call() {
    let session = load_synthetic_session(
        "order",
        "{\"type\":\"user\",\"sessionId\":\"s\",\"timestamp\":\"2026-01-01T00:00:00Z\",\"message\":{\"role\":\"user\",\"content\":\"do the thing\"}}\n\
         {\"type\":\"assistant\",\"sessionId\":\"s\",\"timestamp\":\"2026-01-01T00:00:01Z\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"thinking\",\"thinking\":\"let me think\"},{\"type\":\"text\",\"text\":\"ok, doing it\"},{\"type\":\"tool_use\",\"id\":\"t1\",\"name\":\"Bash\",\"input\":{\"command\":\"ls\"}}]}}\n\
         {\"type\":\"user\",\"sessionId\":\"s\",\"timestamp\":\"2026-01-01T00:00:02Z\",\"message\":{\"role\":\"user\",\"content\":[{\"type\":\"tool_result\",\"tool_use_id\":\"t1\",\"content\":\"file1\\nfile2\"}]}}\n",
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
                name: "Bash".to_string(),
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
        "{\"type\":\"assistant\",\"sessionId\":\"s\",\"timestamp\":\"2026-01-01T00:00:00Z\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"thinking\",\"thinking\":\"   \\n  \"},{\"type\":\"text\",\"text\":\"answer\"}]}}\n",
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
fn a_meta_line_gives_no_timeline_entry() {
    let session = load_synthetic_session(
        "meta",
        "{\"type\":\"user\",\"sessionId\":\"s\",\"timestamp\":\"2026-01-01T00:00:00Z\",\"isMeta\":true,\"message\":{\"role\":\"user\",\"content\":\"<system-reminder>ignored</system-reminder>\"}}\n\
         {\"type\":\"user\",\"sessionId\":\"s\",\"timestamp\":\"2026-01-01T00:00:01Z\",\"message\":{\"role\":\"user\",\"content\":\"kept\"}}\n",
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
fn a_compact_summary_line_gives_a_compaction_summary_entry_not_a_prompt() {
    let session = load_synthetic_session(
        "compact-summary",
        "{\"type\":\"user\",\"sessionId\":\"s\",\"timestamp\":\"2026-01-01T00:00:00Z\",\"isCompactSummary\":true,\"message\":{\"role\":\"user\",\"content\":\"summary of the conversation so far\"}}\n",
    );

    let timeline = &session.agents[0].timeline;
    assert_eq!(
        timeline,
        &[TimelineEntry::CompactionSummary {
            timestamp: Some("2026-01-01T00:00:00Z".parse().unwrap()),
            text: "summary of the conversation so far".to_string(),
        }]
    );
}

#[test]
fn tool_result_text_blocks_are_joined_with_an_image_placeholder() {
    let session = load_synthetic_session(
        "result-blocks",
        "{\"type\":\"assistant\",\"sessionId\":\"s\",\"timestamp\":\"2026-01-01T00:00:00Z\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"tool_use\",\"id\":\"t1\",\"name\":\"Bash\",\"input\":{}}]}}\n\
         {\"type\":\"user\",\"sessionId\":\"s\",\"timestamp\":\"2026-01-01T00:00:01Z\",\"message\":{\"role\":\"user\",\"content\":[{\"type\":\"tool_result\",\"tool_use_id\":\"t1\",\"content\":[{\"type\":\"text\",\"text\":\"first\"},{\"type\":\"image\",\"source\":{\"type\":\"base64\",\"data\":\"abc\"}},{\"type\":\"text\",\"text\":\"second\"}]}]}}\n",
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
        "{\"type\":\"assistant\",\"sessionId\":\"s\",\"timestamp\":\"2026-01-01T00:00:00Z\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"tool_use\",\"id\":\"t1\",\"name\":\"Bash\",\"input\":{}}]}}\n\
         {\"type\":\"user\",\"sessionId\":\"s\",\"timestamp\":\"2026-01-01T00:00:01Z\",\"message\":{\"role\":\"user\",\"content\":[{\"type\":\"tool_result\",\"tool_use_id\":\"t1\",\"content\":\"just a string\"}]}}\n",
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
        "{\"type\":\"assistant\",\"sessionId\":\"s\",\"timestamp\":\"2026-01-01T00:00:00Z\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"tool_use\",\"id\":\"t1\",\"name\":\"Bash\",\"input\":{}}]}}\n\
         {\"type\":\"user\",\"sessionId\":\"s\",\"timestamp\":\"2026-01-01T00:00:01Z\",\"message\":{\"role\":\"user\",\"content\":[{\"type\":\"tool_result\",\"tool_use_id\":\"t1\",\"is_error\":true,\"content\":\"boom: command not found\"}]}}\n",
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
        "{\"type\":\"assistant\",\"sessionId\":\"s\",\"timestamp\":\"2026-01-01T00:00:00Z\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"tool_use\",\"id\":\"t1\",\"name\":\"Bash\",\"input\":{}}]}}\n",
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
        "{\"type\":\"user\",\"sessionId\":\"s\",\"timestamp\":\"2026-01-01T00:00:00Z\",\"message\":{\"role\":\"user\",\"content\":[{\"type\":\"tool_result\",\"tool_use_id\":\"unknown\",\"content\":\"whatever\"}]}}\n",
    );

    assert_eq!(session.agents[0].timeline, &[]);
}

#[test]
fn a_repeated_result_replaces_the_earlier_one() {
    let session = load_synthetic_session(
        "result-repeated",
        "{\"type\":\"assistant\",\"sessionId\":\"s\",\"timestamp\":\"2026-01-01T00:00:00Z\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"tool_use\",\"id\":\"t1\",\"name\":\"Bash\",\"input\":{}}]}}\n\
         {\"type\":\"user\",\"sessionId\":\"s\",\"timestamp\":\"2026-01-01T00:00:01Z\",\"message\":{\"role\":\"user\",\"content\":[{\"type\":\"tool_result\",\"tool_use_id\":\"t1\",\"content\":\"first\"}]}}\n\
         {\"type\":\"user\",\"sessionId\":\"s\",\"timestamp\":\"2026-01-01T00:00:02Z\",\"message\":{\"role\":\"user\",\"content\":[{\"type\":\"tool_result\",\"tool_use_id\":\"t1\",\"is_error\":true,\"content\":\"second\"}]}}\n",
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

/// The meta rule keeps a line from giving entries, not a result from
/// reaching its Tool call: the red flag must agree with `tool_calls`.
#[test]
fn a_result_on_a_meta_line_still_attaches_to_its_tool_call() {
    let session = load_synthetic_session(
        "result-meta",
        "{\"type\":\"assistant\",\"sessionId\":\"s\",\"timestamp\":\"2026-01-01T00:00:00Z\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"tool_use\",\"id\":\"t1\",\"name\":\"Bash\",\"input\":{}}]}}\n\
         {\"type\":\"user\",\"sessionId\":\"s\",\"timestamp\":\"2026-01-01T00:00:01Z\",\"isMeta\":true,\"message\":{\"role\":\"user\",\"content\":[{\"type\":\"tool_result\",\"tool_use_id\":\"t1\",\"is_error\":true,\"content\":\"failed\"}]}}\n",
    );

    let agent = &session.agents[0];
    let TimelineEntry::ToolCall { result, .. } = &agent.timeline[0] else {
        panic!("expected a tool_call entry");
    };
    assert_eq!(
        result,
        &Some(ToolResult {
            content: "failed".to_string(),
            is_error: true,
        })
    );
    assert!(agent.tool_calls[0].is_error);
}

/// A reshaped tool result `content` or a text block without `text` must
/// not cost the whole line (CLAUDE.md: parsing stays tolerant): the line
/// still counts its LLM call and its error flag.
#[test]
fn a_reshaped_result_content_or_text_block_keeps_the_rest_of_the_line() {
    let session = load_synthetic_session(
        "reshaped-content",
        "{\"type\":\"assistant\",\"sessionId\":\"s\",\"timestamp\":\"2026-01-01T00:00:00Z\",\"message\":{\"id\":\"m1\",\"role\":\"assistant\",\"content\":[{\"type\":\"text\"},{\"type\":\"tool_use\",\"id\":\"t1\",\"name\":\"Bash\",\"input\":{}}],\"usage\":{\"input_tokens\":5,\"output_tokens\":7}}}\n\
         {\"type\":\"user\",\"sessionId\":\"s\",\"timestamp\":\"2026-01-01T00:00:01Z\",\"message\":{\"role\":\"user\",\"content\":[{\"type\":\"tool_result\",\"tool_use_id\":\"t1\",\"is_error\":true,\"content\":{\"unexpected\":\"shape\"}}]}}\n\
         {\"type\":\"assistant\",\"sessionId\":\"s\",\"timestamp\":\"2026-01-01T00:00:02Z\",\"message\":{\"id\":\"m2\",\"role\":\"assistant\",\"content\":[{\"type\":\"tool_use\",\"id\":\"t2\",\"name\":\"Read\",\"input\":{}}]}}\n\
         {\"type\":\"user\",\"sessionId\":\"s\",\"timestamp\":\"2026-01-01T00:00:03Z\",\"message\":{\"role\":\"user\",\"content\":[{\"type\":\"tool_result\",\"tool_use_id\":\"t2\",\"content\":[{\"text\":\"no type\"},{\"type\":\"image\"}]}]}}\n",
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

/// One assistant line: `id` is optional, the counters are `(input,
/// cache_read, cache_write, output)`.
fn assistant_line(id: Option<&str>, model: &str, counters: (u64, u64, u64, u64)) -> String {
    let (input, cache_read, cache_write, output) = counters;
    let id = id.map_or(String::new(), |id| format!("\"id\":\"{id}\","));
    format!(
        "{{\"type\":\"assistant\",\"sessionId\":\"s\",\"message\":{{\"role\":\"assistant\",{id}\"model\":\"{model}\",\"content\":[],\"usage\":{{\"input_tokens\":{input},\"cache_read_input_tokens\":{cache_read},\"cache_creation_input_tokens\":{cache_write},\"output_tokens\":{output}}}}}}}\n"
    )
}

fn context_of_main_agent(name: &str, lines: &str) -> Option<ContextSize> {
    load_synthetic_session(name, lines).agents[0]
        .context
        .clone()
}

fn context(tokens: u64, model: &str) -> Option<ContextSize> {
    Some(ContextSize {
        tokens,
        model: Some(model.to_string()),
        provider: Some("anthropic".to_string()),
    })
}

#[test]
fn the_context_size_is_input_plus_cache_read_plus_cache_write_of_the_last_call_not_a_sum() {
    let lines = [
        assistant_line(Some("m1"), "claude-a", (100, 50, 10, 999)),
        assistant_line(Some("m2"), "claude-a", (7, 300, 5, 999)),
    ]
    .concat();

    assert_eq!(
        context_of_main_agent("context-last", &lines),
        context(312, "claude-a")
    );
}

#[test]
fn a_last_call_of_size_zero_or_synthetic_is_skipped_and_the_call_before_counts() {
    let lines = [
        assistant_line(Some("m1"), "claude-a", (100, 50, 10, 1)),
        assistant_line(Some("m2"), "claude-a", (0, 0, 0, 40)),
        assistant_line(Some("m3"), "<synthetic>", (9000, 0, 0, 0)),
    ]
    .concat();

    assert_eq!(
        context_of_main_agent("context-skipped", &lines),
        context(160, "claude-a")
    );
}

#[test]
fn a_response_split_over_several_lines_keeps_the_max_of_each_counter() {
    let lines = [
        assistant_line(Some("m1"), "claude-a", (1, 1, 1, 1)),
        assistant_line(Some("m2"), "claude-a", (3, 100, 0, 1)),
        assistant_line(Some("m2"), "claude-a", (10, 90, 4, 5)),
    ]
    .concat();

    assert_eq!(
        context_of_main_agent("context-split", &lines),
        context(114, "claude-a")
    );
}

#[test]
fn a_call_without_a_message_id_counts() {
    let lines = [
        assistant_line(Some("m1"), "claude-a", (100, 0, 0, 1)),
        assistant_line(None, "claude-a", (5, 6, 7, 1)),
    ]
    .concat();

    assert_eq!(
        context_of_main_agent("context-no-id", &lines),
        context(18, "claude-a")
    );
}

#[test]
fn a_model_switch_gives_the_last_calls_model() {
    let lines = [
        assistant_line(Some("m1"), "claude-a", (100, 0, 0, 1)),
        assistant_line(Some("m2"), "claude-b", (40, 0, 0, 1)),
    ]
    .concat();

    assert_eq!(
        context_of_main_agent("context-switch", &lines),
        context(40, "claude-b")
    );
}

#[test]
fn a_compaction_after_the_last_call_changes_nothing() {
    let compaction = "{\"type\":\"user\",\"sessionId\":\"s\",\"isCompactSummary\":true,\"message\":{\"role\":\"user\",\"content\":\"summary of the work\"}}\n";
    let lines = [
        assistant_line(Some("m1"), "claude-a", (100, 0, 0, 1)),
        compaction.to_string(),
    ]
    .concat();

    assert_eq!(
        context_of_main_agent("context-compaction", &lines),
        context(100, "claude-a")
    );
}

#[test]
fn an_agent_with_no_llm_call_has_no_context_size() {
    let lines = "{\"type\":\"user\",\"sessionId\":\"s\",\"message\":{\"role\":\"user\",\"content\":\"hi\"}}\n";

    assert_eq!(context_of_main_agent("context-none", lines), None);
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

    let copilot = root.join("copilot");
    assert!(
        files.iter().any(|file| file.starts_with(&copilot)),
        "expected fixture files under {copilot:?}"
    );

    for file in files {
        let content = fs::read_to_string(&file).unwrap();
        if let Some(leaked) = find_leaked_home_path(&content) {
            panic!("{} leaks a real home path: {leaked:?}", file.display());
        }
    }
}

// --- Calls (spec #214, ticket #215) -------------------------------------

fn calls_fixture(name: &str) -> Session {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/calls/claude-code/projects/-Users-demo-code-calls-app")
        .join(name);
    load(&ClaudeCodeAdapter, &path).unwrap()
}

fn at(text: &str) -> Option<chrono::DateTime<chrono::Utc>> {
    Some(text.parse().unwrap())
}

#[test]
fn a_model_switch_inside_one_agent_gives_one_call_per_response_with_its_own_model() {
    let session = calls_fixture("ca110001-0000-4000-8000-000000000001.jsonl");
    let agent = &session.agents[0];

    let models: Vec<_> = agent.calls.iter().map(|c| c.model.as_deref()).collect();
    assert_eq!(
        models,
        [
            Some("claude-sonnet-4-5-20250929"),
            Some("claude-sonnet-4-5-20250929"),
            Some("claude-opus-5-5"),
            Some("<synthetic>"),
        ]
    );
    // A response split over two lines keeps the max of each counter; its
    // start is the entry before its first line, its end its last line.
    let first = &agent.calls[0];
    assert_eq!(
        (
            first.usage.input,
            first.usage.output,
            first.usage.cache_write
        ),
        (10, 60, 2000)
    );
    assert_eq!(first.started_at, at("2026-10-01T09:00:00Z"));
    assert_eq!(first.ended_at, at("2026-10-01T09:00:05Z"));
    assert_eq!(agent.calls[2].started_at, at("2026-10-01T09:00:30Z"));
    assert_eq!(agent.calls[2].ended_at, at("2026-10-01T09:00:40Z"));
    assert!(agent.calls.iter().all(|c| c.recorded_cost.is_none()));
    assert!(
        agent
            .calls
            .iter()
            .all(|c| c.provider.as_deref() == Some("anthropic"))
    );
    // The synthetic message made up locally used no token.
    assert_eq!(agent.calls[3].usage.total(), 0);

    // The agent's totals derive from its calls.
    assert_eq!(agent.llm_calls, 4);
    assert_eq!(
        (
            agent.usage.input,
            agent.usage.output,
            agent.usage.cache_read,
            agent.usage.cache_write
        ),
        (37, 180, 4110, 2500)
    );
    assert_eq!(agent.model.as_deref(), Some("claude-sonnet-4-5-20250929"));
    // The last call of non-zero size that is not synthetic: the opus one.
    assert_eq!(
        agent.context,
        Some(ContextSize {
            tokens: 2615,
            model: Some("claude-opus-5-5".to_string()),
            provider: Some("anthropic".to_string()),
        })
    );
}

#[test]
fn a_compaction_shows_as_a_drop_of_the_context_size_between_two_calls() {
    let session = calls_fixture("ca110002-0000-4000-8000-000000000002.jsonl");
    let agent = &session.agents[0];

    let sizes: Vec<u64> = agent
        .calls
        .iter()
        .map(|c| c.usage.prompt_tokens())
        .collect();
    assert_eq!(sizes, [150_020, 152_008, 9_006]);
    assert_eq!(agent.context.as_ref().unwrap().tokens, 9_006);
    // The summary line is the entry just before the post-compaction call.
    assert_eq!(agent.calls[2].started_at, at("2026-10-01T10:05:01Z"));
}

#[test]
fn a_subagent_woken_up_twice_keeps_both_bursts_of_calls_apart() {
    let session = calls_fixture("ca110003-0000-4000-8000-000000000003.jsonl");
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
            (at("2026-10-01T11:00:05Z"), at("2026-10-01T11:00:10Z")),
            (at("2026-10-01T11:00:12Z"), at("2026-10-01T11:00:30Z")),
            (at("2026-10-01T14:00:05Z"), at("2026-10-01T14:00:20Z")),
            (at("2026-10-01T14:00:25Z"), at("2026-10-01T14:00:50Z")),
        ]
    );
    assert_eq!(sub.llm_calls, 4);
    assert_eq!(sub.model.as_deref(), Some("claude-haiku-4-5-20251001"));
}

// --- Tool intervals (spec #214, ticket #221) ----------------------------

#[test]
fn a_tool_call_ends_at_the_line_of_its_result() {
    let session = calls_fixture("ca110003-0000-4000-8000-000000000003.jsonl");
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
fn a_tool_call_with_no_result_has_no_end_and_a_repeated_result_gives_the_last() {
    let session = load_synthetic_session(
        "tool-ends",
        "{\"type\":\"assistant\",\"sessionId\":\"s\",\"timestamp\":\"2026-01-01T00:00:00Z\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"tool_use\",\"id\":\"t1\",\"name\":\"Bash\",\"input\":{}},{\"type\":\"tool_use\",\"id\":\"t2\",\"name\":\"Bash\",\"input\":{}}]}}\n\
         {\"type\":\"user\",\"sessionId\":\"s\",\"timestamp\":\"2026-01-01T00:00:01Z\",\"message\":{\"role\":\"user\",\"content\":[{\"type\":\"tool_result\",\"tool_use_id\":\"t1\",\"content\":\"first\"}]}}\n\
         {\"type\":\"user\",\"sessionId\":\"s\",\"timestamp\":\"2026-01-01T00:00:02Z\",\"message\":{\"role\":\"user\",\"content\":[{\"type\":\"tool_result\",\"tool_use_id\":\"t1\",\"content\":\"second\"}]}}\n",
    );

    let ends: Vec<_> = session.agents[0]
        .tool_calls
        .iter()
        .map(|t| t.ended_at)
        .collect();
    assert_eq!(ends, [at("2026-01-01T00:00:02Z"), None]);
}

fn turns_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/turns/claude-code/projects/-Users-demo-code-turns-app")
}

fn load_turn_session(file: &str) -> Session {
    load(&ClaudeCodeAdapter, &turns_root().join(file)).unwrap()
}

#[test]
fn the_main_agent_turn_follows_the_last_fact_of_its_session() {
    let cases = [
        // `end_turn`, then a `turn_duration` line.
        (
            "7e000100-0000-4000-8000-000000000001.jsonl",
            Some(AgentTurn::Ended),
        ),
        // A tool call with no result.
        (
            "7e000200-0000-4000-8000-000000000002.jsonl",
            Some(AgentTurn::InProgress),
        ),
        // Text in the middle of a turn: `stop_reason` is `tool_use`.
        (
            "7e000300-0000-4000-8000-000000000003.jsonl",
            Some(AgentTurn::InProgress),
        ),
        // `[Request interrupted by user for tool use]`.
        (
            "7e000400-0000-4000-8000-000000000004.jsonl",
            Some(AgentTurn::Ended),
        ),
        // An API error message: `stop_sequence`.
        (
            "7e000500-0000-4000-8000-000000000005.jsonl",
            Some(AgentTurn::Ended),
        ),
        // A Prompt after an `end_turn`.
        (
            "7e000600-0000-4000-8000-000000000006.jsonl",
            Some(AgentTurn::InProgress),
        ),
    ];

    for (file, expected) in cases {
        let session = load_turn_session(file);

        assert_eq!(session.issues, Vec::new(), "{file}");
        assert_eq!(session.main_agent().unwrap().turn, expected, "{file}");
    }
}

#[test]
fn loads_a_session_whose_turn_ended() {
    let session = load_turn_session("7e000100-0000-4000-8000-000000000001.jsonl");

    insta::assert_yaml_snapshot!(session);
}

#[test]
fn loads_a_session_whose_turn_is_in_progress_on_a_tool_with_no_result() {
    let session = load_turn_session("7e000200-0000-4000-8000-000000000002.jsonl");

    insta::assert_yaml_snapshot!(session);
}

#[test]
fn loads_a_session_with_text_in_the_middle_of_a_turn() {
    let session = load_turn_session("7e000300-0000-4000-8000-000000000003.jsonl");

    insta::assert_yaml_snapshot!(session);
}

#[test]
fn loads_a_session_whose_turn_was_interrupted() {
    let session = load_turn_session("7e000400-0000-4000-8000-000000000004.jsonl");

    insta::assert_yaml_snapshot!(session);
}

#[test]
fn loads_a_session_whose_turn_ended_on_an_error() {
    let session = load_turn_session("7e000500-0000-4000-8000-000000000005.jsonl");

    insta::assert_yaml_snapshot!(session);
}

#[test]
fn loads_a_session_with_a_prompt_after_an_end_of_turn() {
    let session = load_turn_session("7e000600-0000-4000-8000-000000000006.jsonl");

    insta::assert_yaml_snapshot!(session);
}
