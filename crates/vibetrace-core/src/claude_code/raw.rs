//! Raw shape of the lines found in Claude Code transcripts
//! (`~/.claude/projects/<project>/<sessionId>.jsonl`).
//!
//! This format is NOT a public, stable API: it changes between Claude Code
//! versions. So these types are deliberately tolerant:
//! - every field is optional or has a default,
//! - unknown fields are ignored (serde's default behaviour),
//! - unknown line types and content blocks fall into an `Unknown`/`Other`
//!   variant thanks to `#[serde(other)]` instead of failing; a content block
//!   without `type`, or missing a field its variant requires, also becomes
//!   `Other` (see `lenient_blocks`).

use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::Value;

use crate::model::TurnFact;

/// One line of a transcript. The `type` field picks the variant.
#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum RawLine {
    User(RawEntry),
    Assistant(RawEntry),
    /// A line the harness writes itself; only its `subtype` is read.
    System(RawSystem),
    /// Any other type ("summary", "file-history-snapshot", ...).
    #[serde(other)]
    Unknown,
}

/// Fields shared by `user` and `assistant` lines.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawEntry {
    pub uuid: Option<String>,
    pub parent_uuid: Option<String>,
    pub session_id: Option<String>,
    pub timestamp: Option<DateTime<Utc>>,
    pub cwd: Option<String>,
    /// `true` for lines written by a subagent.
    #[serde(default)]
    pub is_sidechain: bool,
    /// Set in subagent transcripts.
    pub agent_id: Option<String>,
    pub message: Option<RawMessage>,
    /// Extra data attached to a tool result. For the tool that spawns a
    /// subagent it contains the subagent id (`agentId`).
    pub tool_use_result: Option<Value>,
    /// `true` for a line the Source itself marks as not written by the
    /// user or the model (harness plumbing); excluded from the timeline
    /// (spec #54).
    #[serde(default)]
    pub is_meta: bool,
    /// `true` for a `user` line holding a compaction summary instead of a
    /// prompt (spec #54).
    #[serde(default)]
    pub is_compact_summary: bool,
}

/// A `system` line. `subtype` stays a raw value so a reshaped one never
/// fails the line.
#[derive(Debug, Deserialize)]
pub struct RawSystem {
    pub subtype: Option<Value>,
}

impl RawSystem {
    /// `turn_duration`, written once an Agent turn is over.
    pub fn ends_a_turn(&self) -> bool {
        self.subtype.as_ref().and_then(Value::as_str) == Some("turn_duration")
    }
}

#[derive(Debug, Deserialize)]
pub struct RawMessage {
    /// Id of the API response. One response can be split over several lines
    /// (one per content block) that all repeat the same `usage`: we dedupe on
    /// this id.
    pub id: Option<String>,
    pub model: Option<String>,
    #[serde(default)]
    pub content: RawContent,
    pub usage: Option<RawUsage>,
    /// Why the API response stopped (`end_turn`, `tool_use`, ...), raw so a
    /// reshaped value never fails the line.
    pub stop_reason: Option<Value>,
}

impl RawMessage {
    /// The Agent turn fact of an assistant message: an end for `end_turn`,
    /// `max_tokens` and `stop_sequence`, in progress for `tool_use`, none
    /// for anything else.
    pub fn stop_fact(&self) -> Option<TurnFact> {
        match self.stop_reason.as_ref()?.as_str()? {
            "end_turn" | "max_tokens" | "stop_sequence" => Some(TurnFact::Ended),
            "tool_use" => Some(TurnFact::InProgress),
            _ => None,
        }
    }
}

/// `content` is either a plain string or a list of blocks.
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

impl RawContent {
    pub fn blocks(&self) -> &[RawBlock] {
        match self {
            RawContent::Text(_) => &[],
            RawContent::Blocks(blocks) => blocks,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RawBlock {
    Text {
        #[serde(default)]
        text: String,
    },
    Thinking {
        #[serde(default)]
        thinking: String,
    },
    ToolUse {
        id: String,
        name: String,
        #[serde(default)]
        input: Value,
    },
    ToolResult {
        tool_use_id: String,
        #[serde(default)]
        is_error: Option<bool>,
        /// A string or a list of blocks, kept raw so a reshaped `content`
        /// never fails the line (spec #54).
        #[serde(default)]
        content: Value,
    },
    /// image, redacted_thinking, ... (not needed yet).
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

/// Content of `subagents/agent-<agentId>.meta.json`, written when the
/// subagent starts (so it exists before the parent gets the tool result).
///
/// Example: `{"agentType":"Explore","description":"Find config loading",
/// "toolUseId":"toolu_…","spawnDepth":1}`
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawSubagentMeta {
    pub agent_type: Option<String>,
    /// Short task description given by the parent agent.
    pub description: Option<String>,
    /// Id of the tool call (in the parent) that spawned this subagent.
    pub tool_use_id: Option<String>,
    /// Id of the subagent that spawned this one. Absent when the main agent
    /// did.
    pub parent_agent_id: Option<String>,
    /// 1 for a subagent of the main agent, 2 for a subagent of a subagent...
    /// Not used: `parent_agent_id` already gives the tree.
    pub spawn_depth: Option<u32>,
}

/// `Option` rather than `u64` so that a missing field *or* an explicit `null`
/// both become `None` instead of an error.
#[derive(Debug, Default, Clone, Copy, Deserialize)]
pub struct RawUsage {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cache_creation_input_tokens: Option<u64>,
    pub cache_read_input_tokens: Option<u64>,
}

impl From<RawUsage> for crate::model::Usage {
    fn from(raw: RawUsage) -> Self {
        Self {
            input: raw.input_tokens.unwrap_or(0),
            output: raw.output_tokens.unwrap_or(0),
            cache_read: raw.cache_read_input_tokens.unwrap_or(0),
            cache_write: raw.cache_creation_input_tokens.unwrap_or(0),
        }
    }
}
