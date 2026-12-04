//! The lines of a Copilot CLI `events.jsonl`, as serde reads them. Every
//! field is optional: the format is not a stable API.

use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::Value;

/// The event types this build reads. Any other type is `Unknown` and
/// ignored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub enum EventKind {
    #[serde(rename = "session.start")]
    SessionStart,
    #[serde(rename = "user.message")]
    UserMessage,
    #[serde(rename = "assistant.message")]
    AssistantMessage,
    #[serde(rename = "tool.execution_start")]
    ToolExecutionStart,
    #[serde(rename = "tool.execution_complete")]
    ToolExecutionComplete,
    #[serde(rename = "session.usage_record")]
    UsageRecord,
    #[serde(rename = "subagent.started")]
    SubagentStarted,
    #[serde(rename = "assistant.turn_start")]
    AssistantTurnStart,
    #[serde(rename = "assistant.turn_end")]
    AssistantTurnEnd,
    #[serde(rename = "abort")]
    Abort,
    #[serde(rename = "session.error")]
    SessionError,
    #[serde(other)]
    Unknown,
}

impl EventKind {
    /// The type as the file writes it, for messages.
    pub fn name(self) -> &'static str {
        match self {
            EventKind::SessionStart => "session.start",
            EventKind::UserMessage => "user.message",
            EventKind::AssistantMessage => "assistant.message",
            EventKind::ToolExecutionStart => "tool.execution_start",
            EventKind::ToolExecutionComplete => "tool.execution_complete",
            EventKind::UsageRecord => "session.usage_record",
            EventKind::SubagentStarted => "subagent.started",
            EventKind::AssistantTurnStart => "assistant.turn_start",
            EventKind::AssistantTurnEnd => "assistant.turn_end",
            EventKind::Abort => "abort",
            EventKind::SessionError => "session.error",
            EventKind::Unknown => "unknown",
        }
    }
}

/// One line: its type, its time, the subagent that wrote it (none for the
/// main agent) and the type's own `data`, read apart by [`RawEvent::data`].
#[derive(Debug, Deserialize)]
pub struct RawEvent {
    #[serde(rename = "type")]
    pub kind: EventKind,
    pub timestamp: Option<DateTime<Utc>>,
    #[serde(rename = "agentId")]
    pub agent_id: Option<String>,
    #[serde(default)]
    pub data: Value,
    /// 1-based line of the file this event was read from.
    #[serde(skip)]
    pub line: usize,
}

impl RawEvent {
    /// The `data` of this line as `T`.
    pub fn data<T: serde::de::DeserializeOwned>(&self) -> Result<T, serde_json::Error> {
        serde_json::from_value(self.data.clone())
    }
}

#[derive(Debug, Default, Deserialize)]
pub struct SessionStart {
    #[serde(rename = "sessionId")]
    pub session_id: Option<String>,
    pub context: Option<StartContext>,
}

#[derive(Debug, Default, Deserialize)]
pub struct StartContext {
    pub cwd: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub struct UserMessage {
    pub content: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub struct AssistantMessage {
    pub content: Option<String>,
    #[serde(rename = "reasoningText")]
    pub reasoning_text: Option<String>,
    #[serde(rename = "reasoningBlocks")]
    pub reasoning_blocks: Option<ReasoningBlocks>,
}

#[derive(Debug, Default, Deserialize)]
pub struct ReasoningBlocks {
    #[serde(default)]
    pub blocks: Vec<ReasoningBlock>,
}

#[derive(Debug, Default, Deserialize)]
pub struct ReasoningBlock {
    #[serde(default)]
    pub summary: Vec<Value>,
}

#[derive(Debug, Default, Deserialize)]
pub struct ToolStart {
    #[serde(rename = "toolCallId")]
    pub tool_call_id: Option<String>,
    #[serde(rename = "toolName")]
    pub tool_name: Option<String>,
    #[serde(default)]
    pub arguments: Value,
}

#[derive(Debug, Default, Deserialize)]
pub struct ToolComplete {
    #[serde(rename = "toolCallId")]
    pub tool_call_id: Option<String>,
    pub success: Option<bool>,
    pub result: Option<ToolOutput>,
    pub error: Option<Value>,
}

#[derive(Debug, Default, Deserialize)]
pub struct ToolOutput {
    pub content: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub struct UsageRecord {
    pub usage: Option<RawUsage>,
}

#[derive(Debug, Default, Deserialize)]
pub struct RawUsage {
    pub model: Option<String>,
    #[serde(rename = "inputTokens")]
    pub input_tokens: Option<u64>,
    #[serde(rename = "outputTokens")]
    pub output_tokens: Option<u64>,
    #[serde(rename = "cacheReadTokens")]
    pub cache_read_tokens: Option<u64>,
    #[serde(rename = "cacheWriteTokens")]
    pub cache_write_tokens: Option<u64>,
    /// Milliseconds the call took.
    pub duration: Option<f64>,
}

#[derive(Debug, Default, Deserialize)]
pub struct SubagentStart {
    #[serde(rename = "toolCallId")]
    pub tool_call_id: Option<String>,
    #[serde(rename = "agentType")]
    pub agent_type: Option<String>,
    #[serde(rename = "agentName")]
    pub agent_name: Option<String>,
    #[serde(rename = "agentDescription")]
    pub agent_description: Option<String>,
    pub model: Option<String>,
}
