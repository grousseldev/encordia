//! The shapes of OpenCode's records, deserialized tolerantly: an unknown
//! record table or content block is `Unknown`/`Other`, never an error
//! (session formats are not stable APIs), and every field is optional or
//! defaulted except a session row's `id` and a message row's `type` and
//! `data` (a primary key and `NOT NULL` columns in OpenCode's schema): a
//! record without one of them is a `ParseIssue` of its line, and a first
//! record that fails so makes its file `NotASession`.
//!
//! A record is one row as `store::record` wrote it. A message's `data` is
//! OpenCode's own JSON text, kept verbatim, and is parsed apart (by the
//! row's `type`) so a broken `data` only costs that message.

use serde::Deserialize;

#[derive(Debug, Deserialize)]
#[serde(tag = "table")]
pub enum RawRecord {
    #[serde(rename = "session_v2")]
    Session(RawSession),
    #[serde(rename = "session_message")]
    Message(RawMessage),
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Deserialize)]
pub struct RawSession {
    pub id: String,
    pub directory: Option<String>,
    /// The session that spawned this one, null for a root.
    pub parent_id: Option<String>,
    /// Epoch milliseconds: orders the children of a session, and a message
    /// row dated before it is a copy made by a fork.
    pub time_created: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct RawMessage {
    #[serde(default)]
    pub id: String,
    /// The row's `type` column: `user`, `assistant`, `idle`...
    #[serde(rename = "type")]
    pub kind: String,
    pub time_created: Option<i64>,
    /// OpenCode's JSON text for the message.
    pub data: String,
}

/// `{"created": <epoch ms>, "completed": <epoch ms>}`, any part missing.
#[derive(Debug, Default, Deserialize)]
pub struct RawTime {
    pub created: Option<i64>,
    pub completed: Option<i64>,
}

/// The `data` of a `user`, `synthetic`, `system` or `skill` message.
#[derive(Debug, Deserialize)]
pub struct RawPrompt {
    #[serde(default)]
    pub time: RawTime,
    pub text: Option<String>,
}

/// The `data` of an `assistant` message: one LLM call.
#[derive(Debug, Deserialize)]
pub struct RawAssistant {
    #[serde(default)]
    pub time: RawTime,
    pub model: Option<RawModel>,
    #[serde(default)]
    pub content: Vec<RawBlock>,
    /// USD, total only: OpenCode writes no split by token kind.
    pub cost: Option<f64>,
    pub tokens: Option<RawTokens>,
    /// How the call stopped: `stop`, `error`, `tool-calls`... (absent while
    /// it streams).
    pub finish: Option<String>,
}

/// The `data` of an `idle` message: the session went idle, its turn over.
#[derive(Debug, Deserialize)]
pub struct RawIdle {
    /// `succeeded` or `failed`.
    pub outcome: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct RawModel {
    pub id: Option<String>,
    #[serde(rename = "providerID")]
    pub provider_id: Option<String>,
}

/// OpenCode's `input` excludes the cache and its `output` excludes the
/// reasoning.
#[derive(Debug, Default, Deserialize)]
pub struct RawTokens {
    #[serde(default)]
    pub input: u64,
    #[serde(default)]
    pub output: u64,
    #[serde(default)]
    pub reasoning: u64,
    #[serde(default)]
    pub cache: RawCacheTokens,
}

#[derive(Debug, Default, Deserialize)]
pub struct RawCacheTokens {
    #[serde(default)]
    pub read: u64,
    #[serde(default)]
    pub write: u64,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RawBlock {
    Text {
        #[serde(default)]
        text: String,
    },
    Reasoning {
        #[serde(default)]
        text: String,
        time: Option<RawTime>,
    },
    Tool {
        #[serde(default)]
        id: String,
        #[serde(default)]
        name: String,
        #[serde(default)]
        state: RawToolState,
        time: Option<RawTime>,
    },
    #[serde(other)]
    Other,
}

/// The state of a tool block: `streaming` (its input is the text so far),
/// `running`, `completed` or `error`.
#[derive(Debug, Default, Deserialize)]
pub struct RawToolState {
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub input: serde_json::Value,
    /// Content blocks, `{"type": "text", "text": …}` for the text ones.
    #[serde(default)]
    pub content: Vec<serde_json::Value>,
    pub error: Option<RawError>,
    /// OpenCode's own notes on the call: a `subagent` call's holds the
    /// `sessionID` of the session it spawned.
    #[serde(default)]
    pub metadata: serde_json::Value,
}

#[derive(Debug, Deserialize)]
pub struct RawError {
    pub message: Option<String>,
}

/// The `data` of a `shell` message: a command the user ran in OpenCode.
#[derive(Debug, Deserialize)]
pub struct RawShell {
    #[serde(default, rename = "shellID")]
    pub shell_id: String,
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub time: RawTime,
    pub output: Option<RawShellOutput>,
}

#[derive(Debug, Deserialize)]
pub struct RawShellOutput {
    #[serde(default)]
    pub output: String,
}

/// The `data` of a `compaction` message: the usage is that of the
/// compaction request itself.
#[derive(Debug, Deserialize)]
pub struct RawCompaction {
    #[serde(default)]
    pub time: RawTime,
    #[serde(default)]
    pub status: String,
    pub model: Option<RawModel>,
    #[serde(default)]
    pub summary: String,
    pub cost: Option<f64>,
    pub tokens: Option<RawTokens>,
}
