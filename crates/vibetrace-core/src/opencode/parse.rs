//! From OpenCode's records to the common model.

use chrono::{DateTime, Utc};

use super::raw::{
    RawAssistant, RawBlock, RawCompaction, RawMessage, RawModel, RawPrompt, RawRecord, RawShell,
    RawTokens, RawToolState,
};
use crate::model::{
    Agent, LlmCallUsage, ParseIssue, RecordedCost, TimelineEntry, ToolCall, ToolResult, Usage,
};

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
            "shell" => match serde_json::from_str::<RawShell>(&message.data) {
                Ok(shell) => push_shell(&mut agent, message, shell),
                Err(err) => issues.push(issue(file, *line, data_error(message, &err))),
            },
            "compaction" => match serde_json::from_str::<RawCompaction>(&message.data) {
                Ok(compaction) => push_compaction(&mut agent, &mut calls, message, compaction),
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

    let (model, provider) = model_and_provider(assistant.model.as_ref());
    if agent.model.is_none() {
        agent.model = model.clone();
        agent.provider = provider.clone();
    }

    calls.push(LlmCallUsage {
        started_at,
        ended_at,
        model,
        provider,
        usage: usage_of(assistant.tokens),
        recorded_cost: recorded_cost(assistant.cost),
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
            RawBlock::Tool {
                id,
                name,
                state,
                time,
            } => {
                let time = time.unwrap_or_default();
                let tool_started = time.created.and_then(millis).or(started_at);
                let tool_ended = time.completed.and_then(millis);
                touch(agent, tool_started, tool_ended);
                push_tool(agent, id, name, state, tool_started, tool_ended);
            }
            RawBlock::Other => {}
        }
    }
}

/// A tool block: a Tool call, with its Tool result once the tool completed
/// (its content) or failed (its error text, an error result). A tool still
/// `streaming` or `running` has no result yet.
fn push_tool(
    agent: &mut Agent,
    id: String,
    name: String,
    state: RawToolState,
    started_at: Option<DateTime<Utc>>,
    ended_at: Option<DateTime<Utc>>,
) {
    let result = match state.status.as_str() {
        "completed" => Some(ToolResult {
            content: content_text(&state.content),
            is_error: false,
        }),
        "error" => Some(ToolResult {
            content: state
                .error
                .and_then(|error| error.message)
                .unwrap_or_else(|| content_text(&state.content)),
            is_error: true,
        }),
        _ => None,
    };
    agent.tool_calls.push(ToolCall {
        id: id.clone(),
        name: name.clone(),
        is_error: result.as_ref().is_some_and(|result| result.is_error),
        started_at,
        ended_at: result.as_ref().and(ended_at),
    });
    agent.timeline.push(TimelineEntry::ToolCall {
        timestamp: started_at,
        id,
        name,
        arguments: state.input,
        result,
    });
}

/// The text blocks of a tool's content, one per line; other blocks give
/// nothing.
fn content_text(content: &[serde_json::Value]) -> String {
    content
        .iter()
        .filter_map(|block| block.get("text").and_then(serde_json::Value::as_str))
        .collect::<Vec<_>>()
        .join("\n")
}

/// A command the user ran in OpenCode: a Tool call named `shell`, with its
/// output as the result once the command has completed.
fn push_shell(agent: &mut Agent, message: &RawMessage, shell: RawShell) {
    let started_at = shell.time.created.or(message.time_created).and_then(millis);
    let ended_at = shell.time.completed.and_then(millis);
    touch(agent, started_at, ended_at);

    let result = ended_at.map(|_| ToolResult {
        content: shell.output.map(|output| output.output).unwrap_or_default(),
        is_error: false,
    });
    let id = if shell.shell_id.is_empty() {
        message.id.clone()
    } else {
        shell.shell_id
    };
    agent.tool_calls.push(ToolCall {
        id: id.clone(),
        name: "shell".to_string(),
        is_error: false,
        started_at,
        ended_at,
    });
    agent.timeline.push(TimelineEntry::ToolCall {
        timestamp: started_at,
        id,
        name: "shell".to_string(),
        arguments: serde_json::json!({ "command": shell.command }),
        result,
    });
}

/// A completed compaction is a summary in the Timeline and, when OpenCode
/// recorded its tokens, an LLM call (ADR 0001): the request that wrote the
/// summary. A `running` or `failed` one adds nothing.
fn push_compaction(
    agent: &mut Agent,
    calls: &mut Vec<LlmCallUsage>,
    message: &RawMessage,
    compaction: RawCompaction,
) {
    if compaction.status != "completed" {
        return;
    }
    let started_at = compaction
        .time
        .created
        .or(message.time_created)
        .and_then(millis);
    let ended_at = compaction.time.completed.and_then(millis);
    touch(agent, started_at, ended_at);

    if compaction.tokens.is_some() {
        let (model, provider) = model_and_provider(compaction.model.as_ref());
        calls.push(LlmCallUsage {
            started_at,
            ended_at,
            model,
            provider,
            usage: usage_of(compaction.tokens),
            recorded_cost: recorded_cost(compaction.cost),
        });
    }
    agent.timeline.push(TimelineEntry::CompactionSummary {
        timestamp: started_at,
        text: compaction.summary,
    });
}

fn model_and_provider(model: Option<&RawModel>) -> (Option<String>, Option<String>) {
    match model {
        Some(model) => (model.id.clone(), model.provider_id.clone()),
        None => (None, None),
    }
}

/// OpenCode's `output` excludes the reasoning, which is billed as output:
/// no counter of its own.
fn usage_of(tokens: Option<RawTokens>) -> Usage {
    tokens.map_or_else(Usage::default, |tokens| Usage {
        input: tokens.input,
        output: tokens.output + tokens.reasoning,
        cache_read: tokens.cache.read,
        cache_write: tokens.cache.write,
    })
}

fn recorded_cost(cost: Option<f64>) -> Option<RecordedCost> {
    cost.map(|total| RecordedCost {
        total,
        by_kind: None,
    })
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
