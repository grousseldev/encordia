//! Raw shape of the lines found in oh-my-pi transcripts
//! (`~/.omp/agent/sessions/<bucket>/<timestamp>_<id>.jsonl`).
//!
//! This format is NOT a public, stable API: it changes between oh-my-pi
//! versions. So these types are deliberately tolerant, same policy as
//! `claude_code::raw`:
//! - every field is optional or has a default,
//! - unknown fields are ignored (serde's default behaviour),
//! - unknown line types, message roles and content blocks fall into an
//!   `Unknown`/`Other` variant thanks to `#[serde(other)]` instead of
//!   failing.

use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::Value;

/// One line of a transcript. The `type` field picks the variant.
#[derive(Debug, Deserialize)]
#[serde(tag = "type")]
pub enum RawLine {
    /// `{"type":"session","version":N,"id","cwd","parentSession"?}`, the
    /// header written once per file, right after an optional `title` line.
    #[serde(rename = "session")]
    Session(RawSession),
    /// One turn: `{"type":"message","id","parentId","timestamp","message"}`.
    #[serde(rename = "message")]
    Message(RawEntry),
    /// Any other line type ("title", "model_change", "compaction",
    /// "branch_summary", "reset_boundary", "custom", "custom_message",
    /// "label", "title_change", "ttsr_injection", "credential_pin",
    /// "session_init", "mode_change", ...).
    #[serde(other)]
    Unknown,
}

/// The session header. `version` is what tells an oh-my-pi file apart from
/// a Claude Code one.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawSession {
    pub version: Option<i64>,
    pub id: Option<String>,
    pub cwd: Option<String>,
    /// Path to the parent session's file, set on a subagent's own header.
    /// Not used for linking (ticket #10 links subagents by file layout and
    /// `task` tool result, not by this path).
    pub parent_session: Option<String>,
}

/// Fields shared by every `"type":"message"` line.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawEntry {
    pub id: Option<String>,
    pub parent_id: Option<String>,
    pub timestamp: Option<DateTime<Utc>>,
    pub message: Option<RawMessage>,
}

/// `message.role` picks the shape of `message`.
#[derive(Debug, Deserialize)]
#[serde(tag = "role")]
pub enum RawMessage {
    #[serde(rename = "assistant")]
    Assistant(RawAssistantMessage),
    #[serde(rename = "toolResult")]
    ToolResult(RawToolResultMessage),
    /// "user", "developer", "bashExecution", "pythonExecution",
    /// "hookMessage", "fileMention", ...
    #[serde(other)]
    Other,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawAssistantMessage {
    pub provider: Option<String>,
    pub model: Option<String>,
    #[serde(default)]
    pub content: Vec<RawBlock>,
    pub usage: Option<RawUsage>,
    pub stop_reason: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawToolResultMessage {
    pub tool_call_id: Option<String>,
    pub tool_name: Option<String>,
    #[serde(default)]
    pub is_error: Option<bool>,
    /// On a `toolName == "task"` result: `{"progress":[{"id","agent",...}]}`.
    /// Kept as a raw `Value` (like Claude Code's `tool_use_result`) instead
    /// of a typed struct so a missing or reshaped `details`/`progress` never
    /// fails the whole line, it just yields no spawn data.
    #[serde(default)]
    pub details: Value,
}

/// One block of an assistant message's `content[]`.
#[derive(Debug, Deserialize)]
#[serde(tag = "type")]
pub enum RawBlock {
    #[serde(rename = "toolCall")]
    ToolCall { id: String, name: String },
    /// "thinking", "text", "image", ... (not needed yet).
    #[serde(other)]
    Other,
}

/// Token counters and, when oh-my-pi billed the call, its cost.
///
/// `#[serde(default)]` on the counters (rather than `Option`, unlike Claude
/// Code's `RawUsage`) because oh-my-pi always writes all four, even as `0`
/// for an errored call; only `cost` is genuinely absent sometimes.
#[derive(Debug, Default, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawUsage {
    #[serde(default)]
    pub input: u64,
    #[serde(default)]
    pub output: u64,
    #[serde(default)]
    pub cache_read: u64,
    #[serde(default)]
    pub cache_write: u64,
    pub cost: Option<RawCost>,
}

impl From<RawUsage> for crate::model::Usage {
    fn from(raw: RawUsage) -> Self {
        Self {
            input: raw.input,
            output: raw.output,
            cache_read: raw.cache_read,
            cache_write: raw.cache_write,
        }
    }
}

#[derive(Debug, Clone, Copy, Deserialize)]
pub struct RawCost {
    pub total: f64,
}
