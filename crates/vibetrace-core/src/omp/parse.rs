//! From raw lines to the common model.

use std::collections::HashMap;
use std::io::BufRead;

use super::raw::{RawBlock, RawLine, RawMessage};
use crate::model::{Agent, ParseIssue, ToolCall, Usage};

/// Result of reading one transcript file.
#[derive(Debug, Default)]
pub struct ParsedFile {
    pub lines: Vec<RawLine>,
    pub issues: Vec<ParseIssue>,
}

/// Reads a JSONL transcript. A broken line never stops the reading: it is
/// recorded in `issues` and we move on.
pub fn parse_lines(reader: impl BufRead, file_label: &str) -> ParsedFile {
    let mut parsed = ParsedFile::default();
    for (index, line) in reader.lines().enumerate() {
        let line_no = index + 1;
        let text = match line {
            Ok(text) => text,
            Err(err) => {
                parsed
                    .issues
                    .push(issue(file_label, line_no, err.to_string()));
                continue;
            }
        };
        if text.trim().is_empty() {
            continue;
        }
        match serde_json::from_str::<RawLine>(&text) {
            Ok(raw) => parsed.lines.push(raw),
            Err(err) => parsed
                .issues
                .push(issue(file_label, line_no, err.to_string())),
        }
    }
    parsed
}

fn issue(file: &str, line: usize, message: String) -> ParseIssue {
    ParseIssue {
        file: file.to_string(),
        line,
        message,
    }
}

/// What we learn about the subagents spawned by an agent's `task` tool
/// calls: a `toolName == "task"` result's `details.progress[]` gives, in
/// one shot, a spawned child's dotted id and its agent type, both tied to
/// that result's `toolCallId`. Mirrors Claude Code's `Spawns`
/// (`claude_code/parse.rs`), simpler here since omp gives both facts
/// together instead of across two separate places (a tool call's input and
/// its result).
#[derive(Debug, Default)]
pub struct Spawns {
    /// spawned subagent's dotted id → (id of the spawning tool call, agent type).
    pub by_child_id: HashMap<String, (String, String)>,
}

/// Every `{"id","agent"}` entry of a `task` result's `details.progress[]`.
/// Tolerant of a missing or reshaped `details`/`progress`: they just yield
/// no entries, never a parse failure (`details` is a raw `Value`, see
/// `raw::RawToolResultMessage`).
fn progress_entries(details: &serde_json::Value) -> impl Iterator<Item = (&str, &str)> {
    details
        .get("progress")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let id = entry.get("id")?.as_str()?;
            let agent = entry.get("agent")?.as_str()?;
            Some((id, agent))
        })
}

/// Builds the main agent from a session's transcript lines.
///
/// Only `"type":"message"` entries feed the agent; the header, the title
/// slot and every other entry type are skipped (`RawLine::Unknown`). Within
/// those, only the `assistant` and `toolResult` roles matter; every other
/// role is `RawMessage::Other` and contributes nothing.
///
/// No tree walk (ADR 0001): every entry in the file counts, whatever branch
/// it sits on.
///
/// Subagent identity and parent linkage (dotted filename ids, orphan
/// fallback) are resolved by the caller (`OmpAdapter::load_session`), which
/// knows every loaded file. This function only aggregates the entries of
/// the one file it is given, and returns the `Spawns` it learned from any
/// `task` tool result so the caller can link across files.
pub fn build_agent(id: &str, parent_id: Option<&str>, lines: &[RawLine]) -> (Agent, Spawns) {
    let mut agent = Agent {
        id: id.to_string(),
        parent_id: parent_id.map(str::to_string),
        spawned_by_tool_call: None,
        agent_type: None,
        description: None,
        model: None,
        provider: None,
        started_at: None,
        ended_at: None,
        llm_calls: 0,
        usage: Usage::default(),
        recorded_cost: None,
        tool_calls: Vec::new(),
        timeline: Vec::new(),
    };
    let mut spawns = Spawns::default();

    // All-or-nothing recorded cost (ADR 0002): summed while every billed
    // assistant message carries a `cost`; forced to `None` for good as soon
    // as one with non-zero usage doesn't.
    let mut cost_sum = 0.0;
    let mut cost_known = true;
    // tool call id → its index in `agent.tool_calls`, to attach its result.
    let mut tool_index: HashMap<String, usize> = HashMap::new();

    for line in lines {
        let RawLine::Message(entry) = line else {
            continue;
        };

        if let Some(ts) = entry.timestamp {
            agent.started_at = Some(agent.started_at.map_or(ts, |start| start.min(ts)));
            agent.ended_at = Some(agent.ended_at.map_or(ts, |end| end.max(ts)));
        }

        let Some(message) = &entry.message else {
            continue;
        };

        match message {
            RawMessage::Assistant(assistant) => {
                // One entry per completed call: no dedup by message id
                // (unlike Claude Code, which can split one response over
                // several lines).
                agent.llm_calls += 1;
                if agent.model.is_none() {
                    agent.model = assistant.model.clone();
                    agent.provider = assistant.provider.clone();
                }

                let usage: Usage = assistant.usage.map(Usage::from).unwrap_or_default();
                agent.usage += usage;

                match assistant.usage.and_then(|u| u.cost) {
                    Some(cost) => cost_sum += cost.total,
                    None if usage.total() > 0 => cost_known = false,
                    None => {}
                }

                for block in &assistant.content {
                    if let RawBlock::ToolCall { id, name } = block {
                        tool_index.insert(id.clone(), agent.tool_calls.len());
                        agent.tool_calls.push(ToolCall {
                            id: id.clone(),
                            name: name.clone(),
                            is_error: false,
                            started_at: entry.timestamp,
                        });
                    }
                }
            }
            RawMessage::ToolResult(result) => {
                if let Some(tool_call_id) = &result.tool_call_id {
                    if let Some(&index) = tool_index.get(tool_call_id) {
                        agent.tool_calls[index].is_error = result.is_error.unwrap_or(false);
                    }
                    if result.tool_name.as_deref() == Some("task") {
                        for (child_id, agent_type) in progress_entries(&result.details) {
                            spawns.by_child_id.insert(
                                child_id.to_string(),
                                (tool_call_id.clone(), agent_type.to_string()),
                            );
                        }
                    }
                }
            }
            RawMessage::Other => {}
        }
    }

    agent.recorded_cost = if agent.llm_calls > 0 && cost_known {
        Some(cost_sum)
    } else {
        None
    };

    (agent, spawns)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn broken_and_unknown_lines_do_not_stop_parsing() {
        let input = r#"{"type":"session","version":3,"id":"s1"}
{not json
{"type":"some-future-type","whatever":1}

{"type":"message","id":"a1","message":{"role":"assistant","model":"m","usage":{"input":3,"output":1,"cacheRead":0,"cacheWrite":0}}}"#;

        let parsed = parse_lines(input.as_bytes(), "test.jsonl");

        assert_eq!(parsed.lines.len(), 3);
        assert_eq!(parsed.issues.len(), 1);
        assert_eq!(parsed.issues[0].line, 2);
        assert!(matches!(parsed.lines[1], RawLine::Unknown));
    }

    #[test]
    fn llm_calls_counts_an_errored_message_with_all_zero_usage() {
        let input = r#"{"type":"message","id":"a1","timestamp":"2026-09-20T10:00:00Z","message":{"role":"assistant","provider":"anthropic","model":"m","usage":{"input":10,"output":5,"cacheRead":0,"cacheWrite":0,"cost":{"total":0.01}},"stopReason":"toolUse"}}
{"type":"message","id":"a2","timestamp":"2026-09-20T10:00:01Z","message":{"role":"assistant","provider":"anthropic","model":"m","usage":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0},"stopReason":"error"}}"#;

        let parsed = parse_lines(input.as_bytes(), "test.jsonl");
        let (agent, _) = build_agent("main", None, &parsed.lines);

        assert_eq!(agent.llm_calls, 2);
        assert_eq!(agent.usage.input, 10);
        assert_eq!(agent.usage.output, 5);
    }

    #[test]
    fn recorded_cost_is_none_when_one_billed_message_lacks_cost() {
        let input = r#"{"type":"message","id":"a1","message":{"role":"assistant","model":"m","usage":{"input":10,"output":5,"cacheRead":0,"cacheWrite":0,"cost":{"total":0.01}}}}
{"type":"message","id":"a2","message":{"role":"assistant","model":"m","usage":{"input":4,"output":2,"cacheRead":0,"cacheWrite":0}}}"#;

        let parsed = parse_lines(input.as_bytes(), "test.jsonl");
        let (agent, _) = build_agent("main", None, &parsed.lines);

        assert_eq!(agent.recorded_cost, None);
    }

    #[test]
    fn recorded_cost_ignores_missing_cost_on_an_all_zero_usage_message() {
        let input = r#"{"type":"message","id":"a1","message":{"role":"assistant","model":"m","usage":{"input":10,"output":5,"cacheRead":0,"cacheWrite":0,"cost":{"total":0.01}}}}
{"type":"message","id":"a2","message":{"role":"assistant","model":"m","usage":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0},"stopReason":"error"}}"#;

        let parsed = parse_lines(input.as_bytes(), "test.jsonl");
        let (agent, _) = build_agent("main", None, &parsed.lines);

        assert_eq!(agent.recorded_cost, Some(0.01));
    }

    #[test]
    fn tool_call_is_error_comes_from_the_matching_tool_result() {
        let input = r#"{"type":"message","id":"a1","timestamp":"2026-09-20T10:00:00Z","message":{"role":"assistant","model":"m","content":[{"type":"toolCall","id":"t1","name":"bash"}]}}
{"type":"message","id":"r1","message":{"role":"toolResult","toolCallId":"t1","toolName":"bash","isError":true}}"#;

        let parsed = parse_lines(input.as_bytes(), "test.jsonl");
        let (agent, _) = build_agent("main", None, &parsed.lines);

        assert_eq!(agent.tool_calls.len(), 1);
        assert!(agent.tool_calls[0].is_error);
    }

    #[test]
    fn task_tool_result_links_batch_spawned_subagents_to_their_tool_call() {
        let input = r#"{"type":"message","id":"a1","timestamp":"2026-09-20T10:00:00Z","message":{"role":"assistant","model":"m","content":[{"type":"toolCall","id":"toolu_task1","name":"task"}]}}
{"type":"message","id":"r1","message":{"role":"toolResult","toolCallId":"toolu_task1","toolName":"task","details":{"progress":[{"id":"Child1","agent":"explore"},{"id":"Child2","agent":"smoke"}]}}}"#;

        let parsed = parse_lines(input.as_bytes(), "test.jsonl");
        let (_, spawns) = build_agent("main", None, &parsed.lines);

        assert_eq!(
            spawns.by_child_id.get("Child1"),
            Some(&("toolu_task1".to_string(), "explore".to_string()))
        );
        assert_eq!(
            spawns.by_child_id.get("Child2"),
            Some(&("toolu_task1".to_string(), "smoke".to_string()))
        );
    }

    #[test]
    fn non_task_tool_result_details_are_ignored() {
        let input = r#"{"type":"message","id":"a1","message":{"role":"assistant","model":"m","content":[{"type":"toolCall","id":"t1","name":"bash"}]}}
{"type":"message","id":"r1","message":{"role":"toolResult","toolCallId":"t1","toolName":"bash","details":{"progress":[{"id":"NotASubagent","agent":"whatever"}]}}}"#;

        let parsed = parse_lines(input.as_bytes(), "test.jsonl");
        let (_, spawns) = build_agent("main", None, &parsed.lines);

        assert!(spawns.by_child_id.is_empty());
    }
}
