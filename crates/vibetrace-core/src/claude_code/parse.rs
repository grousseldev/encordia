//! From raw lines to the common model.

use std::collections::HashMap;
use std::io::BufRead;

use serde_json::Value;

use super::raw::{RawBlock, RawLine};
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
        // Claude Code only ever talks to Anthropic.
        provider: Some("anthropic".to_string()),
        started_at: None,
        ended_at: None,
        llm_calls: 0,
        usage: Usage::default(),
        // Claude Code never writes a cost in its transcript.
        recorded_cost: None,
        tool_calls: Vec::new(),
        timeline: Vec::new(),
    };
    let mut spawns = Spawns::default();

    // One API response can be split over several lines, each repeating the
    // usage. We keep one usage per response id, taking the max of each
    // counter to also be safe if an early line carries partial counts.
    let mut usage_by_message: HashMap<String, Usage> = HashMap::new();
    let mut anonymous_usage = Usage::default();
    // tool call id → its index in `agent.tool_calls`, to attach results.
    let mut tool_index: HashMap<String, usize> = HashMap::new();

    for line in lines {
        let (entry, is_assistant) = match line {
            RawLine::User(entry) => (entry, false),
            RawLine::Assistant(entry) => (entry, true),
            RawLine::Unknown => continue,
        };

        if let Some(ts) = entry.timestamp {
            agent.started_at = Some(agent.started_at.map_or(ts, |start| start.min(ts)));
            agent.ended_at = Some(agent.ended_at.map_or(ts, |end| end.max(ts)));
        }

        let Some(message) = &entry.message else {
            continue;
        };

        if is_assistant {
            if agent.model.is_none() {
                // "<synthetic>" marks messages generated locally, not by a model.
                agent.model = message.model.clone().filter(|m| m != "<synthetic>");
            }
            let usage: Usage = message.usage.map(Usage::from).unwrap_or_default();
            match &message.id {
                Some(message_id) => {
                    let kept = usage_by_message.entry(message_id.clone()).or_default();
                    *kept = max_usage(*kept, usage);
                }
                None => {
                    anonymous_usage += usage;
                    agent.llm_calls += 1;
                }
            }
        }

        for block in message.content.blocks() {
            match block {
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
                    });
                }
                RawBlock::ToolResult {
                    tool_use_id,
                    is_error,
                } => {
                    if let Some(&index) = tool_index.get(tool_use_id) {
                        agent.tool_calls[index].is_error = is_error.unwrap_or(false);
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

    agent.llm_calls += usage_by_message.len() as u32;
    agent.usage = anonymous_usage;
    for usage in usage_by_message.into_values() {
        agent.usage += usage;
    }
    (agent, spawns)
}

fn max_usage(a: Usage, b: Usage) -> Usage {
    Usage {
        input: a.input.max(b.input),
        output: a.output.max(b.output),
        cache_read: a.cache_read.max(b.cache_read),
        cache_write: a.cache_write.max(b.cache_write),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
