//! Raw shape of the lines found in Claude Code transcripts
//! (`~/.claude/projects/<project>/<sessionId>.jsonl`).
//!
//! This format is NOT a public, stable API: it changes between Claude Code
//! versions. So these types are deliberately tolerant:
//! - every field is optional or has a default,
//! - unknown fields are ignored (serde's default behaviour),
//! - unknown line types and content blocks fall into an `Unknown`/`Other`
//!   variant thanks to `#[serde(other)]` instead of failing.

use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::Value;

/// One line of a transcript. The `type` field picks the variant.
#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum RawLine {
    User(RawEntry),
    Assistant(RawEntry),
    /// Any other type ("summary", "system", "file-history-snapshot", ...).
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
}

/// `content` is either a plain string or a list of blocks.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub enum RawContent {
    Text(String),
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
        #[serde(default)]
        content: Option<RawToolResultContent>,
    },
    /// image, redacted_thinking, ... (not needed yet).
    #[serde(other)]
    Other,
}

/// A tool result's `content`: either a plain string or a list of blocks
/// (spec #54).
#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub enum RawToolResultContent {
    Text(String),
    Blocks(Vec<RawResultBlock>),
}

/// One block of a tool result's `content` list. Only `text` blocks carry
/// text; any other `type` (`image`, `document`, ...) becomes a
/// `[<type>]` placeholder, so its other fields (binary data included) are
/// never kept.
#[derive(Debug, Deserialize)]
pub struct RawResultBlock {
    #[serde(rename = "type")]
    pub block_type: String,
    pub text: Option<String>,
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
