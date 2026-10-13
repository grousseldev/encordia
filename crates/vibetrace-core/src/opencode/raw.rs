//! The shapes of OpenCode's records, deserialized tolerantly: every field
//! is optional or defaulted, an unknown record table or content block is
//! `Unknown`/`Other`, never an error (session formats are not stable APIs).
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
}

#[derive(Debug, Deserialize)]
pub struct RawMessage {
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
    #[serde(other)]
    Other,
}
