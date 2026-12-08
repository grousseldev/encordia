//! From raw events to the common model.

use std::collections::HashMap;

use chrono::{DateTime, TimeDelta, Utc};
use serde_json::Value;

use super::raw::{
    AssistantMessage, EventKind, RawEvent, RawUsage, SubagentStart, ToolComplete, ToolStart,
    UsageRecord, UserMessage,
};
use crate::jsonl::{issue, read_jsonl_utf8_lines};
use crate::model::{
    Agent, LlmCallUsage, ParseIssue, TimelineEntry, ToolCall, ToolResult, TurnFact, Usage,
};

/// What reading a file's lines gave.
#[derive(Debug, Default)]
pub struct ParsedFile {
    pub events: Vec<RawEvent>,
    pub issues: Vec<ParseIssue>,
}

/// Reads a JSONL file. A broken line never stops the reading: it is
/// recorded in `issues` and we move on.
pub fn parse_lines(content: &[u8], file_label: &str) -> ParsedFile {
    let read = read_jsonl_utf8_lines::<RawEvent>(content, file_label);
    ParsedFile {
        events: read
            .events
            .into_iter()
            .map(|(line, event)| RawEvent { line, ..event })
            .collect(),
        issues: read.issues,
    }
}

/// The subagents the file launched, in the order of their `subagent.started`.
pub fn subagent_starts(events: &[RawEvent]) -> Vec<(String, SubagentStart)> {
    let mut starts: Vec<(String, SubagentStart)> = Vec::new();
    for event in events
        .iter()
        .filter(|e| e.kind == EventKind::SubagentStarted)
    {
        let Some(id) = event.agent_id.clone() else {
            continue;
        };
        if starts.iter().any(|(seen, _)| *seen == id) {
            continue;
        }
        starts.push((id, event.data().unwrap_or_default()));
    }
    starts
}

/// Builds the main agent from the events no subagent wrote. A type this
/// build does not know is ignored; a known type whose `data` does not read
/// is a `ParseIssue`.
pub fn build_main_agent(
    id: &str,
    events: &[RawEvent],
    file_label: &str,
    issues: &mut Vec<ParseIssue>,
) -> Agent {
    build_agent(id, None, None, events, file_label, issues)
}

/// Builds a subagent from the events that carry its `agentId`, attached to
/// the `task` tool call that launched it.
pub fn build_subagent(
    id: &str,
    parent_id: &str,
    start: &SubagentStart,
    events: &[RawEvent],
    file_label: &str,
    issues: &mut Vec<ParseIssue>,
) -> Agent {
    let mut agent = build_agent(id, Some(id), Some(parent_id), events, file_label, issues);
    agent.spawned_by_tool_call = start.tool_call_id.clone();
    agent.agent_type = start.agent_type.clone().or(start.agent_name.clone());
    agent.description = start.agent_description.clone();
    if agent.model.is_none() {
        agent.model = start.model.clone();
    }
    agent
}

fn build_agent(
    id: &str,
    owner: Option<&str>,
    parent_id: Option<&str>,
    events: &[RawEvent],
    file_label: &str,
    issues: &mut Vec<ParseIssue>,
) -> Agent {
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
        // Copilot CLI has no Recorded cost: its premium requests and AIU
        // are not dollars.
        recorded_cost: None,
        context: None,
        turn: None,
        turn_fact_count: 0,
        calls: Vec::new(),
        tool_calls: Vec::new(),
        timeline: Vec::new(),
    };
    let mut calls: Vec<LlmCallUsage> = Vec::new();
    let mut facts: Vec<TurnFact> = Vec::new();
    // tool call id → its index in `agent.tool_calls` and `agent.timeline`.
    let mut tool_index: HashMap<String, (usize, usize)> = HashMap::new();

    for event in events
        .iter()
        .filter(|event| event.agent_id.as_deref() == owner)
    {
        if let Some(at) = event.timestamp {
            agent.started_at = agent.started_at.or(Some(at));
            agent.ended_at = Some(at);
        }
        let mut read = || -> Result<(), serde_json::Error> {
            match event.kind {
                EventKind::UserMessage => {
                    let message: UserMessage = event.data()?;
                    if let Some(text) = message.content.filter(|text| !text.is_empty()) {
                        agent.timeline.push(TimelineEntry::Prompt {
                            timestamp: event.timestamp,
                            text,
                        });
                    }
                }
                EventKind::AssistantMessage => {
                    let message: AssistantMessage = event.data()?;
                    if let Some(text) = reasoning_of(&message) {
                        agent.timeline.push(TimelineEntry::Thinking {
                            timestamp: event.timestamp,
                            text,
                        });
                    }
                    if let Some(text) = message.content.filter(|text| !text.is_empty()) {
                        agent.timeline.push(TimelineEntry::Reply {
                            timestamp: event.timestamp,
                            text,
                        });
                    }
                }
                EventKind::ToolExecutionStart => {
                    let start: ToolStart = event.data()?;
                    let (Some(id), Some(name)) = (start.tool_call_id, start.tool_name) else {
                        return Ok(());
                    };
                    tool_index.insert(id.clone(), (agent.tool_calls.len(), agent.timeline.len()));
                    agent.tool_calls.push(ToolCall {
                        id: id.clone(),
                        name: name.clone(),
                        is_error: false,
                        started_at: event.timestamp,
                        ended_at: None,
                    });
                    agent.timeline.push(TimelineEntry::ToolCall {
                        timestamp: event.timestamp,
                        id,
                        name,
                        arguments: start.arguments,
                        result: None,
                    });
                }
                EventKind::ToolExecutionComplete => {
                    let complete: ToolComplete = event.data()?;
                    let Some(id) = complete.tool_call_id.clone() else {
                        return Ok(());
                    };
                    let Some(&(call_index, entry_index)) = tool_index.get(&id) else {
                        return Ok(());
                    };
                    let is_error = complete.success == Some(false);
                    agent.tool_calls[call_index].is_error = is_error;
                    agent.tool_calls[call_index].ended_at = event.timestamp;
                    if let TimelineEntry::ToolCall { result, .. } = &mut agent.timeline[entry_index]
                    {
                        *result = Some(ToolResult {
                            content: result_text(&complete),
                            is_error,
                        });
                    }
                }
                EventKind::UsageRecord => {
                    let record: UsageRecord = event.data()?;
                    if let Some(raw) = record.usage {
                        calls.push(call_of(&raw, event.timestamp));
                    }
                }
                EventKind::AssistantTurnStart => facts.push(TurnFact::InProgress),
                EventKind::AssistantTurnEnd | EventKind::Abort | EventKind::SessionError => {
                    facts.push(TurnFact::Ended)
                }
                _ => {}
            }
            Ok(())
        };
        if let Err(err) = read() {
            issues.push(issue(
                file_label,
                event.line,
                format!("{}: {err}", event.kind.name()),
            ));
        }
    }

    agent.model = calls.iter().find_map(|call| call.model.clone());
    agent.set_calls(calls);
    agent.set_turn_facts(&facts);
    agent
}

/// The reasoning of a reply: its plain text, else the text of the summaries
/// of its reasoning blocks.
fn reasoning_of(message: &AssistantMessage) -> Option<String> {
    if let Some(text) = message
        .reasoning_text
        .as_ref()
        .filter(|text| !text.is_empty())
    {
        return Some(text.clone());
    }
    let summaries: Vec<String> = message
        .reasoning_blocks
        .iter()
        .flat_map(|blocks| &blocks.blocks)
        .flat_map(|block| &block.summary)
        .filter_map(|part| match part {
            Value::String(text) => Some(text.clone()),
            other => other.get("text")?.as_str().map(str::to_string),
        })
        .filter(|text| !text.is_empty())
        .collect();
    (!summaries.is_empty()).then(|| summaries.join("\n\n"))
}

fn result_text(complete: &ToolComplete) -> String {
    if let Some(text) = complete
        .result
        .as_ref()
        .and_then(|result| result.content.clone())
    {
        return text;
    }
    match &complete.error {
        Some(Value::String(text)) => text.clone(),
        Some(other) => other
            .get("message")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| other.to_string()),
        None => String::new(),
    }
}

/// One `session.usage_record`: `inputTokens` counts the whole prompt, the
/// cache read and written included, which Encordia keeps apart.
fn call_of(raw: &RawUsage, at: Option<DateTime<Utc>>) -> LlmCallUsage {
    let cache_read = raw.cache_read_tokens.unwrap_or(0);
    let cache_write = raw.cache_write_tokens.unwrap_or(0);
    let started_at = at.and_then(|end| {
        let millis = raw.duration?;
        (millis.is_finite() && millis >= 0.0)
            .then(|| end - TimeDelta::milliseconds(millis.round() as i64))
    });
    LlmCallUsage {
        started_at,
        ended_at: at,
        model: raw.model.clone(),
        provider: None,
        usage: Usage {
            input: raw
                .input_tokens
                .unwrap_or(0)
                .saturating_sub(cache_read + cache_write),
            output: raw.output_tokens.unwrap_or(0),
            cache_read,
            cache_write,
        },
        recorded_cost: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_utf8_is_an_issue_and_crlf_lines_keep_their_line_numbers() {
        let mut input = b"{\"type\":\"user.message\",\"data\":{\"content\":\"hi\"}}\r\n".to_vec();
        input.extend_from_slice(b"\xff\xfe\n");
        input.extend_from_slice(b"{\"type\":\"user.message\",\"data\":{\"content\":\"hi\"}}\r\n");

        let parsed = parse_lines(&input, "test.jsonl");

        assert_eq!(parsed.events.len(), 2);
        assert_eq!(parsed.events[0].line, 1);
        assert_eq!(parsed.events[1].line, 3);
        assert_eq!(parsed.issues.len(), 1);
        assert_eq!(parsed.issues[0].line, 2);
        assert_eq!(
            parsed.issues[0].message,
            "invalid utf-8 sequence of 1 bytes from index 0"
        );
    }
}
