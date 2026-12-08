//! From OpenCode's records to the common model.

use std::collections::HashMap;

use chrono::{DateTime, Utc};

use super::raw::{
    RawAssistant, RawBlock, RawCompaction, RawIdle, RawMessage, RawModel, RawPrompt, RawRecord,
    RawShell, RawTokens, RawToolState,
};
use crate::jsonl::{issue, read_jsonl_byte_lines};
use crate::model::{
    Agent, LlmCallUsage, ParseIssue, RecordedCost, TimelineEntry, ToolCall, ToolResult, TurnFact,
    Usage,
};

/// Every record of a Session file with its line number (1-based). A line
/// that is not a valid record is a `ParseIssue` and the reading goes on.
pub fn parse_records(
    content: &[u8],
    file: &str,
    issues: &mut Vec<ParseIssue>,
) -> Vec<(usize, RawRecord)> {
    let read = read_jsonl_byte_lines::<RawRecord>(content, file);
    issues.extend(read.issues);
    read.events
}

/// The message's `data` read as `T`, or `None` with a `ParseIssue` at its
/// line when it is not understood.
fn decode<T: serde::de::DeserializeOwned>(
    message: &RawMessage,
    file: &str,
    line: usize,
    issues: &mut Vec<ParseIssue>,
) -> Option<T> {
    match serde_json::from_str(&message.data) {
        Ok(data) => Some(data),
        Err(err) => {
            issues.push(issue(
                file,
                line,
                format!(
                    "the data of the `{}` message is not understood: {err}",
                    message.kind
                ),
            ));
            None
        }
    }
}

/// One session's agent, with the sessions its `subagent` tool calls spawned
/// (by session id).
pub struct BuiltAgent {
    pub agent: Agent,
    pub spawns: HashMap<String, Spawn>,
}

/// Builds one agent from the records of its session. Message rows are read
/// in file order (`seq` order); a type this adapter does not know gives
/// nothing, and a message whose `data` is not understood is a `ParseIssue`.
/// A message row dated before the session's own creation is a copy made by a
/// fork (ADR 0023): it stays in the records but gives no call and no
/// Timeline entry.
pub fn build_agent(
    id: &str,
    parent_id: Option<&str>,
    records: &[(usize, RawRecord)],
    file: &str,
    issues: &mut Vec<ParseIssue>,
) -> BuiltAgent {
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
    let mut calls = Vec::new();
    let mut spawns = HashMap::new();
    // What the rows said about the Agent turn, in session order.
    let mut turn_facts: Vec<TurnFact> = Vec::new();

    let created = records.iter().find_map(|(_, record)| match record {
        RawRecord::Session(session) => Some(session.time_created),
        _ => None,
    });
    let created = created.flatten();

    for (line, record) in records {
        let RawRecord::Message(message) = record else {
            continue;
        };
        if is_forked_copy(message, created) {
            continue;
        }
        match message.kind.as_str() {
            "user" | "synthetic" | "system" | "skill" => {
                if let Some(prompt) = decode::<RawPrompt>(message, file, *line, issues) {
                    // Only what the user typed starts a turn: the others are
                    // context OpenCode adds around it.
                    if message.kind == "user" {
                        turn_facts.push(TurnFact::InProgress);
                    }
                    push_prompt(&mut agent, message, prompt);
                }
            }
            "assistant" => {
                if let Some(assistant) = decode::<RawAssistant>(message, file, *line, issues) {
                    turn_facts.extend(assistant_fact(&assistant));
                    push_assistant(&mut agent, &mut calls, &mut spawns, message, assistant);
                }
            }
            "shell" => {
                if let Some(shell) = decode::<RawShell>(message, file, *line, issues) {
                    push_shell(&mut agent, message, shell);
                }
            }
            "idle" => {
                if let Some(idle) = decode::<RawIdle>(message, file, *line, issues)
                    && matches!(idle.outcome.as_deref(), Some("succeeded" | "failed"))
                {
                    turn_facts.push(TurnFact::Ended);
                }
            }
            "compaction" => {
                if let Some(compaction) = decode::<RawCompaction>(message, file, *line, issues) {
                    push_compaction(&mut agent, &mut calls, message, compaction);
                }
            }
            _ => {}
        }
    }

    agent.set_calls(calls);
    agent.set_turn_facts(&turn_facts);
    BuiltAgent { agent, spawns }
}

/// The Agent turn fact of an assistant row: a call that has not completed, or
/// that stopped on its tool calls, leaves the turn in progress; one that
/// stopped (`stop`) or failed (`error`) ends it. Any other `finish` is no
/// fact.
fn assistant_fact(assistant: &RawAssistant) -> Option<TurnFact> {
    if assistant.time.completed.is_none() {
        return Some(TurnFact::InProgress);
    }
    match assistant.finish.as_deref() {
        Some("stop" | "error") => Some(TurnFact::Ended),
        Some("tool-calls") => Some(TurnFact::InProgress),
        _ => None,
    }
}

/// A descendant session's agent, before it is linked to its parent.
pub struct Subagent {
    pub agent: Agent,
    pub spawns: HashMap<String, Spawn>,
    /// The session's `time_created`, epoch ms.
    pub created: i64,
}

/// The agents of a session in graph order, whatever the order the Session
/// files came in: the root, then each agent's children depth first, oldest
/// first (the id breaking ties). Each Subagent takes the spawning Tool call,
/// type and description from the `subagent` call of its parent's Timeline
/// that names it; one no call names keeps its parent and has none.
pub fn arrange_agents(root: BuiltAgent, subagents: Vec<Subagent>) -> Vec<Agent> {
    let mut by_parent: HashMap<String, Vec<Subagent>> = HashMap::new();
    for subagent in subagents {
        let parent = subagent.agent.parent_id.clone().unwrap_or_default();
        by_parent.entry(parent).or_default().push(subagent);
    }
    let mut agents = Vec::new();
    let spawns = root.spawns;
    let root_id = root.agent.id.clone();
    agents.push(root.agent);
    descend(&root_id, &spawns, &mut by_parent, &mut agents);
    // A subagent whose parent's file could not be read is not reached: it
    // stays in the graph under the parent its row names.
    let mut lost: Vec<Subagent> = by_parent.into_values().flatten().collect();
    lost.sort_by(|a, b| (a.created, &a.agent.id).cmp(&(b.created, &b.agent.id)));
    agents.extend(lost.into_iter().map(|subagent| subagent.agent));
    agents
}

fn descend(
    parent_id: &str,
    parent_spawns: &HashMap<String, Spawn>,
    by_parent: &mut HashMap<String, Vec<Subagent>>,
    agents: &mut Vec<Agent>,
) {
    let mut children = by_parent.remove(parent_id).unwrap_or_default();
    children.sort_by(|a, b| (a.created, &a.agent.id).cmp(&(b.created, &b.agent.id)));
    for child in children {
        let Subagent {
            mut agent, spawns, ..
        } = child;
        if let Some(spawn) = parent_spawns.get(&agent.id) {
            agent.spawned_by_tool_call = Some(spawn.tool_call_id.clone());
            agent.agent_type = spawn.agent_type.clone();
            agent.description = spawn.description.clone();
        }
        let id = agent.id.clone();
        agents.push(agent);
        descend(&id, &spawns, by_parent, agents);
    }
}

/// The name of OpenCode's tool that spawns a subagent.
const SUBAGENT_TOOL: &str = "subagent";

/// What a `subagent` tool call tells about the session it spawned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spawn {
    pub tool_call_id: String,
    pub agent_type: Option<String>,
    pub description: Option<String>,
}

/// The session a `subagent` tool call spawned (`state.metadata.sessionID`)
/// with the type and description it was given (`state.input.agent` and
/// `state.input.description`). A call that names no session gives nothing.
fn spawn_of(tool_call_id: &str, state: &RawToolState) -> Option<(String, Spawn)> {
    let session_id = state.metadata.get("sessionID")?.as_str()?;
    let input = |key: &str| {
        state
            .input
            .get(key)
            .and_then(serde_json::Value::as_str)
            .map(str::to_string)
    };
    Some((
        session_id.to_string(),
        Spawn {
            tool_call_id: tool_call_id.to_string(),
            agent_type: input("agent"),
            description: input("description"),
        },
    ))
}

/// OpenCode's own rule for its statistics: a message row created before its
/// session was is a copy a fork made of the original session's history. A
/// row or a session with no date is never a copy.
fn is_forked_copy(message: &RawMessage, session_created: Option<i64>) -> bool {
    match (message.time_created, session_created) {
        (Some(message), Some(session)) => message < session,
        _ => false,
    }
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
    spawns: &mut HashMap<String, Spawn>,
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
                if name == SUBAGENT_TOOL
                    && let Some((child, spawn)) = spawn_of(&id, &state)
                {
                    spawns.entry(child).or_insert(spawn);
                }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_utf8_is_an_issue_and_crlf_lines_keep_their_line_numbers() {
        let mut input = b"{\"table\":\"session_v2\",\"id\":\"s1\"}\r\n".to_vec();
        input.extend_from_slice(b"\xff\xfe\n");
        input.extend_from_slice(b"{\"table\":\"session_v2\",\"id\":\"s1\"}\n");
        let mut issues = Vec::new();

        let records = parse_records(&input, "test.jsonl", &mut issues);

        assert_eq!(records.len(), 2);
        assert_eq!(records[0].0, 1);
        assert_eq!(records[1].0, 3);
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].line, 2);
        assert_eq!(issues[0].message, "expected value at line 1 column 1");
    }
}
