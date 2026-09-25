//! Normalized data model, shared by every source.
//!
//! Beginner note: every struct here *owns* its data (`String`, `Vec`), there
//! are no references and therefore no lifetimes. Cloning is fine.

use std::ops::AddAssign;

use chrono::{DateTime, TimeDelta, Utc};
use serde::Serialize;

/// Which tool produced a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum SourceKind {
    ClaudeCode,
    OhMyPi,
}

/// Token counters. Cache reads and writes are billed differently, so they are
/// kept apart from plain input tokens.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Usage {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
}

impl Usage {
    pub fn total(&self) -> u64 {
        self.input + self.output + self.cache_read + self.cache_write
    }
}

/// Lets us write `usage += other_usage;`.
impl AddAssign for Usage {
    fn add_assign(&mut self, other: Self) {
        self.input += other.input;
        self.output += other.output;
        self.cache_read += other.cache_read;
        self.cache_write += other.cache_write;
    }
}

/// One tool call made by an agent (Read, Edit, Bash, Task, ...).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ToolCall {
    /// Id of the `tool_use` block, used to match its result.
    pub id: String,
    pub name: String,
    pub is_error: bool,
    /// When the agent asked for the call.
    pub started_at: Option<DateTime<Utc>>,
}

/// An agent or subagent: one node of the graph.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Agent {
    pub id: String,
    /// `None` for the main agent of a session.
    pub parent_id: Option<String>,
    /// Id of the tool call (in the parent) that spawned this agent, when known.
    pub spawned_by_tool_call: Option<String>,
    /// Agent type as named by the tool (e.g. "Explore"), when known.
    pub agent_type: Option<String>,
    /// Short task description given by the parent, when known.
    pub description: Option<String>,
    pub model: Option<String>,
    /// Model vendor as named by the source (e.g. "anthropic"), used to look
    /// up its price with the right `<provider>/<model>` key.
    pub provider: Option<String>,
    pub started_at: Option<DateTime<Utc>>,
    pub ended_at: Option<DateTime<Utc>>,
    /// Number of LLM calls (API requests) made by this agent.
    pub llm_calls: u32,
    pub usage: Usage,
    /// Cost the source itself billed for this agent, when it writes one for
    /// every LLM call (ADR 0002). `None` for sources that never record a
    /// cost, like Claude Code.
    pub recorded_cost: Option<f64>,
    pub tool_calls: Vec<ToolCall>,
}

impl Agent {
    pub fn duration(&self) -> Option<TimeDelta> {
        Some(self.ended_at? - self.started_at?)
    }
}

/// A line of a session file that could not be understood. We never stop on
/// those: we keep them so they can be reported (and re-parsed later).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ParseIssue {
    pub file: String,
    pub line: usize,
    pub message: String,
}

/// A full session: the main agent and all its subagents.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Session {
    pub id: String,
    pub source: SourceKind,
    pub cwd: Option<String>,
    /// The main agent is always first.
    pub agents: Vec<Agent>,
    pub issues: Vec<ParseIssue>,
}

impl Session {
    pub fn main_agent(&self) -> Option<&Agent> {
        self.agents.iter().find(|a| a.parent_id.is_none())
    }

    pub fn children_of(&self, agent_id: &str) -> Vec<&Agent> {
        self.agents
            .iter()
            .filter(|a| a.parent_id.as_deref() == Some(agent_id))
            .collect()
    }

    pub fn total_usage(&self) -> Usage {
        let mut total = Usage::default();
        for agent in &self.agents {
            total += agent.usage;
        }
        total
    }
}
