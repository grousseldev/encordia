//! Normalized data model, shared by every source.
//!
//! Beginner note: every struct here *owns* its data (`String`, `Vec`), there
//! are no references and therefore no lifetimes. Cloning is fine.

use std::ops::AddAssign;

use chrono::{DateTime, TimeDelta, Utc};
use serde::Serialize;

/// The model name of messages Claude Code generates locally, not by a
/// model: never an agent's model, never an LLM call's Context size
/// (ADR 0016).
pub const SYNTHETIC_MODEL: &str = "<synthetic>";

/// Which tool produced a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ts_rs::TS)]
#[serde(rename_all = "kebab-case")]
#[ts(export)]
pub enum SourceKind {
    ClaudeCode,
    OhMyPi,
    /// Serialized `opencode` (kebab-case would give `open-code`).
    #[serde(rename = "opencode")]
    #[ts(rename = "opencode")]
    OpenCode,
    Copilot,
}

/// Token counters. Cache reads and writes are billed differently, so they are
/// kept apart from plain input tokens.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, ts_rs::TS)]
#[ts(export)]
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

    /// The tokens of the prompt: `input + cache read + cache write`, output
    /// left out. Of one LLM call's usage, its Context size (ADR 0016).
    pub fn prompt_tokens(&self) -> u64 {
        self.input + self.cache_read + self.cache_write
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

/// What a Source billed for one LLM call, split by token kind (spec #214).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct TokenKindCosts {
    pub input: f64,
    pub output: f64,
    pub cache_read: f64,
    pub cache_write: f64,
}

impl TokenKindCosts {
    /// The split from four optional parts: kept only when all four are
    /// there, never completed with a guess.
    pub fn from_parts(
        input: Option<f64>,
        output: Option<f64>,
        cache_read: Option<f64>,
        cache_write: Option<f64>,
    ) -> Option<Self> {
        Some(Self {
            input: input?,
            output: output?,
            cache_read: cache_read?,
            cache_write: cache_write?,
        })
    }
}

/// The cost a Source itself recorded for one LLM call (ADR 0002).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct RecordedCost {
    pub total: f64,
    /// The Source's own split, when it writes one (oh-my-pi does).
    pub by_kind: Option<TokenKindCosts>,
}

/// One LLM call of an agent: when it ran, with which model, what it used
/// and what the Source recorded for it (ADR 0017). The agent's own
/// `llm_calls`, `usage`, `recorded_cost` and `context` derive from its list
/// of calls.
#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct LlmCallUsage {
    pub started_at: Option<DateTime<Utc>>,
    pub ended_at: Option<DateTime<Utc>>,
    pub model: Option<String>,
    pub provider: Option<String>,
    pub usage: Usage,
    pub recorded_cost: Option<RecordedCost>,
}

/// One tool call made by an agent (Read, Edit, Bash, Task, ...).
#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct ToolCall {
    /// Id of the `tool_use` block, used to match its result.
    pub id: String,
    pub name: String,
    pub is_error: bool,
    /// When the agent asked for the call.
    pub started_at: Option<DateTime<Utc>>,
    /// When its Tool result came back (the line the Timeline pairs with
    /// it, the last one for a repeated result); `None` without a result.
    pub ended_at: Option<DateTime<Utc>>,
}

/// What a tool call returned to the agent; an error result carries the
/// error text (spec #54).
#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct ToolResult {
    pub content: String,
    pub is_error: bool,
}

/// One entry of an agent's [`Agent::timeline`]: a prompt, a reply,
/// thinking, a tool call (its result attached) or a compaction summary, in
/// session file order (spec #54). Internally tagged by `kind`
/// (`snake_case`) so the front can switch on it; no `Other`/unknown
/// variant, a block or line an adapter does not map to one of these kinds
/// is left out.
#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum TimelineEntry {
    /// Text given to the agent: what the user typed to the main agent, or
    /// the task a parent agent gave a subagent.
    Prompt {
        /// Time of the session file line this entry comes from.
        timestamp: Option<DateTime<Utc>>,
        text: String,
    },
    /// A text block the model wrote back in an LLM call.
    Reply {
        timestamp: Option<DateTime<Utc>>,
        text: String,
    },
    /// A thinking block with non-empty text.
    Thinking {
        timestamp: Option<DateTime<Utc>>,
        text: String,
    },
    ToolCall {
        timestamp: Option<DateTime<Utc>>,
        /// Id of the `tool_use` block, matches [`ToolCall::id`].
        id: String,
        name: String,
        /// As the source wrote it; `null` when absent.
        arguments: serde_json::Value,
        /// `None` when no matching result was seen (still running,
        /// interrupted, or an orphan result attaches to nothing).
        result: Option<ToolResult>,
    },
    CompactionSummary {
        timestamp: Option<DateTime<Utc>>,
        text: String,
    },
}

/// The prompt an LLM call sent to the model: `input + cache read + cache
/// write` of its usage, output left out (ADR 0016). For an agent, that of
/// its last call whose size is not zero; never summed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct ContextSize {
    pub tokens: u64,
    /// Model of that call.
    pub model: Option<String>,
    /// Provider of that call, to look its Context window up.
    pub provider: Option<String>,
}

/// Whether an agent's Agent turn is going on or over, as its Source
/// recorded it (ADR 0048). "Unknown" is `None` in [`Agent::turn`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum AgentTurn {
    InProgress,
    Ended,
}

/// One fact a Source wrote about an agent's Agent turn: the input of
/// [`agent_turn`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnFact {
    /// A reply that calls no tool, an interruption or an error.
    Ended,
    /// A Prompt, a Tool result, or a reply that calls a tool.
    InProgress,
}

/// The Agent turn of an agent from its facts in session order: the last
/// fact decides, no fact is unknown (ADR 0048). A Subagent launched by a
/// tool leaves the turn in progress, its Tool call has no result yet; a
/// background task lets it end, its Tool call returned at once.
pub fn agent_turn(facts: &[TurnFact]) -> Option<AgentTurn> {
    facts.last().map(|fact| match fact {
        TurnFact::Ended => AgentTurn::Ended,
        TurnFact::InProgress => AgentTurn::InProgress,
    })
}

impl Agent {
    /// Sets [`Agent::turn`] and [`Agent::turn_fact_count`] from the agent's
    /// facts in session order.
    pub fn set_turn_facts(&mut self, facts: &[TurnFact]) {
        self.turn = agent_turn(facts);
        self.turn_fact_count = facts.len();
    }
}

/// An agent or subagent: one node of the graph.
#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
#[ts(export)]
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
    /// Context size of this agent's last LLM call whose size is not zero,
    /// in file order (ADR 0016). `None` when it has no such call.
    pub context: Option<ContextSize>,
    /// Whether this agent's Agent turn is in progress or ended, from the
    /// last fact its Source wrote (ADR 0048). `None` when the Source wrote
    /// no fact encordia recognises: unknown, treated as ended.
    pub turn: Option<AgentTurn>,
    /// How many turn facts the Source wrote for this agent: the input of
    /// [`agent_turn`]. In memory only, for the Workflow engine: never
    /// serialized, never archived.
    #[serde(skip)]
    #[ts(skip)]
    pub turn_fact_count: usize,
    /// Every LLM call of this agent, in session file order (ADR 0017).
    pub calls: Vec<LlmCallUsage>,
    pub tool_calls: Vec<ToolCall>,
    /// Every prompt, reply, thinking, tool call and compaction summary of
    /// this agent, in session file order (spec #54). Sent as `[]` in the
    /// session detail; a client fetches the full timeline per agent.
    pub timeline: Vec<TimelineEntry>,
}

impl Agent {
    pub fn duration(&self) -> Option<TimeDelta> {
        Some(self.ended_at? - self.started_at?)
    }

    /// Sets this agent's calls and derives from them `llm_calls`, `usage`,
    /// `recorded_cost` and `context`, the one rule both Sources share
    /// (ADR 0017). `model` and `provider` stay the adapter's: the agent's
    /// first model.
    pub fn set_calls(&mut self, calls: Vec<LlmCallUsage>) {
        self.llm_calls = calls.len() as u32;

        self.usage = Usage::default();
        for call in &calls {
            self.usage += call.usage;
        }

        // All or nothing (ADR 0002): the sum of the totals when every
        // billed call has one.
        self.recorded_cost = if recorded_cost_is_complete(&calls) {
            Some(
                calls
                    .iter()
                    .filter_map(|c| c.recorded_cost)
                    .map(|c| c.total)
                    .sum(),
            )
        } else {
            None
        };

        // The last call of non-zero size, in file order, that a model
        // really made (ADR 0016).
        self.context = context_call(&calls).map(|call| ContextSize {
            tokens: call.usage.prompt_tokens(),
            model: call.model.clone(),
            provider: call.provider.clone(),
        });

        self.calls = calls;
    }
}

/// The call an agent's [`ContextSize`] comes from: its last one, in file
/// order, whose prompt is not empty and that a model really made.
pub fn context_call(calls: &[LlmCallUsage]) -> Option<&LlmCallUsage> {
    calls.iter().rev().find(|call| {
        call.usage.prompt_tokens() != 0 && call.model.as_deref() != Some(SYNTHETIC_MODEL)
    })
}

/// A line of a session file that could not be understood. We never stop on
/// those: we keep them so they can be reported (and re-parsed later).
#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct ParseIssue {
    pub file: String,
    pub line: usize,
    pub message: String,
}

/// A full session: the main agent and all its subagents.
#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
#[ts(export)]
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

    /// Direct subagents of `agent_id`, sorted most recently started first;
    /// siblings with no `started_at` come last; ties (equal `started_at`,
    /// or both `None`) are broken by `id`, ascending.
    pub fn children_of(&self, agent_id: &str) -> Vec<&Agent> {
        let mut children: Vec<&Agent> = self
            .agents
            .iter()
            .filter(|a| a.parent_id.as_deref() == Some(agent_id))
            .collect();
        // `Option<DateTime<Utc>>`'s default order puts `None` *before* every
        // `Some`, and compares two `Some`s from oldest to newest. `.reverse()`
        // flips that whole order at once: newest `Some` first, `None` last.
        // `.then_with` only runs the id comparison when the dates tied
        // (equal timestamps, or both `None`), so it never overrides the
        // date order, only breaks ties.
        children.sort_by(|a, b| {
            a.started_at
                .cmp(&b.started_at)
                .reverse()
                .then_with(|| a.id.cmp(&b.id))
        });
        children
    }

    pub fn total_usage(&self) -> Usage {
        let mut total = Usage::default();
        for agent in &self.agents {
            total += agent.usage;
        }
        total
    }
}

/// Whether an agent's recorded cost is complete (ADR 0002, all or nothing):
/// at least one call has one and every call that used a token has one (a
/// call with no token needs none). Only then does the recorded cost win;
/// otherwise every call is estimated.
pub fn recorded_cost_is_complete(calls: &[LlmCallUsage]) -> bool {
    let billed_without_cost = calls
        .iter()
        .any(|call| call.recorded_cost.is_none() && call.usage.total() > 0);
    let any_cost = calls.iter().any(|call| call.recorded_cost.is_some());
    any_cost && !billed_without_cost
}

#[cfg(test)]
mod tests {
    use super::*;

    // Minimal agent for the `children_of` tests below: only `id`,
    // `parent_id` and `started_at` matter for ordering.
    fn agent(id: &str, parent_id: Option<&str>, started_at: Option<i64>) -> Agent {
        Agent {
            id: id.to_string(),
            parent_id: parent_id.map(str::to_string),
            spawned_by_tool_call: None,
            agent_type: None,
            description: None,
            model: None,
            provider: None,
            started_at: started_at.map(|secs| DateTime::from_timestamp(secs, 0).unwrap()),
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
        }
    }

    #[test]
    fn an_agent_keeps_the_turn_and_the_number_of_its_facts() {
        use TurnFact::{Ended, InProgress};
        let mut agent = agent("a", None, None);

        agent.set_turn_facts(&[InProgress, Ended, InProgress]);
        assert_eq!(agent.turn, Some(AgentTurn::InProgress));
        assert_eq!(agent.turn_fact_count, 3);

        agent.set_turn_facts(&[]);
        assert_eq!(agent.turn, None);
        assert_eq!(agent.turn_fact_count, 0);
    }

    #[test]
    fn the_last_fact_decides_the_agent_turn() {
        use TurnFact::{Ended, InProgress};

        // A Prompt, a tool call, its result, then the reply that ends. A
        // background task looks the same: its tool call returned at once,
        // then the agent handed back.
        assert_eq!(
            agent_turn(&[InProgress, InProgress, InProgress, Ended]),
            Some(AgentTurn::Ended)
        );
        // A tool call with no result yet. A Subagent launched by a tool looks
        // the same: the Main agent's last fact is the `tool_use` that
        // launched it, its result not written yet.
        assert_eq!(
            agent_turn(&[InProgress, InProgress]),
            Some(AgentTurn::InProgress)
        );
        // The user typed a Prompt after the agent handed back.
        assert_eq!(
            agent_turn(&[InProgress, Ended, InProgress]),
            Some(AgentTurn::InProgress)
        );
        // No fact the adapter recognised.
        assert_eq!(agent_turn(&[]), None);
    }

    #[test]
    fn children_of_sorts_newest_first_ties_by_id_and_none_last() {
        let session = Session {
            id: "s1".to_string(),
            source: SourceKind::OhMyPi,
            cwd: None,
            // Deliberately out of the order we expect back: oldest first,
            // the two `None` siblings in the middle in reverse id order,
            // and a nested grandchild (child of "b") thrown in to make sure
            // it never leaks into the top-level result.
            agents: vec![
                agent("main", None, Some(0)),
                agent("a", Some("main"), Some(100)),
                agent("no-start-2", Some("main"), None),
                agent("no-start-1", Some("main"), None),
                agent("tie-2", Some("main"), Some(200)),
                agent("tie-1", Some("main"), Some(200)),
                agent("b", Some("main"), Some(300)),
                agent("grandchild", Some("b"), Some(400)),
            ],
            issues: Vec::new(),
        };

        let ids: Vec<&str> = session
            .children_of("main")
            .iter()
            .map(|a| a.id.as_str())
            .collect();

        assert_eq!(
            ids,
            vec!["b", "tie-1", "tie-2", "a", "no-start-1", "no-start-2"]
        );
    }

    fn call(model: &str, usage: (u64, u64, u64, u64), cost: Option<f64>) -> LlmCallUsage {
        LlmCallUsage {
            started_at: None,
            ended_at: None,
            model: Some(model.to_string()),
            provider: Some("anthropic".to_string()),
            usage: Usage {
                input: usage.0,
                output: usage.1,
                cache_read: usage.2,
                cache_write: usage.3,
            },
            recorded_cost: cost.map(|total| RecordedCost {
                total,
                by_kind: None,
            }),
        }
    }

    fn agent_with(calls: Vec<LlmCallUsage>) -> Agent {
        let mut agent = agent("main", None, None);
        agent.set_calls(calls);
        agent
    }

    #[test]
    fn set_calls_counts_the_calls_and_sums_their_usage() {
        let agent = agent_with(vec![
            call("m", (10, 5, 100, 20), None),
            call("m", (1, 2, 3, 4), None),
        ]);

        assert_eq!(agent.llm_calls, 2);
        assert_eq!(
            agent.usage,
            Usage {
                input: 11,
                output: 7,
                cache_read: 103,
                cache_write: 24
            }
        );
    }

    #[test]
    fn the_recorded_cost_is_the_sum_when_every_billed_call_has_one() {
        let agent = agent_with(vec![
            call("m", (10, 5, 0, 0), Some(0.25)),
            // No token: needs no recorded cost (ADR 0002).
            call("m", (0, 0, 0, 0), None),
            call("m", (4, 1, 0, 0), Some(0.5)),
        ]);

        assert_eq!(agent.recorded_cost, Some(0.75));
    }

    #[test]
    fn the_recorded_cost_is_none_when_a_billed_call_has_none_or_no_call_has_one() {
        let one_missing = agent_with(vec![
            call("m", (10, 5, 0, 0), Some(0.25)),
            call("m", (4, 1, 0, 0), None),
        ]);
        let never_recorded = agent_with(vec![call("m", (10, 5, 0, 0), None)]);
        let no_call = agent_with(Vec::new());

        assert_eq!(one_missing.recorded_cost, None);
        assert_eq!(never_recorded.recorded_cost, None);
        assert_eq!(no_call.recorded_cost, None);
    }

    #[test]
    fn the_context_is_the_last_call_of_non_zero_size_that_is_not_synthetic() {
        let agent = agent_with(vec![
            call("small", (10, 5, 0, 0), None),
            call("big", (100, 5, 900, 0), None),
            // Made up locally, and a call with no prompt token: both skipped.
            call("<synthetic>", (500, 5, 0, 0), None),
            call("empty", (0, 9, 0, 0), None),
        ]);

        assert_eq!(
            agent.context,
            Some(ContextSize {
                tokens: 1000,
                model: Some("big".to_string()),
                provider: Some("anthropic".to_string()),
            })
        );
        assert_eq!(agent_with(Vec::new()).context, None);
    }
}
