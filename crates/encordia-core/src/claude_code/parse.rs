//! From raw lines to the common model.

use std::collections::HashMap;
use std::io::BufRead;

use chrono::{DateTime, Utc};
use serde_json::Value;

use super::raw::{RawBlock, RawContent, RawEntry, RawLine, RawMessage};
use crate::jsonl::read_jsonl;
use crate::model::{
    Agent, LlmCallUsage, ParseIssue, SYNTHETIC_MODEL, TimelineEntry, ToolCall, ToolResult,
    TurnFact, Usage,
};
use crate::tool_result::tool_result_text;

/// Claude Code only ever talks to Anthropic: the provider of every agent
/// and every call.
const PROVIDER: &str = "anthropic";

/// Result of reading one transcript file.
#[derive(Debug, Default)]
pub struct ParsedFile {
    pub lines: Vec<RawLine>,
    pub issues: Vec<ParseIssue>,
}

/// Reads a JSONL transcript. A broken line never stops the reading: it is
/// recorded in `issues` and we move on.
pub fn parse_lines(reader: impl BufRead, file_label: &str) -> ParsedFile {
    let read = read_jsonl::<RawLine>(reader.lines(), file_label);
    ParsedFile {
        lines: read.events.into_iter().map(|(_, line)| line).collect(),
        issues: read.issues,
    }
}

/// What we learn about the subagents spawned by an agent.
#[derive(Debug, Default)]
pub struct Spawns {
    /// subagent id → id of the tool call that spawned it.
    pub tool_call_by_agent: HashMap<String, String>,
    /// tool call id → requested subagent type (e.g. "Explore").
    pub agent_type_by_tool_call: HashMap<String, String>,
}

/// Builds one agent from its transcript lines.
pub fn build_agent(id: &str, parent_id: Option<&str>, lines: &[RawLine]) -> (Agent, Spawns) {
    let mut agent = Agent {
        id: id.to_string(),
        parent_id: parent_id.map(str::to_string),
        spawned_by_tool_call: None,
        agent_type: None,
        description: None,
        model: None,
        provider: Some(PROVIDER.to_string()),
        started_at: None,
        ended_at: None,
        llm_calls: 0,
        usage: Usage::default(),
        // Claude Code never writes a cost in its transcript.
        recorded_cost: None,
        context: None,
        turn: None,
        turn_fact_count: 0,
        calls: Vec::new(),
        tool_calls: Vec::new(),
        timeline: Vec::new(),
    };
    let mut spawns = Spawns::default();
    // What the lines said about the Agent turn, in session order.
    let mut turn_facts: Vec<TurnFact> = Vec::new();

    // One API response can be split over several lines, each repeating the
    // usage. We keep one entry per response id, taking the max of each
    // counter to also be safe if an early line carries partial counts. A
    // line with no id is a response of its own. Responses stay in the order
    // they first appear: they are the agent's calls.
    let mut responses: Vec<Response> = Vec::new();
    let mut response_index: HashMap<String, usize> = HashMap::new();
    // The timestamp of the last entry read so far: the start of a response
    // whose first line comes next.
    let mut previous_timestamp: Option<DateTime<Utc>> = None;
    // tool call id → its index in `agent.tool_calls`, to attach results.
    let mut tool_index: HashMap<String, usize> = HashMap::new();
    // tool call id → its index in `agent.timeline`, same matching rule as
    // `tool_index` but skipping calls from a meta line, which never get a
    // timeline entry to attach a result to.
    let mut timeline_tool_index: HashMap<String, usize> = HashMap::new();

    for line in lines {
        let (entry, is_assistant) = match line {
            RawLine::User(entry) => (entry, false),
            RawLine::Assistant(entry) => (entry, true),
            RawLine::System(system) => {
                if system.ends_a_turn() {
                    turn_facts.push(TurnFact::Ended);
                }
                continue;
            }
            RawLine::Unknown => continue,
        };

        let entry_timestamp = entry.timestamp;
        if let Some(ts) = entry_timestamp {
            agent.started_at = Some(agent.started_at.map_or(ts, |start| start.min(ts)));
            agent.ended_at = Some(agent.ended_at.map_or(ts, |end| end.max(ts)));
        }
        let before_this_entry = previous_timestamp;
        if entry_timestamp.is_some() {
            previous_timestamp = entry_timestamp;
        }

        let Some(message) = &entry.message else {
            continue;
        };

        turn_facts.extend(if is_assistant {
            message.stop_fact()
        } else {
            user_turn_fact(entry, message)
        });

        if is_assistant {
            if agent.model.is_none() {
                agent.model = message.model.clone().filter(|m| m != SYNTHETIC_MODEL);
            }
            let usage: Usage = message.usage.map(Usage::from).unwrap_or_default();
            let index = match &message.id {
                Some(message_id) => *response_index
                    .entry(message_id.clone())
                    .or_insert(responses.len()),
                None => responses.len(),
            };
            if index == responses.len() {
                responses.push(Response {
                    started_at: before_this_entry.or(entry_timestamp),
                    ..Response::default()
                });
            }
            let response = &mut responses[index];
            response.usage = max_usage(response.usage, usage);
            if message.model.is_some() {
                response.model = message.model.clone();
            }
            if entry_timestamp.is_some() {
                response.ended_at = entry_timestamp;
            }
        }

        // A `user` line with a plain string `content` (the common case for
        // a prompt) never goes through `blocks()`, which is empty for that
        // variant: handled here once per line, spec #54.
        if !is_assistant && let RawContent::Text(text) = &message.content {
            push_user_text(&mut agent.timeline, entry, text);
        }

        for block in message.content.blocks() {
            match block {
                RawBlock::Text { text } => {
                    if is_assistant {
                        if !entry.is_meta {
                            agent.timeline.push(TimelineEntry::Reply {
                                timestamp: entry.timestamp,
                                text: text.clone(),
                            });
                        }
                    } else {
                        push_user_text(&mut agent.timeline, entry, text);
                    }
                }
                RawBlock::Thinking { thinking } => {
                    if is_assistant && !entry.is_meta && !thinking.trim().is_empty() {
                        agent.timeline.push(TimelineEntry::Thinking {
                            timestamp: entry.timestamp,
                            text: thinking.clone(),
                        });
                    }
                }
                RawBlock::ToolUse { id, name, input } => {
                    if let Some(kind) = input.get("subagent_type").and_then(Value::as_str) {
                        spawns
                            .agent_type_by_tool_call
                            .insert(id.clone(), kind.to_string());
                    }
                    tool_index.insert(id.clone(), agent.tool_calls.len());
                    agent.tool_calls.push(ToolCall {
                        id: id.clone(),
                        name: name.clone(),
                        is_error: false,
                        started_at: entry.timestamp,
                        ended_at: None,
                    });
                    if !entry.is_meta {
                        timeline_tool_index.insert(id.clone(), agent.timeline.len());
                        agent.timeline.push(TimelineEntry::ToolCall {
                            timestamp: entry.timestamp,
                            id: id.clone(),
                            name: name.clone(),
                            arguments: input.clone(),
                            result: None,
                        });
                    }
                }
                RawBlock::ToolResult {
                    tool_use_id,
                    is_error,
                    content,
                } => {
                    if let Some(&index) = tool_index.get(tool_use_id) {
                        agent.tool_calls[index].is_error = is_error.unwrap_or(false);
                        agent.tool_calls[index].ended_at = entry.timestamp;
                    }
                    // Attached even from a meta line: the meta rule stops
                    // a line from giving entries, and a result is no entry
                    // of its own, so the red flag always agrees with
                    // `tool_calls` (spec #54).
                    if let Some(&index) = timeline_tool_index.get(tool_use_id)
                        && let TimelineEntry::ToolCall { result, .. } = &mut agent.timeline[index]
                    {
                        *result = Some(ToolResult {
                            content: tool_result_text(content),
                            is_error: is_error.unwrap_or(false),
                        });
                    }
                    // The result of the tool that spawns a subagent carries
                    // `agentId` in `toolUseResult` (checked on real sessions).
                    let spawned = entry
                        .tool_use_result
                        .as_ref()
                        .and_then(|result| result.get("agentId"))
                        .and_then(Value::as_str);
                    if let Some(agent_id) = spawned {
                        spawns
                            .tool_call_by_agent
                            .insert(agent_id.to_string(), tool_use_id.clone());
                    }
                }
                RawBlock::Other => {}
            }
        }
    }

    agent.set_calls(responses.into_iter().map(Response::into_call).collect());
    agent.set_turn_facts(&turn_facts);
    (agent, spawns)
}

/// The Agent turn fact of a `user` line: an interruption or the output of a
/// local command ends the turn (nothing asked a model), a Tool result or a
/// Prompt keeps it in progress, and a line the harness wrote (`isMeta`, a
/// compaction summary) is no fact.
fn user_turn_fact(entry: &RawEntry, message: &RawMessage) -> Option<TurnFact> {
    let texts: Vec<&str> = match &message.content {
        RawContent::Text(text) => vec![text.as_str()],
        RawContent::Blocks(blocks) => blocks
            .iter()
            .filter_map(|block| match block {
                RawBlock::Text { text } => Some(text.as_str()),
                _ => None,
            })
            .collect(),
    };
    let ends_the_turn = texts.iter().any(|text| {
        text.starts_with("[Request interrupted")
            || text.starts_with("<local-command-stdout>")
            || text.starts_with("<local-command-stderr>")
    });
    if ends_the_turn {
        return Some(TurnFact::Ended);
    }
    let has_tool_result = message
        .content
        .blocks()
        .iter()
        .any(|block| matches!(block, RawBlock::ToolResult { .. }));
    if has_tool_result {
        return Some(TurnFact::InProgress);
    }
    if entry.is_meta || entry.is_compact_summary {
        return None;
    }
    Some(TurnFact::InProgress)
}

/// A `user` line's text becomes a compaction summary when the line is
/// flagged `isCompactSummary`, checked before `isMeta` (spec #54): a line
/// that is both gives a compaction summary, not nothing. Otherwise a
/// `isMeta` line gives no entry at all, and any other line gives a Prompt.
fn push_user_text(timeline: &mut Vec<TimelineEntry>, entry: &RawEntry, text: &str) {
    if entry.is_compact_summary {
        timeline.push(TimelineEntry::CompactionSummary {
            timestamp: entry.timestamp,
            text: text.to_string(),
        });
    } else if !entry.is_meta {
        timeline.push(TimelineEntry::Prompt {
            timestamp: entry.timestamp,
            text: text.to_string(),
        });
    }
}

fn max_usage(a: Usage, b: Usage) -> Usage {
    Usage {
        input: a.input.max(b.input),
        output: a.output.max(b.output),
        cache_read: a.cache_read.max(b.cache_read),
        cache_write: a.cache_write.max(b.cache_write),
    }
}

/// One distinct API response of an agent.
#[derive(Debug, Default)]
struct Response {
    usage: Usage,
    model: Option<String>,
    /// The timestamp of the entry just before the response's first line
    /// (its own when there is none).
    started_at: Option<DateTime<Utc>>,
    /// The timestamp of the response's last line.
    ended_at: Option<DateTime<Utc>>,
}

impl Response {
    /// The response as one LLM call. Claude Code records no cost.
    fn into_call(self) -> LlmCallUsage {
        LlmCallUsage {
            started_at: self.started_at,
            ended_at: self.ended_at,
            model: self.model,
            provider: Some(PROVIDER.to_string()),
            usage: self.usage,
            recorded_cost: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_utf8_is_an_issue_and_crlf_lines_are_read() {
        let mut input =
            b"{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"hi\"}}\r\n".to_vec();
        input.extend_from_slice(b"\xff\xfe\n");
        input.extend_from_slice(
            b"{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"hi\"}}\r\n",
        );

        let parsed = parse_lines(input.as_slice(), "test.jsonl");

        assert_eq!(parsed.lines.len(), 2);
        assert_eq!(parsed.issues.len(), 1);
        assert_eq!(parsed.issues[0].line, 2);
        assert_eq!(
            parsed.issues[0].message,
            "stream did not contain valid UTF-8"
        );
    }
    use crate::model::AgentTurn;

    #[test]
    fn broken_and_unknown_lines_do_not_stop_parsing() {
        let input = r#"{"type":"user","message":{"role":"user","content":"hi"}}
{not json
{"type":"some-future-type","whatever":1}

{"type":"assistant","message":{"id":"m1","content":[],"usage":{"input_tokens":3,"output_tokens":null}}}"#;

        let parsed = parse_lines(input.as_bytes(), "test.jsonl");

        assert_eq!(parsed.lines.len(), 3);
        assert_eq!(parsed.issues.len(), 1);
        assert_eq!(parsed.issues[0].line, 2);
        assert!(matches!(parsed.lines[1], RawLine::Unknown));
    }

    #[test]
    fn usage_is_counted_once_per_api_response() {
        // Same response "m1" split over two lines (text, then tool_use).
        let input = r#"{"type":"assistant","message":{"id":"m1","content":[{"type":"text","text":"a"}],"usage":{"input_tokens":10,"output_tokens":5}}}
{"type":"assistant","message":{"id":"m1","content":[{"type":"tool_use","id":"t1","name":"Read","input":{}}],"usage":{"input_tokens":10,"output_tokens":5}}}
{"type":"assistant","message":{"id":"m2","content":[],"usage":{"input_tokens":1,"output_tokens":1}}}"#;

        let parsed = parse_lines(input.as_bytes(), "test.jsonl");
        let (agent, _) = build_agent("main", None, &parsed.lines);

        assert_eq!(agent.llm_calls, 2);
        assert_eq!(agent.usage.input, 11);
        assert_eq!(agent.usage.output, 6);
        assert_eq!(agent.tool_calls.len(), 1);
    }

    /// Parses one agent from `input`, asserting no line was dropped.
    fn agent_without_issues(input: &str) -> Agent {
        let parsed = parse_lines(input.as_bytes(), "test.jsonl");
        assert_eq!(parsed.issues, Vec::new());
        build_agent("main", None, &parsed.lines).0
    }

    fn turn_of(input: &str) -> Option<AgentTurn> {
        agent_without_issues(input).turn
    }

    const PROMPT: &str = r#"{"type":"user","message":{"role":"user","content":"go"}}"#;

    fn assistant(stop_reason: &str) -> String {
        format!(
            r#"{{"type":"assistant","message":{{"id":"m1","content":[{{"type":"text","text":"hi"}}],"stop_reason":{stop_reason}}}}}"#
        )
    }

    #[test]
    fn an_end_stop_reason_ends_the_turn_and_tool_use_keeps_it_in_progress() {
        for ended in ["end_turn", "max_tokens", "stop_sequence"] {
            let input = format!("{PROMPT}\n{}", assistant(&format!("\"{ended}\"")));
            assert_eq!(turn_of(&input), Some(AgentTurn::Ended), "{ended}");
        }

        let input = format!("{PROMPT}\n{}", assistant("\"tool_use\""));
        assert_eq!(turn_of(&input), Some(AgentTurn::InProgress));
    }

    #[test]
    fn a_stop_reason_that_is_missing_null_unknown_or_not_a_string_is_no_fact() {
        let after_a_prompt =
            |stop_reason: &str| turn_of(&format!("{PROMPT}\n{}", assistant(stop_reason)));

        // The Prompt is the last fact: the assistant line adds none.
        assert_eq!(after_a_prompt("null"), Some(AgentTurn::InProgress));
        assert_eq!(
            after_a_prompt("\"pause_turn\""),
            Some(AgentTurn::InProgress)
        );
        assert_eq!(after_a_prompt("42"), Some(AgentTurn::InProgress));
        assert_eq!(
            turn_of(r#"{"type":"assistant","message":{"id":"m1"}}"#),
            None
        );
    }

    #[test]
    fn a_turn_duration_system_line_ends_the_turn_and_another_system_line_does_not() {
        let system = |subtype: &str| format!(r#"{{"type":"system","subtype":"{subtype}"}}"#);

        assert_eq!(
            turn_of(&format!("{PROMPT}\n{}", system("turn_duration"))),
            Some(AgentTurn::Ended)
        );
        assert_eq!(
            turn_of(&format!("{PROMPT}\n{}", system("compact_boundary"))),
            Some(AgentTurn::InProgress)
        );
        assert_eq!(
            turn_of(&format!("{PROMPT}\n{}", r#"{"type":"system","subtype":7}"#)),
            Some(AgentTurn::InProgress)
        );
    }

    #[test]
    fn an_interruption_ends_the_turn_even_in_the_line_of_a_tool_result() {
        let call = r#"{"type":"assistant","message":{"id":"m1","content":[{"type":"tool_use","id":"t1","name":"Bash","input":{}}],"stop_reason":"tool_use"}}"#;
        let interrupted_text = r#"{"type":"user","message":{"role":"user","content":[{"type":"text","text":"[Request interrupted by user]"}]}}"#;
        let interrupted_tool = r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","is_error":true,"content":"stopped"},{"type":"text","text":"[Request interrupted by user for tool use]"}]}}"#;

        assert_eq!(
            turn_of(&format!("{PROMPT}\n{call}\n{interrupted_text}")),
            Some(AgentTurn::Ended)
        );
        assert_eq!(
            turn_of(&format!("{PROMPT}\n{call}\n{interrupted_tool}")),
            Some(AgentTurn::Ended)
        );
    }

    #[test]
    fn a_tool_result_puts_the_turn_back_in_progress() {
        let result = r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","content":"ok"}]}}"#;

        assert_eq!(
            turn_of(&format!(
                "{PROMPT}\n{}\n{result}",
                assistant("\"end_turn\"")
            )),
            Some(AgentTurn::InProgress)
        );
    }

    #[test]
    fn plumbing_lines_leave_the_turn_as_it_is_and_a_local_command_output_hands_back() {
        let ended = format!("{PROMPT}\n{}", assistant("\"end_turn\""));
        let meta = r#"{"type":"user","isMeta":true,"message":{"role":"user","content":"<local-command-caveat>Caveat</local-command-caveat>"}}"#;
        let summary = r#"{"type":"user","isCompactSummary":true,"message":{"role":"user","content":"Summary of the session"}}"#;
        let stdout = r#"{"type":"user","message":{"role":"user","content":"<local-command-stdout>Total cost: $1</local-command-stdout>"}}"#;
        let command = r#"{"type":"user","message":{"role":"user","content":"<command-name>/cost</command-name>"}}"#;

        assert_eq!(turn_of(&format!("{ended}\n{meta}")), Some(AgentTurn::Ended));
        assert_eq!(
            turn_of(&format!("{ended}\n{summary}")),
            Some(AgentTurn::Ended)
        );
        assert_eq!(
            turn_of(&format!("{ended}\n{command}\n{stdout}")),
            Some(AgentTurn::Ended)
        );
    }

    #[test]
    fn assistant_block_without_type_keeps_the_llm_call_and_other_blocks() {
        let with_block = r#"{"type":"assistant","message":{"id":"m1","model":"claude-x","content":[{"type":"text","text":"hi"},{"text":"no type"},{"type":"tool_use","id":"t1","name":"Read","input":{}}],"usage":{"input_tokens":10,"output_tokens":5}}}"#;
        let without_block = r#"{"type":"assistant","message":{"id":"m1","model":"claude-x","content":[{"type":"text","text":"hi"},{"type":"tool_use","id":"t1","name":"Read","input":{}}],"usage":{"input_tokens":10,"output_tokens":5}}}"#;

        let agent = agent_without_issues(with_block);

        assert_eq!(agent.llm_calls, 1);
        assert_eq!(agent.timeline.len(), 2);
        assert_eq!(agent, agent_without_issues(without_block));
    }

    #[test]
    fn tool_use_missing_id_or_name_is_skipped() {
        let with_blocks = r#"{"type":"assistant","message":{"id":"m1","model":"claude-x","content":[{"type":"tool_use","name":"Bash","input":{}},{"type":"text","text":"hi"},{"type":"tool_use","id":"t0","input":{}},{"type":"tool_use","id":"t1","name":"Read","input":{}}],"usage":{"input_tokens":10,"output_tokens":5}}}"#;
        let without_blocks = r#"{"type":"assistant","message":{"id":"m1","model":"claude-x","content":[{"type":"text","text":"hi"},{"type":"tool_use","id":"t1","name":"Read","input":{}}],"usage":{"input_tokens":10,"output_tokens":5}}}"#;

        let agent = agent_without_issues(with_blocks);

        assert_eq!(agent.llm_calls, 1);
        assert_eq!(agent.tool_calls.len(), 1);
        assert_eq!(agent, agent_without_issues(without_blocks));
    }

    #[test]
    fn tool_result_missing_tool_use_id_is_skipped() {
        let call = r#"{"type":"assistant","message":{"id":"m1","model":"claude-x","content":[{"type":"tool_use","id":"t1","name":"Read","input":{}}],"usage":{"input_tokens":10,"output_tokens":5}}}"#;
        let with_block = format!(
            "{call}\n{}",
            r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","is_error":false,"content":"stray"},{"type":"tool_result","tool_use_id":"t1","is_error":true,"content":"boom"}]}}"#
        );
        let without_block = format!(
            "{call}\n{}",
            r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","is_error":true,"content":"boom"}]}}"#
        );

        let agent = agent_without_issues(&with_block);

        assert!(agent.tool_calls[0].is_error);
        assert_eq!(agent, agent_without_issues(&without_block));
    }
}
