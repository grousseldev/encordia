//! Text rendering of a session as a tree, for the `inspect` command.

use std::fmt::Write;

use vibetrace_core::pricing::{CostResolution, PriceTable, resolve_cost, session_total_cost};
use vibetrace_core::stats;
use vibetrace_core::{Agent, Session, Usage};

pub fn tree(session: &Session, prices: Option<&PriceTable>) -> String {
    let mut out = String::new();
    let cwd = session.cwd.as_deref().unwrap_or("?");
    let _ = writeln!(out, "session {} · {:?} · {cwd}", session.id, session.source);

    if let Some(main) = session.main_agent() {
        let _ = writeln!(out, "{}", agent_line(main, "main", prices));
        render_children(session, &main.id, "", prices, &mut out);
    }

    let total = session.total_usage();
    let _ = write!(out, "\ntotal · {}", usage(&total));
    // Agents can use different models, so the total is the sum of each
    // agent's resolved cost (ADR 0002): an unknown-cost agent counts as 0.
    let resolutions: Vec<CostResolution> = session
        .agents
        .iter()
        .map(|a| {
            resolve_cost(
                a.recorded_cost,
                a.model.as_deref(),
                a.provider.as_deref(),
                &a.usage,
                prices,
            )
        })
        .collect();
    match session_total_cost(&resolutions) {
        CostResolution::Unknown => out.push_str(" · $?"),
        CostResolution::Estimated(total_cost) => {
            let _ = write!(out, " · ~${total_cost:.4}");
        }
        CostResolution::Recorded(total_cost) => {
            let _ = write!(out, " · ${total_cost:.4}");
        }
    }
    out.push('\n');

    if !session.issues.is_empty() {
        let first = &session.issues[0];
        let _ = writeln!(
            out,
            "\n{} line(s) could not be parsed (first: {}:{}: {})",
            session.issues.len(),
            first.file,
            first.line,
            first.message
        );
    }
    out
}

fn render_children(
    session: &Session,
    parent_id: &str,
    indent: &str,
    prices: Option<&PriceTable>,
    out: &mut String,
) {
    let children = session.children_of(parent_id);
    for (i, child) in children.iter().enumerate() {
        let last = i + 1 == children.len();
        let branch = if last { "└─ " } else { "├─ " };
        let kind = child.agent_type.as_deref().unwrap_or("subagent");
        let label = match &child.description {
            Some(description) => format!("{kind}: {description}"),
            None => kind.to_string(),
        };
        let _ = writeln!(out, "{indent}{branch}{}", agent_line(child, &label, prices));
        let next_indent = format!("{indent}{}", if last { "   " } else { "│  " });
        render_children(session, &child.id, &next_indent, prices, out);
    }
}

fn agent_line(agent: &Agent, label: &str, prices: Option<&PriceTable>) -> String {
    let model = agent.model.as_deref().unwrap_or("?");
    let errors = agent.tool_calls.iter().filter(|t| t.is_error).count();
    // Active time (ADR 0019) replaces the first-to-last span as the
    // duration; the span stays next to it.
    let active = format_duration(stats::agent_active_time(agent).num_seconds());
    let span = agent
        .duration()
        .map(|d| format_duration(d.num_seconds()))
        .unwrap_or_else(|| "?".into());

    let mut line = format!(
        "{} [{label}] {model} · {} LLM call(s) · {} tool call(s)",
        short_id(&agent.id),
        agent.llm_calls,
        agent.tool_calls.len(),
    );
    if errors > 0 {
        let _ = write!(line, " ({errors} failed)");
    }
    let _ = write!(
        line,
        " · active {active} / span {span} · {}",
        usage(&agent.usage)
    );
    if let Some(context) = &agent.context {
        let _ = write!(line, " · ctx {}", compact(context.tokens));
        // The window is that of the model of the last call, not of the
        // agent, and never stored: read from the table now.
        let window = context
            .model
            .as_deref()
            .zip(prices)
            .and_then(|(model, table)| table.context_window(model, context.provider.as_deref()));
        if let Some(window) = window {
            let percent = (context.tokens as f64 * 100.0 / window as f64).round();
            let _ = write!(line, "/{} {percent}%", compact(window));
        }
    }
    match resolve_cost(
        agent.recorded_cost,
        agent.model.as_deref(),
        agent.provider.as_deref(),
        &agent.usage,
        prices,
    ) {
        CostResolution::Recorded(cost) => {
            let _ = write!(line, " · ${cost:.4}");
        }
        CostResolution::Estimated(cost) => {
            let _ = write!(line, " · ~${cost:.4}");
        }
        CostResolution::Unknown => line.push_str(" · $?"),
    }
    line
}

fn usage(u: &Usage) -> String {
    format!(
        "in {} · out {} · cache read {} · cache write {}",
        compact(u.input),
        compact(u.output),
        compact(u.cache_read),
        compact(u.cache_write)
    )
}

fn short_id(id: &str) -> &str {
    // Only hex/UUID-style ids (hex digits and dashes) are shortened: they
    // are long and unreadable in full. Other ids (e.g. omp's dotted
    // subagent ids like `DemoSubagent.NestedChild`) carry meaning in every
    // character, so they are always shown in full.
    // A hex-like id is pure ASCII, so slicing its first 8 bytes is safe.
    let is_hex_like = id.chars().all(|c| c == '-' || c.is_ascii_hexdigit());
    if id.len() > 8 && is_hex_like {
        &id[..8]
    } else {
        id
    }
}

fn compact(n: u64) -> String {
    match n {
        0..1_000 => n.to_string(),
        1_000..1_000_000 => format!("{:.1}k", n as f64 / 1_000.0),
        _ => format!("{:.1}M", n as f64 / 1_000_000.0),
    }
}

fn format_duration(seconds: i64) -> String {
    match seconds {
        s if s < 60 => format!("{s}s"),
        s if s < 3600 => format!("{}m{:02}s", s / 60, s % 60),
        s => format!("{}h{:02}m", s / 3600, (s % 3600) / 60),
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use vibetrace_core::SourceAdapter;
    use vibetrace_core::claude_code::ClaudeCodeAdapter;
    use vibetrace_core::model::Session;
    use vibetrace_core::omp::OmpAdapter;
    use vibetrace_core::pricing::PriceTable;

    use super::tree;

    /// The synthetic Claude Code session: a sonnet main agent (Context size
    /// 19308) and two haiku subagents (4100 and 800).
    fn claude_code_fixture() -> Session {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(
            "../../fixtures/claude-code/projects/-Users-demo-code-demo-app/0f6c2a4e-1111-4c2b-9d3e-5a6b7c8d9e0f.jsonl",
        );
        ClaudeCodeAdapter.load_session(&path).unwrap()
    }

    #[test]
    fn renders_the_omp_fixture_tree() {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(
            "../../fixtures/omp/sessions/-Users-demo-code-omp-app/2026-09-20T10-00-00-000Z_01a0d900-1a2b-7000-8000-0a0b0c0d0e0f.jsonl",
        );
        let session = OmpAdapter.load_session(&path).unwrap();

        insta::assert_snapshot!(tree(&session, None));
    }

    #[test]
    fn renders_the_claude_code_fixture_tree() {
        let session = claude_code_fixture();

        insta::assert_snapshot!(tree(&session, None));
    }

    #[test]
    fn an_agent_line_shows_its_context_size_only_when_it_has_one() {
        let mut session = claude_code_fixture();
        session.agents[1].context = None;

        let text = tree(&session, None);
        let lines: Vec<&str> = text.lines().collect();

        assert!(lines[1].contains(" · ctx 19.3k"), "{}", lines[1]);
        assert!(!lines[2].contains("ctx"), "{}", lines[2]);
        assert!(lines[3].contains(" · ctx 800"), "{}", lines[3]);
    }

    #[test]
    fn an_agent_line_shows_its_context_size_against_the_models_window() {
        let session = claude_code_fixture();
        // The window follows the model of the agent's last call; the
        // haiku subagents are not in this table.
        let prices = PriceTable::from_litellm_json(
            r#"{"claude-sonnet-4-5-20250929": {"max_input_tokens": 200000}}"#,
        )
        .unwrap();

        let with_window = tree(&session, Some(&prices));
        let lines: Vec<&str> = with_window.lines().collect();
        // 19308 / 200000 = 9.65%, rounded to 10.
        assert!(
            lines[1].contains(" · ctx 19.3k/200.0k 10% · "),
            "{}",
            lines[1]
        );
        assert!(lines[2].contains(" · ctx 4.1k · "), "{}", lines[2]);

        let without_table = tree(&session, None);
        assert!(
            without_table
                .lines()
                .nth(1)
                .unwrap()
                .contains(" · ctx 19.3k · ")
        );
    }

    #[test]
    fn the_context_percentage_is_never_capped() {
        let session = claude_code_fixture();
        let prices = PriceTable::from_litellm_json(
            r#"{"claude-sonnet-4-5-20250929": {"max_input_tokens": 10000}}"#,
        )
        .unwrap();

        let text = tree(&session, Some(&prices));
        // 19308 / 10000 = 193%.
        assert!(
            text.lines()
                .nth(1)
                .unwrap()
                .contains(" · ctx 19.3k/10.0k 193% · ")
        );
    }

    /// The line of the only subagent of a `calls` fixture, woken up twice
    /// by its parent, three hours apart.
    fn woken_subagent_line(session: &Session) -> String {
        let text = tree(session, None);
        text.lines().nth(2).expect("the subagent line").to_string()
    }

    #[test]
    fn a_claude_code_subagent_woken_up_twice_shows_its_active_time_below_its_span() {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(
            "../../fixtures/calls/claude-code/projects/-Users-demo-code-calls-app/ca110003-0000-4000-8000-000000000003.jsonl",
        );
        let session = ClaudeCodeAdapter.load_session(&path).unwrap();
        let line = woken_subagent_line(&session);

        // 11:00:05 to 11:00:30 and 14:00:05 to 14:00:50, 3h00m apart.
        assert!(line.contains(" · active 1m10s / span 3h00m · "), "{line}");
    }

    #[test]
    fn an_omp_subagent_woken_up_twice_shows_its_active_time_below_its_span() {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(
            "../../fixtures/calls/omp/sessions/-Users-demo-code-calls-app/2026-10-01T11-00-00-000Z_01a0d9c3-0000-7000-8000-000000000003.jsonl",
        );
        let session = OmpAdapter.load_session(&path).unwrap();
        let line = woken_subagent_line(&session);

        // Calls 11:00:07-10 and 13-30, a tool 10-12, then the same again
        // at 14:00 (6-20, 20-25, 26-50): 22s + 43s.
        assert!(line.contains(" · active 1m05s / span 3h00m · "), "{line}");
    }
}
