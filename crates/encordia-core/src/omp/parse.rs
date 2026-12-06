//! From raw lines to the common model.

use std::collections::HashMap;
use std::io::BufRead;

use chrono::{DateTime, TimeDelta, Utc};

use super::raw::{RawAssistantMessage, RawBlock, RawContent, RawLine, RawMessage};
use crate::model::{
    Agent, LlmCallUsage, ParseIssue, RecordedCost, TimelineEntry, ToolCall, ToolResult, TurnFact,
    Usage,
};
use crate::tool_result::tool_result_text;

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
/// `"type":"message"` entries feed the agent; the header, the title slot
/// and every other entry type other than `compaction` are skipped
/// (`RawLine::Unknown`). Within a message, `user`, `assistant` and
/// `toolResult` roles matter; every other role (`developer`,
/// `bashExecution`, ...) is `RawMessage::Other` and contributes nothing,
/// excluded as meta from the timeline (spec #54).
///
/// No tree walk (ADR 0001): every entry in the file counts, whatever branch
/// it sits on.
///
/// Subagent identity and parent linkage (dotted filename ids, orphan
/// fallback) are resolved by the caller (`OmpAdapter::parse_session`), which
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
        context: None,
        turn: None,
        turn_fact_count: 0,
        calls: Vec::new(),
        tool_calls: Vec::new(),
        timeline: Vec::new(),
    };
    let mut spawns = Spawns::default();
    // What the messages said about the Agent turn, in session order.
    let mut turn_facts: Vec<TurnFact> = Vec::new();

    // Every assistant message, in file order whatever its branch, is one
    // LLM call; the agent's totals derive from them (ADR 0017).
    let mut calls: Vec<LlmCallUsage> = Vec::new();
    // tool call id → its index in `agent.tool_calls`, to attach its result.
    let mut tool_index: HashMap<String, usize> = HashMap::new();
    // tool call id → its index in `agent.timeline`, same matching rule as
    // `tool_index` (spec #54).
    let mut timeline_tool_index: HashMap<String, usize> = HashMap::new();

    for line in lines {
        let entry = match line {
            RawLine::Message(entry) => entry,
            RawLine::Compaction(compaction) => {
                if let Some(text) = &compaction.summary {
                    agent.timeline.push(TimelineEntry::CompactionSummary {
                        timestamp: compaction.timestamp,
                        text: text.clone(),
                    });
                }
                continue;
            }
            RawLine::Session(_) | RawLine::Unknown => continue,
        };

        if let Some(ts) = entry.timestamp {
            agent.started_at = Some(agent.started_at.map_or(ts, |start| start.min(ts)));
            agent.ended_at = Some(agent.ended_at.map_or(ts, |end| end.max(ts)));
        }

        let Some(message) = &entry.message else {
            continue;
        };

        match message {
            RawMessage::User(user) => {
                turn_facts.push(TurnFact::InProgress);
                push_prompts(&mut agent.timeline, entry.timestamp, &user.content);
            }
            RawMessage::Assistant(assistant) => {
                // One entry per completed call: no dedup by message id
                // (unlike Claude Code, which can split one response over
                // several lines).
                calls.push(call_of(assistant, entry.timestamp));
                turn_facts.extend(assistant.stop_fact());
                if agent.model.is_none() {
                    agent.model = assistant.model.clone();
                    agent.provider = assistant.provider.clone();
                }

                for block in &assistant.content {
                    match block {
                        RawBlock::Text { text } => {
                            agent.timeline.push(TimelineEntry::Reply {
                                timestamp: entry.timestamp,
                                text: text.clone(),
                            });
                        }
                        RawBlock::Thinking { thinking } => {
                            if !thinking.trim().is_empty() {
                                agent.timeline.push(TimelineEntry::Thinking {
                                    timestamp: entry.timestamp,
                                    text: thinking.clone(),
                                });
                            }
                        }
                        RawBlock::ToolCall {
                            id,
                            name,
                            arguments,
                        } => {
                            tool_index.insert(id.clone(), agent.tool_calls.len());
                            agent.tool_calls.push(ToolCall {
                                id: id.clone(),
                                name: name.clone(),
                                is_error: false,
                                started_at: entry.timestamp,
                                ended_at: None,
                            });
                            timeline_tool_index.insert(id.clone(), agent.timeline.len());
                            agent.timeline.push(TimelineEntry::ToolCall {
                                timestamp: entry.timestamp,
                                id: id.clone(),
                                name: name.clone(),
                                arguments: arguments.clone(),
                                result: None,
                            });
                        }
                        RawBlock::Other => {}
                    }
                }
            }
            RawMessage::ToolResult(result) => {
                turn_facts.push(TurnFact::InProgress);
                if let Some(tool_call_id) = &result.tool_call_id {
                    if let Some(&index) = tool_index.get(tool_call_id) {
                        agent.tool_calls[index].is_error = result.is_error.unwrap_or(false);
                        agent.tool_calls[index].ended_at = entry.timestamp;
                    }
                    if let Some(&index) = timeline_tool_index.get(tool_call_id)
                        && let TimelineEntry::ToolCall { result: slot, .. } =
                            &mut agent.timeline[index]
                    {
                        *slot = Some(ToolResult {
                            content: tool_result_text(&result.content),
                            is_error: result.is_error.unwrap_or(false),
                        });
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

    agent.set_calls(calls);
    agent.set_turn_facts(&turn_facts);

    (agent, spawns)
}

/// One assistant message as an LLM call. It starts at `message.timestamp`
/// (epoch ms), else at the entry's timestamp; it ends at
/// `message.completedAt`, else at its start plus `message.duration` (ms),
/// else at the entry's timestamp. A missing counter counts as 0 and a
/// missing date stays `None`.
fn call_of(
    assistant: &RawAssistantMessage,
    entry_timestamp: Option<DateTime<Utc>>,
) -> LlmCallUsage {
    let started_at = assistant
        .timestamp
        .and_then(from_epoch_millis)
        .or(entry_timestamp);
    let ended_at = assistant
        .completed_at
        .and_then(from_epoch_millis)
        .or_else(|| {
            let micros = (assistant.duration? * 1000.0).round();
            // An absurd duration overflows the date: no end from it.
            started_at?.checked_add_signed(TimeDelta::microseconds(micros as i64))
        })
        .or(entry_timestamp);

    let usage: Usage = assistant.usage.map(Usage::from).unwrap_or_default();
    let recorded_cost = assistant
        .usage
        .and_then(|usage| usage.cost)
        .map(RecordedCost::from);

    LlmCallUsage {
        started_at,
        ended_at,
        model: assistant.model.clone(),
        provider: assistant.provider.clone(),
        usage,
        recorded_cost,
    }
}

fn from_epoch_millis(millis: f64) -> Option<DateTime<Utc>> {
    DateTime::from_timestamp_millis(millis as i64)
}

/// A `user` message's `content`: one Prompt per `text` block, one Prompt
/// for a plain string (spec #54).
fn push_prompts(
    timeline: &mut Vec<TimelineEntry>,
    timestamp: Option<DateTime<Utc>>,
    content: &RawContent,
) {
    match content {
        RawContent::Text(text) => {
            timeline.push(TimelineEntry::Prompt {
                timestamp,
                text: text.clone(),
            });
        }
        RawContent::Blocks(blocks) => {
            for block in blocks {
                if let RawBlock::Text { text } = block {
                    timeline.push(TimelineEntry::Prompt {
                        timestamp,
                        text: text.clone(),
                    });
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::AgentTurn;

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

    fn turn_of(input: &str) -> Option<AgentTurn> {
        agent_without_issues(input).turn
    }

    const PROMPT: &str = r#"{"type":"message","id":"u1","message":{"role":"user","content":[{"type":"text","text":"go"}]}}"#;

    fn assistant(stop_reason: &str) -> String {
        format!(
            r#"{{"type":"message","id":"a1","message":{{"role":"assistant","content":[{{"type":"text","text":"hi"}}],"stopReason":{stop_reason}}}}}"#
        )
    }

    #[test]
    fn a_stop_aborted_or_error_message_ends_the_turn_and_tool_use_keeps_it_in_progress() {
        for ended in ["stop", "aborted", "error"] {
            let input = format!("{PROMPT}\n{}", assistant(&format!("\"{ended}\"")));
            assert_eq!(turn_of(&input), Some(AgentTurn::Ended), "{ended}");
        }

        let input = format!("{PROMPT}\n{}", assistant("\"toolUse\""));
        assert_eq!(turn_of(&input), Some(AgentTurn::InProgress));
    }

    #[test]
    fn a_stop_reason_that_is_missing_null_unknown_or_not_a_string_is_no_fact() {
        let after_a_prompt =
            |stop_reason: &str| turn_of(&format!("{PROMPT}\n{}", assistant(stop_reason)));

        // The Prompt is the last fact: the assistant message adds none.
        assert_eq!(after_a_prompt("null"), Some(AgentTurn::InProgress));
        assert_eq!(after_a_prompt("\"length\""), Some(AgentTurn::InProgress));
        assert_eq!(after_a_prompt("42"), Some(AgentTurn::InProgress));
        assert_eq!(
            turn_of(r#"{"type":"message","id":"a1","message":{"role":"assistant"}}"#),
            None
        );
    }

    #[test]
    fn a_tool_result_or_a_prompt_puts_the_turn_back_in_progress() {
        let ended = format!("{PROMPT}\n{}", assistant("\"stop\""));
        let result = r#"{"type":"message","id":"r1","message":{"role":"toolResult","toolCallId":"t1","content":"ok"}}"#;

        assert_eq!(
            turn_of(&format!("{ended}\n{result}")),
            Some(AgentTurn::InProgress)
        );
        assert_eq!(
            turn_of(&format!("{ended}\n{PROMPT}")),
            Some(AgentTurn::InProgress)
        );
    }

    #[test]
    fn messages_of_another_role_and_other_lines_leave_the_turn_as_it_is() {
        let ended = format!("{PROMPT}\n{}", assistant("\"stop\""));
        let developer =
            r#"{"type":"message","id":"d1","message":{"role":"developer","content":"notice"}}"#;
        let title = r#"{"type":"title","title":"x"}"#;

        assert_eq!(
            turn_of(&format!("{ended}\n{developer}\n{title}")),
            Some(AgentTurn::Ended)
        );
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

    /// Parses one agent from `input`, asserting no line was dropped.
    fn agent_without_issues(input: &str) -> Agent {
        let parsed = parse_lines(input.as_bytes(), "test.jsonl");
        assert_eq!(parsed.issues, Vec::new());
        build_agent("main", None, &parsed.lines).0
    }

    #[test]
    fn user_block_without_type_is_skipped_and_its_text_block_kept() {
        let input = r#"{"type":"message","id":"u1","message":{"role":"user","content":[{"type":"text","text":"do it"},{"text":"no type"}]}}"#;

        let agent = agent_without_issues(input);

        assert_eq!(
            agent.timeline,
            vec![TimelineEntry::Prompt {
                timestamp: None,
                text: "do it".to_string(),
            }]
        );
    }

    #[test]
    fn assistant_block_without_type_keeps_the_llm_call_and_other_blocks() {
        let with_block = r#"{"type":"message","id":"a1","message":{"role":"assistant","provider":"anthropic","model":"m","content":[{"type":"text","text":"hi"},{"text":"no type"},{"type":"toolCall","id":"t1","name":"bash"}],"usage":{"input":10,"output":5,"cacheRead":0,"cacheWrite":0,"cost":{"total":0.01}}}}"#;
        let without_block = r#"{"type":"message","id":"a1","message":{"role":"assistant","provider":"anthropic","model":"m","content":[{"type":"text","text":"hi"},{"type":"toolCall","id":"t1","name":"bash"}],"usage":{"input":10,"output":5,"cacheRead":0,"cacheWrite":0,"cost":{"total":0.01}}}}"#;

        let agent = agent_without_issues(with_block);

        assert_eq!(agent.llm_calls, 1);
        assert_eq!(agent.timeline.len(), 2);
        assert_eq!(agent, agent_without_issues(without_block));
    }

    #[test]
    fn tool_call_missing_id_or_name_is_skipped() {
        let with_blocks = r#"{"type":"message","id":"a1","message":{"role":"assistant","model":"m","content":[{"type":"toolCall","name":"bash"},{"type":"text","text":"hi"},{"type":"toolCall","id":"t0"},{"type":"toolCall","id":"t1","name":"read"}],"usage":{"input":10,"output":5,"cacheRead":0,"cacheWrite":0,"cost":{"total":0.01}}}}"#;
        let without_blocks = r#"{"type":"message","id":"a1","message":{"role":"assistant","model":"m","content":[{"type":"text","text":"hi"},{"type":"toolCall","id":"t1","name":"read"}],"usage":{"input":10,"output":5,"cacheRead":0,"cacheWrite":0,"cost":{"total":0.01}}}}"#;

        let agent = agent_without_issues(with_blocks);

        assert_eq!(agent.llm_calls, 1);
        assert_eq!(agent.tool_calls.len(), 1);
        assert_eq!(agent, agent_without_issues(without_blocks));
    }
}
