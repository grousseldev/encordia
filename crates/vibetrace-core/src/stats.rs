//! Pure statistics over parsed sessions (spec #214): no I/O, no clock.

use chrono::{DateTime, TimeDelta, Utc};

use crate::model::{Agent, Session};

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
}
