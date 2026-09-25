//! Text rendering of a session as a tree, for the `inspect` command.

use std::fmt::Write;

use vibetrace_core::pricing::PriceTable;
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
    if let Some(prices) = prices {
        // Agents can use different models, so the total cost is the sum of
        // each agent's cost (agents with an unknown model count as 0).
        let cost: f64 = session
            .agents
            .iter()
            .filter_map(|a| prices.cost(a.model.as_deref()?, &a.usage))
            .sum();
        let _ = write!(out, " · ${cost:.4}");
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
    let duration = agent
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
    let _ = write!(line, " · {duration} · {}", usage(&agent.usage));
    if let Some(prices) = prices {
        match agent
            .model
            .as_deref()
            .and_then(|m| prices.cost(m, &agent.usage))
        {
            Some(cost) => {
                let _ = write!(line, " · ${cost:.4}");
            }
            None => line.push_str(" · $? (model not in price table)"),
        }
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
    // Ids are ASCII (uuids / hex), so slicing on bytes is safe here.
    if id.len() > 8 && id.is_ascii() {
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
