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
//!   failing; a content block without `type`, or missing a field its
//!   variant requires, also becomes `Other` (see `lenient_blocks`).

use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::Value;

use crate::model::TurnFact;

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
    Message(Box<RawEntry>),
    /// `{"type":"compaction","id","parentId","timestamp","summary"}`: a
    /// context compaction, whose `summary` becomes a compaction summary
    /// entry (spec #54).
    #[serde(rename = "compaction")]
    Compaction(RawCompaction),
    /// Any other line type ("title", "model_change", "branch_summary",
    /// "reset_boundary", "custom", "custom_message", "label",
    /// "title_change", "ttsr_injection", "credential_pin", "session_init",
    /// "mode_change", ...).
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Deserialize)]
pub struct RawCompaction {
    pub timestamp: Option<DateTime<Utc>>,
    pub summary: Option<String>,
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
    #[serde(rename = "user")]
    User(RawUserMessage),
    #[serde(rename = "assistant")]
    Assistant(RawAssistantMessage),
    #[serde(rename = "toolResult")]
    ToolResult(RawToolResultMessage),
    /// "developer" (a synthetic notice, excluded as meta, spec #54),
    /// "bashExecution", "pythonExecution", "hookMessage", "fileMention", ...
    #[serde(other)]
    Other,
}

/// A `user` message: its `content` gives one Prompt per `text` block
/// (one for a plain string), whatever the message's `attribution` ("user"
/// for the human, "agent" for a subagent's task given by its parent),
/// spec #54.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawUserMessage {
    #[serde(default)]
    pub content: RawContent,
}

/// `content` is either a plain string or a list of blocks (spec #54).
#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub enum RawContent {
    Text(String),
    #[serde(deserialize_with = "lenient_blocks")]
    Blocks(Vec<RawBlock>),
}

impl Default for RawContent {
    fn default() -> Self {
        RawContent::Blocks(Vec::new())
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawAssistantMessage {
    pub provider: Option<String>,
    pub model: Option<String>,
    #[serde(default, deserialize_with = "lenient_blocks")]
    pub content: Vec<RawBlock>,
    pub usage: Option<RawUsage>,
    /// Why the call stopped (`stop`, `toolUse`, ...), raw so a reshaped
    /// value never fails the line.
    pub stop_reason: Option<Value>,
    /// When the call started, in epoch milliseconds.
    pub timestamp: Option<f64>,
    /// When the call completed, in epoch milliseconds.
    pub completed_at: Option<f64>,
    /// How long the call took, in milliseconds.
    pub duration: Option<f64>,
}

impl RawAssistantMessage {
    /// The Agent turn fact of an assistant message: an end for `stop`,
    /// `aborted` and `error`, in progress for `toolUse`, none for anything
    /// else.
    pub fn stop_fact(&self) -> Option<TurnFact> {
        match self.stop_reason.as_ref()?.as_str()? {
            "stop" | "aborted" | "error" => Some(TurnFact::Ended),
            "toolUse" => Some(TurnFact::InProgress),
            _ => None,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawToolResultMessage {
    pub tool_call_id: Option<String>,
    pub tool_name: Option<String>,
    pub is_error: Option<bool>,
    /// A string or a list of blocks, kept raw (like `details` below) so a
    /// reshaped `content` never fails the whole line (spec #54).
    #[serde(default)]
    pub content: Value,
    /// On a `toolName == "task"` result: `{"progress":[{"id","agent",...}]}`.
    /// Kept as a raw `Value` (like Claude Code's `tool_use_result`) instead
    /// of a typed struct so a missing or reshaped `details`/`progress` never
    /// fails the whole line, it just yields no spawn data.
    #[serde(default)]
    pub details: Value,
}

/// One block of a `user` or assistant message's `content[]` (spec #54).
#[derive(Debug, Deserialize)]
#[serde(tag = "type")]
pub enum RawBlock {
    #[serde(rename = "text")]
    Text {
        #[serde(default)]
        text: String,
    },
    #[serde(rename = "thinking")]
    Thinking {
        #[serde(default)]
        thinking: String,
    },
    #[serde(rename = "toolCall")]
    ToolCall {
        id: String,
        name: String,
        /// As the source wrote it; `null` when absent (spec #54).
        #[serde(default)]
        arguments: Value,
    },
    /// "image", ... (not needed yet).
    #[serde(other)]
    Other,
}

/// Reads a `content[]` list block by block: a block that does not fit
/// `RawBlock` (no `type`, or a known `type` missing a required field)
/// becomes `RawBlock::Other` instead of failing the whole line (issue #62).
fn lenient_blocks<'de, D>(deserializer: D) -> Result<Vec<RawBlock>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let values = Vec::<Value>::deserialize(deserializer)?;
    Ok(values
        .into_iter()
        .map(|value| RawBlock::deserialize(value).unwrap_or(RawBlock::Other))
        .collect())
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

impl From<RawCost> for crate::model::RecordedCost {
    /// The split by kind is kept only when oh-my-pi wrote all four parts.
    fn from(raw: RawCost) -> Self {
        Self {
            total: raw.total,
            by_kind: crate::model::TokenKindCosts::from_parts(
                raw.input,
                raw.output,
                raw.cache_read,
                raw.cache_write,
            ),
        }
    }
}

/// What oh-my-pi billed for a call: the total and, when it writes them, the
/// four parts.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawCost {
    pub total: f64,
    pub input: Option<f64>,
    pub output: Option<f64>,
    pub cache_read: Option<f64>,
    pub cache_write: Option<f64>,
}
