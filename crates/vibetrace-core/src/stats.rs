//! Pure statistics over parsed sessions (spec #214): no I/O, no clock.

use chrono::{DateTime, TimeDelta, Utc};

use crate::model::{Agent, LlmCallUsage, SYNTHETIC_MODEL, Session, Usage};
use crate::pricing::{CostSum, KindCosts, PriceHistory, call_costs, call_kind_costs};

/// A closed span of time, `(start, end)`.
pub type Interval = (DateTime<Utc>, DateTime<Utc>);

/// An agent's activity intervals (spec #214, ADR 0019): each LLM call from
/// its start to its end, each Tool call from the call to its result. A
/// Tool call without a result lasts up to the agent's last timestamp,
/// never beyond; a call or tool missing a date, or ending before it
/// starts, adds nothing.
pub fn agent_intervals(agent: &Agent) -> Vec<Interval> {
    let mut intervals = Vec::new();
    for call in &agent.calls {
        if let (Some(start), Some(end)) = (call.started_at, call.ended_at) {
            intervals.push((start, end));
        }
    }
    for tool in &agent.tool_calls {
        let Some(start) = tool.started_at else {
            continue;
        };
        if let Some(end) = tool.ended_at.or(agent.ended_at) {
            intervals.push((start, end));
        }
    }
    intervals.retain(|(start, end)| start < end);
    intervals
}

/// The length of the union of `intervals`, overlaps counted once, clipped
/// to `window` when there is one.
pub fn union_length(intervals: &[Interval], window: Option<Interval>) -> TimeDelta {
    let mut clipped: Vec<Interval> = intervals
        .iter()
        .map(|&(start, end)| match window {
            Some((from, to)) => (start.max(from), end.min(to)),
            None => (start, end),
        })
        .filter(|(start, end)| start < end)
        .collect();
    clipped.sort();

    let mut total = TimeDelta::zero();
    // The union built so far, its last interval still open to growth.
    let mut current: Option<Interval> = None;
    for (start, end) in clipped {
        match current {
            Some((from, to)) if start <= to => current = Some((from, to.max(end))),
            Some((from, to)) => {
                total += to - from;
                current = Some((start, end));
            }
            None => current = Some((start, end)),
        }
    }
    if let Some((from, to)) = current {
        total += to - from;
    }
    total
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
        }
        stats
    }

    /// Adds `other`'s calls to these.
    pub fn merge(&mut self, other: &CallsStats) {
        self.cost += other.cost;
        self.cost_by_kind += other.cost_by_kind;
        self.cache_read += other.cache_read;
        self.prompt += other.prompt;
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
        (self.prompt > 0).then(|| self.cache_read as f64 / self.prompt as f64)
    }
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
}
