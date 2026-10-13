//! From OpenCode's records to the common model.

use chrono::{DateTime, Utc};

use super::raw::{RawAssistant, RawBlock, RawMessage, RawPrompt, RawRecord};
use crate::model::{Agent, LlmCallUsage, ParseIssue, RecordedCost, TimelineEntry, Usage};

/// Every record of a Session file with its line number (1-based). A line
/// that is not a valid record is a `ParseIssue` and the reading goes on.
pub fn parse_records(
    content: &[u8],
    file: &str,
    issues: &mut Vec<ParseIssue>,
) -> Vec<(usize, RawRecord)> {
    let mut records = Vec::new();
    for (index, line) in content.split(|byte| *byte == b'\n').enumerate() {
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        match serde_json::from_slice::<RawRecord>(line) {
            Ok(record) => records.push((index + 1, record)),
            Err(err) => issues.push(issue(file, index + 1, err.to_string())),
        }
    }
    records
}

fn data_error(message: &RawMessage, err: &serde_json::Error) -> String {
    format!(
        "the data of the `{}` message is not understood: {err}",
        message.kind
    )
}

fn issue(file: &str, line: usize, message: String) -> ParseIssue {
    ParseIssue {
        file: file.to_string(),
        line,
        message,
    }
}

/// Builds one agent from the records of its session. Message rows are read
/// in file order (`seq` order); a type this adapter does not know gives
/// nothing, and a message whose `data` is not understood is a `ParseIssue`.
pub fn build_agent(
    id: &str,
    parent_id: Option<&str>,
    records: &[(usize, RawRecord)],
    file: &str,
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
        recorded_cost: None,
        context: None,
        calls: Vec::new(),
        tool_calls: Vec::new(),
        timeline: Vec::new(),
    };
    let mut calls = Vec::new();

    for (line, record) in records {
        let RawRecord::Message(message) = record else {
            continue;
        };
        match message.kind.as_str() {
            "user" | "synthetic" | "system" | "skill" => {
                match serde_json::from_str::<RawPrompt>(&message.data) {
                    Ok(prompt) => push_prompt(&mut agent, message, prompt),
                    Err(err) => issues.push(issue(file, *line, data_error(message, &err))),
                }
            }
            "assistant" => match serde_json::from_str::<RawAssistant>(&message.data) {
                Ok(assistant) => push_assistant(&mut agent, &mut calls, message, assistant),
                Err(err) => issues.push(issue(file, *line, data_error(message, &err))),
            },
            _ => {}
        }
    }

    agent.set_calls(calls);
    agent
}

fn push_prompt(agent: &mut Agent, message: &RawMessage, prompt: RawPrompt) {
    let timestamp = prompt
        .time
        .created
        .or(message.time_created)
        .and_then(millis);
    touch(agent, timestamp, None);
    if let Some(text) = prompt.text {
        agent
            .timeline
            .push(TimelineEntry::Prompt { timestamp, text });
    }
}

/// One assistant row is one LLM call (ADR 0001, 0023): its Timeline entries
/// follow its content in order.
fn push_assistant(
    agent: &mut Agent,
    calls: &mut Vec<LlmCallUsage>,
    message: &RawMessage,
    assistant: RawAssistant,
) {
    let started_at = assistant
        .time
        .created
        .or(message.time_created)
        .and_then(millis);
    let ended_at = assistant.time.completed.and_then(millis);
    touch(agent, started_at, ended_at);

    let (model, provider) = match &assistant.model {
        Some(model) => (model.id.clone(), model.provider_id.clone()),
        None => (None, None),
    };
    if agent.model.is_none() {
        agent.model = model.clone();
        agent.provider = provider.clone();
    }

    // OpenCode's `output` excludes the reasoning, which is billed as output:
    // no counter of its own.
    let usage = assistant
        .tokens
        .map_or_else(Usage::default, |tokens| Usage {
            input: tokens.input,
            output: tokens.output + tokens.reasoning,
            cache_read: tokens.cache.read,
            cache_write: tokens.cache.write,
        });
    calls.push(LlmCallUsage {
        started_at,
        ended_at,
        model,
        provider,
        usage,
        recorded_cost: assistant.cost.map(|total| RecordedCost {
            total,
            by_kind: None,
        }),
    });

    for block in assistant.content {
        match block {
            RawBlock::Text { text } => agent.timeline.push(TimelineEntry::Reply {
                timestamp: started_at,
                text,
            }),
            RawBlock::Reasoning { text, time } => {
                if !text.trim().is_empty() {
                    let timestamp = time
                        .and_then(|time| time.created)
                        .and_then(millis)
                        .or(started_at);
                    agent
                        .timeline
                        .push(TimelineEntry::Thinking { timestamp, text });
                }
            }
            RawBlock::Other => {}
        }
    }
}

/// Stretches the agent's first and last dates over an entry.
fn touch(agent: &mut Agent, start: Option<DateTime<Utc>>, end: Option<DateTime<Utc>>) {
    for date in [start, end].into_iter().flatten() {
        agent.started_at = Some(agent.started_at.map_or(date, |first| first.min(date)));
        agent.ended_at = Some(agent.ended_at.map_or(date, |last| last.max(date)));
    }
}

fn millis(millis: i64) -> Option<DateTime<Utc>> {
    DateTime::from_timestamp_millis(millis)
}
