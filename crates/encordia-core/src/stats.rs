//! Pure statistics over parsed sessions (spec #214): no I/O, no clock.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::ops::AddAssign;

use chrono::{DateTime, TimeDelta, Utc};

use crate::execution::{UnitState, WorkflowStatus};
use crate::model::{
    Agent, LlmCallUsage, SYNTHETIC_MODEL, Session, SourceKind, TimelineEntry, Usage,
};
use crate::pricing::{CostSum, KindCosts, PriceHistory, call_costs, call_kind_costs, rewrite_cost};

/// A closed span of time, `(start, end)`.
pub type Interval = (DateTime<Utc>, DateTime<Utc>);

/// An agent's activity intervals (spec #214, ADR 0019): each LLM call from
/// its start to its end, each Tool call from the call to its result. A
/// Tool call without a result lasts up to the agent's last timestamp,
/// never beyond; a call or tool missing a date, or ending before it
/// starts, adds nothing.
pub fn agent_intervals(agent: &Agent) -> Vec<Interval> {
    let calls: Vec<DatedSpan> = agent
        .calls
        .iter()
        .map(|call| (call.started_at, call.ended_at))
        .collect();
    let tools: Vec<DatedSpan> = agent
        .tool_calls
        .iter()
        .map(|tool| (tool.started_at, tool.ended_at))
        .collect();
    activity_intervals(&calls, &tools, agent.ended_at)
}

/// A call's or tool's start and end, either missing.
pub type DatedSpan = (Option<DateTime<Utc>>, Option<DateTime<Utc>>);

/// The rule of [`agent_intervals`] over bare dates, for the Archive's rows:
/// `calls` and `tools` are `(started_at, ended_at)`, `agent_ended_at` the
/// agent's last timestamp.
pub fn activity_intervals(
    calls: &[DatedSpan],
    tools: &[DatedSpan],
    agent_ended_at: Option<DateTime<Utc>>,
) -> Vec<Interval> {
    let mut intervals = Vec::new();
    for (start, end) in calls {
        if let (Some(start), Some(end)) = (start, end) {
            intervals.push((*start, *end));
        }
    }
    for (start, end) in tools {
        let Some(start) = start else {
            continue;
        };
        if let Some(end) = end.or(agent_ended_at) {
            intervals.push((*start, end));
        }
    }
    intervals.retain(|(start, end)| start < end);
    intervals
}

/// The union of `intervals`, overlaps merged, clipped to `window` when
/// there is one: disjoint intervals in order.
pub fn union_intervals(intervals: &[Interval], window: Option<Interval>) -> Vec<Interval> {
    let mut clipped: Vec<Interval> = intervals
        .iter()
        .map(|&(start, end)| match window {
            Some((from, to)) => (start.max(from), end.min(to)),
            None => (start, end),
        })
        .filter(|(start, end)| start < end)
        .collect();
    clipped.sort();

    let mut union: Vec<Interval> = Vec::new();
    for (start, end) in clipped {
        match union.last_mut() {
            Some((_, to)) if start <= *to => *to = (*to).max(end),
            _ => union.push((start, end)),
        }
    }
    union
}

/// The length of the union of `intervals`, overlaps counted once, clipped
/// to `window` when there is one.
pub fn union_length(intervals: &[Interval], window: Option<Interval>) -> TimeDelta {
    union_intervals(intervals, window)
        .iter()
        .map(|(start, end)| *end - *start)
        .fold(TimeDelta::zero(), |total, length| total + length)
}

/// The Active time of one agent.
pub fn agent_active_time(agent: &Agent) -> TimeDelta {
    union_length(&agent_intervals(agent), None)
}

/// The Active time of a set of agents, a unit's or a Workflow's (all the
/// agents of all their sessions), within `window`: the time at least one
/// of them was working.
pub fn agents_active_time(agents: &[&Agent], window: Option<Interval>) -> TimeDelta {
    let intervals: Vec<Interval> = agents
        .iter()
        .flat_map(|agent| agent_intervals(agent))
        .collect();
    union_length(&intervals, window)
}

/// The Active time of a session: all its agents, a subagent's work and its
/// parent's wait on it counted once.
pub fn session_active_time(session: &Session) -> TimeDelta {
    let agents: Vec<&Agent> = session.agents.iter().collect();
    agents_active_time(&agents, None)
}

/// An interval of a unit's Status history (`workflow_unit_states`, ADR
/// 0019): the unit spent `[started_at, ended_at]` in `state`; `ended_at` is
/// `None` while it is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StateInterval {
    pub state: UnitState,
    pub started_at: DateTime<Utc>,
    pub ended_at: Option<DateTime<Utc>>,
}

/// A unit's or a Workflow's Waiting time (ADR 0019), its Elapsed time minus
/// its Active time, told apart by cause.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct WaitingTime {
    pub gate: TimeDelta,
    pub user: TimeDelta,
    pub queue: TimeDelta,
    pub stopped: TimeDelta,
    /// Not active while the unit runs, or after its last recorded interval.
    pub other: TimeDelta,
    /// Before the first recorded interval: a Workflow from before 7b has no
    /// Status history, its whole Waiting time is this.
    pub not_recorded: TimeDelta,
}

impl AddAssign for WaitingTime {
    fn add_assign(&mut self, other: WaitingTime) {
        self.gate += other.gate;
        self.user += other.user;
        self.queue += other.queue;
        self.stopped += other.stopped;
        self.other += other.other;
        self.not_recorded += other.not_recorded;
    }
}

/// The window of a unit or a Workflow: from `started_at` to `ended_at`, or
/// to `now` while it has not ended. Never negative.
pub fn unit_window(
    started_at: DateTime<Utc>,
    ended_at: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) -> Interval {
    (started_at, ended_at.unwrap_or(now).max(started_at))
}

/// The Elapsed time of a `window` ([`unit_window`]).
pub fn elapsed_time(window: Interval) -> TimeDelta {
    window.1 - window.0
}

/// The Waiting time of `window`: every instant in it that no `active`
/// interval covers, by cause (spec #214). `states` are the Status history
/// intervals of the unit, or of all the units of a repeated step or a
/// Workflow; where several cover an instant the first cause in the order
/// gate, user, queue, stopped wins, `running` standing for `other`. An
/// instant no interval covers is `not_recorded` before the first interval
/// and `other` after it.
pub fn waiting_time(
    window: Interval,
    active: &[Interval],
    states: &[StateInterval],
) -> WaitingTime {
    // The idle stretches of the window: what no active interval covers.
    let mut idle: Vec<Interval> = Vec::new();
    let mut cursor = window.0;
    for (start, end) in union_intervals(active, Some(window)) {
        if cursor < start {
            idle.push((cursor, start));
        }
        cursor = end;
    }
    if cursor < window.1 {
        idle.push((cursor, window.1));
    }

    let intervals: Vec<(UnitState, Interval)> = states
        .iter()
        .map(|interval| {
            let end = interval.ended_at.unwrap_or(window.1);
            (interval.state, (interval.started_at, end))
        })
        .collect();
    let first = intervals.iter().map(|(_, (start, _))| *start).min();

    let mut waiting = WaitingTime::default();
    for (from, to) in idle {
        // Cut the stretch where an interval starts or ends: the cause is
        // the same inside each piece.
        let mut cuts = vec![from, to];
        for (_, (start, end)) in &intervals {
            cuts.extend(
                [*start, *end]
                    .into_iter()
                    .filter(|cut| from < *cut && *cut < to),
            );
        }
        cuts.sort();
        cuts.dedup();
        for piece in cuts.windows(2) {
            let (start, end) = (piece[0], piece[1]);
            let covering = intervals
                .iter()
                .filter(|(_, (from, to))| *from <= start && start < *to)
                .map(|(state, _)| *state)
                .min_by_key(|state| cause_rank(*state));
            let slot = match covering {
                Some(UnitState::Gate) => &mut waiting.gate,
                Some(UnitState::User) => &mut waiting.user,
                Some(UnitState::Queue) => &mut waiting.queue,
                Some(UnitState::Stopped) => &mut waiting.stopped,
                Some(UnitState::Running | UnitState::Resolving) => &mut waiting.other,
                None if first.is_some_and(|first| first <= start) => &mut waiting.other,
                None => &mut waiting.not_recorded,
            };
            *slot += end - start;
        }
    }
    waiting
}

/// Which cause wins when several intervals cover an instant: the lowest.
/// `running` and `resolving` are no cause of their own, they come last.
fn cause_rank(state: UnitState) -> u8 {
    match state {
        UnitState::Gate => 0,
        UnitState::User => 1,
        UnitState::Queue => 2,
        UnitState::Stopped => 3,
        UnitState::Running | UnitState::Resolving => 4,
    }
}

/// The cost of one LLM call and the date it counts at for the Rework cost.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DatedCost {
    /// The call's start, else its end; `None` for a call with neither.
    pub at: Option<DateTime<Utc>>,
    pub cost: CostSum,
}

/// The cost of each of an agent's `calls` ([`call_costs`]: the agent's own
/// rule, so `calls` must be all of its calls) with its date.
pub fn dated_call_costs(calls: &[LlmCallUsage], history: &PriceHistory) -> Vec<DatedCost> {
    calls
        .iter()
        .zip(call_costs(calls, history))
        .map(|(call, cost)| DatedCost {
            at: call.started_at.or(call.ended_at),
            cost,
        })
        .collect()
}

/// When the gates of a unit were refused (spec #214): the end of each `gate`
/// interval of `states` (one unit's Status history) that a `running`
/// interval starts right at, which only a Refuse does. A gate that was
/// approved, cut short by a Stop or is still open is no refusal.
pub fn gate_refusals(states: &[StateInterval]) -> Vec<DateTime<Utc>> {
    states
        .iter()
        .filter(|gate| gate.state == UnitState::Gate)
        .filter_map(|gate| gate.ended_at)
        .filter(|end| {
            states
                .iter()
                .any(|next| next.state == UnitState::Running && next.started_at == *end)
        })
        .collect()
}

/// When the Conflict resolutions of a unit began (ADR 0028): the start of
/// each `resolving` interval of `states` (one unit's Status history).
pub fn resolution_starts(states: &[StateInterval]) -> Vec<DateTime<Utc>> {
    states
        .iter()
        .filter(|interval| interval.state == UnitState::Resolving)
        .map(|interval| interval.started_at)
        .collect()
}

/// The number of Conflict resolutions of a unit: its `resolving` intervals.
/// Zero for a unit with none, and for a Workflow from before they existed.
pub fn conflict_resolutions(states: &[StateInterval]) -> u32 {
    resolution_starts(states).len() as u32
}

/// Where the current session's rework begins (spec #214, ADR 0028): the
/// earliest of the end of a refused gate (`refusals`), `taken_over_at` and
/// the start of a Conflict resolution (`resolutions`,
/// [`resolution_starts`]), among those that came after `session_started_at`
/// (a refusal, Takeover or resolution of a session a Retry or Resume
/// replaced has its cost in that session already). `None` when there is
/// none.
pub fn rework_since(
    refusals: &[DateTime<Utc>],
    taken_over_at: Option<DateTime<Utc>>,
    resolutions: &[DateTime<Utc>],
    session_started_at: Option<DateTime<Utc>>,
) -> Option<DateTime<Utc>> {
    refusals
        .iter()
        .copied()
        .chain(taken_over_at)
        .chain(resolutions.iter().copied())
        .filter(|at| session_started_at.is_none_or(|start| *at > start))
        .min()
}

/// The Rework cost of a unit (spec #214): the cost of its `earlier`
/// sessions, each a whole, plus that of the calls of its `current` session
/// that started after `since` ([`rework_since`]), each counted once. A call
/// with no date is never rework. A unit with no part has a known cost of 0.
pub fn rework_cost(
    earlier: &[CostSum],
    current: &[DatedCost],
    since: Option<DateTime<Utc>>,
) -> CostSum {
    let redone = current
        .iter()
        .filter(|call| call.at.zip(since).is_some_and(|(at, since)| at > since))
        .map(|call| call.cost);
    let parts: Vec<CostSum> = earlier.iter().copied().chain(redone).collect();
    if parts.is_empty() {
        CostSum::recorded(0.0)
    } else {
        parts.into_iter().sum()
    }
}

/// A session a unit ran before its current one, as the counters see it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EarlierSession {
    /// A Retry replaced it (else a Resume did).
    pub replaced_by_retry: bool,
    /// It carries a failure.
    pub failed: bool,
}

/// What went wrong with a unit, but for gate refusals ([`gate_refusals`]),
/// which come from the Status history.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counters {
    pub failures: u32,
    pub retries: u32,
    pub takeovers: u32,
}

/// The counters of a unit (spec #214): failures are its `earlier` sessions
/// that carry a failure plus one when it is `failed_now`, Retries the
/// sessions a Retry replaced, Takeovers one when it was `taken_over`.
pub fn counters(earlier: &[EarlierSession], failed_now: bool, taken_over: bool) -> Counters {
    Counters {
        failures: earlier.iter().filter(|session| session.failed).count() as u32
            + u32::from(failed_now),
        retries: earlier
            .iter()
            .filter(|session| session.replaced_by_retry)
            .count() as u32,
        takeovers: u32::from(taken_over),
    }
}

/// What one model did in a set of LLM calls (spec #214): the calls it made,
/// their tokens and their cost. `model` is `None` for calls that name none
/// (they are priced unknown).
#[derive(Debug, Clone, PartialEq)]
pub struct ModelStats {
    pub model: Option<String>,
    pub provider: Option<String>,
    pub llm_calls: u32,
    pub usage: Usage,
    pub cost: CostSum,
}

/// The cost figures of a set of LLM calls: an agent's, a session's, a
/// unit's. One value merges into another, so a Step cost is the merge of
/// the stats of every agent of every session of the unit, and a repeated
/// step's the merge of its items' (spec #214).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CallsStats {
    pub cost: CostSum,
    /// One entry per (model, provider), in order of first use. Calls of
    /// `<synthetic>` messages are no model's and have none.
    pub by_model: Vec<ModelStats>,
    pub cost_by_kind: KindCosts,
    /// Cache read tokens and prompt tokens (`input + cache read + cache
    /// write`) of the calls that count for the Cache hit rate: kept as
    /// the two sums, since a rate does not add up.
    cache_read: u64,
    prompt: u64,
    /// The Peak context size: the largest Context size among the calls that
    /// are not `<synthetic>`, `None` without a sized call. Never summed: a
    /// merge keeps the larger one (spec #214, 7c).
    pub peak_context: Option<u64>,
}

impl CallsStats {
    /// The stats of one agent's calls, priced by [`call_costs`]' rule:
    /// `calls` must be all of an agent's calls.
    pub fn of_agent(calls: &[LlmCallUsage], history: &PriceHistory) -> Self {
        let costs = call_costs(calls, history);
        let kinds = call_kind_costs(calls, history);
        let mut stats = CallsStats::default();
        for ((call, cost), kind) in calls.iter().zip(costs).zip(kinds) {
            stats.cost += cost;
            stats.cost_by_kind += kind;
            if call.model.as_deref() == Some(SYNTHETIC_MODEL) {
                continue;
            }
            stats.add_model(ModelStats {
                model: call.model.clone(),
                provider: call.provider.clone(),
                llm_calls: 1,
                usage: call.usage,
                cost,
            });
            stats.cache_read += call.usage.cache_read;
            stats.prompt += call.usage.prompt_tokens();
            let size = call.usage.prompt_tokens();
            if size != 0 {
                stats.peak_context = stats.peak_context.max(Some(size));
            }
        }
        stats
    }

    /// Adds `other`'s calls to these.
    pub fn merge(&mut self, other: &CallsStats) {
        self.cost += other.cost;
        self.cost_by_kind += other.cost_by_kind;
        self.cache_read += other.cache_read;
        self.prompt += other.prompt;
        self.peak_context = self.peak_context.max(other.peak_context);
        for entry in &other.by_model {
            self.add_model(entry.clone());
        }
    }

    fn add_model(&mut self, entry: ModelStats) {
        let existing = self
            .by_model
            .iter_mut()
            .find(|known| known.model == entry.model && known.provider == entry.provider);
        match existing {
            Some(known) => {
                known.llm_calls += entry.llm_calls;
                known.usage += entry.usage;
                known.cost += entry.cost;
            }
            None => self.by_model.push(entry),
        }
    }

    /// The Cache hit rate: `Σ cache read / Σ (input + cache read + cache
    /// write)` over the calls with a non-zero Context size that are not
    /// `<synthetic>`. `None` when the denominator is 0.
    pub fn cache_hit_rate(&self) -> Option<f64> {
        (self.prompt > 0).then_some(self.cache_read as f64 / self.prompt as f64)
    }
}

/// The number of compactions of an agent: its `CompactionSummary` Timeline
/// entries. Per agent only: a unit's are never summed, as the Archive does
/// not keep the Timelines its figures would need.
pub fn compactions(agent: &Agent) -> u32 {
    agent
        .timeline
        .iter()
        .filter(|entry| matches!(entry, TimelineEntry::CompactionSummary { .. }))
        .count() as u32
}

/// The dates of the dated compactions of an agent, in Timeline order: the
/// vertical marks of the context curve. A compaction with no timestamp
/// counts in [`compactions`] but has no place on the curve.
pub fn compaction_times(agent: &Agent) -> Vec<DateTime<Utc>> {
    agent
        .timeline
        .iter()
        .filter_map(|entry| match entry {
            TimelineEntry::CompactionSummary { timestamp, .. } => *timestamp,
            _ => None,
        })
        .collect()
}

/// A call is a Cache rewrite when it reads less than this share of the
/// previous Context size of its agent (spec #504, ADR 0053).
pub const CACHE_REWRITE_THRESHOLD: f64 = 0.6;

/// The Cache lifetime of OpenCode: its cache is written for 5 minutes.
pub const CACHE_LIFETIME_SHORT: TimeDelta = TimeDelta::minutes(5);

/// The Cache lifetime of Copilot CLI: 30 minutes.
pub const CACHE_LIFETIME_MEDIUM: TimeDelta = TimeDelta::minutes(30);

/// The Cache lifetime of Claude Code and oh-my-pi: 1 hour.
pub const CACHE_LIFETIME_LONG: TimeDelta = TimeDelta::hours(1);

/// How long a Source's prompt cache survives without being read. The
/// oh-my-pi value is not verified (no fixture).
pub fn cache_lifetime(source: SourceKind) -> TimeDelta {
    match source {
        SourceKind::OpenCode => CACHE_LIFETIME_SHORT,
        SourceKind::Copilot => CACHE_LIFETIME_MEDIUM,
        SourceKind::ClaudeCode | SourceKind::OhMyPi => CACHE_LIFETIME_LONG,
    }
}

/// Why a Cache rewrite happened, in the order the causes are tested.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RewriteCause {
    User,
    Tool,
    Expired,
    Unknown,
}

impl RewriteCause {
    /// Every cause, in the order of [`RewriteStats::by_cause`].
    pub const ALL: [RewriteCause; 4] = [
        RewriteCause::User,
        RewriteCause::Tool,
        RewriteCause::Expired,
        RewriteCause::Unknown,
    ];
}

/// A Tool call as the Cache rewrite rule sees it: its name and its dates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolSpan {
    pub name: String,
    pub started_at: Option<DateTime<Utc>>,
    pub ended_at: Option<DateTime<Utc>>,
}

/// The tools that ask the user a question, and the shell tools, by the
/// names the three Sources use.
const QUESTION_TOOLS: [&str; 3] = ["question", "AskUserQuestion", "ask"];
const SHELL_TOOLS: [&str; 3] = ["bash", "Bash", "shell"];

/// One Cache rewrite found in a session.
#[derive(Debug, Clone, PartialEq)]
pub struct CacheRewrite {
    /// Index of the agent in the list given to [`find_cache_rewrites`].
    pub agent: usize,
    pub tokens: u64,
    pub cost: CostSum,
    pub cause: RewriteCause,
    /// The longest tool of the gap, for the `tool` cause.
    pub tool: Option<String>,
    /// The model of the rewriting call.
    pub model: Option<String>,
}

/// What a set of Cache rewrites amounts to: tokens and Rewrite cost.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct RewriteTotals {
    pub count: u32,
    pub tokens: u64,
    pub cost: CostSum,
}

impl RewriteTotals {
    fn add(&mut self, tokens: u64, cost: CostSum) {
        self.count += 1;
        self.tokens += tokens;
        self.cost += cost;
    }

    fn merge(&mut self, other: &RewriteTotals) {
        self.count += other.count;
        self.tokens += other.tokens;
        self.cost += other.cost;
    }
}

/// The Cache rewrites of a unit: the total, by cause (always the four
/// [`RewriteCause::ALL`], in that order) and, for the `tool` cause, by tool
/// name in order of first appearance. A repeated step merges its items'.
#[derive(Debug, Clone, PartialEq)]
pub struct RewriteStats {
    pub total: RewriteTotals,
    pub by_cause: Vec<(RewriteCause, RewriteTotals)>,
    pub by_tool: Vec<(String, RewriteTotals)>,
}

impl Default for RewriteStats {
    fn default() -> Self {
        RewriteStats {
            total: RewriteTotals::default(),
            by_cause: RewriteCause::ALL
                .iter()
                .map(|cause| (*cause, RewriteTotals::default()))
                .collect(),
            by_tool: Vec::new(),
        }
    }
}

impl RewriteStats {
    pub fn of(rewrites: &[CacheRewrite]) -> Self {
        let mut stats = RewriteStats::default();
        for rewrite in rewrites {
            stats.total.add(rewrite.tokens, rewrite.cost);
            if let Some((_, totals)) = stats
                .by_cause
                .iter_mut()
                .find(|(cause, _)| *cause == rewrite.cause)
            {
                totals.add(rewrite.tokens, rewrite.cost);
            }
            if rewrite.cause == RewriteCause::Tool
                && let Some(name) = &rewrite.tool
            {
                stats.tool_totals(name).add(rewrite.tokens, rewrite.cost);
            }
        }
        stats
    }

    fn tool_totals(&mut self, name: &str) -> &mut RewriteTotals {
        let position = match self.by_tool.iter().position(|(known, _)| known == name) {
            Some(position) => position,
            None => {
                self.by_tool
                    .push((name.to_string(), RewriteTotals::default()));
                self.by_tool.len() - 1
            }
        };
        &mut self.by_tool[position].1
    }

    /// Adds `other`'s rewrites to these.
    pub fn merge(&mut self, other: &RewriteStats) {
        self.total.merge(&other.total);
        for (cause, totals) in &other.by_cause {
            if let Some((_, mine)) = self.by_cause.iter_mut().find(|(known, _)| known == cause) {
                mine.merge(totals);
            }
        }
        for (name, totals) in &other.by_tool {
            self.tool_totals(name).merge(totals);
        }
    }
}

/// What [`find_cache_rewrites`] needs, besides the calls, the tools and the
/// Status history, to tell why a cache was rewritten.
pub struct RewriteContext {
    pub lifetime: TimeDelta,
    /// The unit is an Interactive step or was taken over.
    pub interactive: bool,
}

/// The Cache rewrites among the LLM calls of each agent of a session (spec
/// #504, ADR 0053). Calls of size zero and `<synthetic>` ones are skipped.
/// A call is a rewrite when, against the previous kept call of its agent,
/// the model is the same, the Context size did not shrink and it reads less
/// than [`CACHE_REWRITE_THRESHOLD`] of that previous Context size. `tools`
/// are those of the session, every agent's, and `states` the Status history
/// of the unit.
pub fn find_cache_rewrites(
    agents: &[Vec<LlmCallUsage>],
    tools: &[ToolSpan],
    states: &[StateInterval],
    history: &PriceHistory,
    context: &RewriteContext,
) -> Vec<CacheRewrite> {
    let mut rewrites = Vec::new();
    for (agent, calls) in agents.iter().enumerate() {
        let mut kept = calls
            .iter()
            .filter(|call| call.model.as_deref() != Some(SYNTHETIC_MODEL))
            .filter(|call| call.usage.prompt_tokens() != 0);
        let Some(mut previous) = kept.next() else {
            continue;
        };
        for call in kept {
            let before = previous.usage.prompt_tokens();
            let size = call.usage.prompt_tokens();
            let is_rewrite = call.model == previous.model
                && size >= before
                && (call.usage.cache_read as f64) < CACHE_REWRITE_THRESHOLD * before as f64;
            if is_rewrite {
                let tokens = before - call.usage.cache_read;
                let (cause, tool) = rewrite_cause(previous, call, tools, states, context);
                rewrites.push(CacheRewrite {
                    agent,
                    tokens,
                    cost: rewrite_cost(call, tokens, history),
                    cause,
                    tool,
                    model: call.model.clone(),
                });
            }
            previous = call;
        }
    }
    rewrites
}

/// The Cache rewrites of a session, summed: [`find_cache_rewrites`] as
/// [`RewriteStats`].
pub fn cache_rewrites(
    agents: &[Vec<LlmCallUsage>],
    tools: &[ToolSpan],
    states: &[StateInterval],
    history: &PriceHistory,
    context: &RewriteContext,
) -> RewriteStats {
    RewriteStats::of(&find_cache_rewrites(
        agents, tools, states, history, context,
    ))
}

/// The Rewrite cause of `call`, from the gap since `previous` started, and
/// the longest tool of that gap when the cause is `tool`.
fn rewrite_cause(
    previous: &LlmCallUsage,
    call: &LlmCallUsage,
    tools: &[ToolSpan],
    states: &[StateInterval],
    context: &RewriteContext,
) -> (RewriteCause, Option<String>) {
    let (Some(from), Some(to)) = (
        previous.started_at.or(previous.ended_at),
        call.started_at.or(call.ended_at),
    ) else {
        return (RewriteCause::Unknown, None);
    };
    let overlaps = |start: DateTime<Utc>, end: DateTime<Utc>| start < to && end > from;

    let user_wait = states.iter().any(|interval| {
        matches!(
            interval.state,
            UnitState::User | UnitState::Gate | UnitState::Stopped
        ) && overlaps(
            interval.started_at,
            interval.ended_at.unwrap_or(DateTime::<Utc>::MAX_UTC),
        )
    });
    let longest = tools
        .iter()
        .filter_map(|tool| Some((tool, tool.started_at?, tool.ended_at?)))
        .filter(|(_, start, end)| overlaps(*start, *end))
        .max_by_key(|(_, start, end)| *end - *start);
    let name = longest.map(|(tool, _, _)| tool.name.as_str());

    let asked_user = name.is_some_and(|name| QUESTION_TOOLS.contains(&name));
    let approved_by_user =
        context.interactive && name.is_some_and(|name| !SHELL_TOOLS.contains(&name));
    if user_wait || asked_user || approved_by_user {
        return (RewriteCause::User, None);
    }

    let gap = to - from;
    if gap <= context.lifetime {
        return (RewriteCause::Unknown, None);
    }
    match longest {
        Some((tool, start, end)) if end - start > context.lifetime => {
            (RewriteCause::Tool, Some(tool.name.clone()))
        }
        _ => (RewriteCause::Expired, None),
    }
}

/// The kind of an agent in the Usage tab's "By Agent kind" table: the root
/// of a session, the type its Source gives a Subagent, or none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentKind {
    Main,
    Type(String),
    Untyped,
}

impl AgentKind {
    /// The kind of an agent from its parent and its `agent_type`: a
    /// nested Subagent keeps its own type.
    pub fn of(parent_id: Option<&str>, agent_type: Option<&str>) -> Self {
        match (parent_id, agent_type) {
            (None, _) => AgentKind::Main,
            (Some(_), Some(kind)) if !kind.is_empty() => AgentKind::Type(kind.to_string()),
            _ => AgentKind::Untyped,
        }
    }

    /// The name the table shows.
    pub fn label(&self) -> &str {
        match self {
            AgentKind::Main => "Main agent",
            AgentKind::Type(kind) => kind,
            AgentKind::Untyped => "untyped",
        }
    }

    /// Main agent first, then the types alphabetically, then untyped.
    fn order(&self) -> (u8, &str) {
        match self {
            AgentKind::Main => (0, ""),
            AgentKind::Type(kind) => (1, kind),
            AgentKind::Untyped => (2, ""),
        }
    }
}

/// One row of the "By Agent kind" table: an Agent kind on one model. A merge
/// adds the rows of the same (kind, model); the average Context size and the
/// share of the Step cost are derived, since neither adds up.
#[derive(Debug, Clone, PartialEq)]
pub struct AgentKindStats {
    pub kind: AgentKind,
    pub model: Option<String>,
    /// Agents with a call on this model; an agent with calls on two models
    /// counts in each row.
    pub agents: u32,
    pub llm_calls: u32,
    pub cost: CostSum,
    pub rewrites: u32,
    context_sum: u64,
    context_calls: u32,
}

impl AgentKindStats {
    fn new(kind: AgentKind, model: Option<String>) -> Self {
        AgentKindStats {
            kind,
            model,
            agents: 0,
            llm_calls: 0,
            cost: CostSum::default(),
            rewrites: 0,
            context_sum: 0,
            context_calls: 0,
        }
    }

    /// The row of a unit with no archived session yet, so that its table
    /// always has the Main agent: no agent, no call, a cost of 0.
    pub fn main_agent_without_session() -> Self {
        let mut row = AgentKindStats::new(AgentKind::Main, None);
        row.cost = CostSum::recorded(0.0);
        row
    }

    /// The average Context size of the sized calls, `None` without one.
    pub fn avg_context(&self) -> Option<u64> {
        (self.context_calls > 0)
            .then(|| (self.context_sum as f64 / self.context_calls as f64).round() as u64)
    }

    /// The share of the Step cost `total`; `None` when either is unknown or
    /// the total is zero.
    pub fn share_of(&self, total: &CostSum) -> Option<f64> {
        let total = total.usd().filter(|usd| *usd > 0.0)?;
        Some(self.cost.usd()? / total)
    }
}

fn sort_agent_kinds(rows: &mut [AgentKindStats]) {
    rows.sort_by(|a, b| {
        a.kind
            .order()
            .cmp(&b.kind.order())
            .then(a.model.is_none().cmp(&b.model.is_none()))
            .then(a.model.cmp(&b.model))
    });
}

fn kind_row<'a>(
    rows: &'a mut Vec<AgentKindStats>,
    kind: &AgentKind,
    model: &Option<String>,
) -> &'a mut AgentKindStats {
    let position = match rows
        .iter()
        .position(|row| row.kind == *kind && row.model == *model)
    {
        Some(position) => position,
        None => {
            rows.push(AgentKindStats::new(kind.clone(), model.clone()));
            rows.len() - 1
        }
    };
    &mut rows[position]
}

/// Adds the rows `other` to `rows`: those of the same Agent kind and model
/// are summed. A repeated step merges its items' this way.
pub fn merge_agent_kinds(rows: &mut Vec<AgentKindStats>, other: &[AgentKindStats]) {
    for row in other {
        let mine = kind_row(rows, &row.kind, &row.model);
        mine.agents += row.agents;
        mine.llm_calls += row.llm_calls;
        mine.cost += row.cost;
        mine.rewrites += row.rewrites;
        mine.context_sum += row.context_sum;
        mine.context_calls += row.context_calls;
    }
    sort_agent_kinds(rows);
}

/// The "By Agent kind" rows of a session (spec #504): one row per (kind,
/// model), from each agent's LLM calls (`calls[i]` is the agent `kinds[i]`)
/// priced by [`call_costs`]' rule, and the Cache `rewrites` found among them
/// ([`find_cache_rewrites`], whose `agent` indexes the same lists).
/// `<synthetic>` calls are no model's and are left out. An agent with no
/// call of a model still shows its kind, with no model.
pub fn agent_kind_stats(
    kinds: &[AgentKind],
    calls: &[Vec<LlmCallUsage>],
    rewrites: &[CacheRewrite],
    history: &PriceHistory,
) -> Vec<AgentKindStats> {
    let mut rows: Vec<AgentKindStats> = Vec::new();
    for (index, (kind, agent_calls)) in kinds.iter().zip(calls).enumerate() {
        let costs = call_costs(agent_calls, history);
        let mut models: Vec<Option<String>> = Vec::new();
        for (call, cost) in agent_calls.iter().zip(costs) {
            if call.model.as_deref() == Some(SYNTHETIC_MODEL) {
                continue;
            }
            if !models.contains(&call.model) {
                models.push(call.model.clone());
                kind_row(&mut rows, kind, &call.model).agents += 1;
            }
            let row = kind_row(&mut rows, kind, &call.model);
            row.llm_calls += 1;
            row.cost += cost;
            let size = call.usage.prompt_tokens();
            if size != 0 {
                row.context_sum += size;
                row.context_calls += 1;
            }
        }
        if models.is_empty() {
            kind_row(&mut rows, kind, &None).agents += 1;
        }
        for rewrite in rewrites.iter().filter(|rewrite| rewrite.agent == index) {
            kind_row(&mut rows, kind, &rewrite.model).rewrites += 1;
        }
    }
    sort_agent_kinds(&mut rows);
    rows
}

/// One point of the context curve: the Context size of an LLM call, at its
/// start (its end when it has no start), with the Context window of its
/// model at that date.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextPoint {
    pub at: DateTime<Utc>,
    pub tokens: u64,
    /// `None` when the Price history has no window for the call's model.
    pub window: Option<u64>,
}

/// The context curve of an agent's `calls`, in file order: one point per
/// call whose Context size is not zero and that a model really made. A call
/// with no date has no place on a time axis and is left out.
pub fn context_points(calls: &[LlmCallUsage], history: &PriceHistory) -> Vec<ContextPoint> {
    calls
        .iter()
        .filter(|call| call.model.as_deref() != Some(SYNTHETIC_MODEL))
        .filter_map(|call| {
            let tokens = call.usage.prompt_tokens();
            let at = call.started_at.or(call.ended_at)?;
            let window = call.model.as_deref().and_then(|model| {
                history.context_window_at(model, call.provider.as_deref(), Some(at))
            });
            (tokens != 0).then_some(ContextPoint { at, tokens, window })
        })
        .collect()
}

/// The width of a bucket of the project's cost points, in seconds: every
/// real time-zone offset is a multiple of 15 minutes, so the browser can
/// group the buckets by local day, week or month exactly (spec #214, 7c).
pub const BUCKET_SECONDS: i64 = 15 * 60;

/// The calls of one archived session, as the project's cost points sum them:
/// one list per agent (the cost rule is an agent's, ADR 0002), and whether
/// a Workflow step or item ran the session.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionCalls {
    pub in_workflow: bool,
    pub agents: Vec<Vec<LlmCallUsage>>,
}

/// What the calls of one model cost in one 15-minute bucket, inside or
/// outside a Workflow.
#[derive(Debug, Clone, PartialEq)]
pub struct CostPoint {
    /// The start of the bucket, UTC.
    pub at: DateTime<Utc>,
    pub in_workflow: bool,
    /// `None` for calls that name no model (they are priced unknown).
    pub model: Option<String>,
    pub provider: Option<String>,
    pub cost: CostSum,
    pub cost_by_kind: KindCosts,
}

/// The project's cost over time (spec #214, 7c): every call of the sessions
/// priced by the core rule, summed per 15-minute UTC bucket, per
/// in-a-Workflow or not, model and provider. A call belongs to the bucket
/// of its start, else of its end; one with neither date has no place on a
/// time axis and is left out, as are `<synthetic>` calls (no model's, they
/// cost nothing). Empty buckets are omitted; the points are sorted by
/// bucket, then outside before inside a Workflow, then model, then provider.
pub fn cost_points(sessions: &[SessionCalls], history: &PriceHistory) -> Vec<CostPoint> {
    type Key = (i64, bool, Option<String>, Option<String>);
    let mut sums: BTreeMap<Key, (CostSum, KindCosts)> = BTreeMap::new();
    for session in sessions {
        for calls in &session.agents {
            let costs = call_costs(calls, history);
            let kinds = call_kind_costs(calls, history);
            for ((call, cost), kind) in calls.iter().zip(costs).zip(kinds) {
                if call.model.as_deref() == Some(SYNTHETIC_MODEL) {
                    continue;
                }
                let Some(at) = call.started_at.or(call.ended_at) else {
                    continue;
                };
                let bucket = at.timestamp().div_euclid(BUCKET_SECONDS) * BUCKET_SECONDS;
                let key = (
                    bucket,
                    session.in_workflow,
                    call.model.clone(),
                    call.provider.clone(),
                );
                let sum = sums.entry(key).or_default();
                sum.0 += cost;
                sum.1 += kind;
            }
        }
    }
    sums.into_iter()
        .filter_map(
            |((bucket, in_workflow, model, provider), (cost, cost_by_kind))| {
                Some(CostPoint {
                    at: DateTime::from_timestamp(bucket, 0)?,
                    in_workflow,
                    model,
                    provider,
                    cost,
                    cost_by_kind,
                })
            },
        )
        .collect()
}

/// Whether each Workflow of a template's series (in launch order) froze a
/// template that differs from the previous Workflow's: the exact text is
/// compared, so a comment or a blank line counts. The first has no
/// previous one and is never changed (spec #214, 7c).
pub fn template_changes(texts: &[&str]) -> Vec<bool> {
    (0..texts.len())
        .map(|index| index > 0 && texts[index] != texts[index - 1])
        .collect()
}

/// What the project's time points need of one Workflow: its window (its
/// start to its end, or to now while it has not ended), the activity
/// intervals of every session its units ran and the Status history of all
/// its units.
#[derive(Debug, Clone, PartialEq)]
pub struct WorkflowTime {
    pub window: Interval,
    pub active: Vec<Interval>,
    pub states: Vec<StateInterval>,
}

/// The Active and Waiting time of the project's Workflows in one 15-minute
/// bucket.
#[derive(Debug, Clone, PartialEq)]
pub struct TimePoint {
    /// The start of the bucket, UTC.
    pub at: DateTime<Utc>,
    pub active: TimeDelta,
    pub waiting: WaitingTime,
}

/// The project's time over time (spec #214, 7c): the Active time and the
/// Waiting time by cause of `workflows`, each Workflow's window clipped to
/// the 15-minute UTC buckets it meets and its time computed inside each
/// piece by the rules of [`waiting_time`] (so a bucket's figures add up to
/// the bucket's share of the Workflows' Elapsed time, and the buckets' to
/// each Workflow's own). Buckets with no time at all are omitted; the
/// points are sorted by bucket.
pub fn time_points(workflows: &[WorkflowTime]) -> Vec<TimePoint> {
    let mut sums: BTreeMap<i64, (TimeDelta, WaitingTime)> = BTreeMap::new();
    for workflow in workflows {
        let (from, to) = workflow.window;
        let active = union_intervals(&workflow.active, Some(workflow.window));
        let mut bucket = from.timestamp().div_euclid(BUCKET_SECONDS) * BUCKET_SECONDS;
        while let Some(start) = DateTime::from_timestamp(bucket, 0).filter(|start| *start < to) {
            let end = start + TimeDelta::seconds(BUCKET_SECONDS);
            let piece = (start.max(from), end.min(to));
            let sum = sums.entry(bucket).or_default();
            sum.0 += union_length(&active, Some(piece));
            sum.1 += waiting_time(piece, &active, &workflow.states);
            bucket += BUCKET_SECONDS;
        }
    }
    sums.into_iter()
        .filter(|(_, (active, waiting))| !active.is_zero() || *waiting != WaitingTime::default())
        .filter_map(|(bucket, (active, waiting))| {
            Some(TimePoint {
                at: DateTime::from_timestamp(bucket, 0)?,
                active,
                waiting,
            })
        })
        .collect()
}

/// One archived session as the Home's Activity reads it (ADR 0034): its
/// Source, whether a Workflow step or item ran it, whether it is a Launched
/// session, and the calls of each agent (the cost rule is an agent's, ADR
/// 0002).
#[derive(Debug, Clone, PartialEq)]
pub struct PeriodSession {
    pub source: String,
    pub project: Option<PeriodProject>,
    pub in_workflow: bool,
    pub launched: bool,
    pub agents: Vec<Vec<LlmCallUsage>>,
}

/// The project a session is attached to, as the Home's top reads it: `None`
/// on a [`PeriodSession`] is "No project".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeriodProject {
    pub id: i64,
    pub root: String,
    pub hidden: bool,
}

/// How many projects the Home's top lists.
pub const TOP_PROJECTS: usize = 5;

/// One row of the Home's "Top projects by cost" (ADR 0034): a project, or
/// "No project" (`project` is `None`), over the LLM calls dated in the
/// Period. `share` is its part of the Period's whole cost, hidden projects
/// included (ADR 0035), as a fraction; `None` when that whole has no known
/// amount or is zero. `last_activity` is its last LLM call in the Period.
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectActivity {
    pub project: Option<PeriodProject>,
    pub cost: CostSum,
    pub share: Option<f64>,
    pub sessions: u32,
    pub last_activity: Option<DateTime<Utc>>,
}

/// How many sessions made an LLM call in the Period, in total, by Source
/// (sorted by name) and by kind. Each session has one kind: in a Workflow
/// first (a step session is never launched), else launched, else observed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionCounts {
    pub total: u32,
    pub by_source: Vec<(String, u32)>,
    pub in_workflow: u32,
    pub launched: u32,
    pub observed: u32,
}

/// The Activity of a Period (ADR 0034): the cost of the LLM calls dated in
/// it and the sessions that made one.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PeriodActivity {
    pub cost: CostSum,
    pub cost_in_workflow: CostSum,
    pub cost_outside: CostSum,
    pub sessions: SessionCounts,
    pub top_projects: Vec<ProjectActivity>,
}

/// The Activity of the Period `[from, to)` over `sessions` (every archived
/// session, hidden projects and "No project" included): an LLM call counts
/// when it starts in the Period (else, with no start, when it ends in it);
/// `<synthetic>` calls and calls with no date are left out. Cost follows the
/// common rule (a recorded cost, else an estimate at the price in force on
/// the call's date, an unknown model adding to `unknown_calls`), so a sum is
/// estimated as soon as a part is.
pub fn period_activity(
    sessions: &[PeriodSession],
    history: &PriceHistory,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
) -> PeriodActivity {
    let mut activity = PeriodActivity::default();
    let mut by_source: BTreeMap<String, u32> = BTreeMap::new();
    let mut by_project: BTreeMap<Option<i64>, ProjectActivity> = BTreeMap::new();
    for session in sessions {
        let mut cost = CostSum::default();
        let mut made_a_call = false;
        let mut last_call: Option<DateTime<Utc>> = None;
        for calls in &session.agents {
            for (call, call_cost) in calls.iter().zip(call_costs(calls, history)) {
                if call.model.as_deref() == Some(SYNTHETIC_MODEL) {
                    continue;
                }
                let dated = call.started_at.or(call.ended_at);
                if let Some(at) = dated.filter(|at| from <= *at && *at < to) {
                    cost += call_cost;
                    made_a_call = true;
                    last_call = last_call.max(Some(at));
                }
            }
        }
        if !made_a_call {
            continue;
        }
        activity.cost += cost;
        if session.in_workflow {
            activity.cost_in_workflow += cost;
            activity.sessions.in_workflow += 1;
        } else {
            activity.cost_outside += cost;
            if session.launched {
                activity.sessions.launched += 1;
            } else {
                activity.sessions.observed += 1;
            }
        }
        activity.sessions.total += 1;
        *by_source.entry(session.source.clone()).or_default() += 1;
        let row = by_project
            .entry(session.project.as_ref().map(|project| project.id))
            .or_insert_with(|| ProjectActivity {
                project: session.project.clone(),
                cost: CostSum::default(),
                share: None,
                sessions: 0,
                last_activity: None,
            });
        row.cost += cost;
        row.sessions += 1;
        row.last_activity = row.last_activity.max(last_call);
    }
    activity.sessions.by_source = by_source.into_iter().collect();
    activity.top_projects = top_projects(by_project.into_values().collect(), activity.cost);
    activity
}

/// The Home's top: the [`TOP_PROJECTS`] visible projects that cost the most,
/// "No project" a row like another. Ties go by root, "No project" last. A
/// row's share is relative to `total`, the whole cost of the Period, hidden
/// projects included (ADR 0035), so the shares of the top may not sum to 1.
fn top_projects(rows: Vec<ProjectActivity>, total: CostSum) -> Vec<ProjectActivity> {
    let mut rows: Vec<ProjectActivity> = rows
        .into_iter()
        .filter(|row| row.project.as_ref().is_none_or(|project| !project.hidden))
        .collect();
    let amount = |row: &ProjectActivity| row.cost.usd().unwrap_or(0.0);
    rows.sort_by(|a, b| {
        amount(b)
            .total_cmp(&amount(a))
            .then_with(|| match (&a.project, &b.project) {
                (Some(a), Some(b)) => a.root.cmp(&b.root),
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (None, None) => Ordering::Equal,
            })
    });
    rows.truncate(TOP_PROJECTS);
    if let Some(whole) = total.usd().filter(|whole| *whole > 0.0) {
        for row in &mut rows {
            row.share = row.cost.usd().map(|usd| usd / whole);
        }
    }
    rows
}

/// One Workflow as the Home's Activity reads it (ADR 0034): when it was
/// launched, its current derived status and its whole figures (not clipped to
/// any Period). `rework_cost` is `None` when it is not recorded (a Workflow
/// launched before schema v12 with a gated step).
#[derive(Debug, Clone, PartialEq)]
pub struct LaunchedWorkflow {
    pub launched_at: DateTime<Utc>,
    pub status: WorkflowStatus,
    pub active: TimeDelta,
    pub waiting: WaitingTime,
    pub cost: CostSum,
    pub rework_cost: Option<CostSum>,
}

/// How many Workflows were launched in the Period, and how many of them are
/// now `done`, `failed`, `cancelled` or in progress (`running`, `waiting` or
/// `stopped`). Each Workflow is in exactly one of the last four.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkflowCounts {
    pub launched: u32,
    pub done: u32,
    pub failed: u32,
    pub cancelled: u32,
    pub in_progress: u32,
}

/// The figures of the Workflows launched in a Period (ADR 0034), counted
/// whole with their current status.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PeriodWorkflows {
    pub counts: WorkflowCounts,
    pub active: TimeDelta,
    pub waiting: WaitingTime,
    /// Their Step cost, the base of the Rework cost's share.
    pub cost: CostSum,
    /// Their Rework cost; `None` as soon as one of them is not recorded.
    pub rework_cost: Option<CostSum>,
}

impl PeriodWorkflows {
    /// The Rework cost as a share of the Step cost, both of the launched
    /// Workflows; `None` when either is not known or the Step cost is 0.
    pub fn rework_share(&self) -> Option<f64> {
        let rework = self.rework_cost?.usd()?;
        let cost = self.cost.usd().filter(|cost| *cost > 0.0)?;
        Some(rework / cost)
    }
}

/// The Workflows launched in the Period `[from, to)` (a launch on `from`
/// counts, one on `to` does not), summed whole: a Workflow launched before the
/// Period that costs inside it is not here (ADR 0034). `workflows` are all the
/// Workflows, hidden projects' included.
pub fn period_workflows(
    workflows: &[LaunchedWorkflow],
    from: DateTime<Utc>,
    to: DateTime<Utc>,
) -> PeriodWorkflows {
    let mut totals = PeriodWorkflows {
        cost: CostSum::recorded(0.0),
        rework_cost: Some(CostSum::recorded(0.0)),
        ..PeriodWorkflows::default()
    };
    for workflow in workflows
        .iter()
        .filter(|workflow| from <= workflow.launched_at && workflow.launched_at < to)
    {
        totals.counts.launched += 1;
        match workflow.status {
            WorkflowStatus::Done => totals.counts.done += 1,
            WorkflowStatus::Failed => totals.counts.failed += 1,
            WorkflowStatus::Cancelled => totals.counts.cancelled += 1,
            WorkflowStatus::Running | WorkflowStatus::Waiting | WorkflowStatus::Stopped => {
                totals.counts.in_progress += 1;
            }
        }
        totals.active += workflow.active;
        totals.waiting += workflow.waiting;
        totals.cost += workflow.cost;
        totals.rework_cost = match (totals.rework_cost, workflow.rework_cost) {
            (Some(mut sum), Some(rework)) => {
                sum += rework;
                Some(sum)
            }
            _ => None,
        };
    }
    totals
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{LlmCallUsage, ToolCall, Usage};

    fn t(seconds: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(seconds, 0).unwrap()
    }

    fn secs(delta: TimeDelta) -> i64 {
        delta.num_seconds()
    }

    fn call(start: Option<i64>, end: Option<i64>) -> LlmCallUsage {
        LlmCallUsage {
            started_at: start.map(t),
            ended_at: end.map(t),
            model: None,
            provider: None,
            usage: Usage::default(),
            recorded_cost: None,
        }
    }

    fn tool(start: Option<i64>, end: Option<i64>) -> ToolCall {
        ToolCall {
            id: "t".to_string(),
            name: "Bash".to_string(),
            is_error: false,
            started_at: start.map(t),
            ended_at: end.map(t),
        }
    }

    /// An agent whose last timestamp is `last`.
    fn agent(last: Option<i64>, calls: Vec<LlmCallUsage>, tools: Vec<ToolCall>) -> Agent {
        Agent {
            id: "a".to_string(),
            parent_id: None,
            spawned_by_tool_call: None,
            agent_type: None,
            description: None,
            model: None,
            provider: None,
            started_at: None,
            ended_at: last.map(t),
            llm_calls: 0,
            usage: Usage::default(),
            recorded_cost: None,
            context: None,
            turn: None,
            turn_fact_count: 0,
            calls,
            tool_calls: tools,
            timeline: Vec::new(),
        }
    }

    #[test]
    fn overlapping_intervals_count_once() {
        let intervals = [(t(0), t(10)), (t(5), t(15))];
        assert_eq!(secs(union_length(&intervals, None)), 15);
    }

    #[test]
    fn a_nested_interval_adds_nothing() {
        let intervals = [(t(0), t(20)), (t(5), t(10))];
        assert_eq!(secs(union_length(&intervals, None)), 20);
    }

    #[test]
    fn a_gap_between_intervals_is_not_counted() {
        let intervals = [(t(10), t(15)), (t(0), t(5))];
        assert_eq!(secs(union_length(&intervals, None)), 10);
    }

    #[test]
    fn intervals_are_clipped_to_the_window() {
        let intervals = [(t(0), t(5)), (t(10), t(15))];
        // 3..5 and 10..12.
        assert_eq!(secs(union_length(&intervals, Some((t(3), t(12))))), 4);
        // Entirely outside.
        assert_eq!(secs(union_length(&intervals, Some((t(20), t(30))))), 0);
    }

    #[test]
    fn an_agents_calls_and_tools_make_its_active_time() {
        // A call 0..10, a tool 10..12 right after it, a call 20..25.
        let agent = agent(
            Some(25),
            vec![call(Some(0), Some(10)), call(Some(20), Some(25))],
            vec![tool(Some(10), Some(12))],
        );
        assert_eq!(secs(agent_active_time(&agent)), 17);
    }

    #[test]
    fn a_tool_without_a_result_counts_up_to_the_agents_last_timestamp() {
        let agent = agent(Some(100), vec![], vec![tool(Some(40), None)]);
        assert_eq!(secs(agent_active_time(&agent)), 60);
    }

    #[test]
    fn a_tool_with_a_result_is_not_stretched_to_the_last_timestamp() {
        let agent = agent(Some(100), vec![], vec![tool(Some(40), Some(70))]);
        assert_eq!(secs(agent_active_time(&agent)), 30);
    }

    #[test]
    fn a_tool_starting_after_the_agents_last_timestamp_adds_nothing() {
        let agent = agent(Some(30), vec![], vec![tool(Some(40), None)]);
        assert_eq!(secs(agent_active_time(&agent)), 0);
    }

    #[test]
    fn a_call_or_tool_without_both_dates_adds_nothing() {
        let agent = agent(
            None,
            vec![call(Some(0), None), call(None, Some(10))],
            vec![tool(None, Some(10)), tool(Some(5), None)],
        );
        assert_eq!(secs(agent_active_time(&agent)), 0);
    }

    #[test]
    fn a_subagent_working_while_its_parent_waits_counts_once() {
        // The parent waits on its Task tool 10..60 while the subagent
        // calls the model 20..50.
        let parent = agent(Some(60), vec![], vec![tool(Some(10), Some(60))]);
        let sub = agent(Some(50), vec![call(Some(20), Some(50))], vec![]);
        let session = Session {
            id: "s".to_string(),
            source: crate::model::SourceKind::OhMyPi,
            cwd: None,
            agents: vec![parent, sub],
            issues: Vec::new(),
        };
        assert_eq!(secs(session_active_time(&session)), 50);
    }

    #[test]
    fn agents_of_several_sessions_share_one_window() {
        let one = agent(Some(10), vec![call(Some(0), Some(10))], vec![]);
        let two = agent(Some(30), vec![call(Some(20), Some(30))], vec![]);
        let active = agents_active_time(&[&one, &two], Some((t(5), t(25))));
        // 5..10 and 20..25.
        assert_eq!(secs(active), 10);
    }

    // --- Breakdowns, Cache hit rate and Step cost (7a)

    use crate::model::{RecordedCost, SYNTHETIC_MODEL, TokenKindCosts};
    use crate::pricing::{CostKind, ModelPrice, PriceHistory};

    /// `model-a` and `model-b` with distinct, round per-kind prices.
    fn history() -> PriceHistory {
        let price = |scale: f64| ModelPrice {
            input: scale,
            output: scale * 10.0,
            cache_read: scale / 2.0,
            cache_write: scale * 2.0,
            max_input_tokens: None,
        };
        PriceHistory::from_versions([
            ("model-a".to_string(), DateTime::<Utc>::MIN_UTC, price(1.0)),
            ("model-b".to_string(), DateTime::<Utc>::MIN_UTC, price(2.0)),
        ])
    }

    fn usage(input: u64, output: u64, cache_read: u64, cache_write: u64) -> Usage {
        Usage {
            input,
            output,
            cache_read,
            cache_write,
        }
    }

    fn model_call(model: &str, usage: Usage) -> LlmCallUsage {
        LlmCallUsage {
            started_at: Some(t(0)),
            ended_at: Some(t(1)),
            model: Some(model.to_string()),
            provider: None,
            usage,
            recorded_cost: None,
        }
    }

    fn billed(mut call: LlmCallUsage, total: f64, by_kind: Option<TokenKindCosts>) -> LlmCallUsage {
        call.recorded_cost = Some(RecordedCost { total, by_kind });
        call
    }

    fn usd(sum: crate::pricing::CostSum) -> f64 {
        sum.usd().expect("a known cost")
    }

    #[test]
    fn calls_break_down_by_model_in_order_of_first_use() {
        let calls = [
            model_call("model-b", usage(1, 0, 0, 0)),
            model_call("model-a", usage(2, 1, 0, 0)),
            model_call("model-b", usage(3, 0, 0, 0)),
        ];

        let stats = CallsStats::of_agent(&calls, &history());

        assert_eq!(stats.by_model.len(), 2);
        let b = &stats.by_model[0];
        assert_eq!(b.model.as_deref(), Some("model-b"));
        assert_eq!(b.llm_calls, 2);
        assert_eq!(b.usage, usage(4, 0, 0, 0));
        assert_eq!(usd(b.cost), 8.0);
        let a = &stats.by_model[1];
        assert_eq!(a.model.as_deref(), Some("model-a"));
        assert_eq!(a.llm_calls, 1);
        assert_eq!(usd(a.cost), 12.0);
        assert_eq!(usd(stats.cost), 20.0);
    }

    #[test]
    fn synthetic_calls_are_no_models_but_a_call_without_a_model_is_one_entry() {
        let mut nameless = model_call("x", usage(1, 0, 0, 0));
        nameless.model = None;
        let calls = [
            model_call(SYNTHETIC_MODEL, Usage::default()),
            model_call("model-a", usage(1, 0, 0, 0)),
            nameless,
        ];

        let stats = CallsStats::of_agent(&calls, &history());

        let models: Vec<Option<&str>> = stats
            .by_model
            .iter()
            .map(|entry| entry.model.as_deref())
            .collect();
        assert_eq!(models, vec![Some("model-a"), None]);
        assert_eq!(stats.by_model[1].cost.unknown_calls, 1);
        assert_eq!(stats.cost.unknown_calls, 1);
    }

    #[test]
    fn cost_by_kind_is_the_price_of_each_kind_times_its_tokens_and_adds_up_to_the_cost() {
        let calls = [model_call("model-a", usage(3, 2, 4, 5))];

        let stats = CallsStats::of_agent(&calls, &history());

        assert_eq!(stats.cost_by_kind.input, 3.0);
        assert_eq!(stats.cost_by_kind.output, 20.0);
        assert_eq!(stats.cost_by_kind.cache_read, 2.0);
        assert_eq!(stats.cost_by_kind.cache_write, 10.0);
        assert_eq!(stats.cost_by_kind.unsplit, 0.0);
        assert_eq!(usd(stats.cost), 35.0);
    }

    #[test]
    fn a_recorded_cost_without_a_split_is_unsplit_and_one_with_it_keeps_its_split() {
        let split = TokenKindCosts {
            input: 1.0,
            output: 2.0,
            cache_read: 0.25,
            cache_write: 0.75,
        };
        let calls = [
            billed(model_call("m", usage(1, 1, 1, 1)), 4.0, Some(split)),
            billed(model_call("m", usage(1, 1, 1, 1)), 6.0, None),
        ];

        let stats = CallsStats::of_agent(&calls, &PriceHistory::default());

        assert_eq!(stats.cost.kind(), CostKind::Recorded);
        assert_eq!(usd(stats.cost), 10.0);
        assert_eq!(stats.cost_by_kind.input, 1.0);
        assert_eq!(stats.cost_by_kind.output, 2.0);
        assert_eq!(stats.cost_by_kind.cache_read, 0.25);
        assert_eq!(stats.cost_by_kind.cache_write, 0.75);
        assert_eq!(stats.cost_by_kind.unsplit, 6.0);
    }

    #[test]
    fn the_cache_hit_rate_is_cache_read_over_the_prompt_tokens() {
        // Prompt: 10 + 60 + 30 = 100, of which 60 read from the cache.
        let calls = [model_call("model-a", usage(10, 99, 60, 30))];

        let stats = CallsStats::of_agent(&calls, &history());

        assert_eq!(stats.cache_hit_rate(), Some(0.6));
    }

    #[test]
    fn the_cache_hit_rate_skips_synthetic_and_zero_size_calls() {
        let calls = [
            model_call("model-a", usage(0, 50, 0, 0)),
            model_call(SYNTHETIC_MODEL, usage(100, 0, 0, 0)),
            model_call("model-a", usage(50, 0, 50, 0)),
        ];

        let stats = CallsStats::of_agent(&calls, &history());

        assert_eq!(stats.cache_hit_rate(), Some(0.5));
    }

    #[test]
    fn the_cache_hit_rate_is_none_on_a_zero_denominator() {
        let calls = [
            model_call("model-a", usage(0, 50, 0, 0)),
            model_call(SYNTHETIC_MODEL, usage(100, 0, 0, 0)),
        ];

        assert_eq!(
            CallsStats::of_agent(&calls, &history()).cache_hit_rate(),
            None
        );
        assert_eq!(CallsStats::default().cache_hit_rate(), None);
    }

    #[test]
    fn merged_stats_are_the_stats_of_all_their_calls_the_rate_included() {
        // First session: 20% of 100 prompt tokens; second: 80% of 300.
        let first = CallsStats::of_agent(&[model_call("model-a", usage(80, 0, 20, 0))], &history());
        let second = CallsStats::of_agent(
            &[
                model_call("model-a", usage(60, 0, 240, 0)),
                model_call("model-b", usage(0, 5, 0, 0)),
            ],
            &history(),
        );

        let mut unit = CallsStats::default();
        unit.merge(&first);
        unit.merge(&second);

        // (20 + 240) / (100 + 300)
        assert_eq!(unit.cache_hit_rate(), Some(0.65));
        assert_eq!(unit.by_model.len(), 2);
        assert_eq!(unit.by_model[0].llm_calls, 2);
        assert_eq!(unit.by_model[0].usage, usage(140, 0, 260, 0));
        assert_eq!(unit.by_model[1].llm_calls, 1);
        assert_eq!(usd(unit.cost), usd(first.cost) + usd(second.cost));
    }

    #[test]
    fn a_step_cost_over_sessions_is_estimated_when_any_session_is_and_counts_unknown_calls() {
        let recorded_session = CallsStats::of_agent(
            &[billed(model_call("model-a", usage(1, 1, 0, 0)), 3.0, None)],
            &history(),
        );
        let estimated_session = CallsStats::of_agent(
            &[
                model_call("model-a", usage(1, 0, 0, 0)),
                model_call("mystery", usage(5, 0, 0, 0)),
            ],
            &history(),
        );

        let mut unit = CallsStats::default();
        unit.merge(&recorded_session);
        unit.merge(&estimated_session);

        assert_eq!(unit.cost.kind(), CostKind::Estimated);
        assert_eq!(usd(unit.cost), 4.0);
        assert_eq!(unit.cost.unknown_calls, 1);
        assert_eq!(unit.cost_by_kind.unsplit, 3.0);
        assert_eq!(unit.cost_by_kind.input, 1.0);
    }

    // --- Context curve, Peak context size and compactions (7c)

    use crate::model::TimelineEntry;

    #[test]
    fn the_peak_context_is_the_largest_prompt_of_the_calls_never_summed() {
        // Prompts: 10 + 5 + 5 = 20, then 100 (output left out), then 40.
        let calls = [
            model_call("model-a", usage(10, 99, 5, 5)),
            model_call("model-a", usage(60, 99, 40, 0)),
            model_call("model-a", usage(0, 0, 40, 0)),
        ];

        let stats = CallsStats::of_agent(&calls, &history());

        assert_eq!(stats.peak_context, Some(100));
    }

    #[test]
    fn the_peak_context_skips_synthetic_calls_and_is_none_without_a_sized_call() {
        let synthetic = [model_call(SYNTHETIC_MODEL, usage(900, 0, 0, 0))];
        let output_only = [model_call("model-a", usage(0, 50, 0, 0))];

        assert_eq!(
            CallsStats::of_agent(&synthetic, &history()).peak_context,
            None
        );
        assert_eq!(
            CallsStats::of_agent(&output_only, &history()).peak_context,
            None
        );
        assert_eq!(CallsStats::default().peak_context, None);
    }

    #[test]
    fn the_peak_context_of_a_unit_or_a_repeated_step_is_the_maximum_of_its_parts() {
        let small = CallsStats::of_agent(&[model_call("model-a", usage(30, 0, 0, 0))], &history());
        let large = CallsStats::of_agent(&[model_call("model-a", usage(80, 0, 0, 0))], &history());
        let none = CallsStats::of_agent(&[], &history());

        // A unit over its sessions, then a repeated step over its items.
        let mut unit = CallsStats::default();
        unit.merge(&small);
        unit.merge(&none);
        assert_eq!(unit.peak_context, Some(30));
        unit.merge(&large);
        assert_eq!(unit.peak_context, Some(80));
        let mut repeated = CallsStats::default();
        repeated.merge(&large);
        repeated.merge(&unit);
        repeated.merge(&small);
        assert_eq!(repeated.peak_context, Some(80));
    }

    #[test]
    fn compactions_are_the_compaction_summaries_of_the_agents_timeline() {
        let mut main = agent(None, vec![], vec![]);
        main.timeline = vec![
            TimelineEntry::Prompt {
                timestamp: None,
                text: "go".to_string(),
            },
            TimelineEntry::CompactionSummary {
                timestamp: Some(t(10)),
                text: "first".to_string(),
            },
            TimelineEntry::Reply {
                timestamp: None,
                text: "ok".to_string(),
            },
            TimelineEntry::CompactionSummary {
                timestamp: Some(t(20)),
                text: "second".to_string(),
            },
        ];

        assert_eq!(compactions(&main), 2);
        assert_eq!(compactions(&agent(None, vec![], vec![])), 0);
    }

    #[test]
    fn the_curves_compaction_marks_are_the_dates_of_the_dated_compactions() {
        let mut main = agent(None, vec![], vec![]);
        main.timeline = vec![
            TimelineEntry::CompactionSummary {
                timestamp: Some(t(10)),
                text: "first".to_string(),
            },
            TimelineEntry::CompactionSummary {
                timestamp: None,
                text: "undated".to_string(),
            },
            TimelineEntry::CompactionSummary {
                timestamp: Some(t(20)),
                text: "second".to_string(),
            },
        ];

        let marks: Vec<i64> = compaction_times(&main)
            .iter()
            .map(|at| at.timestamp())
            .collect();

        assert_eq!(marks, vec![10, 20]);
        // The undated one still counts as a compaction.
        assert_eq!(compactions(&main), 3);
    }

    #[test]
    fn the_context_curve_has_a_point_per_sized_call_with_the_window_at_its_date() {
        let window = |tokens: u64| ModelPrice {
            input: 1.0,
            output: 1.0,
            cache_read: 1.0,
            cache_write: 1.0,
            max_input_tokens: Some(tokens),
        };
        let prices = PriceHistory::from_versions([
            (
                "model-a".to_string(),
                DateTime::<Utc>::MIN_UTC,
                window(1000),
            ),
            ("model-a".to_string(), t(100), window(2000)),
        ]);
        let at = |seconds: i64, model: &str, usage: Usage| LlmCallUsage {
            started_at: Some(t(seconds)),
            ended_at: Some(t(seconds + 1)),
            ..model_call(model, usage)
        };
        let mut undated = at(0, "model-a", usage(7, 0, 0, 0));
        undated.started_at = None;
        undated.ended_at = None;
        let calls = [
            at(50, "model-a", usage(10, 99, 5, 5)),
            at(60, "model-a", usage(0, 99, 0, 0)),
            at(70, SYNTHETIC_MODEL, usage(500, 0, 0, 0)),
            undated,
            at(150, "model-a", usage(300, 0, 0, 0)),
            at(160, "mystery", usage(40, 0, 0, 0)),
        ];

        let points = context_points(&calls, &prices);

        let seen: Vec<(i64, u64, Option<u64>)> = points
            .iter()
            .map(|point| (point.at.timestamp(), point.tokens, point.window))
            .collect();
        assert_eq!(
            seen,
            vec![
                (50, 20, Some(1000)),
                (150, 300, Some(2000)),
                (160, 40, None)
            ]
        );
    }

    // --- Project cost points (7c)

    fn call_at(seconds: i64, model: &str, usage: Usage) -> LlmCallUsage {
        LlmCallUsage {
            started_at: Some(t(seconds)),
            ended_at: Some(t(seconds + 1)),
            ..model_call(model, usage)
        }
    }

    fn session_of(in_workflow: bool, calls: Vec<LlmCallUsage>) -> SessionCalls {
        SessionCalls {
            in_workflow,
            agents: vec![calls],
        }
    }

    /// `(bucket start, in a workflow, model, USD)` of each point.
    fn seen(points: &[CostPoint]) -> Vec<(i64, bool, Option<String>, f64)> {
        points
            .iter()
            .map(|point| {
                (
                    point.at.timestamp(),
                    point.in_workflow,
                    point.model.clone(),
                    usd(point.cost),
                )
            })
            .collect()
    }

    #[test]
    fn calls_are_summed_per_15_minute_utc_bucket() {
        let sessions = [session_of(
            false,
            vec![
                call_at(0, "model-a", usage(1, 0, 0, 0)),
                // The last second of the bucket, then the first of the next.
                call_at(899, "model-a", usage(2, 0, 0, 0)),
                call_at(900, "model-a", usage(4, 0, 0, 0)),
                // Two empty buckets in between are omitted.
                call_at(3 * 900 + 5, "model-a", usage(8, 0, 0, 0)),
            ],
        )];

        let points = cost_points(&sessions, &history());

        assert_eq!(
            seen(&points),
            vec![
                (0, false, Some("model-a".to_string()), 3.0),
                (900, false, Some("model-a".to_string()), 4.0),
                (2700, false, Some("model-a".to_string()), 8.0),
            ]
        );
    }

    #[test]
    fn a_bucket_is_split_by_workflow_model_and_provider_in_a_stable_order() {
        let mut other_provider = call_at(20, "model-a", usage(16, 0, 0, 0));
        other_provider.provider = Some("anthropic".to_string());
        let sessions = [
            session_of(
                true,
                vec![
                    call_at(10, "model-b", usage(1, 0, 0, 0)),
                    call_at(11, "model-a", usage(1, 0, 0, 0)),
                ],
            ),
            session_of(
                false,
                vec![call_at(30, "model-a", usage(2, 0, 0, 0)), other_provider],
            ),
            // A second agent of the same session adds to the same point.
            SessionCalls {
                in_workflow: true,
                agents: vec![
                    vec![call_at(12, "model-a", usage(4, 0, 0, 0))],
                    vec![call_at(13, "model-a", usage(8, 0, 0, 0))],
                ],
            },
        ];

        let points = cost_points(&sessions, &history());

        let model_a = Some("model-a".to_string());
        assert_eq!(
            seen(&points),
            vec![
                (0, false, model_a.clone(), 2.0),
                // `model-a` through a provider the history does not know
                // under that key is its own point.
                (0, false, model_a.clone(), 16.0),
                (0, true, model_a, 13.0),
                (0, true, Some("model-b".to_string()), 2.0),
            ]
        );
        assert_eq!(points[0].provider, None);
        assert_eq!(points[1].provider.as_deref(), Some("anthropic"));
    }

    #[test]
    fn a_point_carries_the_cost_by_kind_and_counts_the_unknown_calls() {
        let sessions = [session_of(
            false,
            vec![
                call_at(0, "model-a", usage(1, 2, 4, 8)),
                call_at(1, "mystery", usage(5, 0, 0, 0)),
                call_at(2, "mystery", usage(5, 0, 0, 0)),
                // A `<synthetic>` call is no model's: no point of its own.
                call_at(3, SYNTHETIC_MODEL, usage(0, 0, 0, 0)),
            ],
        )];

        let points = cost_points(&sessions, &history());

        assert_eq!(points.len(), 2);
        let known = &points[0];
        assert_eq!(known.model.as_deref(), Some("model-a"));
        assert_eq!(known.cost.kind(), CostKind::Estimated);
        // Prices of `model-a`: 1, 10, 0.5 and 2 per token.
        assert_eq!(known.cost_by_kind.input, 1.0);
        assert_eq!(known.cost_by_kind.output, 20.0);
        assert_eq!(known.cost_by_kind.cache_read, 2.0);
        assert_eq!(known.cost_by_kind.cache_write, 16.0);
        let unknown = &points[1];
        assert_eq!(unknown.model.as_deref(), Some("mystery"));
        assert_eq!(unknown.cost.kind(), CostKind::Unknown);
        assert_eq!(unknown.cost.unknown_calls, 2);
    }

    #[test]
    fn a_call_is_dated_by_its_start_then_its_end_and_an_undated_one_has_no_bucket() {
        let mut only_end = call_at(0, "model-a", usage(1, 0, 0, 0));
        only_end.started_at = None;
        only_end.ended_at = Some(t(1000));
        let mut undated = call_at(0, "model-a", usage(2, 0, 0, 0));
        undated.started_at = None;
        undated.ended_at = None;
        let sessions = [session_of(false, vec![only_end, undated])];

        let points = cost_points(&sessions, &history());

        assert_eq!(
            seen(&points),
            vec![(900, false, Some("model-a".to_string()), 1.0)]
        );
    }

    fn state(state: UnitState, start: i64, end: Option<i64>) -> StateInterval {
        StateInterval {
            state,
            started_at: t(start),
            ended_at: end.map(t),
        }
    }

    /// `[gate, user, queue, stopped, other, not_recorded]` in seconds.
    fn causes(waiting: WaitingTime) -> [i64; 6] {
        [
            secs(waiting.gate),
            secs(waiting.user),
            secs(waiting.queue),
            secs(waiting.stopped),
            secs(waiting.other),
            secs(waiting.not_recorded),
        ]
    }

    #[test]
    fn a_running_units_window_goes_up_to_now_and_an_ended_ones_stops_at_its_end() {
        let running = unit_window(t(100), None, t(160));
        assert_eq!(secs(elapsed_time(running)), 60);
        let ended = unit_window(t(100), Some(t(130)), t(160));
        assert_eq!(secs(elapsed_time(ended)), 30);
    }

    #[test]
    fn waiting_time_of_a_unit_goes_to_the_cause_of_the_interval_covering_each_idle_instant() {
        let states = [
            state(UnitState::Running, 0, Some(30)),
            state(UnitState::Gate, 30, Some(60)),
            state(UnitState::User, 60, Some(80)),
            state(UnitState::Stopped, 80, Some(90)),
            state(UnitState::Running, 90, Some(100)),
        ];
        // Active 5..25 and 35..40: idle 0..5 and 25..30 running, 30..35 and
        // 40..60 gate, 60..80 user, 80..90 stopped, 90..100 running.
        let active = [(t(5), t(25)), (t(35), t(40))];

        let waiting = waiting_time((t(0), t(100)), &active, &states);

        assert_eq!(causes(waiting), [25, 20, 0, 10, 20, 0]);
    }

    #[test]
    fn an_instant_no_interval_covers_is_other_after_the_first_interval_and_not_recorded_before() {
        let states = [
            state(UnitState::Running, 10, Some(20)),
            state(UnitState::Gate, 30, Some(40)),
        ];

        let waiting = waiting_time((t(0), t(50)), &[], &states);

        // 0..10 before the first interval; running 10..20, then 20..30 and
        // 40..50 uncovered after it.
        assert_eq!(causes(waiting), [10, 0, 0, 0, 30, 10]);
    }

    #[test]
    fn a_unit_with_no_status_history_waits_entirely_not_recorded() {
        let active = [(t(10), t(20))];

        let waiting = waiting_time((t(0), t(50)), &active, &[]);

        assert_eq!(causes(waiting), [0, 0, 0, 0, 0, 40]);
    }

    #[test]
    fn an_open_interval_lasts_to_the_end_of_the_window() {
        let states = [state(UnitState::Gate, 20, None)];

        let waiting = waiting_time((t(0), t(50)), &[], &states);

        assert_eq!(causes(waiting), [30, 0, 0, 0, 0, 20]);
    }

    #[test]
    fn activity_outside_the_window_does_not_reduce_the_waiting_time() {
        let states = [state(UnitState::Running, 0, None)];
        let active = [(t(0), t(40)), (t(60), t(90))];

        let waiting = waiting_time((t(30), t(70)), &active, &states);

        // Idle 40..60 only.
        assert_eq!(causes(waiting), [0, 0, 0, 0, 20, 0]);
    }

    #[test]
    fn an_interactive_steps_agent_work_is_active_and_the_rest_of_its_terminal_is_waiting_for_the_user()
     {
        let window = (t(0), t(60));
        let states = [state(UnitState::User, 0, Some(60))];
        // The agent works 10..20 and 30..35 inside the Terminal.
        let active = [(t(10), t(20)), (t(30), t(35))];

        let waiting = waiting_time(window, &active, &states);

        assert_eq!(secs(union_length(&active, Some(window))), 15);
        assert_eq!(causes(waiting), [0, 45, 0, 0, 0, 0]);
    }

    #[test]
    fn waiting_time_of_a_repeated_step_takes_the_strongest_cause_over_all_its_items() {
        let states = [
            state(UnitState::Gate, 0, Some(20)),
            state(UnitState::User, 10, Some(30)),
            state(UnitState::Queue, 0, Some(40)),
            state(UnitState::Stopped, 35, Some(50)),
            state(UnitState::Running, 0, Some(50)),
        ];

        let waiting = waiting_time((t(0), t(50)), &[], &states);

        // 0..20 gate, 20..30 user, 30..40 queue, 40..50 stopped; `running`
        // never beats a cause.
        assert_eq!(causes(waiting), [20, 10, 10, 10, 0, 0]);
    }

    #[test]
    fn queue_time_falls_in_the_steps_window_not_in_the_items() {
        // An item waits 10..30 for a place, then runs 30..60.
        let states = [
            state(UnitState::Queue, 10, Some(30)),
            state(UnitState::Running, 30, Some(60)),
        ];

        let step = waiting_time((t(10), t(60)), &[], &states);
        let item = waiting_time((t(30), t(60)), &[], &states);

        assert_eq!(causes(step), [0, 0, 20, 0, 30, 0]);
        assert_eq!(causes(item), [0, 0, 0, 0, 30, 0]);
    }

    #[test]
    fn time_no_activity_covers_under_resolving_goes_to_other_like_running() {
        // A conflict resolution 20..60: idle 20..30 and 40..60 are `other`,
        // no cause of its own; the gate before it keeps its own.
        let states = [
            state(UnitState::Gate, 0, Some(20)),
            state(UnitState::Resolving, 20, Some(60)),
        ];
        let active = [(t(30), t(40))];

        let waiting = waiting_time((t(0), t(60)), &active, &states);

        assert_eq!(causes(waiting), [20, 0, 0, 0, 30, 0]);
    }

    #[test]
    fn a_cause_beats_resolving_where_both_cover_an_instant() {
        // The items of a repeated step: one resolves 0..40, another waits
        // for its gate 10..20.
        let states = [
            state(UnitState::Resolving, 0, Some(40)),
            state(UnitState::Gate, 10, Some(20)),
        ];

        let waiting = waiting_time((t(0), t(40)), &[], &states);

        assert_eq!(causes(waiting), [10, 0, 0, 0, 30, 0]);
    }

    #[test]
    fn a_waiting_time_and_the_active_time_add_up_to_the_elapsed_time() {
        let states = [
            state(UnitState::Running, 0, Some(40)),
            state(UnitState::Gate, 40, None),
        ];
        let active = [(t(5), t(15)), (t(10), t(20)), (t(70), t(80))];
        let window = (t(0), t(100));

        let waiting = waiting_time(window, &active, &states);

        let total: i64 = causes(waiting).iter().sum();
        assert_eq!(
            total + secs(union_length(&active, Some(window))),
            secs(elapsed_time(window))
        );
    }

    /// An LLM call costing `usd` (recorded) that started at `at`.
    fn dated(at: Option<i64>, usd: f64) -> DatedCost {
        DatedCost {
            at: at.map(t),
            cost: CostSum::recorded(usd),
        }
    }

    #[test]
    fn a_call_counts_at_its_start_or_else_its_end_with_its_own_cost() {
        let mut calls = [
            billed(model_call("model-a", usage(1, 0, 0, 0)), 2.0, None),
            billed(model_call("model-a", usage(1, 0, 0, 0)), 3.0, None),
            billed(model_call("model-a", usage(1, 0, 0, 0)), 4.0, None),
        ];
        calls[0].started_at = Some(t(10));
        calls[1].started_at = None;
        calls[1].ended_at = Some(t(20));
        calls[2].started_at = None;
        calls[2].ended_at = None;

        let priced = dated_call_costs(&calls, &history());

        assert_eq!(
            priced.iter().map(|call| call.at).collect::<Vec<_>>(),
            [Some(t(10)), Some(t(20)), None]
        );
        assert_eq!(
            priced.iter().map(|call| usd(call.cost)).collect::<Vec<_>>(),
            [2.0, 3.0, 4.0]
        );
    }

    #[test]
    fn a_gate_refusal_is_a_gate_interval_directly_followed_by_running() {
        let states = [
            state(UnitState::Running, 0, Some(10)),
            state(UnitState::Gate, 10, Some(20)),
            state(UnitState::Running, 20, Some(30)),
            state(UnitState::Gate, 30, Some(40)),
            state(UnitState::Running, 40, Some(50)),
            state(UnitState::Gate, 50, Some(60)),
        ];

        let refusals = gate_refusals(&states);

        // The last gate was approved: nothing follows it.
        assert_eq!(refusals, [t(20), t(40)]);
    }

    #[test]
    fn a_gate_followed_later_by_running_is_not_a_refusal() {
        // Approved (the unit then failed, which opens no interval), then
        // retried: running starts after the gate ended.
        let approved_then_retried = [
            state(UnitState::Gate, 10, Some(20)),
            state(UnitState::Running, 25, Some(30)),
        ];
        // A gate cut short by a Stop is followed by `stopped`.
        let stopped = [
            state(UnitState::Gate, 10, Some(20)),
            state(UnitState::Stopped, 20, Some(30)),
            state(UnitState::Running, 30, None),
        ];
        // An open gate has not been answered.
        let open = [state(UnitState::Gate, 10, None)];

        assert!(gate_refusals(&approved_then_retried).is_empty());
        assert!(gate_refusals(&stopped).is_empty());
        assert!(gate_refusals(&open).is_empty());
    }

    #[test]
    fn an_approved_gate_followed_by_a_resolution_is_no_refusal() {
        let states = [
            state(UnitState::Gate, 10, Some(20)),
            state(UnitState::Resolving, 20, Some(30)),
            state(UnitState::Running, 30, None),
        ];

        assert!(gate_refusals(&states).is_empty());
    }

    #[test]
    fn rework_also_starts_at_a_resolution_and_the_earliest_of_the_three_wins() {
        assert_eq!(rework_since(&[], None, &[t(50)], None), Some(t(50)));
        assert_eq!(
            rework_since(&[t(40)], Some(t(30)), &[t(50), t(35)], None),
            Some(t(30))
        );
        assert_eq!(
            rework_since(&[t(40)], Some(t(30)), &[t(10)], None),
            Some(t(10))
        );
    }

    #[test]
    fn a_resolution_before_the_current_session_started_is_no_start_of_rework() {
        // The resolution at 20 belongs to the session a Retry replaced at 25.
        assert_eq!(rework_since(&[], None, &[t(20)], Some(t(25))), None);
        assert_eq!(
            rework_since(&[], None, &[t(20), t(60)], Some(t(25))),
            Some(t(60))
        );
    }

    #[test]
    fn the_conflict_resolutions_of_a_unit_are_its_resolving_intervals() {
        let states = [
            state(UnitState::Running, 0, Some(10)),
            state(UnitState::Resolving, 10, Some(20)),
            state(UnitState::Running, 20, Some(30)),
            state(UnitState::Resolving, 30, None),
        ];

        assert_eq!(resolution_starts(&states), [t(10), t(30)]);
        assert_eq!(conflict_resolutions(&states), 2);
        assert_eq!(conflict_resolutions(&states[..1]), 0);
        assert_eq!(conflict_resolutions(&[]), 0);
    }

    #[test]
    fn rework_starts_at_the_earliest_refusal_or_takeover_of_the_current_session() {
        assert_eq!(
            rework_since(&[t(40), t(20)], Some(t(30)), &[], None),
            Some(t(20))
        );
        assert_eq!(rework_since(&[t(40)], Some(t(30)), &[], None), Some(t(30)));
        assert_eq!(rework_since(&[], Some(t(30)), &[], None), Some(t(30)));
        assert_eq!(rework_since(&[], None, &[], None), None);
    }

    #[test]
    fn rework_ignores_what_happened_before_the_current_session_started() {
        // A refusal at 20 belongs to the session a Retry replaced at 25:
        // the new session's calls are not rework for it.
        assert_eq!(
            rework_since(&[t(20), t(60)], None, &[], Some(t(25))),
            Some(t(60))
        );
        assert_eq!(rework_since(&[t(20)], Some(t(10)), &[], Some(t(25))), None);
    }

    #[test]
    fn the_rework_cost_is_the_earlier_sessions_plus_the_calls_after_the_start_of_the_rework() {
        let current = [
            dated(Some(10), 1.0),
            dated(Some(20), 2.0),
            dated(Some(30), 4.0),
            dated(Some(40), 8.0),
        ];

        let after_a_refusal = rework_cost(&[CostSum::recorded(16.0)], &current, Some(t(20)));

        // The call that starts at the refusal's end is not after it.
        assert_eq!(usd(after_a_refusal), 16.0 + 4.0 + 8.0);
    }

    #[test]
    fn the_rework_cost_counts_each_call_once_whether_refused_taken_over_or_both() {
        let current = [
            dated(Some(10), 1.0),
            dated(Some(30), 4.0),
            dated(Some(40), 8.0),
        ];
        // A refusal at 20 then a Takeover at 35: one start, the earliest.
        let since = rework_since(&[t(20)], Some(t(35)), &[], None);

        let cost = rework_cost(&[], &current, since);

        assert_eq!(usd(cost), 4.0 + 8.0);
    }

    #[test]
    fn the_rework_cost_without_a_refusal_or_takeover_is_the_earlier_sessions_alone() {
        let current = [dated(Some(10), 1.0)];

        let cost = rework_cost(&[CostSum::recorded(5.0)], &current, None);

        assert_eq!(usd(cost), 5.0);
    }

    #[test]
    fn a_call_with_no_date_is_never_rework_and_the_cost_keeps_its_kind() {
        let current = [
            dated(None, 1.0),
            DatedCost {
                at: Some(t(30)),
                cost: CostSum::estimated(2.0),
            },
            DatedCost {
                at: Some(t(31)),
                cost: CostSum::unknown_call(),
            },
        ];

        let cost = rework_cost(&[], &current, Some(t(20)));

        assert_eq!(usd(cost), 2.0);
        assert_eq!(cost.kind(), crate::pricing::CostKind::Estimated);
        assert_eq!(cost.unknown_calls, 1);
    }

    #[test]
    fn a_rework_cost_over_no_call_is_a_known_zero() {
        let cost = rework_cost(&[], &[], Some(t(0)));

        assert_eq!(usd(cost), 0.0);
        assert_eq!(cost.kind(), crate::pricing::CostKind::Recorded);
    }

    fn earlier(retry: bool, failed: bool) -> EarlierSession {
        EarlierSession {
            replaced_by_retry: retry,
            failed,
        }
    }

    #[test]
    fn failures_are_the_earlier_sessions_with_a_failure_plus_one_when_failed_now() {
        // A Retry replaced a failed session; a Resume one that did not fail.
        let sessions = [earlier(true, true), earlier(false, false)];

        let live = counters(&sessions, false, false);
        let failed = counters(&sessions, true, false);

        assert_eq!((live.failures, failed.failures), (1, 2));
    }

    #[test]
    fn retries_are_the_earlier_sessions_a_retry_replaced_and_a_takeover_counts_once() {
        let sessions = [
            earlier(true, true),
            earlier(false, false),
            earlier(true, true),
        ];

        let counted = counters(&sessions, false, true);

        assert_eq!((counted.retries, counted.takeovers), (2, 1));
        assert_eq!(counters(&[], false, false), Counters::default());
    }

    #[test]
    fn a_workflow_is_changed_when_its_frozen_text_differs_from_the_previous_ones() {
        let texts = ["a: 1\n", "a: 1\n", "a: 2\n", "a: 2\n", "a: 1\n"];

        assert_eq!(
            template_changes(&texts),
            [false, false, true, false, true],
            "the first Workflow has no previous one"
        );
    }

    #[test]
    fn a_text_that_differs_only_by_whitespace_is_a_change() {
        assert_eq!(template_changes(&["a: 1\n", "a: 1\n\n"]), [false, true]);
        assert!(template_changes(&[]).is_empty());
    }

    fn workflow_time(
        window: (i64, i64),
        active: &[(i64, i64)],
        states: Vec<StateInterval>,
    ) -> WorkflowTime {
        WorkflowTime {
            window: (t(window.0), t(window.1)),
            active: active.iter().map(|&(a, b)| (t(a), t(b))).collect(),
            states,
        }
    }

    /// `(bucket start, active seconds, waiting causes in seconds)`.
    fn times(points: &[TimePoint]) -> Vec<(i64, i64, [i64; 6])> {
        points
            .iter()
            .map(|point| {
                (
                    point.at.timestamp(),
                    secs(point.active),
                    causes(point.waiting),
                )
            })
            .collect()
    }

    #[test]
    fn a_workflows_window_is_clipped_to_each_15_minute_bucket_it_meets() {
        // 300..1500 meets the buckets 0..900 and 900..1800.
        let states = vec![
            state(UnitState::Running, 300, Some(1000)),
            state(UnitState::Gate, 1000, Some(1500)),
        ];
        let workflow = workflow_time((300, 1500), &[(600, 1000)], states);

        let points = time_points(&[workflow]);

        // Bucket 0: idle 300..600 while running (other), active 600..900.
        // Bucket 900: active 900..1000, then the gate until 1500.
        assert_eq!(
            times(&points),
            vec![
                (0, 300, [0, 0, 0, 0, 300, 0]),
                (900, 100, [500, 0, 0, 0, 0, 0])
            ]
        );
    }

    #[test]
    fn the_buckets_add_up_to_the_whole_workflow_and_a_state_open_at_the_end_is_clipped() {
        let states = vec![
            state(UnitState::Running, 100, Some(2000)),
            state(UnitState::User, 2000, None),
        ];
        let workflow = workflow_time((50, 4000), &[(500, 700), (1700, 2100)], states.clone());

        let points = time_points(std::slice::from_ref(&workflow));

        let whole = waiting_time(workflow.window, &workflow.active, &states);
        let mut summed = [0; 6];
        for point in &points {
            for (total, part) in summed.iter_mut().zip(causes(point.waiting)) {
                *total += part;
            }
        }
        assert_eq!(summed, causes(whole));
        // Idle 50..100 is before the first interval; 100..500, 700..1700
        // run; 2100..4000 waits for the user.
        assert_eq!(summed, [0, 1900, 0, 0, 1400, 50]);
        let active: i64 = points.iter().map(|point| secs(point.active)).sum();
        assert_eq!(active, 600);
    }

    #[test]
    fn workflows_add_up_in_a_shared_bucket_and_empty_buckets_are_omitted() {
        let first = workflow_time(
            (10, 40),
            &[(10, 20)],
            vec![state(UnitState::Running, 10, None)],
        );
        let second = workflow_time((20, 50), &[], vec![state(UnitState::Gate, 20, None)]);
        // Far later: two empty buckets in between.
        let third = workflow_time(
            (3 * 900 + 10, 3 * 900 + 20),
            &[(3 * 900 + 10, 3 * 900 + 15)],
            vec![state(UnitState::Running, 3 * 900 + 10, None)],
        );

        let points = time_points(&[first, second, third]);

        assert_eq!(
            times(&points),
            vec![
                // First: active 10, other 20. Second: gate 30.
                (0, 10, [30, 0, 0, 0, 20, 0]),
                (2700, 5, [0, 0, 0, 0, 5, 0]),
            ]
        );
    }

    #[test]
    fn a_workflow_with_no_status_history_waits_not_recorded_in_every_bucket() {
        let workflow = workflow_time((800, 1000), &[(850, 900)], Vec::new());

        let points = time_points(&[workflow]);

        assert_eq!(
            times(&points),
            vec![(0, 50, [0, 0, 0, 0, 0, 50]), (900, 0, [0, 0, 0, 0, 0, 100])]
        );
    }

    #[test]
    fn no_workflow_and_an_empty_window_have_no_point() {
        assert!(time_points(&[]).is_empty());
        let instant = workflow_time((900, 900), &[], Vec::new());
        assert!(time_points(&[instant]).is_empty());
    }

    // --- The Activity of a Period (Home, milestone 4a)

    fn period_session(
        source: &str,
        in_workflow: bool,
        launched: bool,
        calls: Vec<LlmCallUsage>,
    ) -> PeriodSession {
        PeriodSession {
            source: source.to_string(),
            project: None,
            in_workflow,
            launched,
            agents: vec![calls],
        }
    }

    fn observed(calls: Vec<LlmCallUsage>) -> PeriodSession {
        period_session("claude-code", false, false, calls)
    }

    #[test]
    fn a_call_starting_exactly_on_from_counts_and_one_exactly_on_to_does_not() {
        let sessions = [observed(vec![
            call_at(99, "model-a", usage(1, 0, 0, 0)),
            call_at(100, "model-a", usage(2, 0, 0, 0)),
            call_at(199, "model-a", usage(4, 0, 0, 0)),
            call_at(200, "model-a", usage(8, 0, 0, 0)),
        ])];

        let activity = period_activity(&sessions, &history(), t(100), t(200));

        assert_eq!(usd(activity.cost), 6.0);
    }

    #[test]
    fn a_call_with_no_start_is_dated_by_its_end_and_one_with_no_date_is_left_out() {
        let mut ends_inside = call_at(0, "model-a", usage(1, 0, 0, 0));
        ends_inside.started_at = None;
        ends_inside.ended_at = Some(t(150));
        let mut undated = call_at(0, "model-a", usage(2, 0, 0, 0));
        undated.started_at = None;
        undated.ended_at = None;

        let activity = period_activity(
            &[observed(vec![ends_inside, undated])],
            &history(),
            t(100),
            t(200),
        );

        assert_eq!(usd(activity.cost), 1.0);
        assert_eq!(activity.sessions.total, 1);
    }

    #[test]
    fn a_call_of_an_unknown_model_adds_to_the_unknown_calls_instead_of_costing_zero() {
        let sessions = [observed(vec![
            call_at(100, "model-a", usage(3, 0, 0, 0)),
            call_at(110, "mystery", usage(5, 0, 0, 0)),
        ])];

        let activity = period_activity(&sessions, &history(), t(100), t(200));

        assert_eq!(usd(activity.cost), 3.0);
        assert_eq!(activity.cost.unknown_calls, 1);
        assert_eq!(activity.cost.kind(), CostKind::Estimated);
    }

    #[test]
    fn a_period_with_no_call_costs_an_unknown_amount() {
        let activity = period_activity(&[], &history(), t(100), t(200));

        assert_eq!(activity.cost.kind(), CostKind::Unknown);
        assert_eq!(activity.cost.unknown_calls, 0);
        assert_eq!(activity.sessions, SessionCounts::default());
    }

    #[test]
    fn a_recorded_and_an_estimated_session_make_an_estimated_cost() {
        let recorded = billed(call_at(100, "model-b", usage(1, 0, 0, 0)), 0.5, None);
        let estimated = call_at(120, "model-a", usage(2, 0, 0, 0));

        let only_recorded = period_activity(
            &[observed(vec![recorded.clone()])],
            &history(),
            t(100),
            t(200),
        );
        let mixed = period_activity(
            &[observed(vec![recorded]), observed(vec![estimated])],
            &history(),
            t(100),
            t(200),
        );

        assert_eq!(only_recorded.cost.kind(), CostKind::Recorded);
        assert_eq!(mixed.cost.kind(), CostKind::Estimated);
        assert_eq!(usd(mixed.cost), 2.5);
    }

    #[test]
    fn the_cost_splits_into_what_workflows_spent_and_what_was_spent_outside() {
        let sessions = [
            period_session(
                "claude-code",
                true,
                false,
                vec![call_at(100, "model-a", usage(4, 0, 0, 0))],
            ),
            observed(vec![call_at(110, "model-a", usage(1, 0, 0, 0))]),
        ];

        let activity = period_activity(&sessions, &history(), t(100), t(200));

        assert_eq!(usd(activity.cost), 5.0);
        assert_eq!(usd(activity.cost_in_workflow), 4.0);
        assert_eq!(usd(activity.cost_outside), 1.0);
    }

    #[test]
    fn a_session_that_started_before_the_period_costs_only_the_calls_inside_it() {
        // A Workflow step session that began long before `from`.
        let sessions = [period_session(
            "omp",
            true,
            false,
            vec![
                call_at(10, "model-a", usage(100, 0, 0, 0)),
                call_at(150, "model-a", usage(2, 0, 0, 0)),
            ],
        )];

        let activity = period_activity(&sessions, &history(), t(100), t(200));

        assert_eq!(usd(activity.cost_in_workflow), 2.0);
        assert_eq!(activity.sessions.total, 1);
    }

    #[test]
    fn a_session_counts_when_it_made_a_call_in_the_period_and_once_whatever_its_agents() {
        let mut two_agents = observed(vec![call_at(120, "model-a", usage(1, 0, 0, 0))]);
        two_agents
            .agents
            .push(vec![call_at(130, "model-a", usage(1, 0, 0, 0))]);
        let sessions = [
            two_agents,
            observed(vec![call_at(50, "model-a", usage(1, 0, 0, 0))]),
            observed(vec![]),
            observed(vec![call_at(200, "model-a", usage(1, 0, 0, 0))]),
        ];

        let activity = period_activity(&sessions, &history(), t(100), t(200));

        assert_eq!(activity.sessions.total, 1);
    }

    #[test]
    fn a_session_with_only_synthetic_calls_is_not_counted() {
        let sessions = [observed(vec![call_at(
            120,
            SYNTHETIC_MODEL,
            usage(0, 0, 0, 0),
        )])];

        let activity = period_activity(&sessions, &history(), t(100), t(200));

        assert_eq!(activity.sessions.total, 0);
    }

    #[test]
    fn sessions_count_by_source_in_name_order() {
        let calls = || vec![call_at(120, "model-a", usage(1, 0, 0, 0))];
        let sessions = [
            period_session("opencode", false, false, calls()),
            period_session("claude-code", false, false, calls()),
            period_session("opencode", false, false, calls()),
            period_session("omp", false, false, calls()),
        ];

        let activity = period_activity(&sessions, &history(), t(100), t(200));

        assert_eq!(activity.sessions.total, 4);
        assert_eq!(
            activity.sessions.by_source,
            vec![
                ("claude-code".to_string(), 1),
                ("omp".to_string(), 1),
                ("opencode".to_string(), 2),
            ]
        );
    }

    #[test]
    fn each_session_has_one_kind_and_a_step_session_is_never_launched() {
        let calls = || vec![call_at(120, "model-a", usage(1, 0, 0, 0))];
        let sessions = [
            // A step session that also has a Launched session row (its
            // Terminal): in a Workflow, not launched.
            period_session("omp", true, true, calls()),
            period_session("omp", true, false, calls()),
            period_session("omp", false, true, calls()),
            period_session("omp", false, false, calls()),
            period_session("omp", false, false, calls()),
        ];

        let activity = period_activity(&sessions, &history(), t(100), t(200));

        let counts = &activity.sessions;
        assert_eq!(
            (counts.in_workflow, counts.launched, counts.observed),
            (2, 1, 2)
        );
        assert_eq!(counts.total, 5);
    }

    // --- The top projects of a Period (Home, milestone 4a, ticket #350)

    fn in_project(mut session: PeriodSession, id: i64, root: &str, hidden: bool) -> PeriodSession {
        session.project = Some(PeriodProject {
            id,
            root: root.to_string(),
            hidden,
        });
        session
    }

    /// A session of project `id` (root `/work/p<id>`) that made one call of
    /// `input` tokens of `model-a` (one dollar each) at second `at`.
    fn project_session(id: i64, at: i64, input: u64) -> PeriodSession {
        in_project(
            observed(vec![call_at(at, "model-a", usage(input, 0, 0, 0))]),
            id,
            &format!("/work/p{id}"),
            false,
        )
    }

    fn top_ids(activity: &PeriodActivity) -> Vec<Option<i64>> {
        activity
            .top_projects
            .iter()
            .map(|row| row.project.as_ref().map(|project| project.id))
            .collect()
    }

    #[test]
    fn the_top_ranks_projects_by_cost_and_keeps_five() {
        let sessions: Vec<PeriodSession> = (1..=7)
            .map(|id| project_session(id, 120, [3, 9, 1, 7, 5, 2, 8][id as usize - 1]))
            .collect();

        let activity = period_activity(&sessions, &history(), t(100), t(200));

        assert_eq!(
            top_ids(&activity),
            vec![Some(2), Some(7), Some(4), Some(5), Some(1)]
        );
        let costs: Vec<f64> = activity
            .top_projects
            .iter()
            .map(|row| usd(row.cost))
            .collect();
        assert_eq!(costs, vec![9.0, 8.0, 7.0, 5.0, 3.0]);
    }

    #[test]
    fn projects_that_cost_the_same_are_ranked_by_root_and_no_project_comes_last() {
        let sessions = [
            project_session(2, 120, 4),
            project_session(1, 120, 4),
            observed(vec![call_at(120, "model-a", usage(4, 0, 0, 0))]),
            project_session(3, 120, 4),
        ];

        let activity = period_activity(&sessions, &history(), t(100), t(200));

        assert_eq!(top_ids(&activity), vec![Some(1), Some(2), Some(3), None]);
    }

    #[test]
    fn no_project_is_a_row_like_another() {
        let sessions = [
            project_session(1, 120, 2),
            observed(vec![call_at(130, "model-a", usage(6, 0, 0, 0))]),
        ];

        let activity = period_activity(&sessions, &history(), t(100), t(200));

        assert_eq!(top_ids(&activity), vec![None, Some(1)]);
        assert_eq!(activity.top_projects[0].project, None);
        assert_eq!(usd(activity.top_projects[0].cost), 6.0);
        assert_eq!(activity.top_projects[0].sessions, 1);
    }

    #[test]
    fn a_hidden_project_is_not_in_the_top_but_counts_in_the_total_the_share_is_relative_to() {
        let sessions = [
            project_session(1, 120, 2),
            in_project(
                observed(vec![call_at(130, "model-a", usage(6, 0, 0, 0))]),
                2,
                "/work/secret",
                true,
            ),
            observed(vec![call_at(140, "model-a", usage(2, 0, 0, 0))]),
        ];

        let activity = period_activity(&sessions, &history(), t(100), t(200));

        assert_eq!(usd(activity.cost), 10.0);
        assert_eq!(top_ids(&activity), vec![Some(1), None]);
        let shares: Vec<Option<f64>> = activity.top_projects.iter().map(|row| row.share).collect();
        assert_eq!(shares, vec![Some(0.2), Some(0.2)]);
    }

    #[test]
    fn the_share_is_none_when_the_total_has_no_known_amount_or_is_zero() {
        let known = [project_session(1, 120, 1)];
        let mystery = call_at(120, "mystery", usage(5, 0, 0, 0));
        let nothing_known = [in_project(observed(vec![mystery]), 1, "/work/p1", false)];
        let free = [project_session(1, 120, 0)];

        let priced = period_activity(&known, &history(), t(100), t(200));
        let unpriced = period_activity(&nothing_known, &history(), t(100), t(200));
        let zero = period_activity(&free, &history(), t(100), t(200));

        assert_eq!(priced.top_projects[0].share, Some(1.0));
        assert_eq!(unpriced.top_projects[0].share, None);
        assert_eq!(unpriced.top_projects[0].cost.unknown_calls, 1);
        assert_eq!(zero.top_projects[0].share, None);
    }

    #[test]
    fn a_project_row_counts_its_sessions_and_dates_its_last_activity_by_its_last_call_in_the_period()
     {
        let mut two_calls = project_session(1, 120, 1);
        two_calls.agents[0].push(call_at(150, "model-a", usage(1, 0, 0, 0)));
        // After the Period: neither costs nor dates the project.
        two_calls.agents[0].push(call_at(200, "model-a", usage(1, 0, 0, 0)));
        let sessions = [
            two_calls,
            project_session(1, 110, 1),
            // Before the Period: no call in it, so not counted.
            project_session(1, 50, 1),
        ];

        let activity = period_activity(&sessions, &history(), t(100), t(200));

        let row = &activity.top_projects[0];
        assert_eq!(row.sessions, 2);
        assert_eq!(usd(row.cost), 3.0);
        assert_eq!(row.last_activity, Some(t(150)));
    }

    #[test]
    fn a_project_with_no_call_in_the_period_is_not_in_the_top() {
        let sessions = [project_session(1, 50, 1), project_session(2, 120, 1)];

        let activity = period_activity(&sessions, &history(), t(100), t(200));

        assert_eq!(top_ids(&activity), vec![Some(2)]);
    }

    #[test]
    fn the_sessions_of_a_project_in_and_out_of_workflows_are_one_row() {
        let mut step = project_session(1, 120, 3);
        step.in_workflow = true;
        let sessions = [step, project_session(1, 130, 1)];

        let activity = period_activity(&sessions, &history(), t(100), t(200));

        assert_eq!(top_ids(&activity), vec![Some(1)]);
        assert_eq!(usd(activity.top_projects[0].cost), 4.0);
        assert_eq!(activity.top_projects[0].sessions, 2);
    }

    // --- Workflows of a Period (Home, milestone 4a, ADR 0034)

    fn launched(at: i64, status: WorkflowStatus) -> LaunchedWorkflow {
        LaunchedWorkflow {
            launched_at: t(at),
            status,
            active: TimeDelta::seconds(0),
            waiting: WaitingTime::default(),
            cost: CostSum::recorded(0.0),
            rework_cost: Some(CostSum::recorded(0.0)),
        }
    }

    #[test]
    fn a_workflow_launched_before_the_period_is_in_none_of_its_workflow_figures() {
        let mut before = launched(99, WorkflowStatus::Done);
        before.active = TimeDelta::seconds(60);
        before.waiting.gate = TimeDelta::seconds(30);
        before.cost = CostSum::recorded(10.0);
        before.rework_cost = Some(CostSum::recorded(4.0));
        let mut inside = launched(150, WorkflowStatus::Done);
        inside.active = TimeDelta::seconds(5);
        inside.waiting.gate = TimeDelta::seconds(2);
        inside.cost = CostSum::recorded(1.0);
        inside.rework_cost = Some(CostSum::recorded(0.5));

        let totals = period_workflows(&[before, inside], t(100), t(200));

        assert_eq!(totals.counts.launched, 1);
        assert_eq!(secs(totals.active), 5);
        assert_eq!(secs(totals.waiting.gate), 2);
        assert_eq!(usd(totals.cost), 1.0);
        assert_eq!(usd(totals.rework_cost.unwrap()), 0.5);
    }

    #[test]
    fn a_workflow_launched_on_from_counts_and_one_launched_on_to_does_not() {
        let workflows = [
            launched(100, WorkflowStatus::Done),
            launched(200, WorkflowStatus::Done),
        ];

        let totals = period_workflows(&workflows, t(100), t(200));

        assert_eq!(totals.counts.launched, 1);
    }

    #[test]
    fn workflows_count_once_by_their_current_status_and_stopped_ones_are_in_progress() {
        let workflows = [
            launched(110, WorkflowStatus::Done),
            launched(120, WorkflowStatus::Done),
            launched(130, WorkflowStatus::Failed),
            launched(140, WorkflowStatus::Cancelled),
            launched(150, WorkflowStatus::Running),
            launched(160, WorkflowStatus::Waiting),
            launched(170, WorkflowStatus::Stopped),
        ];

        let counts = period_workflows(&workflows, t(100), t(200)).counts;

        assert_eq!(
            counts,
            WorkflowCounts {
                launched: 7,
                done: 2,
                failed: 1,
                cancelled: 1,
                in_progress: 3,
            }
        );
    }

    #[test]
    fn active_and_waiting_time_are_the_sum_over_the_launched_workflows() {
        let mut one = launched(110, WorkflowStatus::Done);
        one.active = TimeDelta::seconds(10);
        one.waiting.user = TimeDelta::seconds(3);
        one.waiting.stopped = TimeDelta::seconds(1);
        let mut two = launched(120, WorkflowStatus::Running);
        two.active = TimeDelta::seconds(20);
        two.waiting.user = TimeDelta::seconds(4);
        two.waiting.queue = TimeDelta::seconds(2);

        let totals = period_workflows(&[one, two], t(100), t(200));

        assert_eq!(secs(totals.active), 30);
        assert_eq!(secs(totals.waiting.user), 7);
        assert_eq!(secs(totals.waiting.stopped), 1);
        assert_eq!(secs(totals.waiting.queue), 2);
    }

    #[test]
    fn the_rework_share_is_relative_to_the_step_cost_of_the_launched_workflows_only() {
        let mut one = launched(110, WorkflowStatus::Done);
        one.cost = CostSum::recorded(6.0);
        one.rework_cost = Some(CostSum::recorded(1.0));
        let mut two = launched(120, WorkflowStatus::Done);
        two.cost = CostSum::recorded(2.0);
        two.rework_cost = Some(CostSum::recorded(1.0));
        // Costly, but launched before: not in the base.
        let mut before = launched(50, WorkflowStatus::Done);
        before.cost = CostSum::recorded(1000.0);
        before.rework_cost = Some(CostSum::recorded(1000.0));

        let totals = period_workflows(&[one, two, before], t(100), t(200));

        assert_eq!(usd(totals.cost), 8.0);
        assert_eq!(usd(totals.rework_cost.unwrap()), 2.0);
        assert_eq!(totals.rework_share(), Some(0.25));
    }

    #[test]
    fn the_rework_share_is_unknown_without_a_step_cost() {
        let none = period_workflows(&[], t(100), t(200));
        let free = period_workflows(&[launched(110, WorkflowStatus::Done)], t(100), t(200));

        assert_eq!(none.rework_share(), None);
        assert_eq!(free.rework_share(), None);
        assert_eq!(usd(free.rework_cost.unwrap()), 0.0);
    }

    #[test]
    fn the_rework_cost_is_not_recorded_as_soon_as_one_launched_workflow_has_none() {
        let mut unrecorded = launched(110, WorkflowStatus::Done);
        unrecorded.cost = CostSum::recorded(1.0);
        unrecorded.rework_cost = None;
        let mut recorded = launched(120, WorkflowStatus::Done);
        recorded.cost = CostSum::recorded(1.0);
        recorded.rework_cost = Some(CostSum::recorded(0.5));

        let totals = period_workflows(&[recorded, unrecorded], t(100), t(200));

        assert_eq!(totals.rework_cost, None);
        assert_eq!(totals.rework_share(), None);
        assert_eq!(usd(totals.cost), 2.0);
    }

    // --- Cache rewrites (7d, spec #504)

    /// A call of `model-a` at `at` seconds with `cache_read` tokens read and
    /// `rest` tokens of fresh input: a Context size of their sum.
    fn sized(at: i64, cache_read: u64, rest: u64) -> LlmCallUsage {
        LlmCallUsage {
            started_at: Some(t(at)),
            ended_at: Some(t(at + 1)),
            ..model_call("model-a", usage(rest, 0, cache_read, 0))
        }
    }

    fn named(name: &str, start: i64, end: i64) -> ToolSpan {
        ToolSpan {
            name: name.to_string(),
            started_at: Some(t(start)),
            ended_at: Some(t(end)),
        }
    }

    fn wait(state: UnitState, start: i64, end: i64) -> StateInterval {
        StateInterval {
            state,
            started_at: t(start),
            ended_at: Some(t(end)),
        }
    }

    const MINUTE: i64 = 60;

    /// The rewrites of one agent in a unit that is not interactive, with
    /// the OpenCode Cache lifetime (5 minutes).
    fn rewrites_of(
        calls: Vec<LlmCallUsage>,
        tools: &[ToolSpan],
        states: &[StateInterval],
        interactive: bool,
    ) -> Vec<CacheRewrite> {
        let history = history();
        find_cache_rewrites(
            &[calls],
            tools,
            states,
            &history,
            &RewriteContext {
                lifetime: cache_lifetime(SourceKind::OpenCode),
                interactive,
            },
        )
    }

    /// A first call of 1000 tokens then one `gap` seconds later reading
    /// `cache_read` of its 1000 tokens.
    fn pair(gap: i64, cache_read: u64) -> Vec<LlmCallUsage> {
        vec![sized(0, 1000, 0), sized(gap, cache_read, 1000 - cache_read)]
    }

    fn cause_of(
        gap: i64,
        tools: &[ToolSpan],
        states: &[StateInterval],
        interactive: bool,
    ) -> (RewriteCause, Option<String>) {
        let rewrites = rewrites_of(pair(gap, 0), tools, states, interactive);
        assert_eq!(rewrites.len(), 1);
        (rewrites[0].cause, rewrites[0].tool.clone())
    }

    #[test]
    fn a_call_reading_just_under_60_percent_is_a_rewrite_and_at_60_is_not() {
        assert_eq!(rewrites_of(pair(10, 599), &[], &[], false).len(), 1);
        assert_eq!(rewrites_of(pair(10, 600), &[], &[], false).len(), 0);
    }

    #[test]
    fn a_rewrite_counts_the_tokens_written_again_at_the_price_difference() {
        let rewrites = rewrites_of(pair(10, 200), &[], &[], false);

        // 1000 - 200 tokens at (write 2.0 - read 0.5).
        assert_eq!(rewrites[0].tokens, 800);
        assert_eq!(usd(rewrites[0].cost), 800.0 * 1.5);
    }

    #[test]
    fn a_rewrite_costs_the_price_difference_even_when_the_source_recorded_a_cost() {
        let mut calls = pair(10, 0);
        calls[1] = billed(calls[1].clone(), 999.0, None);

        let rewrites = rewrites_of(calls, &[], &[], false);

        assert_eq!(usd(rewrites[0].cost), 1000.0 * 1.5);
    }

    #[test]
    fn a_rewrite_on_a_model_the_history_does_not_know_is_an_unknown_cost() {
        let mut calls = pair(10, 0);
        for call in &mut calls {
            call.model = Some("mystery".to_string());
        }

        let rewrites = rewrites_of(calls, &[], &[], false);

        assert_eq!(rewrites.len(), 1);
        assert_eq!(rewrites[0].cost.usd(), None);
        assert_eq!(rewrites[0].cost.unknown_calls, 1);
    }

    #[test]
    fn a_context_that_shrinks_is_a_compaction_not_a_rewrite() {
        let calls = vec![sized(0, 1000, 0), sized(10, 0, 999)];
        assert!(rewrites_of(calls, &[], &[], false).is_empty());
    }

    #[test]
    fn a_model_change_is_not_a_rewrite() {
        let mut calls = pair(10, 0);
        calls[1].model = Some("model-b".to_string());
        assert!(rewrites_of(calls, &[], &[], false).is_empty());
    }

    #[test]
    fn the_first_call_of_an_agent_is_never_a_rewrite() {
        assert!(rewrites_of(vec![sized(0, 0, 1000)], &[], &[], false).is_empty());
    }

    #[test]
    fn zero_size_and_synthetic_calls_are_skipped_not_compared() {
        let mut synthetic = sized(5, 0, 5000);
        synthetic.model = Some(SYNTHETIC_MODEL.to_string());
        let calls = vec![
            sized(0, 1000, 0),
            sized(3, 0, 0),
            synthetic,
            sized(10, 1000, 0),
        ];
        assert!(rewrites_of(calls, &[], &[], false).is_empty());
    }

    #[test]
    fn each_agent_is_compared_with_its_own_previous_call() {
        let history = history();
        let main = vec![sized(0, 1000, 0), sized(10, 1000, 0)];
        let sub = vec![sized(5, 0, 1000), sized(15, 1000, 0)];
        let rewrites = find_cache_rewrites(
            &[main, sub],
            &[],
            &[],
            &history,
            &RewriteContext {
                lifetime: CACHE_LIFETIME_SHORT,
                interactive: false,
            },
        );
        assert!(rewrites.is_empty());
    }

    #[test]
    fn a_wait_for_the_user_in_the_gap_is_the_user_cause() {
        for waiting in [UnitState::User, UnitState::Gate, UnitState::Stopped] {
            let states = [wait(waiting, 100, 200)];
            assert_eq!(
                cause_of(10 * MINUTE, &[], &states, false).0,
                RewriteCause::User,
                "{waiting:?}"
            );
        }
        // Queue is not a user cause: the gap is past the lifetime.
        let queued = [wait(UnitState::Queue, 100, 200)];
        assert_eq!(
            cause_of(10 * MINUTE, &[], &queued, false).0,
            RewriteCause::Expired
        );
        // A user interval after the gap is no cause either.
        let later = [wait(UnitState::User, 2000, 3000)];
        assert_eq!(
            cause_of(10 * MINUTE, &[], &later, false).0,
            RewriteCause::Expired
        );
    }

    #[test]
    fn a_question_tool_is_the_user_cause() {
        for name in ["question", "AskUserQuestion", "ask"] {
            let tools = [named(name, 10, 20 * MINUTE)];
            assert_eq!(
                cause_of(30 * MINUTE, &tools, &[], false).0,
                RewriteCause::User,
                "{name}"
            );
        }
    }

    #[test]
    fn in_an_interactive_unit_a_non_shell_tool_is_the_user_cause_and_a_shell_tool_the_tool() {
        let edit = [named("edit", 10, 20 * MINUTE)];
        assert_eq!(
            cause_of(30 * MINUTE, &edit, &[], true).0,
            RewriteCause::User
        );
        // The same tool in an unattended unit is the tool.
        assert_eq!(
            cause_of(30 * MINUTE, &edit, &[], false),
            (RewriteCause::Tool, Some("edit".to_string()))
        );
        for shell in ["bash", "Bash", "shell"] {
            let tools = [named(shell, 10, 20 * MINUTE)];
            assert_eq!(
                cause_of(30 * MINUTE, &tools, &[], true),
                (RewriteCause::Tool, Some(shell.to_string()))
            );
        }
    }

    #[test]
    fn an_interactive_gap_without_a_tool_is_not_blamed_on_the_user() {
        assert_eq!(
            cause_of(30 * MINUTE, &[], &[], true),
            (RewriteCause::Expired, None)
        );
        assert_eq!(
            cause_of(2 * MINUTE, &[], &[], true),
            (RewriteCause::Unknown, None)
        );
    }

    #[test]
    fn the_longest_tool_of_the_gap_is_the_one_named() {
        let tools = [
            named("grep", 10, 20),
            named("bash", 30, 30 + 8 * MINUTE),
            named("read", 600, 700),
            // Outside the gap, and longer.
            named("build", 40 * MINUTE, 80 * MINUTE),
        ];
        assert_eq!(
            cause_of(20 * MINUTE, &tools, &[], false),
            (RewriteCause::Tool, Some("bash".to_string()))
        );
    }

    #[test]
    fn a_gap_past_the_lifetime_with_no_long_tool_is_expired() {
        assert_eq!(
            cause_of(10 * MINUTE, &[], &[], false).0,
            RewriteCause::Expired
        );
        let short = [named("bash", 10, 100)];
        assert_eq!(
            cause_of(10 * MINUTE, &short, &[], false).0,
            RewriteCause::Expired
        );
        // A tool with no end is ignored.
        let open = [ToolSpan {
            name: "bash".to_string(),
            started_at: Some(t(10)),
            ended_at: None,
        }];
        assert_eq!(
            cause_of(10 * MINUTE, &open, &[], false).0,
            RewriteCause::Expired
        );
    }

    #[test]
    fn a_gap_within_the_lifetime_is_unknown() {
        assert_eq!(
            cause_of(4 * MINUTE, &[], &[], false).0,
            RewriteCause::Unknown
        );
        assert_eq!(
            cause_of(5 * MINUTE, &[], &[], false).0,
            RewriteCause::Unknown
        );
    }

    #[test]
    fn a_gap_with_a_missing_date_is_unknown() {
        let mut calls = pair(10 * MINUTE, 0);
        calls[1].started_at = None;
        calls[1].ended_at = None;
        assert_eq!(
            rewrites_of(calls, &[], &[], false)[0].cause,
            RewriteCause::Unknown
        );
    }

    #[test]
    fn the_cache_lifetime_depends_on_the_source() {
        assert_eq!(cache_lifetime(SourceKind::OpenCode), TimeDelta::minutes(5));
        assert_eq!(cache_lifetime(SourceKind::ClaudeCode), TimeDelta::hours(1));
        assert_eq!(cache_lifetime(SourceKind::OhMyPi), TimeDelta::hours(1));
        assert_eq!(cache_lifetime(SourceKind::Copilot), TimeDelta::minutes(30));
    }

    #[test]
    fn a_20_minute_gap_expires_the_cache_of_opencode_but_not_of_claude_code() {
        let history = history();
        let calls = [pair(20 * MINUTE, 0)];
        let cause = |source| {
            find_cache_rewrites(
                &calls,
                &[],
                &[],
                &history,
                &RewriteContext {
                    lifetime: cache_lifetime(source),
                    interactive: false,
                },
            )[0]
            .cause
        };
        assert_eq!(cause(SourceKind::OpenCode), RewriteCause::Expired);
        assert_eq!(cause(SourceKind::ClaudeCode), RewriteCause::Unknown);
    }

    #[test]
    fn rewrite_stats_break_down_by_cause_and_tool_and_merge() {
        let mut calls = vec![sized(0, 1000, 0)];
        // user (gap in a user wait), tool bash, tool bash, expired, unknown.
        let mut at = 0;
        let mut tools = Vec::new();
        let mut states = Vec::new();
        for gap in [
            ("user", 10 * MINUTE),
            ("bash", 10 * MINUTE),
            ("bash", 10 * MINUTE),
            ("expired", 10 * MINUTE),
            ("unknown", MINUTE),
        ] {
            let end = at + gap.1;
            match gap.0 {
                "user" => states.push(wait(UnitState::User, at + 1, end - 1)),
                "bash" => tools.push(named("bash", at + 1, end - 1)),
                _ => {}
            }
            calls.push(sized(end, 0, 1000));
            // The next call reads everything again, so only the gap's call
            // is a rewrite; then the cache is rewritten again below.
            at = end + 2;
            calls.push(sized(at, 1000, 0));
        }

        let stats = RewriteStats::of(&rewrites_of(calls, &tools, &states, false));

        let by_cause: Vec<(RewriteCause, u32)> = stats
            .by_cause
            .iter()
            .map(|(cause, totals)| (*cause, totals.count))
            .collect();
        assert_eq!(
            by_cause,
            vec![
                (RewriteCause::User, 1),
                (RewriteCause::Tool, 2),
                (RewriteCause::Expired, 1),
                (RewriteCause::Unknown, 1),
            ]
        );
        assert_eq!(stats.total.count, 5);
        assert_eq!(stats.total.tokens, 5000);
        assert_eq!(usd(stats.total.cost), 5000.0 * 1.5);
        assert_eq!(stats.by_tool.len(), 1);
        assert_eq!(stats.by_tool[0].0, "bash");
        assert_eq!(stats.by_tool[0].1.count, 2);

        let mut merged = stats.clone();
        merged.merge(&stats);
        assert_eq!(merged.total.count, 10);
        assert_eq!(merged.by_tool[0].1.tokens, 4000);
        assert_eq!(merged.by_cause[2].1.count, 2);
    }

    // --- By Agent kind (7d, spec #504)

    fn call_on(model: &str, at: i64, cache_read: u64, rest: u64) -> LlmCallUsage {
        LlmCallUsage {
            model: Some(model.to_string()),
            ..sized(at, cache_read, rest)
        }
    }

    fn kinds_of(kinds: &[AgentKind], calls: Vec<Vec<LlmCallUsage>>) -> Vec<AgentKindStats> {
        let history = history();
        let found = find_cache_rewrites(
            &calls,
            &[],
            &[],
            &history,
            &RewriteContext {
                lifetime: CACHE_LIFETIME_SHORT,
                interactive: false,
            },
        );
        agent_kind_stats(kinds, &calls, &found, &history)
    }

    fn typed(name: &str) -> AgentKind {
        AgentKind::Type(name.to_string())
    }

    fn labels(rows: &[AgentKindStats]) -> Vec<(&str, Option<&str>)> {
        rows.iter()
            .map(|row| (row.kind.label(), row.model.as_deref()))
            .collect()
    }

    #[test]
    fn the_agent_kind_is_main_for_a_root_its_own_type_for_a_subagent_and_untyped_without_one() {
        assert_eq!(AgentKind::of(None, Some("explore")), AgentKind::Main);
        assert_eq!(AgentKind::of(Some("a"), Some("explore")), typed("explore"));
        assert_eq!(AgentKind::of(Some("a"), None), AgentKind::Untyped);
        assert_eq!(AgentKind::of(Some("a"), Some("")), AgentKind::Untyped);
    }

    #[test]
    fn rows_are_main_first_then_types_alphabetically_then_untyped() {
        let calls = |at| vec![call_on("model-a", at, 0, 100)];
        let rows = kinds_of(
            &[
                AgentKind::Untyped,
                typed("general"),
                AgentKind::Main,
                typed("explore"),
            ],
            vec![calls(0), calls(1), calls(2), calls(3)],
        );

        assert_eq!(
            labels(&rows),
            vec![
                ("Main agent", Some("model-a")),
                ("explore", Some("model-a")),
                ("general", Some("model-a")),
                ("untyped", Some("model-a")),
            ]
        );
    }

    #[test]
    fn a_nested_subagent_counts_under_its_own_type_and_agents_of_a_type_add_up() {
        let calls = |at| {
            vec![
                call_on("model-a", at, 0, 100),
                call_on("model-a", at + 1, 100, 0),
            ]
        };
        let rows = kinds_of(
            &[AgentKind::Main, typed("explore"), typed("explore")],
            vec![calls(0), calls(10), calls(20)],
        );

        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].kind, typed("explore"));
        assert_eq!(rows[1].agents, 2);
        assert_eq!(rows[1].llm_calls, 4);
        assert_eq!(rows[0].agents, 1);
    }

    #[test]
    fn a_kind_that_used_two_models_has_a_row_per_model_and_the_agent_counts_in_each() {
        let rows = kinds_of(
            &[AgentKind::Main],
            vec![vec![
                call_on("model-b", 0, 0, 100),
                call_on("model-a", 1, 0, 100),
                call_on("model-a", 2, 0, 100),
            ]],
        );

        assert_eq!(
            labels(&rows),
            vec![
                ("Main agent", Some("model-a")),
                ("Main agent", Some("model-b"))
            ]
        );
        assert_eq!((rows[0].agents, rows[0].llm_calls), (1, 2));
        assert_eq!((rows[1].agents, rows[1].llm_calls), (1, 1));
        // 100 input tokens at 1.0 on model-a, at 2.0 on model-b.
        assert_eq!(usd(rows[0].cost), 200.0);
        assert_eq!(usd(rows[1].cost), 200.0);
    }

    #[test]
    fn the_average_context_counts_sized_calls_only_and_is_none_without_one() {
        let mut synthetic = call_on("model-a", 3, 0, 9000);
        synthetic.model = Some(SYNTHETIC_MODEL.to_string());
        let rows = kinds_of(
            &[AgentKind::Main, typed("explore")],
            vec![
                vec![
                    call_on("model-a", 0, 0, 100),
                    call_on("model-a", 1, 0, 0),
                    call_on("model-a", 2, 0, 301),
                    synthetic,
                ],
                vec![call_on("model-a", 4, 0, 0)],
            ],
        );

        assert_eq!(rows[0].avg_context(), Some(201));
        assert_eq!(rows[0].llm_calls, 3);
        assert_eq!(rows[1].avg_context(), None);
    }

    #[test]
    fn a_unit_with_no_session_has_a_main_agent_row_with_nothing_in_it() {
        let row = AgentKindStats::main_agent_without_session();

        assert_eq!(row.kind, AgentKind::Main);
        assert_eq!(row.model, None);
        assert_eq!((row.agents, row.llm_calls, row.rewrites), (0, 0, 0));
        assert_eq!(row.avg_context(), None);
        assert_eq!(row.cost.usd(), Some(0.0));
        assert_eq!(row.share_of(&CostSum::recorded(0.0)), None);
    }

    #[test]
    fn an_agent_with_no_call_still_shows_its_kind_with_no_model() {
        let rows = kinds_of(&[AgentKind::Main], vec![vec![]]);

        assert_eq!(labels(&rows), vec![("Main agent", None)]);
        assert_eq!((rows[0].agents, rows[0].llm_calls), (1, 0));
    }

    #[test]
    fn the_share_of_the_step_cost_is_none_for_a_zero_or_unknown_total_or_row() {
        let rows = kinds_of(
            &[AgentKind::Main],
            vec![vec![call_on("model-a", 0, 0, 100)]],
        );
        let row = &rows[0];

        assert_eq!(row.share_of(&CostSum::estimated(400.0)), Some(0.25));
        assert_eq!(row.share_of(&CostSum::estimated(0.0)), None);
        assert_eq!(row.share_of(&CostSum::default()), None);

        let unknown = kinds_of(
            &[AgentKind::Main],
            vec![vec![call_on("mystery", 0, 0, 100)]],
        );
        assert_eq!(unknown[0].cost.usd(), None);
        assert_eq!(unknown[0].share_of(&CostSum::estimated(400.0)), None);
    }

    #[test]
    fn a_row_counts_the_cache_rewrites_of_its_agents_on_its_model() {
        let rewriting = vec![
            call_on("model-a", 0, 1000, 0),
            call_on("model-a", 10, 0, 1000),
        ];
        let calm = vec![
            call_on("model-a", 5, 1000, 0),
            call_on("model-a", 15, 1000, 0),
        ];
        let rows = kinds_of(&[AgentKind::Main, typed("explore")], vec![rewriting, calm]);

        assert_eq!((rows[0].kind.label(), rows[0].rewrites), ("Main agent", 1));
        assert_eq!((rows[1].kind.label(), rows[1].rewrites), ("explore", 0));
    }

    #[test]
    fn merging_sums_the_rows_of_the_same_kind_and_model_and_keeps_the_order() {
        let session = |at| {
            kinds_of(
                &[AgentKind::Main, typed("explore")],
                vec![
                    vec![call_on("model-a", at, 0, 100)],
                    vec![call_on("model-a", at + 1, 0, 300)],
                ],
            )
        };
        let mut rows = session(0);
        let other = kinds_of(&[typed("build")], vec![vec![call_on("model-a", 9, 0, 50)]]);
        merge_agent_kinds(&mut rows, &session(10));
        merge_agent_kinds(&mut rows, &other);

        assert_eq!(
            labels(&rows),
            vec![
                ("Main agent", Some("model-a")),
                ("build", Some("model-a")),
                ("explore", Some("model-a")),
            ]
        );
        assert_eq!((rows[0].agents, rows[0].llm_calls), (2, 2));
        assert_eq!(rows[2].avg_context(), Some(300));
        assert_eq!(usd(rows[2].cost), 600.0);
    }
}
