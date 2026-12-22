//! The HTTP API and Server-Sent Events stream (spec #39, #63): an axum
//! [`Router`] over the Archive. Reads (`GET /api/sessions`,
//! `GET /api/sessions/{source}/{session_id}`, `GET /api/projects` and
//! `GET /api/projects/{project_id}`) go through a fresh read-only
//! connection per request (see [`archive::open_read_only`], inside
//! `spawn_blocking`). The only writes, `POST /api/projects` (declare) and
//! `PATCH /api/projects/{project_id}` (hide), go through the writer
//! thread's request channel ([`crate::writer::WriterRequest`]), never a
//! connection of their own. `GET /api/projects/{project_id}/templates`
//! (and `.../{name}`) read the project's repository on disk at each
//! request ([`crate::template`]), never the Archive. `GET /api/events`
//! streams every [`archive::SessionChange`] the writer thread publishes, as
//! Server-Sent Events, ending on the shared shutdown signal or when the
//! broadcast channel closes. `Command::Serve` (`main.rs`) builds
//! [`AppState`] and calls [`router`]; tests call the same function with
//! a hand-built state, no TCP. Every `/api` route sits behind the
//! security layer ([`crate::security`]): `Host`/`Origin` checks and the
//! access token (ADR 0004).

use std::collections::{BTreeMap, HashMap};
use std::convert::Infallible;
use std::path::PathBuf;
use std::sync::Arc;

use axum::extract::rejection::QueryRejection;
use axum::extract::ws::WebSocketUpgrade;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use encordia_core::diff::{self, DiffOverlap, DiffState, DirectoryDiffBase, FileDiff, StepDiff};
use encordia_core::execution::{
    self, ConflictResolutionState, StepStatus, StopReason, WaitingFor, WorkflowStatus,
};
use encordia_core::model::LlmCallUsage;
use encordia_core::pricing::{CostKind, CostSum, KindCosts, PriceHistory};
use encordia_core::stats::{self, CallsStats};
use encordia_core::subscription::{SubscriptionChange, SubscriptionRow};
use encordia_core::workflow::{
    self, Item, Step, Template, TemplateError, TemplateWarning, WorkflowInput,
};
use encordia_core::{Agent, Session, SourceKind, TimelineEntry, Usage};
use serde::{Deserialize, Serialize};
use tokio::sync::{broadcast, mpsc, watch};
use tokio_stream::wrappers::ReceiverStream;

mod triggers;

use crate::archive::{self, SessionReadOutcome, SessionSummary};
use crate::directory_diff;
use crate::launch::{self, LaunchContext, LaunchPlace, LaunchRefusal, LaunchRequest};
use crate::project;
use crate::project_context;
use crate::repository;
use crate::session_worktree;
use crate::template::{self, TemplateOrigin, TemplateReport};
use crate::terminal::{self, Terminals};
use crate::workflows::{self, Workflows};
use crate::worktree;
use crate::worktree_removal;
use crate::writer::WriterRequest;

/// What every handler needs to answer a request: the Archive path (each
/// request opens its own read-only connection, see
/// [`archive::open_read_only`], inside `spawn_blocking`), the optional
/// shared price table used to estimate a cost absent a recorded one, the
/// broadcast sender every `GET /api/events` request subscribes to (the
/// forwarding thread in `Command::Serve` is its only publisher), the
/// shutdown signal an open SSE stream awaits alongside the broadcast, so
/// graceful shutdown never waits forever on a connected browser tab, and
/// the writer thread's request channel (declaring or hiding a project
/// writes to the Archive, so it goes through the writer thread, the
/// Archive's single writer), and what [`crate::security::guard`] checks
/// every `/api` request against: the access token (read once at start)
/// and the port `serve` listens on; the Sources `serve` indexes
/// (`--source`), as a Workflow step on another one could never be read;
/// and the directory Session worktrees are created under (ADR 0029).
/// `Clone` is cheap (five `Arc` clones, two `Sender` clones and a
/// `Receiver` clone): axum clones the state into every handler.
#[derive(Clone)]
pub struct AppState {
    pub db_path: Arc<PathBuf>,
    pub prices: Arc<PriceHistory>,
    pub changes: broadcast::Sender<archive::SessionChange>,
    pub shutdown: watch::Receiver<bool>,
    pub writer: std::sync::mpsc::Sender<WriterRequest>,
    pub token: Arc<String>,
    pub port: u16,
    pub terminals: Terminals,
    pub workflows: Workflows,
    pub sources: Arc<Vec<crate::Source>>,
    /// `<data dir>/encordia/session-worktrees` in `serve`: a Session
    /// worktree is `<session_worktree_root>/<project id>/<slug>`. Distinct
    /// from the Item worktrees' root, so that the list of a project's
    /// worktrees keeps Session worktrees and never takes one for an Item
    /// worktree.
    pub session_worktree_root: Arc<PathBuf>,
    /// `<data dir>/encordia/workflow-worktrees` in `serve` (milestone 6j,
    /// ADR 0032): a Workflow worktree is `<workflow_worktree_root>/<project
    /// id>/<YYYYMMDD-HHMMSS>-<4 hex>`. Distinct from the Item worktrees' and
    /// the Session worktrees' roots, so that the list of a project's
    /// worktrees names it and never takes it for either.
    pub workflow_worktree_root: Arc<PathBuf>,
    /// Every `subscription-change` event `GET /api/events` forwards (milestone
    /// 4c, spec #353): its own broadcast, as the Workflows' and the
    /// Terminals'.
    pub subscription_changes: broadcast::Sender<SubscriptionChange>,
    /// The poller that reads the Subscription of each Tracked Source and
    /// keeps the last measurement in memory (milestone 4c).
    pub subscriptions: crate::subscription::Subscriptions,
    /// Every `trigger-change` event `GET /api/events` forwards (milestone 10,
    /// spec #387): a trigger changed state, fired or failed.
    pub trigger_changes: broadcast::Sender<crate::trigger_store::TriggerChange>,
    /// Asks the trigger manager for a Manual check (milestone 10d, spec
    /// #449); `Triggers::start` connects it.
    pub trigger_manager: crate::triggers::TriggerHandle,
    /// `<data dir>/encordia/includes` in `serve` (milestone 15a, ADR 0066):
    /// the Include cache, one entry per Shared repository.
    pub include_cache_root: Arc<PathBuf>,
}

impl AppState {
    /// What the shared launch path ([`crate::launch`]) takes of `serve`.
    pub fn launch_context(&self) -> LaunchContext {
        LaunchContext {
            db_path: Arc::clone(&self.db_path),
            prices: Arc::clone(&self.prices),
            workflows: self.workflows.clone(),
            sources: Arc::clone(&self.sources),
            workflow_worktree_root: Arc::clone(&self.workflow_worktree_root),
            include_cache: crate::include_cache::IncludeCache::new(
                self.include_cache_root.as_ref().clone(),
                self.workflows.git().clone(),
            ),
        }
    }
}

/// Builds the API router from `state`, plus the embedded front's fallback
/// (spec #46, [`crate::front`]) for every path the routes above don't
/// match: the same router-building function `Command::Serve` uses, so
/// the front is served, and tested, through this one function. Every
/// `/api` route sits behind [`crate::security::guard`] (ADR 0004; part
/// b's WebSocket route goes under it too); the front is public.
pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/api/sessions", get(list_sessions))
        .route("/api/stats", get(period_stats))
        .route("/api/projects", get(list_projects).post(declare_project))
        .route(
            "/api/projects/{project_id}",
            get(project_detail).patch(set_project_hidden),
        )
        .route(
            "/api/projects/{project_id}/repository",
            get(project_repository),
        )
        .route("/api/projects/{project_id}/context", get(project_context))
        .route(
            "/api/projects/{project_id}/start-points",
            get(project_start_points),
        )
        .route(
            "/api/projects/{project_id}/worktrees/remove",
            post(remove_project_worktree),
        )
        .route(
            "/api/projects/{project_id}/triggers",
            get(triggers::list_triggers),
        )
        .route(
            "/api/projects/{project_id}/triggers/{name}",
            get(triggers::trigger_detail),
        )
        .route(
            "/api/projects/{project_id}/triggers/{name}/text",
            get(triggers::trigger_text),
        )
        .route(
            "/api/projects/{project_id}/triggers/{name}/arm",
            post(triggers::arm_trigger),
        )
        .route(
            "/api/projects/{project_id}/triggers/{name}/disarm",
            post(triggers::disarm_trigger),
        )
        .route(
            "/api/projects/{project_id}/triggers/{name}/check",
            post(triggers::check_trigger),
        )
        .route(
            "/api/trigger-pause",
            get(triggers::trigger_pause).put(triggers::set_trigger_pause),
        )
        .route("/api/projects/{project_id}/stats", get(project_stats))
        .route("/api/projects/{project_id}/includes", get(list_includes))
        .route(
            "/api/projects/{project_id}/includes/fetch",
            post(fetch_includes),
        )
        .route("/api/projects/{project_id}/templates", get(list_templates))
        .route(
            "/api/projects/{project_id}/templates/{name}",
            get(template_detail),
        )
        .route(
            "/api/projects/{project_id}/templates/{name}/workflows",
            get(template_workflows),
        )
        .route(
            "/api/projects/{project_id}/workflows",
            get(list_workflows).post(launch_workflow),
        )
        .route("/api/workflows", get(list_all_workflows))
        .route("/api/workflows/{workflow_id}", get(workflow_detail))
        .route(
            "/api/workflows/{workflow_id}/steps/{step_id}/diff",
            get(step_diff),
        )
        .route(
            "/api/workflows/{workflow_id}/steps/{step_id}/items/{item_id}/diff",
            get(item_diff),
        )
        .route(
            "/api/workflows/{workflow_id}/steps/{step_id}/approve",
            post(approve_step),
        )
        .route(
            "/api/workflows/{workflow_id}/steps/{step_id}/refuse",
            post(refuse_step),
        )
        .route(
            "/api/workflows/{workflow_id}/steps/{step_id}/done",
            post(done_step),
        )
        .route(
            "/api/workflows/{workflow_id}/steps/{step_id}/reopen",
            post(reopen_step),
        )
        .route(
            "/api/workflows/{workflow_id}/steps/{step_id}/takeover",
            post(takeover_step),
        )
        .route(
            "/api/workflows/{workflow_id}/steps/{step_id}/retry",
            post(retry_step),
        )
        .route(
            "/api/workflows/{workflow_id}/steps/{step_id}/items/{item_id}/approve",
            post(approve_item),
        )
        .route(
            "/api/workflows/{workflow_id}/steps/{step_id}/items/{item_id}/refuse",
            post(refuse_item),
        )
        .route(
            "/api/workflows/{workflow_id}/steps/{step_id}/items/{item_id}/done",
            post(done_item),
        )
        .route(
            "/api/workflows/{workflow_id}/steps/{step_id}/items/{item_id}/reopen",
            post(reopen_item),
        )
        .route(
            "/api/workflows/{workflow_id}/steps/{step_id}/items/{item_id}/takeover",
            post(takeover_item),
        )
        .route(
            "/api/workflows/{workflow_id}/steps/{step_id}/items/{item_id}/retry",
            post(retry_item),
        )
        .route("/api/workflows/{workflow_id}/resume", post(resume_workflow))
        .route("/api/workflows/{workflow_id}/stop", post(stop_workflow))
        .route("/api/workflows/{workflow_id}/cancel", post(cancel_workflow))
        .route("/api/sessions/{source}/{session_id}", get(session_detail))
        .route(
            "/api/workflows/{workflow_id}/blobs/{sha}",
            get(workflow_blob),
        )
        .route(
            "/api/sessions/{source}/{session_id}/diff",
            get(directory_diff),
        )
        .route(
            "/api/sessions/{source}/{session_id}/blobs/{sha}",
            get(session_blob),
        )
        .route(
            "/api/sessions/{source}/{session_id}/agents/{agent_id}",
            get(agent_timeline),
        )
        .route("/api/events", get(events))
        .route("/api/subscriptions", get(list_subscriptions))
        .route(
            "/api/subscriptions/{source}",
            axum::routing::put(set_subscription_tracked),
        )
        .route("/api/terminals", get(list_terminals).post(open_terminal))
        .route(
            "/api/terminals/{terminal_id}",
            get(terminal_detail).delete(close_terminal),
        )
        .route("/api/terminals/{terminal_id}/ws", get(terminal_ws))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            crate::security::guard,
        ))
        .fallback(crate::front::fallback)
        .layer(middleware::from_fn(crate::security::security_headers))
        .with_state(state)
}

/// Serves [`router`]`(state)` on `listener` until the shutdown signal in
/// `state` fires, as `Command::Serve` does. Every Terminal is closed and
/// every Workflow stopped on the signal, and again once the server
/// stopped: `serve` returns only when no Source process is left, so the
/// process may exit right after.
pub async fn serve(listener: tokio::net::TcpListener, state: AppState) -> std::io::Result<()> {
    let terminals = state.terminals.clone();
    let workflows = state.workflows.clone();
    let mut graceful = state.shutdown.clone();
    let mut signalled = state.shutdown.clone();
    // Kills the Sources as soon as the signal fires, without waiting for
    // the connections to drain.
    let early = tokio::spawn({
        let terminals = terminals.clone();
        let workflows = workflows.clone();
        async move {
            let _ = signalled.changed().await;
            tokio::join!(terminals.shutdown(), workflows.shutdown());
        }
    });
    let served = axum::serve(listener, router(state))
        .with_graceful_shutdown(async move {
            let _ = graceful.changed().await;
        })
        .await;
    // Also when the server stopped on an error, or a Terminal or Workflow
    // was launched meanwhile: queued behind an early shutdown still
    // running.
    tokio::join!(terminals.shutdown(), workflows.shutdown());
    early.abort();
    served
}

/// A [`CostSum`] as the API serializes it (spec #39, ADR 0017): `{"kind":
/// "recorded" | "estimated" | "unknown", "usd": <number> | null,
/// "unknown_calls": <number>}`, `usd` `null` only for `unknown`;
/// `unknown_calls` is the number of calls the price history could not
/// price, missing from `usd`. Kept local to the API: the JSON shape is a
/// presentation choice. Exported to TypeScript as `Cost` (spec #46), the
/// kind inlined.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, ts_rs::TS)]
#[ts(export, rename = "Cost")]
struct CostJson {
    #[ts(inline)]
    kind: CostKind,
    usd: Option<f64>,
    unknown_calls: u32,
}

impl From<CostSum> for CostJson {
    fn from(sum: CostSum) -> Self {
        CostJson {
            kind: sum.kind(),
            usd: sum.usd(),
            unknown_calls: sum.unknown_calls,
        }
    }
}

/// One model's share of a set of LLM calls, as the API serializes it and
/// TypeScript sees it (`ModelStats`): `model` is `null` for calls that
/// name none.
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export, rename = "ModelStats")]
struct ModelStatsJson {
    model: Option<String>,
    provider: Option<String>,
    llm_calls: u32,
    usage: Usage,
    cost: CostJson,
}

fn model_stats_json(stats: &CallsStats) -> Vec<ModelStatsJson> {
    stats
        .by_model
        .iter()
        .map(|entry| ModelStatsJson {
            model: entry.model.clone(),
            provider: entry.provider.clone(),
            llm_calls: entry.llm_calls,
            usage: entry.usage,
            cost: CostJson::from(entry.cost),
        })
        .collect()
}

/// The cost breakdowns and the duration of one agent (spec #214): its calls
/// by model and by token kind, its Cache hit rate (`null` on a zero
/// denominator), its Active time (ADR 0019: the union of its LLM call and
/// Tool call intervals, whatever the session's Workflow) and its span
/// (first to last timestamp, `null` without two), both in milliseconds.
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
struct AgentStats {
    by_model: Vec<ModelStatsJson>,
    cost_by_kind: KindCosts,
    cache_hit_rate: Option<f64>,
    active_ms: i64,
    span_ms: Option<i64>,
    /// The largest Context size of the agent's calls, `<synthetic>` ones
    /// left out; `null` without a sized call (spec #214, 7c).
    #[ts(type = "number | null")]
    peak_context: Option<u64>,
    /// The agent's `CompactionSummary` Timeline entries.
    compactions: u32,
    /// The dates of the dated compactions: the curve's vertical marks (an
    /// undated compaction counts above but has no mark).
    compaction_times: Vec<DateTime<Utc>>,
    /// The context curve: one point per call with a non-zero Context size.
    context_points: Vec<ContextPointJson>,
}

/// One point of the context curve, as the API serializes it
/// (`ContextPoint`): the call's Context size and the Context window of its
/// model at the call's date, `null` when the Price history has none.
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export, rename = "ContextPoint")]
struct ContextPointJson {
    at: DateTime<Utc>,
    #[ts(type = "number")]
    tokens: u64,
    #[ts(type = "number | null")]
    window: Option<u64>,
}

impl AgentStats {
    /// The breakdowns of `stats` (the agent's calls), its durations, its
    /// compactions and its context curve, the windows taken from `prices`.
    fn new(stats: &CallsStats, agent: &Agent, prices: &PriceHistory) -> Self {
        AgentStats {
            by_model: model_stats_json(stats),
            cost_by_kind: stats.cost_by_kind,
            cache_hit_rate: stats.cache_hit_rate(),
            active_ms: encordia_core::stats::agent_active_time(agent).num_milliseconds(),
            span_ms: agent.duration().map(|span| span.num_milliseconds()),
            peak_context: stats.peak_context,
            compactions: stats::compactions(agent),
            compaction_times: stats::compaction_times(agent),
            context_points: stats::context_points(&agent.calls, prices)
                .into_iter()
                .map(|point| ContextPointJson {
                    at: point.at,
                    tokens: point.tokens,
                    window: point.window,
                })
                .collect(),
        }
    }
}

/// The figures of a Workflow unit, a step that does not repeat or one item
/// (spec #214): `cost` is its Step cost, with the breakdowns of
/// [`AgentStats`] over every session of the unit.
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
struct UnitStats {
    cost: CostJson,
    by_model: Vec<ModelStatsJson>,
    cost_by_kind: KindCosts,
    cache_hit_rate: Option<f64>,
    /// The largest Context size among the main agents of the unit's
    /// sessions; for a repeated step, the largest of its items'. `null`
    /// without a sized call (spec #214, 7c).
    #[ts(type = "number | null")]
    peak_context: Option<u64>,
    /// From the unit's start to its end, or to now while it has not ended
    /// (spec #214, ADR 0019). For a repeated step, its own window, which
    /// holds its items'.
    elapsed_ms: i64,
    /// The time the unit's agents were working, in all its sessions
    /// (`stats::union_length` of their activity), within the window.
    active_ms: i64,
    waiting: WaitingTime,
    /// The part of the Step cost that came from replaced sessions (Retry,
    /// Resume) and from the work redone after a refused gate or a Takeover
    /// (spec #214, ADR 0019). `null` ("not recorded") for a gated unit of a
    /// Workflow launched before schema v12: a refusal left no trace, so the
    /// refusal part is unknown. A repeated step's is its items'.
    rework_cost: Option<CostJson>,
    /// The earlier sessions that carry a failure, plus one when the unit is
    /// `failed` now; a repeated step's is its items'.
    failures: u32,
    /// The earlier sessions a Retry replaced.
    retries: u32,
    /// One when the unit was taken over.
    takeovers: u32,
    /// The `gate` intervals of its Status history that a `running` interval
    /// directly follows (only a Refuse does that); `null` for a Workflow
    /// with no Status history.
    gate_refusals: Option<u32>,
    /// The `resolving` intervals of its Status history: the Conflict
    /// resolutions of the item, a repeated step's being its items' summed
    /// (milestone 6h, ADR 0028). `0` for a unit with none and for a
    /// Workflow from before they existed, never `null`.
    conflict_resolutions: u32,
    /// The Cache rewrites of the unit's LLM calls, every session and agent
    /// of it; a repeated step's is its items' summed (spec #504).
    cache_rewrites: CacheRewritesJson,
    /// The cost of the unit by Agent kind and model: one row per pair, the
    /// Main agent first, then the types alphabetically, then `untyped`; a
    /// repeated step's rows are its items' summed (spec #504).
    by_agent_kind: Vec<AgentKindStatsJson>,
}

/// One row of the "By Agent kind" table (`AgentKindStats`). `share` is the
/// row's cost over the unit's Step cost, `null` when either is zero or
/// unknown; `avg_context` is `null` without a sized call.
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export, rename = "AgentKindStats")]
struct AgentKindStatsJson {
    kind: String,
    model: Option<String>,
    agents: u32,
    llm_calls: u32,
    #[ts(type = "number | null")]
    avg_context: Option<u64>,
    cost: CostJson,
    share: Option<f64>,
    cache_rewrites: u32,
}

fn agent_kind_rows(rows: &[stats::AgentKindStats], step_cost: &CostSum) -> Vec<AgentKindStatsJson> {
    let empty = [stats::AgentKindStats::main_agent_without_session()];
    let rows = if rows.is_empty() { &empty[..] } else { rows };
    rows.iter()
        .map(|row| AgentKindStatsJson {
            kind: row.kind.label().to_string(),
            model: row.model.clone(),
            agents: row.agents,
            llm_calls: row.llm_calls,
            avg_context: row.avg_context(),
            cost: CostJson::from(row.cost),
            share: row.share_of(step_cost),
            cache_rewrites: row.rewrites,
        })
        .collect()
}

/// One Rewrite cause, as the API serializes it and TypeScript sees it
/// (`RewriteCause`).
#[derive(Debug, Clone, Copy, Serialize, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, rename = "RewriteCause")]
enum RewriteCauseJson {
    User,
    Tool,
    Expired,
    Unknown,
}

impl From<stats::RewriteCause> for RewriteCauseJson {
    fn from(cause: stats::RewriteCause) -> Self {
        match cause {
            stats::RewriteCause::User => RewriteCauseJson::User,
            stats::RewriteCause::Tool => RewriteCauseJson::Tool,
            stats::RewriteCause::Expired => RewriteCauseJson::Expired,
            stats::RewriteCause::Unknown => RewriteCauseJson::Unknown,
        }
    }
}

/// The Cache rewrites of a unit (`CacheRewrites`): their count, the tokens
/// written again and the Rewrite cost, then the same by Rewrite cause
/// (always the four, in the order user, tool, expired, unknown) and, for
/// the `tool` cause, by tool name.
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export, rename = "CacheRewrites")]
struct CacheRewritesJson {
    count: u32,
    #[ts(type = "number")]
    tokens: u64,
    cost: CostJson,
    by_cause: Vec<RewriteByCauseJson>,
    by_tool: Vec<RewriteByToolJson>,
}

#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export, rename = "RewriteByCause")]
struct RewriteByCauseJson {
    cause: RewriteCauseJson,
    count: u32,
    #[ts(type = "number")]
    tokens: u64,
    cost: CostJson,
}

#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export, rename = "RewriteByTool")]
struct RewriteByToolJson {
    tool: String,
    count: u32,
    #[ts(type = "number")]
    tokens: u64,
    cost: CostJson,
}

impl From<&stats::RewriteStats> for CacheRewritesJson {
    fn from(rewrites: &stats::RewriteStats) -> Self {
        CacheRewritesJson {
            count: rewrites.total.count,
            tokens: rewrites.total.tokens,
            cost: CostJson::from(rewrites.total.cost),
            by_cause: rewrites
                .by_cause
                .iter()
                .map(|(cause, totals)| RewriteByCauseJson {
                    cause: (*cause).into(),
                    count: totals.count,
                    tokens: totals.tokens,
                    cost: CostJson::from(totals.cost),
                })
                .collect(),
            by_tool: rewrites
                .by_tool
                .iter()
                .map(|(tool, totals)| RewriteByToolJson {
                    tool: tool.clone(),
                    count: totals.count,
                    tokens: totals.tokens,
                    cost: CostJson::from(totals.cost),
                })
                .collect(),
        }
    }
}

/// A unit's Waiting time (spec #214, ADR 0019): its Elapsed time minus its
/// Active time, by cause, in milliseconds. Every cause but `not_recorded`
/// comes from the unit's Status history; a Workflow launched before 7b has
/// none, and its whole Waiting time is `not_recorded`.
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
struct WaitingTime {
    gate_ms: i64,
    user_ms: i64,
    queue_ms: i64,
    stopped_ms: i64,
    other_ms: i64,
    not_recorded_ms: i64,
}

impl From<stats::WaitingTime> for WaitingTime {
    fn from(waiting: stats::WaitingTime) -> Self {
        WaitingTime {
            gate_ms: waiting.gate.num_milliseconds(),
            user_ms: waiting.user.num_milliseconds(),
            queue_ms: waiting.queue.num_milliseconds(),
            stopped_ms: waiting.stopped.num_milliseconds(),
            other_ms: waiting.other.num_milliseconds(),
            not_recorded_ms: waiting.not_recorded.num_milliseconds(),
        }
    }
}

/// One row of `GET /api/sessions`: [`SessionSummary`] renamed and shaped
/// for JSON (`total_cost` -> `cost`, resolved cost as [`CostJson`]).
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
struct SessionRow {
    source: String,
    session_id: String,
    cwd: Option<String>,
    started_at: Option<DateTime<Utc>>,
    ended_at: Option<DateTime<Utc>>,
    main_agent_model: Option<String>,
    main_agent_provider: Option<String>,
    agent_count: u32,
    llm_calls: u32,
    usage: Usage,
    cost: CostJson,
    parse_issue_count: u32,
    project: Option<SessionProject>,
    /// The session ran in one of encordia's Terminals (ADR 0004).
    launched: bool,
    /// The Session name given at launch or resume; `null` when the session
    /// is not launched or was launched unnamed.
    name: Option<String>,
    /// The Workflow step this session ran (spec #97); `null` for every
    /// other session.
    workflow: Option<SessionWorkflow>,
    /// The Trigger this session is an agent check of (milestone 10, ADR
    /// 0046); `null` for every other session.
    trigger_check: Option<SessionTriggerCheck>,
}

impl From<SessionSummary> for SessionRow {
    fn from(summary: SessionSummary) -> Self {
        SessionRow {
            source: summary.source,
            session_id: summary.session_id,
            cwd: summary.cwd,
            started_at: summary.started_at,
            ended_at: summary.ended_at,
            main_agent_model: summary.main_agent_model,
            main_agent_provider: summary.main_agent_provider,
            agent_count: summary.agent_count,
            llm_calls: summary.llm_calls,
            usage: summary.usage,
            cost: summary.total_cost.into(),
            parse_issue_count: summary.parse_issue_count,
            project: summary.project.map(SessionProject::from),
            launched: summary.launched,
            name: summary.name,
            workflow: summary.workflow.map(SessionWorkflow::from),
            trigger_check: summary.trigger_check.map(SessionTriggerCheck::from),
        }
    }
}

/// The Trigger an agent check's session belongs to, as the API serializes
/// it: what the "trigger check" badge links to (`/projects/<project_id>/
/// triggers/<name>`).
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
struct SessionTriggerCheck {
    project_id: i64,
    name: String,
}

impl From<archive::SessionTriggerCheck> for SessionTriggerCheck {
    fn from(check: archive::SessionTriggerCheck) -> Self {
        SessionTriggerCheck {
            project_id: check.project_id,
            name: check.name,
        }
    }
}

/// A session's project as the API serializes it (`null` = "No project"):
/// [`archive::SessionProject`] shaped for JSON. `worktree` is the
/// worktree's name when the session ran in a git worktree.
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
struct SessionProject {
    id: i64,
    root: String,
    worktree: Option<String>,
}

impl From<archive::SessionProject> for SessionProject {
    fn from(project: archive::SessionProject) -> Self {
        SessionProject {
            id: project.id,
            root: project.root,
            worktree: project.worktree,
        }
    }
}

/// The Workflow step (and item) a session ran or a Terminal runs, as the
/// API serializes it: what the "Workflow <name> · step <id>" badge shows
/// and links to. `item_id` is the item of a repeated step, `null` for a
/// step that does not repeat.
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
struct SessionWorkflow {
    id: i64,
    name: String,
    step_id: String,
    item_id: Option<String>,
}

impl From<archive::SessionWorkflow> for SessionWorkflow {
    fn from(workflow: archive::SessionWorkflow) -> Self {
        SessionWorkflow {
            id: workflow.id,
            name: workflow.name,
            step_id: workflow.step_id,
            item_id: workflow.item_id,
        }
    }
}

/// One project of `GET /api/projects` and of the project routes:
/// [`archive::ProjectSummary`] shaped for JSON (resolved cost as
/// [`CostJson`]). `id` and `root` are `null` only for the virtual "No
/// project"; a client derives the display name from the root's last
/// segment.
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
struct ProjectRow {
    id: Option<i64>,
    root: Option<String>,
    session_count: u32,
    last_activity: Option<DateTime<Utc>>,
    cost: CostJson,
    declared: bool,
    hidden: bool,
}

impl From<archive::ProjectSummary> for ProjectRow {
    fn from(summary: archive::ProjectSummary) -> Self {
        ProjectRow {
            id: summary.id,
            root: summary.root,
            session_count: summary.session_count,
            last_activity: summary.last_activity,
            cost: summary.cost.into(),
            declared: summary.declared,
            hidden: summary.hidden,
        }
    }
}

/// Body of `GET /api/projects/{project_id}`: the project and its
/// sessions, in the session list's order.
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
struct ProjectDetail {
    project: ProjectRow,
    sessions: Vec<SessionRow>,
    /// Directories a Terminal may run in besides the project root, known
    /// from the project's sessions and still on disk; `[]` for "No
    /// project" (ticket #75).
    worktrees: Vec<project::Worktree>,
}

/// Body of `GET /api/sessions/{source}/{session_id}`: `session` is the
/// parsed `Session` (spec #39) except that every agent's `timeline`
/// is sent empty (`[]`, spec #54): a client must not read it here, but
/// fetch an agent's Timeline from
/// `GET /api/sessions/{source}/{session_id}/agents/{agent_id}`
/// ([`AgentTimeline`]). Plus each agent's resolved cost and the session's
/// total, so a UI never re-implements ADR 0002.
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
struct SessionDetail {
    session: Session,
    project: Option<SessionProject>,
    /// A Launched session row exists (ADR 0004). Same as
    /// [`SessionRow::launched`].
    launched: bool,
    /// The Session name, `null` when not launched or launched unnamed.
    name: Option<String>,
    /// The Workflow step this session ran, `null` for every other session.
    /// Same as [`SessionRow::workflow`].
    workflow: Option<SessionWorkflow>,
    /// The Trigger this session is an agent check of, `null` for every
    /// other session. Same as [`SessionRow::trigger_check`].
    trigger_check: Option<SessionTriggerCheck>,
    /// The marked deliverable of the session's main agent
    /// ([`execution::deliverable`], the engine's own rule): what "Step
    /// done" would hand on. `null` for a session of no Workflow and for
    /// one with no Marked reply.
    deliverable: Option<String>,
    /// Typed with optional values in TypeScript (spec #46): a front must
    /// treat an agent missing from this map as an unknown cost.
    #[ts(type = "{ [key in string]?: Cost }")]
    agent_costs: HashMap<String, CostJson>,
    /// The Context window (LiteLLM `max_input_tokens`) of each agent's
    /// Context size, for the model and provider of its last LLM call
    /// (ADR 0016). An agent is missing from the map when it has no
    /// Context size, when there is no Price table or when the table has
    /// no window for that model: a front shows then the raw size only.
    #[ts(type = "{ [key in string]?: number }")]
    agent_context_windows: HashMap<String, u64>,
    /// Every agent's cost breakdowns and Cache hit rate (spec #214).
    agent_stats: HashMap<String, AgentStats>,
    total_cost: CostJson,
}

/// Body of `GET /api/sessions/{source}/{session_id}/agents/{agent_id}`
/// (spec #54): one agent's full [`TimelineEntry`] content, never cut by
/// the server (any cut is a display choice of the client), so a client
/// loads only the agent it shows instead of the whole session's content
/// through [`SessionDetail`].
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
struct AgentTimeline {
    agent_id: String,
    timeline: Vec<TimelineEntry>,
}

/// [`archive::SessionChangeKind`] as the API serializes it and TypeScript
/// sees it (spec #46): inlined into [`SessionChangeJson`]'s binding
/// rather than exported on its own (the committed bindings list
/// `SessionChange`, not `SessionChangeKind`).
#[derive(Debug, Serialize, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
enum SessionChangeKind {
    New,
    Updated,
}

/// A [`archive::SessionChange`] as the `session-change` SSE event's
/// `data` (spec #39): `{"source": ..., "session_id": ..., "kind": "new"
/// | "updated"}`. Exported to TypeScript as `SessionChange` (spec #46).
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export, rename = "SessionChange")]
struct SessionChangeJson {
    source: String,
    session_id: String,
    #[ts(inline)]
    kind: SessionChangeKind,
}

impl From<archive::SessionChange> for SessionChangeJson {
    fn from(change: archive::SessionChange) -> Self {
        SessionChangeJson {
            source: change.source,
            session_id: change.session_id,
            kind: match change.kind {
                archive::SessionChangeKind::New => SessionChangeKind::New,
                archive::SessionChangeKind::Updated => SessionChangeKind::Updated,
            },
        }
    }
}

/// Whether a Terminal's Source still runs, as the API serializes it and
/// TypeScript sees it: inlined into [`TerminalRow`]'s binding.
#[derive(Debug, Serialize, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
enum TerminalState {
    Running,
    Exited,
}

/// One Terminal of `GET /api/terminals` and `GET /api/terminals/{id}`
/// (spec #72): [`terminal::TerminalInfo`] shaped for JSON. `exit_code` is
/// `null` while the Source runs and when a signal killed it (`state`
/// tells which). A Claude Code launch has its generated session id as
/// `current_session` from the start; an oh-my-pi launch has none until
/// the Source's state file names one, and every later change of session
/// (`previous_sessions`, most recent first) follows the state file too.
/// `workflow` names the Workflow step the Terminal runs (spec #109),
/// `null` for any other Terminal.
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
struct TerminalRow {
    id: String,
    project_id: i64,
    #[ts(type = "\"claude-code\" | \"omp\" | \"opencode\" | \"copilot\"")]
    source: String,
    cwd: String,
    started_at: DateTime<Utc>,
    #[ts(inline)]
    state: TerminalState,
    exit_code: Option<i32>,
    current_session: Option<String>,
    previous_sessions: Vec<String>,
    workflow: Option<SessionWorkflow>,
}

impl From<terminal::TerminalInfo> for TerminalRow {
    fn from(info: terminal::TerminalInfo) -> Self {
        TerminalRow {
            id: info.id,
            project_id: info.project_id,
            source: info.source.adapter().name().to_string(),
            cwd: info.cwd.to_string_lossy().into_owned(),
            started_at: info.started_at,
            state: match info.exit {
                None => TerminalState::Running,
                Some(_) => TerminalState::Exited,
            },
            exit_code: info.exit.flatten(),
            current_session: info.current_session,
            previous_sessions: info.previous_sessions,
            workflow: info.step.map(|step| SessionWorkflow {
                id: step.workflow_id,
                name: step.workflow_name,
                step_id: step.step_id,
                item_id: step.item_id,
            }),
        }
    }
}

/// A [`terminal::TerminalChange`] as the `terminal-change` SSE event's
/// `data`: `{"terminal_id": ..., "project_id": ...}`, sent when a Terminal
/// is opened, closed or exits, or when its current session changes.
/// Exported to TypeScript as `TerminalChange`.
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export, rename = "TerminalChange")]
struct TerminalChangeJson {
    terminal_id: String,
    project_id: i64,
}

impl From<terminal::TerminalChange> for TerminalChangeJson {
    fn from(change: terminal::TerminalChange) -> Self {
        TerminalChangeJson {
            terminal_id: change.terminal_id,
            project_id: change.project_id,
        }
    }
}

/// `GET /api/sessions`: every archived session, most recently started
/// first ([`archive::list_sessions`]'s own order); `[]` on an empty
/// Archive.
async fn list_sessions(State(state): State<AppState>) -> Response {
    let db_path = Arc::clone(&state.db_path);
    let prices = state.prices.clone();
    let summaries = run_blocking(move || {
        let conn = archive::open_read_only(&db_path)?;
        archive::list_sessions(&conn, &prices)
    })
    .await;

    match summaries {
        Ok(summaries) => {
            let rows: Vec<SessionRow> = summaries.into_iter().map(SessionRow::from).collect();
            Json(rows).into_response()
        }
        Err(response) => *response,
    }
}

/// `GET /api/projects`: every project, hidden ones included, in
/// [`archive::list_projects`]'s own order (`last_activity` descending, no
/// activity last, ties by root); `[]` on an empty Archive.
async fn list_projects(State(state): State<AppState>) -> Response {
    let db_path = Arc::clone(&state.db_path);
    let prices = state.prices.clone();
    let summaries = run_blocking(move || {
        let conn = archive::open_read_only(&db_path)?;
        archive::list_projects(&conn, &prices)
    })
    .await;

    match summaries {
        Ok(summaries) => {
            let rows: Vec<ProjectRow> = summaries.into_iter().map(ProjectRow::from).collect();
            Json(rows).into_response()
        }
        Err(response) => *response,
    }
}

/// Reads one project for a request, in a fresh read-only connection
/// inside [`run_blocking`]. `Err` is the response to send (`500` on a
/// read failure); an unknown id is the [`archive::ProjectReadOutcome`]
/// the caller maps.
async fn read_project_outcome(
    state: &AppState,
    key: archive::ProjectKey,
) -> Result<archive::ProjectReadOutcome, Box<Response>> {
    let db_path = Arc::clone(&state.db_path);
    let prices = state.prices.clone();
    run_blocking(move || {
        let conn = archive::open_read_only(&db_path)?;
        archive::read_project(&conn, key, &prices)
    })
    .await
}

/// `GET /api/projects/{project_id}`: `{project, sessions, worktrees}`. `{project_id}`
/// is a numeric id or the literal `none` ("No project", always `200`,
/// its list empty when every session has a project); `404` for an unknown
/// id or a segment that is neither. A hidden project is served normally.
async fn project_detail(State(state): State<AppState>, Path(project_id): Path<String>) -> Response {
    let Some(key) = parse_project_key(&project_id) else {
        return (StatusCode::NOT_FOUND, "unknown project").into_response();
    };
    match read_project_outcome(&state, key).await {
        Ok(archive::ProjectReadOutcome::Found { project, sessions }) => {
            let for_worktrees = sessions.clone();
            let root = project.root.clone().map(PathBuf::from);
            let worktree_root = state.workflows.worktree_root().to_path_buf();
            let worktrees = match run_blocking(move || {
                Ok(project::project_worktrees(
                    root.as_deref(),
                    &for_worktrees,
                    &worktree_root,
                ))
            })
            .await
            {
                Ok(worktrees) => worktrees,
                Err(response) => return *response,
            };
            Json(ProjectDetail {
                project: project.into(),
                sessions: sessions.into_iter().map(SessionRow::from).collect(),
                worktrees,
            })
            .into_response()
        }
        Ok(archive::ProjectReadOutcome::NotFound) => {
            (StatusCode::NOT_FOUND, "unknown project").into_response()
        }
        Err(response) => *response,
    }
}

/// `GET /api/projects/{project_id}/repository`: the Repository status of
/// the project's directories (ADR 0015), read from git at each request:
/// `RepositoryStatus[]`, the root, then the worktrees [`project::project_worktrees`]
/// lists (the order of `ProjectDetail.worktrees`),
/// read one after the other. `200` whatever git says (an unreadable
/// directory is `unavailable` with its reason); `404` for `none` and an
/// unknown id. A hidden project is served normally. Reads the Archive and
/// the repository, writes nothing.
async fn project_repository(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
) -> Response {
    let not_found = || (StatusCode::NOT_FOUND, "unknown project").into_response();
    let Some(archive::ProjectKey::Id(id)) = parse_project_key(&project_id) else {
        return not_found();
    };
    let (root, sessions) = match read_project_outcome(&state, archive::ProjectKey::Id(id)).await {
        Ok(archive::ProjectReadOutcome::Found { project, sessions }) => (project.root, sessions),
        Ok(archive::ProjectReadOutcome::NotFound) => return not_found(),
        Err(response) => return *response,
    };
    let Some(root) = root else {
        return not_found();
    };
    let git = state.workflows.git().clone();
    let item_worktrees = state.workflows.worktree_root().to_path_buf();
    let read = move || {
        let mut directories = vec![repository::read_root(&git, &PathBuf::from(&root))];
        for worktree in
            project::project_worktrees(Some(&PathBuf::from(&root)), &sessions, &item_worktrees)
        {
            directories.push(repository::read_worktree(
                &git,
                &worktree.name,
                &PathBuf::from(worktree.path),
            ));
        }
        Ok(directories)
    };
    match run_blocking(read).await {
        Ok(directories) => Json(directories).into_response(),
        Err(response) => *response,
    }
}

/// `GET /api/projects/{project_id}/context`: the Project context of the
/// project (ADR 0058), read from `.encordia/context/` under its root at each
/// request: `ProjectContext`. `installed: false` with empty fields when the
/// project has no root or no such directory; `404` for `none` and an unknown
/// id. `freshness.workflows_done_since` counts the project's `done`
/// Workflows ended after `state.md`'s `generated`. Reads the Archive and the
/// files, writes nothing.
async fn project_context(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
) -> Response {
    let not_found = || (StatusCode::NOT_FOUND, "unknown project").into_response();
    let Some(archive::ProjectKey::Id(id)) = parse_project_key(&project_id) else {
        return not_found();
    };
    let db_path = Arc::clone(&state.db_path);
    let read = move || {
        let conn = archive::open_read_only(&db_path)?;
        let Some(root) = archive::project_root(&conn, id)? else {
            return Ok(None);
        };
        let mut ended = Vec::new();
        for stored in archive::list_workflows(&conn, id)? {
            let done =
                workflows::view(&stored).is_ok_and(|view| view.status == WorkflowStatus::Done);
            if let (true, Some(at)) = (done, stored.ended_at) {
                ended.push(at);
            }
        }
        let root = (!root.is_empty()).then(|| PathBuf::from(root));
        Ok(Some(project_context::read(root.as_deref(), &ended)))
    };
    match run_blocking(read).await {
        Ok(Some(context)) => Json(context).into_response(),
        Ok(None) => not_found(),
        Err(response) => *response,
    }
}

/// The body of `POST /api/projects/{project_id}/worktrees/remove`. `force`
/// is the user's explicit confirmation to throw away what the removal would.
#[derive(Deserialize)]
struct RemoveWorktreeBody {
    path: String,
    force: bool,
}

/// `POST /api/projects/{project_id}/worktrees/remove` with `{path, force}`
/// (milestone 6n, ADR 0041, spec #372): removes the worktree `path` of the
/// project with `git worktree remove`, run from its root, and keeps its
/// branch. The checks all run before anything is written: `404` for an
/// unknown project or `none`; `400` when `path` is not the path of one of
/// the project's worktrees ([`project::project_worktrees`]: neither the root nor an
/// Item worktree), the path used being the list's; `422` when `git` is not
/// on `serve`'s `PATH` or the project has no repository (a bare root is not
/// refused); `409` with the JSON [`worktree_removal::WorktreeRemovalRefusal`]
/// (`blocked`: a running Terminal in the worktree or under it, a Workflow in
/// progress in it, a lock, listed in that order) even with `force`: those are
/// never forced, a lock never lifted. Then, when nothing blocks and `force`
/// is false, `409` with `discardable` and the counts of what the removal would
/// throw away (Uncommitted files; for a detached `HEAD`, commits no branch,
/// tag or remote keeps): nothing is counted when something blocks or `force`
/// is true, and then `git worktree remove --force` runs. `500` with git's
/// message when a read or the removal fails. `204` once removed, the project's
/// folder it leaves empty under the Session or the Workflow worktree root
/// removed with it. Writes nothing to the Archive.
async fn remove_project_worktree(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    Json(body): Json<RemoveWorktreeBody>,
) -> Response {
    let not_found = || (StatusCode::NOT_FOUND, "unknown project").into_response();
    let Some(archive::ProjectKey::Id(id)) = parse_project_key(&project_id) else {
        return not_found();
    };
    let (project, sessions) = match read_project_outcome(&state, archive::ProjectKey::Id(id)).await
    {
        Ok(archive::ProjectReadOutcome::Found { project, sessions }) => (project, sessions),
        Ok(archive::ProjectReadOutcome::NotFound) => return not_found(),
        Err(response) => return *response,
    };
    let root = project.root.clone().map(PathBuf::from);
    let item_worktrees = state.workflows.worktree_root().to_path_buf();
    let listed = {
        let root = root.clone();
        run_blocking(move || {
            Ok(project::project_worktrees(
                root.as_deref(),
                &sessions,
                &item_worktrees,
            ))
        })
        .await
    };
    let worktrees = match listed {
        Ok(worktrees) => worktrees,
        Err(response) => return *response,
    };
    let requested = PathBuf::from(&body.path);
    let Some(worktree) = worktrees
        .iter()
        .find(|worktree| std::path::Path::new(&worktree.path) == requested)
    else {
        return (
            StatusCode::BAD_REQUEST,
            "path must be one of the project's worktrees",
        )
            .into_response();
    };
    let path = PathBuf::from(&worktree.path);
    let git = state.workflows.git().clone();
    if !git.is_available() {
        return (
            StatusCode::UNPROCESSABLE_ENTITY,
            "`git` was not found: removing a worktree needs it, and it must be on the PATH of the shell that started `encordia serve`",
        )
            .into_response();
    }
    let Some(root) = root else {
        return (
            StatusCode::UNPROCESSABLE_ENTITY,
            "the project has no root directory: removing a worktree needs a git repository",
        )
            .into_response();
    };
    if !project::has_repository(&root) {
        return (
            StatusCode::UNPROCESSABLE_ENTITY,
            format!(
                "the project {} has no git repository: removing a worktree needs one",
                root.display()
            ),
        )
            .into_response();
    }
    let lock = {
        let (git, root, path) = (git.clone(), root.clone(), path.clone());
        run_git_blocking(move || git.worktree_lock(&root, &path)).await
    };
    let lock = match lock {
        Ok(lock) => lock,
        Err(response) => return *response,
    };
    let db_path = Arc::clone(&state.db_path);
    let terminals = state.terminals.list(None).await;
    let in_use = run_blocking(move || {
        let conn = archive::open_read_only(&db_path)?;
        worktree_removal::WorktreeUse::gather(&conn, id, None, terminals, lock)
    })
    .await;
    let in_use = match in_use {
        Ok(in_use) => in_use,
        Err(response) => return *response,
    };
    let lost = if worktree_removal::needs_lost_work(&path, &in_use, body.force) {
        let (git, path) = (git.clone(), path.clone());
        match run_git_blocking(move || worktree_removal::read_lost_work(&git, &path)).await {
            Ok(lost) => Some(lost),
            Err(response) => return *response,
        }
    } else {
        None
    };
    let removal = match worktree_removal::check(&path, &in_use, body.force, lost) {
        Ok(removal) => removal,
        Err(refusal) => return (StatusCode::CONFLICT, Json(refusal)).into_response(),
    };
    let session_root = state.session_worktree_root.as_ref().clone();
    let workflow_root = state.workflow_worktree_root.as_ref().clone();
    let removed = run_git_blocking(move || {
        worktree_removal::remove(
            &git,
            &root,
            &path,
            id,
            [&session_root, &workflow_root],
            removal,
        )
    })
    .await;
    match removed {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(response) => *response,
    }
}

/// `GET /api/projects/{project_id}/start-points` (milestone 6j, spec #328):
/// the refs a Workflow worktree can start from, `StartPoint[]`: the Default
/// branch first when there is one, then the local branches by name, each
/// clean or with its reason ([`repository::read_start_points`]). Read from
/// git at each request, never fetching. `200 []` when the project has no
/// root, no git repository, `git` is missing or the root is not a git
/// working tree; `404` for `none` and an unknown id; `500` with git's
/// message when a git command fails or its budget runs out, and when the
/// Archive cannot be read. Writes nothing.
async fn project_start_points(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
) -> Response {
    let not_found = || (StatusCode::NOT_FOUND, "unknown project").into_response();
    let Some(archive::ProjectKey::Id(id)) = parse_project_key(&project_id) else {
        return not_found();
    };
    let root = match read_project_outcome(&state, archive::ProjectKey::Id(id)).await {
        Ok(archive::ProjectReadOutcome::Found { project, .. }) => project.root,
        Ok(archive::ProjectReadOutcome::NotFound) => return not_found(),
        Err(response) => return *response,
    };
    let Some(root) = root else {
        return Json(Vec::<encordia_core::repository::StartPoint>::new()).into_response();
    };
    let git = state.workflows.git().clone();
    let read = move || repository::read_start_points(&git, &PathBuf::from(root));
    match tokio::task::spawn_blocking(read).await {
        Ok(Ok(points)) => Json(points).into_response(),
        Ok(Err(err)) => (StatusCode::INTERNAL_SERVER_ERROR, format!("{err:#}")).into_response(),
        Err(join_err) => internal_error(anyhow::anyhow!(join_err)),
    }
}

/// One point of the project's cost over time: the calls of one model in
/// one 15-minute UTC bucket (`at` is its start), inside or outside a
/// Workflow (spec #214, 7c).
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
struct CostPoint {
    at: DateTime<Utc>,
    in_workflow: bool,
    model: Option<String>,
    provider: Option<String>,
    cost: CostJson,
    cost_by_kind: KindCosts,
}

impl From<stats::CostPoint> for CostPoint {
    fn from(point: stats::CostPoint) -> Self {
        CostPoint {
            at: point.at,
            in_workflow: point.in_workflow,
            model: point.model,
            provider: point.provider,
            cost: CostJson::from(point.cost),
            cost_by_kind: point.cost_by_kind,
        }
    }
}

/// One point of the project's time over time: the Active time and the
/// Waiting time by cause of the project's Workflows in one 15-minute UTC
/// bucket (`at` is its start), in milliseconds (spec #214, 7c).
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
struct TimePoint {
    at: DateTime<Utc>,
    active_ms: i64,
    waiting: WaitingTime,
}

impl From<stats::TimePoint> for TimePoint {
    fn from(point: stats::TimePoint) -> Self {
        TimePoint {
            at: point.at,
            active_ms: point.active.num_milliseconds(),
            waiting: point.waiting.into(),
        }
    }
}

/// One template of the project that has Workflows: how many, the cost of
/// the last one (a [`CostJson`], `unknown` while it has no call) and
/// whether its file is still in the repository.
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
struct ProjectTemplate {
    name: String,
    workflow_count: u32,
    last_cost: CostJson,
    in_repository: bool,
}

/// Body of `GET /api/projects/{project_id}/stats`.
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
struct ProjectStats {
    cost_points: Vec<CostPoint>,
    time_points: Vec<TimePoint>,
    templates: Vec<ProjectTemplate>,
}

/// `GET /api/projects/{project_id}/stats` (spec #214, 7c): the project's
/// figures over time. `cost_points` are the LLM calls of all its sessions
/// summed per 15-minute UTC bucket, in or out of a Workflow, model and
/// provider (empty buckets omitted), priced with the server's Price
/// history; `time_points` the Active and Waiting time of its Workflows per
/// bucket (a Workflow that has not ended counts up to now); `templates`
/// the template names that have Workflows, by name, each with its number of
/// Workflows, the cost of the last and whether its file is still in the
/// repository. `404` for `none` and an unknown id. A hidden project is
/// served normally. Reads the Archive and the project's template files,
/// writes nothing.
async fn project_stats(State(state): State<AppState>, Path(project_id): Path<String>) -> Response {
    let Some(archive::ProjectKey::Id(id)) = parse_project_key(&project_id) else {
        return (StatusCode::NOT_FOUND, "unknown project").into_response();
    };
    let prices = state.prices.clone();
    let include_cache_root = state.include_cache_root.clone();
    let git = state.workflows.git().clone();
    let read = move || {
        let conn = archive::open_read_only(&state.db_path)?;
        let Some(sessions) = archive::read_project_session_calls(&conn, id)? else {
            return Ok(None);
        };
        let in_repository: Vec<String> = match archive::project_root(&conn, id)? {
            Some(root) => {
                let cache = crate::include_cache::IncludeCache::new(
                    include_cache_root.as_ref().clone(),
                    git,
                );
                template::read_templates_with_includes(&PathBuf::from(root), &cache)?
                    .into_iter()
                    .map(|report| report.name)
                    .collect()
            }
            None => Vec::new(),
        };
        let now = Utc::now();
        let mut times = Vec::new();
        let mut templates: BTreeMap<String, ProjectTemplate> = BTreeMap::new();
        // Newest first: the first Workflow of a name is its last one.
        for stored in archive::list_workflows(&conn, id)? {
            let figures = workflow_figures(&conn, &stored, &prices, now)?;
            times.push(workflow_time(&stored, &figures));
            match templates.get_mut(&stored.template_name) {
                Some(template) => template.workflow_count += 1,
                None => {
                    let view = workflows::view(&stored)?;
                    let last = workflow_stats(
                        &stored,
                        &view.steps,
                        &steps_figures(&view.steps, &figures),
                        &figures,
                    );
                    templates.insert(
                        stored.template_name.clone(),
                        ProjectTemplate {
                            in_repository: in_repository.contains(&stored.template_name),
                            name: stored.template_name,
                            workflow_count: 1,
                            last_cost: last.cost,
                        },
                    );
                }
            }
        }
        Ok(Some(ProjectStats {
            cost_points: stats::cost_points(&sessions, &prices)
                .into_iter()
                .map(CostPoint::from)
                .collect(),
            time_points: stats::time_points(&times)
                .into_iter()
                .map(TimePoint::from)
                .collect(),
            templates: templates.into_values().collect(),
        }))
    };
    match run_blocking(read).await {
        Ok(Some(body)) => Json(body).into_response(),
        Ok(None) => (StatusCode::NOT_FOUND, "unknown project").into_response(),
        Err(response) => *response,
    }
}

/// Query of `GET /api/stats`: the Period `[from, to)`, two RFC 3339
/// instants with an offset. Kept as text so each fault has its own reason.
#[derive(Debug, Deserialize)]
struct StatsQuery {
    from: Option<String>,
    to: Option<String>,
}

/// An RFC 3339 instant with an offset, as the Period's bounds are given.
fn parse_bound(name: &str, text: Option<&str>) -> Result<DateTime<Utc>, String> {
    let Some(text) = text else {
        return Err(format!("`{name}` is required"));
    };
    DateTime::parse_from_rfc3339(text)
        .map(|instant| instant.with_timezone(&Utc))
        .map_err(|_| format!("`{name}` must be an RFC 3339 instant with an offset, got {text:?}"))
}

/// The cost of the LLM calls dated in the Period: all of them, those of
/// sessions that a Workflow step or item ran, and the others.
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
struct ActivityCost {
    total: CostJson,
    in_workflow: CostJson,
    outside: CostJson,
}

/// The sessions of a Source that made an LLM call in the Period.
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
struct SessionsBySource {
    source: String,
    sessions: u32,
}

/// The sessions that made an LLM call in the Period: in total, by Source
/// (by name) and by kind, each session in exactly one kind (`in_workflow`
/// first, then `launched`, else `observed`).
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
struct SessionCounts {
    total: u32,
    by_source: Vec<SessionsBySource>,
    in_workflow: u32,
    launched: u32,
    observed: u32,
}

/// One row of the Home's "Top projects by cost": a visible project, or "No
/// project" (`project` is `null`), over the LLM calls dated in the Period.
/// `share` is its part of the Period's whole cost, hidden projects included,
/// as a fraction (`0.25` is 25 %); `null` when that whole has no known amount
/// or is zero. `last_activity` is its last LLM call in the Period.
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
struct ProjectActivity {
    project: Option<WorkflowProject>,
    cost: CostJson,
    share: Option<f64>,
    sessions: u32,
    last_activity: Option<DateTime<Utc>>,
}

impl From<stats::ProjectActivity> for ProjectActivity {
    fn from(row: stats::ProjectActivity) -> Self {
        ProjectActivity {
            project: row.project.map(|project| WorkflowProject {
                id: project.id,
                name: project_name(&project.root),
            }),
            cost: row.cost.into(),
            share: row.share,
            sessions: row.sessions,
            last_activity: row.last_activity,
        }
    }
}

/// The Workflows launched in the Period (not those that merely cost in it),
/// counted whole with their current status: `in_progress` is `running`,
/// `waiting` or `stopped`, and each Workflow is in exactly one of the last
/// four counts. `active_ms` and `waiting` add up their Active and Waiting
/// time, those of their own pages.
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
struct ActivityWorkflows {
    launched: u32,
    done: u32,
    failed: u32,
    cancelled: u32,
    in_progress: u32,
    active_ms: i64,
    waiting: WaitingTime,
}

/// The Rework cost of the Workflows launched in the Period and its share of
/// their Step cost (`step_cost`), not of the Cost card. `cost` and `share`
/// are `null`, "not recorded", as soon as one of them has none (as
/// [`WorkflowStats::rework_cost`]); `share` is also `null` with no Step cost.
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
struct ActivityRework {
    cost: Option<CostJson>,
    step_cost: CostJson,
    share: Option<f64>,
}

/// Body of `GET /api/stats`: the Activity of a Period, every project
/// together, and the (at most 5) projects that cost the most in it.
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
struct Activity {
    cost: ActivityCost,
    sessions: SessionCounts,
    top_projects: Vec<ProjectActivity>,
    workflows: ActivityWorkflows,
    rework: ActivityRework,
}

impl Activity {
    fn new(activity: stats::PeriodActivity, workflows: stats::PeriodWorkflows) -> Self {
        let share = workflows.rework_share();
        Activity {
            workflows: ActivityWorkflows {
                launched: workflows.counts.launched,
                done: workflows.counts.done,
                failed: workflows.counts.failed,
                cancelled: workflows.counts.cancelled,
                in_progress: workflows.counts.in_progress,
                active_ms: workflows.active.num_milliseconds(),
                waiting: workflows.waiting.into(),
            },
            rework: ActivityRework {
                cost: workflows.rework_cost.map(CostJson::from),
                step_cost: workflows.cost.into(),
                share,
            },
            cost: ActivityCost {
                total: activity.cost.into(),
                in_workflow: activity.cost_in_workflow.into(),
                outside: activity.cost_outside.into(),
            },
            sessions: SessionCounts {
                total: activity.sessions.total,
                by_source: activity
                    .sessions
                    .by_source
                    .into_iter()
                    .map(|(source, sessions)| SessionsBySource { source, sessions })
                    .collect(),
                in_workflow: activity.sessions.in_workflow,
                launched: activity.sessions.launched,
                observed: activity.sessions.observed,
            },
            top_projects: activity
                .top_projects
                .into_iter()
                .map(ProjectActivity::from)
                .collect(),
        }
    }
}

/// The figures of `stored` that the Activity sums, whole and as of `now`:
/// the ones its own page shows (status, Active and Waiting time, Step cost
/// and Rework cost).
fn launched_workflow(
    conn: &rusqlite::Connection,
    stored: &archive::StoredWorkflow,
    prices: &PriceHistory,
    now: DateTime<Utc>,
) -> anyhow::Result<stats::LaunchedWorkflow> {
    let view = workflows::view(stored)?;
    let figures = workflow_figures(conn, stored, prices, now)?;
    let (cost, rework_cost) =
        workflow_costs(&view.steps, &steps_figures(&view.steps, &figures), &figures);
    let time = workflow_time(stored, &figures);
    Ok(stats::LaunchedWorkflow {
        launched_at: stored.started_at,
        status: view.status,
        active: stats::union_length(&time.active, Some(time.window)),
        waiting: stats::waiting_time(time.window, &time.active, &time.states),
        cost,
        rework_cost,
    })
}

/// `GET /api/stats?from=<RFC 3339>&to=<RFC 3339>` (Home, milestone 4a, ADR
/// 0034): the Activity of the Period `[from, to)`, computed by
/// [`stats::period_activity`] over every archived session, hidden projects
/// and "No project" included (ADR 0035). Both bounds are required, with an
/// offset, and `from` must be before `to`; otherwise `400` with the reason.
/// The body also holds the top 5 projects by cost, hidden ones left out of
/// the top but not of the total their share is relative to. Reads the
/// Archive, writes nothing.
async fn period_stats(
    State(state): State<AppState>,
    query: Result<Query<StatsQuery>, QueryRejection>,
) -> Response {
    let Ok(Query(query)) = query else {
        return (StatusCode::BAD_REQUEST, "invalid query string").into_response();
    };
    let bounds = parse_bound("from", query.from.as_deref()).and_then(|from| {
        let to = parse_bound("to", query.to.as_deref())?;
        if from < to {
            Ok((from, to))
        } else {
            Err("`from` must be before `to`".to_string())
        }
    });
    let (from, to) = match bounds {
        Ok(bounds) => bounds,
        Err(reason) => return (StatusCode::BAD_REQUEST, reason).into_response(),
    };
    let prices = state.prices.clone();
    let read = move || {
        let conn = archive::open_read_only(&state.db_path)?;
        let sessions = archive::read_period_sessions(&conn)?;
        let now = Utc::now();
        // Only the Workflows launched in the Period count (ADR 0034): their
        // figures are not computed for the rest of the history.
        let launched = archive::list_every_workflow(&conn)?
            .iter()
            .filter(|stored| from <= stored.started_at && stored.started_at < to)
            .map(|stored| launched_workflow(&conn, stored, &prices, now))
            .collect::<anyhow::Result<Vec<_>>>()?;
        Ok(Activity::new(
            stats::period_activity(&sessions, &prices, from, to),
            stats::period_workflows(&launched, from, to),
        ))
    };
    match run_blocking(read).await {
        Ok(body) => Json(body).into_response(),
        Err(response) => *response,
    }
}

/// One row of `GET /api/projects/{project_id}/templates`: a template of
/// the project's repository. An invalid one has no `step_count` and at
/// least one error; its `description` is given when it could be read.
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
struct TemplateRow {
    name: String,
    origin: TemplateOrigin,
    description: Option<String>,
    step_count: Option<u32>,
    errors: Vec<TemplateError>,
    /// `[]` for an invalid template.
    warnings: Vec<TemplateWarning>,
}

impl From<&TemplateReport> for TemplateRow {
    fn from(report: &TemplateReport) -> Self {
        TemplateRow {
            name: report.name.clone(),
            origin: report.origin.clone(),
            description: report.description.clone(),
            step_count: report
                .result
                .as_ref()
                .ok()
                .map(|template| template.steps.len() as u32),
            errors: report.result.as_ref().err().cloned().unwrap_or_default(),
            warnings: report
                .result
                .as_ref()
                .ok()
                .map(|template| template.warnings.clone())
                .unwrap_or_default(),
        }
    }
}

/// Body of `GET /api/projects/{project_id}/templates/{name}`: the
/// validated `steps` and no error, or no `steps` and the errors.
/// `in_repository` is false for a template only the Archive still knows:
/// the rest then comes from its newest Workflow's frozen text.
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
struct TemplateDetail {
    name: String,
    description: Option<String>,
    steps: Option<Vec<Step>>,
    errors: Vec<TemplateError>,
    /// The Workflow inputs the Run box asks, in declaration order; `[]`
    /// for an invalid template and for one that declares none.
    inputs: Vec<WorkflowInput>,
    /// The template's Start ref, `null` when it has none or is invalid.
    start_from: Option<String>,
    /// `[]` for an invalid template and for a frozen one.
    warnings: Vec<TemplateWarning>,
    in_repository: bool,
}

impl TemplateDetail {
    fn new(
        name: String,
        description: Option<String>,
        result: Result<Template, Vec<TemplateError>>,
        in_repository: bool,
    ) -> Self {
        let (steps, inputs, start_from, errors, warnings) = match result {
            Ok(template) => (
                Some(template.steps),
                template.inputs,
                template.start_from,
                Vec::new(),
                template.warnings,
            ),
            Err(errors) => (None, Vec::new(), None, errors, Vec::new()),
        };
        TemplateDetail {
            name,
            description,
            steps,
            errors,
            inputs,
            start_from,
            warnings,
            in_repository,
        }
    }

    fn from_file(report: TemplateReport) -> Self {
        TemplateDetail::new(report.name, report.description, report.result, true)
    }

    fn from_frozen(name: String, text: &str) -> Self {
        let result = workflow::check_frozen(text);
        let description = result
            .as_ref()
            .ok()
            .and_then(|template| template.description.clone());
        TemplateDetail::new(name, description, result, false)
    }
}

/// The templates of the project `project_id` names, read from its root on
/// disk at each call ([`template::read_templates_with_includes`]): empty when the root
/// is gone or has none. `Err` is the response to send: `404` for "No
/// project" (it has no repository) or an unknown or malformed id.
async fn read_project_templates(
    state: &AppState,
    project_id: &str,
) -> Result<Vec<TemplateReport>, Box<Response>> {
    let root = project_repository_root(state, project_id).await?;
    let cache = crate::include_cache::IncludeCache::new(
        state.include_cache_root.as_ref().clone(),
        state.workflows.git().clone(),
    );
    run_blocking(move || template::read_templates_with_includes(&PathBuf::from(root), &cache)).await
}

/// The root of the project `project_id` names. `Err` is the response to
/// send: `404` for "No project" (it has no repository) or an unknown or
/// malformed id.
async fn project_repository_root(
    state: &AppState,
    project_id: &str,
) -> Result<String, Box<Response>> {
    let not_found = || Box::new((StatusCode::NOT_FOUND, "unknown project").into_response());
    let Some(archive::ProjectKey::Id(id)) = parse_project_key(project_id) else {
        return Err(not_found());
    };
    let root = match read_project_outcome(state, archive::ProjectKey::Id(id)).await? {
        archive::ProjectReadOutcome::Found { project, .. } => project.root,
        archive::ProjectReadOutcome::NotFound => return Err(not_found()),
    };
    root.ok_or_else(not_found)
}

/// One Include of `GET /api/projects/{project_id}/includes`.
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
struct IncludeRow {
    name: String,
    repository: String,
    #[serde(rename = "ref")]
    #[ts(rename = "ref")]
    reference: String,
    state: IncludeState,
    /// The Include commit the cache holds for the ref; `None` when not
    /// fetched.
    commit: Option<String>,
    /// Why the last "Fetch includes" failed for this Include (git's message);
    /// always `None` for a read.
    error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
enum IncludeState {
    Fetched,
    NotFetched,
}

/// Body of `GET /api/projects/{project_id}/includes` and of `POST
/// .../includes/fetch`: the Includes in declaration order, or the errors of
/// an invalid `includes.yaml` (then no Include).
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
struct IncludesBody {
    includes: Vec<IncludeRow>,
    errors: Vec<TemplateError>,
}

/// Reads the project's Includes from the Include cache, fetching first when
/// `fetch` (ADR 0066): a failing Include carries its error and does not stop
/// the others.
async fn project_includes(
    state: &AppState,
    project_id: &str,
    fetch: bool,
) -> Result<IncludesBody, Box<Response>> {
    let root = project_repository_root(state, project_id).await?;
    let cache = crate::include_cache::IncludeCache::new(
        state.include_cache_root.as_ref().clone(),
        state.workflows.git().clone(),
    );
    run_blocking(move || {
        let file = match template::read_includes(&PathBuf::from(root))? {
            None => Ok(Vec::new()),
            Some(Ok(file)) => Ok(file.includes),
            Some(Err(errors)) => Err(errors),
        };
        let includes = match file {
            Ok(includes) => includes,
            Err(errors) => {
                return Ok(IncludesBody {
                    includes: Vec::new(),
                    errors,
                });
            }
        };
        let rows = includes
            .into_iter()
            .map(|include| {
                let error = if fetch {
                    cache
                        .fetch(&include.repository, &include.reference)
                        .err()
                        .map(|err| format!("{err:#}"))
                } else {
                    None
                };
                let commit = cache.cached_commit(&include.repository, &include.reference);
                IncludeRow {
                    name: include.name,
                    state: if commit.is_some() {
                        IncludeState::Fetched
                    } else {
                        IncludeState::NotFetched
                    },
                    repository: include.repository,
                    reference: include.reference,
                    commit,
                    error,
                }
            })
            .collect();
        Ok(IncludesBody {
            includes: rows,
            errors: Vec::new(),
        })
    })
    .await
}

/// `GET /api/projects/{project_id}/includes`: the project's Includes with
/// their ref, cached commit and state. Reads the Include cache only, never
/// fetches (ADR 0066); `404` as [`project_repository_root`].
async fn list_includes(State(state): State<AppState>, Path(project_id): Path<String>) -> Response {
    match project_includes(&state, &project_id, false).await {
        Ok(body) => Json(body).into_response(),
        Err(response) => *response,
    }
}

/// `POST /api/projects/{project_id}/includes/fetch`: fetches every Include
/// of the project into the Include cache, then answers as
/// [`list_includes`] with the error of each Include that failed.
async fn fetch_includes(State(state): State<AppState>, Path(project_id): Path<String>) -> Response {
    match project_includes(&state, &project_id, true).await {
        Ok(body) => Json(body).into_response(),
        Err(response) => *response,
    }
}

/// `GET /api/projects/{project_id}/templates`: the project's templates in
/// name order, invalid ones included with their errors (`[]` when it has
/// none or its root no longer exists); `404` as
/// [`read_project_templates`]. A hidden project is served normally.
async fn list_templates(State(state): State<AppState>, Path(project_id): Path<String>) -> Response {
    match read_project_templates(&state, &project_id).await {
        Ok(reports) => {
            Json(reports.iter().map(TemplateRow::from).collect::<Vec<_>>()).into_response()
        }
        Err(response) => *response,
    }
}

/// `GET /api/projects/{project_id}/templates/{name}`: one template with
/// its steps, or its errors when invalid (still `200`). `404` as
/// [`read_project_templates`], and for a `name` that is neither in the
/// listing nor the template name of a Workflow of the project: the name
/// is only compared to the listed names and bound as a query parameter,
/// never joined to a path. A name only the Archive knows answers with its
/// newest Workflow's frozen template and `in_repository: false`.
async fn template_detail(
    State(state): State<AppState>,
    Path((project_id, name)): Path<(String, String)>,
) -> Response {
    let reports = match read_project_templates(&state, &project_id).await {
        Ok(reports) => reports,
        Err(response) => return *response,
    };
    if let Some(report) = reports.into_iter().find(|report| report.name == name) {
        return Json(TemplateDetail::from_file(report)).into_response();
    }
    // `read_project_templates` answered, so the id is a project's.
    let Some(archive::ProjectKey::Id(id)) = parse_project_key(&project_id) else {
        return (StatusCode::NOT_FOUND, "unknown project").into_response();
    };
    let db_path = Arc::clone(&state.db_path);
    let frozen = {
        let name = name.clone();
        run_blocking(move || {
            let conn = archive::open_read_only(&db_path)?;
            archive::newest_frozen_template(&conn, id, &name)
        })
        .await
    };
    match frozen {
        Ok(Some(text)) => Json(TemplateDetail::from_frozen(name, &text)).into_response(),
        Ok(None) => (StatusCode::NOT_FOUND, "unknown template").into_response(),
        Err(response) => *response,
    }
}

/// `cwd` when it is the project's root or one of its worktrees (the ones
/// [`project::project_worktrees`] lists), as a Terminal or a
/// Workflow may run there; `Err` is the `400` to send.
async fn allowed_cwd(
    project: &archive::ProjectSummary,
    sessions: Vec<SessionSummary>,
    cwd: &str,
    item_worktrees: &std::path::Path,
) -> Result<PathBuf, Box<Response>> {
    let item_worktrees = item_worktrees.to_path_buf();
    let root = project.root.clone().map(PathBuf::from);
    let worktrees = run_blocking(move || {
        Ok(project::project_worktrees(
            root.as_deref(),
            &sessions,
            &item_worktrees,
        ))
    })
    .await?;
    let cwd = PathBuf::from(cwd);
    if project::is_allowed_dir(project.root.as_deref(), &worktrees, &cwd) {
        Ok(cwd)
    } else {
        Err(Box::new(
            (
                StatusCode::BAD_REQUEST,
                "cwd must be the project's root or one of its worktrees",
            )
                .into_response(),
        ))
    }
}

/// A `{project_id}` URL segment: the literal `none` or an id made of
/// ASCII digits only (no sign); anything else is `None`, which the routes
/// answer with `404` (`400` for `PATCH`'s `none`, see [`set_project_hidden`]).
fn parse_project_key(segment: &str) -> Option<archive::ProjectKey> {
    if segment == "none" {
        return Some(archive::ProjectKey::NoProject);
    }
    if segment.is_empty() || !segment.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    segment.parse().ok().map(archive::ProjectKey::Id)
}

/// Sends a request to the writer thread and waits for its answer on the
/// request's own reply channel (built by `make_request`), without
/// blocking the async runtime. `Err` is the response to send: `500` when
/// the writer thread is gone.
async fn ask_writer<T: Send + 'static>(
    state: &AppState,
    make_request: impl FnOnce(std::sync::mpsc::Sender<T>) -> WriterRequest,
) -> Result<T, Box<Response>> {
    let (reply_tx, reply_rx) = std::sync::mpsc::channel();
    if state.writer.send(make_request(reply_tx)).is_err() {
        return Err(Box::new(internal_error(anyhow::anyhow!(
            "the writer thread is gone"
        ))));
    }
    run_blocking(move || {
        reply_rx
            .recv()
            .map_err(|_| anyhow::anyhow!("the writer thread dropped the request"))
    })
    .await
}

/// The [`ProjectRow`] of stored project `id`, read after a write: `Err`
/// is the response to send (`404` when no such project exists, `500` on
/// a read failure).
async fn read_project_row(state: &AppState, id: i64) -> Result<ProjectRow, Box<Response>> {
    match read_project_outcome(state, archive::ProjectKey::Id(id)).await? {
        archive::ProjectReadOutcome::Found { project, .. } => Ok(project.into()),
        archive::ProjectReadOutcome::NotFound => Err(Box::new(
            (StatusCode::NOT_FOUND, "unknown project").into_response(),
        )),
    }
}

/// Body of `POST /api/projects`.
#[derive(Debug, Deserialize)]
struct DeclareBody {
    path: String,
}

/// `POST /api/projects` `{"path": <string>}`: declares the project of a
/// directory through the writer thread ([`archive::declare_project`]).
/// `201` with the [`ProjectRow`] when the project was created, `200` when
/// its root was already known; `400` with a plain-text message when the
/// path is not absolute, does not exist or is not a directory. The JSON
/// extractor answers `415` for any other content type.
async fn declare_project(State(state): State<AppState>, Json(body): Json<DeclareBody>) -> Response {
    let declared = ask_writer(&state, |reply| WriterRequest::DeclareProject {
        path: PathBuf::from(body.path),
        reply,
    })
    .await;
    let declared = match declared {
        Ok(Ok(declared)) => declared,
        Ok(Err(archive::DeclareError::Invalid(message))) => {
            return (StatusCode::BAD_REQUEST, message).into_response();
        }
        Ok(Err(archive::DeclareError::Archive(err))) => return internal_error(err),
        Err(response) => return *response,
    };
    match read_project_row(&state, declared.id).await {
        Ok(row) => {
            let status = if declared.created {
                StatusCode::CREATED
            } else {
                StatusCode::OK
            };
            (status, Json(row)).into_response()
        }
        Err(response) => *response,
    }
}

/// Body of `PATCH /api/projects/{project_id}`.
#[derive(Debug, Deserialize)]
struct HiddenBody {
    hidden: bool,
}

/// `PATCH /api/projects/{project_id}` `{"hidden": <bool>}`: hides or
/// unhides a project through the writer thread
/// ([`archive::set_project_hidden`]), changing nothing else. `200` with
/// the updated [`ProjectRow`]; `404` for an unknown id (or a segment that
/// is neither an id nor `none`); `400` for `none`, which cannot be
/// hidden. The JSON extractor answers `415` for any other content type.
async fn set_project_hidden(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    Json(body): Json<HiddenBody>,
) -> Response {
    let id = match parse_project_key(&project_id) {
        Some(archive::ProjectKey::Id(id)) => id,
        Some(archive::ProjectKey::NoProject) => {
            return (StatusCode::BAD_REQUEST, "\"No project\" cannot be hidden").into_response();
        }
        None => return (StatusCode::NOT_FOUND, "unknown project").into_response(),
    };
    let known = ask_writer(&state, |reply| WriterRequest::SetProjectHidden {
        project_id: id,
        hidden: body.hidden,
        reply,
    })
    .await;
    match known {
        Ok(Ok(true)) => {}
        Ok(Ok(false)) => return (StatusCode::NOT_FOUND, "unknown project").into_response(),
        Ok(Err(err)) => return internal_error(err),
        Err(response) => return *response,
    }
    match read_project_row(&state, id).await {
        Ok(row) => Json(row).into_response(),
        Err(response) => *response,
    }
}

/// Query of `GET /api/subscriptions`.
#[derive(Debug, Deserialize)]
struct SubscriptionsQuery {
    refresh: Option<String>,
}

/// `GET /api/subscriptions[?refresh=1]`: a row per Source this `serve` indexes that has
/// a Measurement channel, Claude Code then OpenCode (spec #353), with what
/// the poller last read of each Tracked Source, the freshness rules applied
/// at the time of the request.
async fn list_subscriptions(
    State(state): State<AppState>,
    Query(query): Query<SubscriptionsQuery>,
) -> Response {
    let db_path = state.db_path.clone();
    let subscriptions = state.subscriptions.clone();
    let read = run_blocking(move || {
        let conn = archive::open_read_only(&db_path)?;
        Ok((
            archive::read_tracked_sources(&conn)?,
            subscriptions.measurements()?,
        ))
    })
    .await;
    let (tracked, measurements) = match read {
        Ok(read) => read,
        Err(response) => return *response,
    };
    // After the measurements, which the poller must answer before it starts: the
    // route does not wait for the new measurement.
    if query.refresh.as_deref() == Some("1") {
        state.subscriptions.refresh();
    }
    let now = chrono::Utc::now();
    let rows: Vec<SubscriptionRow> = crate::subscription::measured_sources()
        .into_iter()
        .filter(|source| state.sources.contains(source))
        .filter_map(|source| {
            let name = source.adapter().name();
            let measured = measurements.get(name).and_then(Option::as_ref);
            state
                .subscriptions
                .row(source, tracked.contains(name), measured, now)
        })
        .collect();
    Json(rows).into_response()
}

/// Body of `PUT /api/subscriptions/{source}`.
#[derive(Debug, Deserialize)]
struct TrackedBody {
    tracked: bool,
}

/// `PUT /api/subscriptions/{source}`: tracks the Source or stops tracking
/// it, through the writer thread, and answers its row. `404` for a name
/// that is no Source, a Source this `serve` does not index and one with no
/// Measurement channel; `400` for a body that is not `{tracked: boolean}`.
/// A `subscription-change` event follows a change of the tracking.
async fn set_subscription_tracked(
    State(state): State<AppState>,
    Path(name): Path<String>,
    body: Result<Json<TrackedBody>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let target = crate::source_named(&name)
        .filter(|source| state.sources.contains(source))
        .and_then(|source| crate::subscription::channel_of(source).map(|(kind, _)| (source, kind)));
    let Some((source, kind)) = target else {
        return (StatusCode::NOT_FOUND, "unknown source").into_response();
    };
    let Ok(Json(body)) = body else {
        return (
            StatusCode::BAD_REQUEST,
            "the body must be a JSON object with a boolean \"tracked\"",
        )
            .into_response();
    };
    let changed = ask_writer(&state, |reply| WriterRequest::SetSourceTracked {
        source: name,
        tracked: body.tracked,
        reply,
    })
    .await;
    match changed {
        Ok(Ok(true)) => {
            let _ = state
                .subscription_changes
                .send(SubscriptionChange { source: kind });
        }
        Ok(Ok(false)) => {}
        Ok(Err(err)) => return internal_error(err),
        Err(response) => return *response,
    }
    let subscriptions = state.subscriptions.clone();
    let tracked = body.tracked;
    let measured = match run_blocking(move || subscriptions.set_tracked(source, tracked)).await {
        Ok(measured) => measured,
        Err(response) => return *response,
    };
    let row = state
        .subscriptions
        .row(source, tracked, measured.as_ref(), chrono::Utc::now());
    Json(row).into_response()
}

/// Body of `POST /api/terminals`: a launch (`project_id`, `source` and
/// either a `cwd` or a `new_worktree`) or a resume (`resume`), each with an
/// optional `model` and `name`. Untagged: the body with a `resume` member
/// is a resume.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum TerminalBody {
    Resume(ResumeBody),
    Launch(LaunchBody),
}

/// Launch mode of [`TerminalBody`]: a body with both a `cwd` and a
/// `new_worktree`, or with neither, is malformed (`422`, as for a missing
/// field).
#[derive(Debug, Deserialize)]
#[serde(try_from = "RawLaunchBody")]
struct LaunchBody {
    project_id: i64,
    target: LaunchTarget,
    source: String,
    model: Option<String>,
    name: Option<String>,
}

/// Where a launch runs.
#[derive(Debug)]
enum LaunchTarget {
    /// The project's root or one of its worktrees.
    Cwd(String),
    /// A new Session worktree (ADR 0029).
    NewWorktree(NewWorktree),
}

/// A request for a new Session worktree.
#[derive(Debug, Deserialize)]
struct NewWorktree {
    /// The worktree's slug; a timestamp when absent or blank. Not the
    /// Session name.
    name: Option<String>,
}

/// [`LaunchBody`] as it is on the wire.
#[derive(Debug, Deserialize)]
struct RawLaunchBody {
    project_id: i64,
    cwd: Option<String>,
    new_worktree: Option<NewWorktree>,
    source: String,
    model: Option<String>,
    name: Option<String>,
}

impl TryFrom<RawLaunchBody> for LaunchBody {
    type Error = &'static str;

    fn try_from(raw: RawLaunchBody) -> Result<LaunchBody, Self::Error> {
        let target = match (raw.cwd, raw.new_worktree) {
            (Some(cwd), None) => LaunchTarget::Cwd(cwd),
            (None, Some(worktree)) => LaunchTarget::NewWorktree(worktree),
            _ => return Err("a launch needs exactly one of `cwd` and `new_worktree`"),
        };
        Ok(LaunchBody {
            project_id: raw.project_id,
            target,
            source: raw.source,
            model: raw.model,
            name: raw.name,
        })
    }
}

/// Resume mode of [`TerminalBody`].
#[derive(Debug, Deserialize)]
struct ResumeBody {
    resume: ResumedSession,
    model: Option<String>,
    name: Option<String>,
}

/// The archived session a resume picks up.
#[derive(Debug, Deserialize)]
struct ResumedSession {
    source: String,
    session_id: String,
}

/// Answer of `POST /api/terminals`: the Terminal's id and, for a launch in a
/// new Session worktree only, the directory it runs in.
#[derive(Debug, Serialize)]
struct LaunchedTerminal {
    terminal_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    cwd: Option<String>,
}

/// Where a launch runs once its request is checked: the `cwd` asked for, or
/// a new Session worktree of this validated slug.
enum Place {
    Cwd(String),
    NewWorktree(String),
}

/// `POST /api/terminals`: starts the Source's own interactive interface in
/// a Terminal ([`crate::terminal`], ADR 0004), either a new session
/// ([`launch_terminal`]) or an archived one ([`resume_terminal`]). The
/// JSON extractor answers `415` for any other content type and `422` for
/// a body that is neither.
async fn open_terminal(State(state): State<AppState>, Json(body): Json<TerminalBody>) -> Response {
    match body {
        TerminalBody::Launch(body) => launch_terminal(state, body).await,
        TerminalBody::Resume(body) => resume_terminal(state, body).await,
    }
}

/// A model and a Session name as the body gave them, validated
/// ([`terminal::validate_model`], [`terminal::validate_name`]); `Err` is
/// the `400`.
fn validate_model_and_name(
    model: Option<&str>,
    name: Option<&str>,
) -> Result<(Option<String>, Option<String>), Box<Response>> {
    let model = terminal::validate_model(model.unwrap_or(""))
        .map_err(|message| Box::new((StatusCode::BAD_REQUEST, message).into_response()))?;
    let name = terminal::validate_name(name.unwrap_or(""))
        .map_err(|message| Box::new((StatusCode::BAD_REQUEST, message).into_response()))?;
    Ok((model, name))
}

/// The response to a Terminal that did not start: `422` when the program
/// is not on `serve`'s `PATH` or the directory is gone, `500` when the
/// PTY or the process cannot be created.
fn launch_error_response(err: terminal::LaunchError) -> Response {
    match err {
        terminal::LaunchError::ProgramNotFound(program) => (
            StatusCode::UNPROCESSABLE_ENTITY,
            format!(
                "`{program}` was not found: it must be on the PATH of the shell that started `encordia serve`"
            ),
        )
            .into_response(),
        terminal::LaunchError::DirectoryMissing(dir) => (
            StatusCode::UNPROCESSABLE_ENTITY,
            format!("directory {} does not exist", dir.display()),
        )
            .into_response(),
        terminal::LaunchError::Failed(err) => internal_error(err),
    }
}

/// Launch mode of `POST /api/terminals` `{"project_id", "source", "cwd" |
/// "new_worktree": {"name"?}, "model"?, "name"?}`. `400` for an invalid
/// model, name or Source, an invalid worktree name (a slug, see
/// [`session_worktree::validate_slug`]), or a `cwd` that is neither the
/// project's root nor one of its worktrees; `404` for an unknown project;
/// for a new Session worktree (ADR 0029) `422` when `git` is not on
/// `serve`'s `PATH`, the project has no repository, its root is not a git
/// working tree (a bare repository) or the repository has no Default branch,
/// and `409` when the directory or the branch is taken,
/// with nothing written; `422` when the program is not on `serve`'s `PATH`
/// or the directory is gone, and `500` when the PTY or the process cannot be
/// created, the Session worktree this launch just created being then removed
/// with its branch (a failed removal is logged, the error stays the answer);
/// else `201` with the Terminal's id (and, for a new Session
/// worktree, the `cwd` it runs in). The first session of a Claude Code or
/// OpenCode launch, the id it was given, is recorded as a Launched session
/// by the Terminal itself ([`crate::terminal`]).
async fn launch_terminal(state: AppState, body: LaunchBody) -> Response {
    let (model, name) = match validate_model_and_name(body.model.as_deref(), body.name.as_deref()) {
        Ok(validated) => validated,
        Err(response) => return *response,
    };
    let Some(source) = crate::source_named(&body.source) else {
        return (
            StatusCode::BAD_REQUEST,
            "source must be \"claude-code\", \"omp\", \"opencode\" or \"copilot\"",
        )
            .into_response();
    };
    let place = match body.target {
        LaunchTarget::Cwd(cwd) => Place::Cwd(cwd),
        LaunchTarget::NewWorktree(worktree) => {
            match session_worktree::validate_slug(worktree.name.as_deref().unwrap_or("")) {
                Ok(slug) => Place::NewWorktree(
                    slug.unwrap_or_else(|| worktree::timestamp_slug(chrono::Utc::now())),
                ),
                Err(message) => return (StatusCode::BAD_REQUEST, message).into_response(),
            }
        }
    };

    let (project, sessions) =
        match read_project_outcome(&state, archive::ProjectKey::Id(body.project_id)).await {
            Ok(archive::ProjectReadOutcome::Found { project, sessions }) => (project, sessions),
            Ok(archive::ProjectReadOutcome::NotFound) => {
                return (StatusCode::NOT_FOUND, "unknown project").into_response();
            }
            Err(response) => return *response,
        };
    // The Session worktree this launch creates, if any: the one to remove
    // when the Terminal does not start.
    let (cwd, created) = match place {
        Place::Cwd(cwd) => {
            match allowed_cwd(&project, sessions, &cwd, state.workflows.worktree_root()).await {
                Ok(cwd) => (cwd, None),
                Err(response) => return *response,
            }
        }
        Place::NewWorktree(slug) => {
            match create_session_worktree(&state, body.project_id, &project, slug).await {
                Ok(worktree) => (worktree.dir.clone(), Some(worktree)),
                Err(response) => return *response,
            }
        }
    };

    let launched = state
        .terminals
        .launch(terminal::LaunchRequest {
            project_id: body.project_id,
            source,
            cwd,
            model,
            name,
            step: None,
        })
        .await;
    match launched {
        Ok(terminal_id) => (
            StatusCode::CREATED,
            Json(LaunchedTerminal {
                terminal_id,
                cwd: created
                    .as_ref()
                    .map(|worktree| worktree.dir.to_string_lossy().into_owned()),
            }),
        )
            .into_response(),
        Err(err) => {
            if let Some(worktree) = created {
                discard_session_worktree(&state, &project, worktree).await;
            }
            launch_error_response(err)
        }
    }
}

/// Creates the Session worktree `slug` of the project `project_id`
/// (`project`, [`session_worktree::create`]) in `serve`'s Session worktree
/// root, in `spawn_blocking`: the worktree, or the response to send
/// (`422`, `409`, `500`).
async fn create_session_worktree(
    state: &AppState,
    project_id: i64,
    project: &archive::ProjectSummary,
    slug: String,
) -> Result<session_worktree::SessionWorktree, Box<Response>> {
    let root = project.root.clone().map(PathBuf::from);
    let git = state.workflows.git().clone();
    let session_root = state.session_worktree_root.as_ref().clone();
    let created = run_blocking(move || {
        Ok(session_worktree::create(
            &git,
            root.as_deref(),
            &session_root,
            project_id,
            &slug,
        ))
    })
    .await?;
    created.map_err(|refusal| Box::new(worktree_refusal_response(refusal)))
}

/// The response to a worktree encordia did not create: `422` for the
/// project or the machine, `409` for what is taken or not usable, `500`
/// for a git failure.
fn worktree_refusal_response(refusal: worktree::Refusal) -> Response {
    match refusal {
        worktree::Refusal::Unprocessable(message) => {
            (StatusCode::UNPROCESSABLE_ENTITY, message).into_response()
        }
        worktree::Refusal::Conflict(message) => (StatusCode::CONFLICT, message).into_response(),
        worktree::Refusal::Failed(err) => internal_error(err),
    }
}

/// Removes the Session worktree that [`create_session_worktree`] just made
/// for a Terminal that did not start ([`session_worktree::discard`]), in
/// `spawn_blocking`. Never fails: a removal that does not work is logged.
async fn discard_session_worktree(
    state: &AppState,
    project: &archive::ProjectSummary,
    worktree: session_worktree::SessionWorktree,
) {
    let Some(root) = project.root.clone().map(PathBuf::from) else {
        return;
    };
    let git = state.workflows.git().clone();
    let _ = run_blocking(move || {
        session_worktree::discard(&git, &root, &worktree);
        Ok(())
    })
    .await;
}

/// Why the session `(source, session_id)` must not be resumed from the
/// Terminal routes: it is the current session of a step (or item) that is
/// `running` or in its Step terminal, whose process or Terminal writes it.
/// The message names the step and its Workflow and says where to go
/// instead; `None` for a session no step ran, an earlier session of a step
/// (replaced by a Retry or a Resume), or a step in any other state
/// (`pending`, `done`, `failed`, `stopped`, or waiting for its gate). The
/// step is the one the session's badge shows (the latest Workflow's).
fn step_writing_session(
    conn: &rusqlite::Connection,
    source: &str,
    session_id: &str,
) -> anyhow::Result<Option<String>> {
    let Some(linked) = archive::session_workflow(conn, source, session_id)? else {
        return Ok(None);
    };
    let Some(stored) = archive::read_workflow(conn, linked.id)? else {
        return Ok(None);
    };
    let view = workflows::view(&stored)?;
    let Some((step, row)) = view
        .steps
        .iter()
        .find(|(step, _)| step.id == linked.step_id)
    else {
        return Ok(None);
    };
    // Only the current session of the step or item is written by its
    // process or Terminal: an earlier one (replaced by a Retry or a
    // Resume) resumes like any other session.
    let (status, taken_over, current) = match &linked.item_id {
        None => (
            row.status,
            row.taken_over_at.is_some(),
            row.session_id.as_deref(),
        ),
        Some(item_id) => match row.items.iter().find(|item| &item.item_id == item_id) {
            Some(item) => (
                item.status,
                item.taken_over_at.is_some(),
                item.session_id.as_deref(),
            ),
            None => return Ok(None),
        },
    };
    if current != Some(session_id) {
        return Ok(None);
    }
    let advice = if execution::in_step_terminal(step, status, taken_over) {
        "which is in its Step terminal: open it from the Workflow (\"Reopen terminal\")"
    } else if status == StepStatus::Running {
        "which is running: follow it from the Workflow"
    } else {
        return Ok(None);
    };
    let what = match &linked.item_id {
        None => format!("step \"{}\"", linked.step_id),
        Some(item_id) => format!("item \"{item_id}\" of step \"{}\"", linked.step_id),
    };
    Ok(Some(format!(
        "this session belongs to {what} of Workflow \"{}\" (#{}), {advice}, not from here",
        linked.name, linked.id
    )))
}

/// Resume mode of `POST /api/terminals` `{"resume": {"source",
/// "session_id"}, "model"?, "name"?}`: the archived session runs again in
/// a new Terminal of its project, in the working directory it recorded.
/// `400` for an invalid model or name; `404` for an unknown Source or a
/// session not archived under it; `409` with a message pointing to the
/// Workflow when the session is that of a step that is `running` or
/// in its Step terminal (no second process writes a session a step is
/// writing: its Terminal is reopened from the Workflow); `422` for a
/// session with no recorded working directory or no project, a directory
/// that is gone, or a program not on `serve`'s `PATH`; `500` when the PTY
/// or the process cannot be created. `200` with the existing Terminal's id
/// when the session is the current session of a running Terminal (nothing
/// is started, the model and name are not applied); else `201` with the
/// new Terminal's id, and the Terminal records the session as a Launched
/// session: an empty or absent name keeps the name it had.
async fn resume_terminal(state: AppState, body: ResumeBody) -> Response {
    let (model, name) = match validate_model_and_name(body.model.as_deref(), body.name.as_deref()) {
        Ok(validated) => validated,
        Err(response) => return *response,
    };
    let ResumedSession { source, session_id } = body.resume;
    let Some(source) = crate::source_named(&source) else {
        return (StatusCode::NOT_FOUND, "unknown source").into_response();
    };
    let adapter = source.adapter();

    let db_path = Arc::clone(&state.db_path);
    let lookup = {
        let session_id = session_id.clone();
        run_blocking(move || {
            let conn = archive::open_read_only(&db_path)?;
            if let Some(refusal) = step_writing_session(&conn, adapter.name(), &session_id)? {
                return Ok(Err(refusal));
            }
            Ok(Ok(archive::session_resume_target(
                &conn,
                adapter.name(),
                &session_id,
            )?))
        })
        .await
    };
    let target = match lookup {
        Ok(Err(refusal)) => return (StatusCode::CONFLICT, refusal).into_response(),
        Ok(Ok(Some(target))) => target,
        Ok(Ok(None)) => return (StatusCode::NOT_FOUND, "session not archived").into_response(),
        Err(response) => return *response,
    };
    let Some(cwd) = target.cwd.filter(|cwd| !cwd.is_empty()) else {
        return (
            StatusCode::UNPROCESSABLE_ENTITY,
            "the session has no recorded working directory",
        )
            .into_response();
    };
    let Some(project_id) = target.project_id else {
        return (
            StatusCode::UNPROCESSABLE_ENTITY,
            "the session belongs to no project",
        )
            .into_response();
    };

    let resumed = state
        .terminals
        .resume(terminal::ResumeRequest {
            project_id,
            source,
            cwd: PathBuf::from(cwd),
            session_id,
            model,
            name,
            step: None,
        })
        .await;
    let resumed = match resumed {
        Ok(resumed) => resumed,
        Err(err) => return launch_error_response(err),
    };

    let status = if resumed.already_running {
        StatusCode::OK
    } else {
        StatusCode::CREATED
    };
    (
        status,
        Json(LaunchedTerminal {
            terminal_id: resumed.terminal_id,
            cwd: None,
        }),
    )
        .into_response()
}

/// Query of `GET /api/terminals`.
#[derive(Debug, Deserialize)]
struct TerminalsQuery {
    project_id: Option<i64>,
}

/// `GET /api/terminals[?project_id=<id>]`: that project's Terminals, or
/// every Terminal without `project_id`, most recently started first;
/// `400` for a `project_id` that is not a number.
async fn list_terminals(
    State(state): State<AppState>,
    Query(query): Query<TerminalsQuery>,
) -> Response {
    let rows: Vec<TerminalRow> = state
        .terminals
        .list(query.project_id)
        .await
        .into_iter()
        .map(TerminalRow::from)
        .collect();
    Json(rows).into_response()
}

/// `GET /api/terminals/{terminal_id}`: one Terminal, `404` if unknown.
async fn terminal_detail(
    State(state): State<AppState>,
    Path(terminal_id): Path<String>,
) -> Response {
    match state.terminals.get(&terminal_id).await {
        Some(info) => Json(TerminalRow::from(info)).into_response(),
        None => (StatusCode::NOT_FOUND, "unknown terminal").into_response(),
    }
}

/// `DELETE /api/terminals/{terminal_id}`: closes the Terminal
/// ([`Terminals::close`]): `204`, `404` if unknown.
async fn close_terminal(
    State(state): State<AppState>,
    Path(terminal_id): Path<String>,
) -> Response {
    if state.terminals.close(&terminal_id).await {
        StatusCode::NO_CONTENT.into_response()
    } else {
        (StatusCode::NOT_FOUND, "unknown terminal").into_response()
    }
}

/// `GET /api/terminals/{terminal_id}/ws`: upgrades to the WebSocket of one
/// view of the Terminal ([`terminal::relay`]). Besides the security layer,
/// an `Origin` header is required (`403` when absent): a WebSocket has no
/// CORS and a browser always sends one, so only encordia's own page gets
/// through. `404` for an unknown Terminal, before upgrading.
async fn terminal_ws(
    State(state): State<AppState>,
    Path(terminal_id): Path<String>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Response {
    if !headers.contains_key(header::ORIGIN) {
        return (StatusCode::FORBIDDEN, "a WebSocket needs an Origin header").into_response();
    }
    let Some(view) = state.terminals.attach(&terminal_id).await else {
        return (StatusCode::NOT_FOUND, "unknown terminal").into_response();
    };
    let terminals = state.terminals.clone();
    let shutdown = state.shutdown.clone();
    upgrade.on_upgrade(move |socket| {
        terminal::relay::serve_view(socket, terminals, terminal_id, view, shutdown)
    })
}

/// One Workflow of `GET /api/projects/{project_id}/workflows`: its status
/// is derived from its steps ([`workflows::view`]).
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
struct WorkflowRow {
    id: i64,
    name: String,
    template_name: String,
    status: WorkflowStatus,
    started_at: DateTime<Utc>,
    ended_at: Option<DateTime<Utc>>,
    /// Where the Workflow started when it runs in a Workflow worktree
    /// (milestone 6j, ADR 0032); `null` for any other Workflow, one recorded
    /// before schema v17 included.
    start: Option<WorkflowStart>,
    /// What the Worktree cleanup did to the Workflow worktree (milestone
    /// 6r, ADR 0061): `removed` or `kept: <reason>`; `null` when none was
    /// made, one recorded before schema v22 included.
    worktree_cleanup: Option<String>,
    /// The Trigger that launched the Workflow (milestone 10, spec #387);
    /// `null` for a launch of the Run box and for any Workflow recorded
    /// before schema v19.
    trigger: Option<WorkflowTriggerLink>,
}

/// The Firing a Workflow was launched by: its trigger's name, the Occurrence
/// key and Subject (`null` without one) and the Firing's id.
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
struct WorkflowTriggerLink {
    name: String,
    key: String,
    subject: Option<String>,
    firing_id: i64,
}

impl From<&archive::StoredTriggerLink> for WorkflowTriggerLink {
    fn from(link: &archive::StoredTriggerLink) -> Self {
        WorkflowTriggerLink {
            name: link.name.clone(),
            key: link.key.clone(),
            subject: link.subject.clone(),
            firing_id: link.firing_id,
        }
    }
}

/// The Start point a Workflow worktree was created at: its ref and the
/// commit checked out.
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
struct WorkflowStart {
    #[serde(rename = "ref")]
    #[ts(rename = "ref")]
    reference: String,
    commit: String,
}

impl From<&archive::WorkflowStart> for WorkflowStart {
    fn from(start: &archive::WorkflowStart) -> Self {
        WorkflowStart {
            reference: start.reference.clone(),
            commit: start.commit.clone(),
        }
    }
}

/// The figures of a whole Workflow, shown in the header of its page (spec
/// #214, ticket #231): `cost` is the sum of its steps' Step costs and
/// `rework_cost` of their Rework costs (`null`, "not recorded", as soon as
/// a started step's is: a Workflow launched before schema v12 with a gated
/// step). The time runs from its start to its end, or to now while it has
/// not ended: `active_ms` is the union of the activity of every session its
/// units ran and `waiting` follows the by-priority rule of
/// [`stats::waiting_time`] over the Status history of all its units.
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
struct WorkflowStats {
    cost: CostJson,
    rework_cost: Option<CostJson>,
    elapsed_ms: i64,
    active_ms: i64,
    waiting: WaitingTime,
}

/// Body of `GET /api/workflows/{id}`: one Workflow, its steps in the
/// frozen template's order.
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
struct WorkflowDetail {
    id: i64,
    name: String,
    project_id: i64,
    template_name: String,
    cwd: String,
    status: WorkflowStatus,
    stop_reason: Option<StopReason>,
    started_at: DateTime<Utc>,
    ended_at: Option<DateTime<Utc>>,
    /// When the user cancelled the Workflow (milestone 6g, ADR 0021);
    /// `null` for one that was not. `status` is then `cancelled`.
    cancelled_at: Option<DateTime<Utc>>,
    /// Where the Workflow started when it runs in a Workflow worktree
    /// (milestone 6j, ADR 0032); `null` for any other Workflow, one recorded
    /// before schema v17 included.
    start: Option<WorkflowStart>,
    /// What the Worktree cleanup did to the Workflow worktree (milestone
    /// 6r, ADR 0061): `removed` or `kept: <reason>`; `null` when none was
    /// made, one recorded before schema v22 included.
    worktree_cleanup: Option<String>,
    /// The Trigger that launched the Workflow, as for [`WorkflowRow`].
    trigger: Option<WorkflowTriggerLink>,
    /// The Workflow inputs the template declares, each with the text the
    /// user gave at launch, in the frozen template's order (milestone 6i,
    /// ADR 0031); empty for a template that declares none and for a
    /// Workflow recorded before the texts were stored.
    inputs: Vec<WorkflowInputText>,
    stats: WorkflowStats,
    steps: Vec<WorkflowStepRow>,
}

/// One Workflow input of a [`WorkflowDetail`]: the question the frozen
/// template asks and the text the user gave at launch, shown as plain text.
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
struct WorkflowInputText {
    id: String,
    question: String,
    text: String,
}

/// The Workflow inputs the frozen template declares that have a text, in
/// the template's order. One without a text (a Workflow recorded before
/// its texts were stored) is left out.
fn workflow_input_rows(
    declared: &[workflow::WorkflowInput],
    texts: &BTreeMap<String, String>,
) -> Vec<WorkflowInputText> {
    declared
        .iter()
        .filter_map(|input| {
            texts.get(&input.id).map(|text| WorkflowInputText {
                id: input.id.clone(),
                question: input.question.clone(),
                text: text.clone(),
            })
        })
        .collect()
}

/// One step of a [`WorkflowDetail`]: the template API's `Step`, read from
/// the frozen text, what the run recorded for it and what it offers, so
/// the front holds no rule. `waiting_for` is `null` unless the step is
/// `waiting`; `in_step_terminal` is the pure rule of
/// [`execution::in_step_terminal`] (the step is interactive or taken over,
/// and `running` or waiting for the user: "Step done" and "Reopen
/// terminal" apply to it); `can_take_over` is the pure rule of
/// [`execution::can_take_over`]; `taken_over_at` is the date of the
/// step's Takeover; `terminal` is the step's Terminal, `null` until the
/// engine opens one; `can_retry` is the pure rule of
/// [`execution::can_retry`].
///
/// A step that repeats over another (spec #123) has no session, Terminal or
/// action of its own, only its items do (`items` is `null` until they are
/// frozen, then every item in run order): its `waiting_for`, `session`,
/// `taken_over_at` and `terminal` are `null`, `in_step_terminal`,
/// `can_take_over` and `can_retry` `false` and `earlier_sessions` empty (the items carry theirs; its own
/// `failure` is only set when its items could not be frozen). Its `status`
/// is derived from its items
/// ([`execution::repeated_step_status`]) and its `deliverable` is their
/// concatenation once all are done. `input` is the text the user gave the
/// step at launch, frozen with the Workflow (`null` for a step that
/// declares no `input`): the one the step's own `Step.input` question asked
/// for. Items do not repeat it.
///
/// `warning` is the step's Step warning (ticket #272), what encordia
/// reports on it without failing it, `null` when it has none; a repeated
/// step's is always `null`, its items carry theirs.
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
struct WorkflowStepRow {
    step: Step,
    status: StepStatus,
    input: Option<String>,
    waiting_for: Option<WaitingFor>,
    in_step_terminal: bool,
    can_take_over: bool,
    can_retry: bool,
    session: Option<WorkflowSession>,
    deliverable: Option<String>,
    failure: Option<String>,
    started_at: Option<DateTime<Utc>>,
    ended_at: Option<DateTime<Utc>>,
    taken_over_at: Option<DateTime<Utc>>,
    warning: Option<String>,
    terminal: Option<WorkflowStepTerminal>,
    items: Option<Vec<WorkflowItemRow>>,
    /// The Step cost and its breakdowns (spec #214): every session of the
    /// step, current and earlier, with all their agents; for a repeated
    /// step the sums over its items. `null` until the step first starts.
    stats: Option<UnitStats>,
    earlier_sessions: Vec<WorkflowEarlierSession>,
}

/// One item of a repeated step, in a [`WorkflowStepRow`]. It carries what
/// its own actions need (ticket #163), computed with the pure rules of
/// [`execution`] applied to the item: `waiting_for` is `null` unless the
/// item is `waiting`, `in_step_terminal` is [`execution::in_step_terminal`],
/// `can_take_over` and `can_retry` are
/// [`execution::can_take_over`] and [`execution::can_retry`], and
/// `terminal` is the item's Terminal, `null` until the engine opens one.
/// `worktree` (absolute path) and `branch` say where an item of a parallel
/// step works (ticket #169): both `null` for an item of a step that is not
/// parallel and until the item starts; they stay once the item is done,
/// its worktree removed. `merge` says how a done item of a parallel step
/// was merged, `null` for any other item.
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
struct WorkflowItemRow {
    id: String,
    needs: Vec<String>,
    prompt: String,
    status: StepStatus,
    waiting_for: Option<WaitingFor>,
    in_step_terminal: bool,
    can_take_over: bool,
    can_retry: bool,
    session: Option<WorkflowSession>,
    deliverable: Option<String>,
    failure: Option<String>,
    started_at: Option<DateTime<Utc>>,
    ended_at: Option<DateTime<Utc>>,
    taken_over_at: Option<DateTime<Utc>>,
    warning: Option<String>,
    terminal: Option<WorkflowStepTerminal>,
    worktree: Option<String>,
    branch: Option<String>,
    merge: Option<WorkflowItemMerge>,
    /// The Conflict resolution the item recorded (ADR 0028), `null` for an
    /// item with no conflict; kept once the item is done.
    conflict_resolution: Option<WorkflowItemConflictResolution>,
    /// `null` until the item first starts.
    stats: Option<UnitStats>,
    earlier_sessions: Vec<WorkflowEarlierSession>,
}

/// How the done item of a parallel step was merged into the Workflow's
/// directory (ADR 0013): by its merge commit, or not at all when its
/// branch held no commit.
#[derive(Debug, Serialize, ts_rs::TS)]
#[serde(tag = "state", rename_all = "snake_case")]
#[ts(export)]
enum WorkflowItemMerge {
    Merged { commit: String },
    Nothing,
}

/// The merge conflict an item recorded and where its resolution stands
/// (spec #285): the sha its session merges and the conflicting files.
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
struct WorkflowItemConflictResolution {
    state: ConflictResolutionState,
    commit: String,
    files: Vec<String>,
}

impl From<&archive::ItemMerge> for WorkflowItemMerge {
    fn from(merge: &archive::ItemMerge) -> WorkflowItemMerge {
        match merge {
            archive::ItemMerge::Merged { commit } => WorkflowItemMerge::Merged {
                commit: commit.clone(),
            },
            archive::ItemMerge::Nothing => WorkflowItemMerge::Nothing,
        }
    }
}

/// A session a step or item ran before its current one: replaced by a
/// Retry (with the failure it replaced) or by a Resume.
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
struct WorkflowEarlierSession {
    session: WorkflowSession,
    started_at: DateTime<Utc>,
    replaced_at: DateTime<Utc>,
    #[ts(type = "\"retry\" | \"resume\"")]
    replaced_by: String,
    failure: Option<String>,
}

/// The Terminal of a step, as the step row shows it.
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
struct WorkflowStepTerminal {
    id: String,
    #[ts(inline)]
    state: TerminalState,
}

/// The session a step ran.
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
struct WorkflowSession {
    #[ts(type = "\"claude-code\" | \"omp\" | \"opencode\" | \"copilot\"")]
    source: String,
    session_id: String,
}

/// A [`workflows::WorkflowChange`] as the `workflow-change` SSE event's
/// `data`: `{"workflow_id": ..., "project_id": ...}`, sent whenever a
/// Workflow is created or changes. Exported to TypeScript as
/// `WorkflowChange`.
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export, rename = "WorkflowChange")]
struct WorkflowChangeJson {
    workflow_id: i64,
    project_id: i64,
}

impl From<workflows::WorkflowChange> for WorkflowChangeJson {
    fn from(change: workflows::WorkflowChange) -> Self {
        WorkflowChangeJson {
            workflow_id: change.workflow_id,
            project_id: change.project_id,
        }
    }
}

fn workflow_row(stored: &archive::StoredWorkflow) -> anyhow::Result<WorkflowRow> {
    Ok(WorkflowRow {
        id: stored.id,
        name: stored.name.clone(),
        template_name: stored.template_name.clone(),
        status: workflows::view(stored)?.status,
        started_at: stored.started_at,
        ended_at: stored.ended_at,
        start: stored.start.as_ref().map(WorkflowStart::from),
        worktree_cleanup: stored.worktree_cleanup.clone(),
        trigger: stored.trigger.as_ref().map(WorkflowTriggerLink::from),
    })
}

/// The Terminal a step or item has open, if any: the most recently started
/// Terminal of the engine that runs this step (`terminals` lists the most
/// recent first). A closed Terminal is forgotten by the Terminals, so a
/// step has none once it was closed.
fn step_terminal(
    terminals: &[terminal::TerminalInfo],
    workflow_id: i64,
    step_id: &str,
    item_id: Option<&str>,
) -> Option<WorkflowStepTerminal> {
    terminals
        .iter()
        .find(|info| {
            info.step.as_ref().is_some_and(|link| {
                link.workflow_id == workflow_id
                    && link.step_id == step_id
                    && link.item_id.as_deref() == item_id
            })
        })
        .map(|info| WorkflowStepTerminal {
            id: info.id.clone(),
            state: match info.exit {
                None => TerminalState::Running,
                Some(_) => TerminalState::Exited,
            },
        })
}

fn workflow_session(source: &str, session_id: String) -> WorkflowSession {
    WorkflowSession {
        source: source.to_string(),
        session_id,
    }
}

fn earlier_sessions_json(
    source: &str,
    sessions: &[archive::StoredEarlierSession],
) -> Vec<WorkflowEarlierSession> {
    sessions
        .iter()
        .map(|earlier| WorkflowEarlierSession {
            session: workflow_session(source, earlier.session_id.clone()),
            started_at: earlier.started_at,
            replaced_at: earlier.replaced_at,
            replaced_by: earlier.replaced_by.clone(),
            failure: earlier.failure.clone(),
        })
        .collect()
}

/// The figures of the LLM calls of each session a Workflow ran, by Source
/// and session id: what its units' Step costs sum.
type SessionStats = HashMap<(String, String), CallsStats>;

/// The LLM calls of each agent of a session (the main agent first) and its
/// Tool calls, every agent's.
struct SessionCallsAndTools {
    agents: Vec<Vec<LlmCallUsage>>,
    /// The Agent kind of each of `agents`.
    kinds: Vec<stats::AgentKind>,
    tools: Vec<stats::ToolSpan>,
}

/// What a Workflow's units' figures are computed from, all read from the
/// Archive with no re-parse.
struct WorkflowFigures {
    /// The LLM calls of each session a unit ran.
    sessions: SessionStats,
    /// The activity intervals of each of those sessions.
    activity: HashMap<(String, String), Vec<stats::Interval>>,
    /// The cost and date of each LLM call of each of those sessions, every
    /// agent's: what the Rework cost picks the calls after a refusal from.
    dated_costs: HashMap<(String, String), Vec<stats::DatedCost>>,
    /// The LLM calls of each agent and the Tool calls of each of those
    /// sessions: what the Cache rewrites (spec #504) are found in.
    calls: HashMap<(String, String), SessionCallsAndTools>,
    /// The Price history the Rewrite cost is priced with.
    prices: PriceHistory,
    /// The Status history of every unit.
    states: Vec<archive::StoredUnitState>,
    /// The end of the window of a unit that has not ended.
    now: DateTime<Utc>,
}

/// Reads, from `llm_calls`, `tool_calls` and `workflow_unit_states`, the
/// figures of every session the steps and items of `stored` ran, current
/// and earlier ones, and the Workflow's Status history. A session missing
/// from the Archive has none.
fn workflow_figures(
    conn: &rusqlite::Connection,
    stored: &archive::StoredWorkflow,
    prices: &PriceHistory,
    now: DateTime<Utc>,
) -> anyhow::Result<WorkflowFigures> {
    let mut figures = WorkflowFigures {
        sessions: SessionStats::new(),
        activity: HashMap::new(),
        states: archive::read_unit_states(conn, stored.id)?,
        now,
        dated_costs: HashMap::new(),
        calls: HashMap::new(),
        prices: prices.clone(),
    };
    for row in &stored.steps {
        let unit_sessions = row_session_ids(row)
            .chain(row.items.iter().flat_map(item_session_ids))
            .map(|session_id| (row.source.clone(), session_id));
        for key in unit_sessions {
            if figures.sessions.contains_key(&key) {
                continue;
            }
            // The main agent is first. A subagent's calls count for the
            // unit's cost, but its context is its own: the Peak context
            // size is the main agent's.
            let agents = archive::read_session_agent_calls(conn, &key.0, &key.1)?;
            let mut calls = CallsStats::default();
            let mut dated = Vec::new();
            let mut main_peak = None;
            for (position, agent_calls) in agents.iter().enumerate() {
                let agent = CallsStats::of_agent(agent_calls, prices);
                dated.extend(stats::dated_call_costs(agent_calls, prices));
                if position == 0 {
                    main_peak = agent.peak_context;
                }
                calls.merge(&agent);
            }
            calls.peak_context = main_peak;
            let activity = archive::read_session_activity(conn, &key.0, &key.1)?;
            figures.activity.insert(key.clone(), activity);
            figures.dated_costs.insert(key.clone(), dated);
            let tools = archive::read_session_tool_spans(conn, &key.0, &key.1)?;
            let kinds = archive::read_session_agent_kinds(conn, &key.0, &key.1)?;
            figures.calls.insert(
                key.clone(),
                SessionCallsAndTools {
                    agents,
                    kinds,
                    tools,
                },
            );
            figures.sessions.insert(key, calls);
        }
    }
    Ok(figures)
}

/// The sessions a step ran itself, in the order they ran: its earlier ones,
/// then its current one.
fn row_session_ids(row: &archive::StoredWorkflowStep) -> impl Iterator<Item = String> {
    row.earlier_sessions
        .iter()
        .map(|earlier| earlier.session_id.clone())
        .chain(row.session_id.clone())
}

/// The sessions an item ran, in the order they ran: its earlier ones, then
/// its current one.
fn item_session_ids(item: &archive::StoredWorkflowItem) -> impl Iterator<Item = String> {
    item.earlier_sessions
        .iter()
        .map(|earlier| earlier.session_id.clone())
        .chain(item.session_id.clone())
}

/// The Step cost of a unit and its breakdowns: the sum over `session_ids`,
/// every session of the unit with all its agents.
fn unit_calls_stats(
    source: &str,
    session_ids: impl Iterator<Item = String>,
    sessions: &SessionStats,
) -> CallsStats {
    let mut stats = CallsStats::default();
    for session_id in session_ids {
        if let Some(session) = sessions.get(&(source.to_string(), session_id)) {
            stats.merge(session);
        }
    }
    stats
}

/// The Elapsed, Active and Waiting time of a window (spec #214, ADR 0019),
/// in milliseconds: what a unit's and a Workflow's figures share.
struct TimeFigures {
    elapsed_ms: i64,
    active_ms: i64,
    waiting: WaitingTime,
}

impl TimeFigures {
    /// The time of `window` given the `active` intervals of its sessions
    /// and the Status history `states` its waiting is told apart by.
    fn of(
        window: stats::Interval,
        active: &[stats::Interval],
        states: &[stats::StateInterval],
    ) -> Self {
        TimeFigures {
            elapsed_ms: stats::elapsed_time(window).num_milliseconds(),
            active_ms: stats::union_length(active, Some(window)).num_milliseconds(),
            waiting: stats::waiting_time(window, active, states).into(),
        }
    }
}

/// The time of a unit that started at `started_at` and ended at `ended_at`
/// (`None` while it has not): its window ends at now. `sessions` are the
/// sessions it ran, `states` the Status history intervals of the unit, or
/// of all the items of a repeated step.
fn unit_time(
    figures: &WorkflowFigures,
    source: &str,
    sessions: impl Iterator<Item = String>,
    states: &[stats::StateInterval],
    started_at: DateTime<Utc>,
    ended_at: Option<DateTime<Utc>>,
) -> TimeFigures {
    let window = stats::unit_window(started_at, ended_at, figures.now);
    let active: Vec<stats::Interval> = sessions
        .filter_map(|session_id| figures.activity.get(&(source.to_string(), session_id)))
        .flatten()
        .copied()
        .collect();
    TimeFigures::of(window, &active, states)
}

/// The Status history intervals of the unit `step_id`, `item_id` (`None`
/// for a step), or of all the items of the repeated step `step_id` when
/// `all_items` is set.
fn unit_states(
    figures: &WorkflowFigures,
    step_id: &str,
    item_id: Option<&str>,
    all_items: bool,
) -> Vec<stats::StateInterval> {
    figures
        .states
        .iter()
        .filter(|stored| {
            stored.step_id == step_id && (all_items || stored.item_id.as_deref() == item_id)
        })
        .map(|stored| stored.interval)
        .collect()
}

/// The Rework cost and the counters of a unit, or of a repeated step's items
/// added up.
struct Rework {
    cost: CostSum,
    counters: stats::Counters,
    gate_refusals: u32,
    conflict_resolutions: u32,
}

impl Rework {
    /// What a unit with no rework has: a known cost of 0.
    fn none() -> Self {
        Rework {
            cost: CostSum::recorded(0.0),
            counters: stats::Counters::default(),
            gate_refusals: 0,
            conflict_resolutions: 0,
        }
    }

    fn add(&mut self, other: &Rework) {
        self.cost += other.cost;
        self.counters.failures += other.counters.failures;
        self.counters.retries += other.counters.retries;
        self.counters.takeovers += other.counters.takeovers;
        self.gate_refusals += other.gate_refusals;
        self.conflict_resolutions += other.conflict_resolutions;
    }
}

/// What the cost audit of a unit (spec #504) finds in its sessions: the Cache
/// rewrites and the rows of the "By Agent kind" table.
#[derive(Default)]
struct CostAudit {
    rewrites: stats::RewriteStats,
    kinds: Vec<stats::AgentKindStats>,
}

impl CostAudit {
    fn merge(&mut self, other: &CostAudit) {
        self.rewrites.merge(&other.rewrites);
        stats::merge_agent_kinds(&mut self.kinds, &other.kinds);
    }
}

/// The cost audit of the unit that ran `session_ids`: that of each
/// session, with the Cache lifetime of the Source and the unit's own Status
/// history `states`. `interactive` is whether the unit is an Interactive
/// step or was taken over.
fn unit_cost_audit(
    figures: &WorkflowFigures,
    source: &str,
    session_ids: impl Iterator<Item = String>,
    states: &[stats::StateInterval],
    interactive: bool,
) -> CostAudit {
    let lifetime = stats::cache_lifetime(match source {
        "opencode" => SourceKind::OpenCode,
        "copilot" => SourceKind::Copilot,
        "claude-code" => SourceKind::ClaudeCode,
        _ => SourceKind::OhMyPi,
    });
    let mut audit = CostAudit::default();
    for session_id in session_ids {
        let Some(session_calls) = figures.calls.get(&(source.to_string(), session_id)) else {
            continue;
        };
        let context = stats::RewriteContext {
            lifetime,
            interactive,
        };
        let found = stats::find_cache_rewrites(
            &session_calls.agents,
            &session_calls.tools,
            states,
            &figures.prices,
            &context,
        );
        let session = CostAudit {
            rewrites: stats::RewriteStats::of(&found),
            kinds: stats::agent_kind_stats(
                &session_calls.kinds,
                &session_calls.agents,
                &found,
                &figures.prices,
            ),
        };
        audit.merge(&session);
    }
    audit
}

/// The cost audit of an item.
fn item_cost_audit(
    figures: &WorkflowFigures,
    step: &Step,
    source: &str,
    item: &archive::StoredWorkflowItem,
) -> CostAudit {
    let states = unit_states(figures, &step.id, Some(&item.item_id), false);
    unit_cost_audit(
        figures,
        source,
        item_session_ids(item),
        &states,
        step.interactive || item.taken_over_at.is_some(),
    )
}

/// The [`Rework`] of one unit (spec #214): `states` is its Status history,
/// `earlier` its earlier sessions, `session_id` its current one and
/// `failed_now` whether it is `failed`. The calls of the current session
/// that started after its first refusal or its Takeover (those of an
/// earlier session already count whole) are redone work.
fn unit_rework(
    figures: &WorkflowFigures,
    source: &str,
    states: &[stats::StateInterval],
    earlier: &[archive::StoredEarlierSession],
    session_id: Option<&str>,
    taken_over_at: Option<DateTime<Utc>>,
    failed_now: bool,
) -> Rework {
    let session_key = |session_id: &str| (source.to_string(), session_id.to_string());
    let earlier_costs: Vec<CostSum> = earlier
        .iter()
        .filter_map(|session| figures.sessions.get(&session_key(&session.session_id)))
        .map(|session| session.cost)
        .collect();
    let refusals = stats::gate_refusals(states);
    let resolutions = stats::resolution_starts(states);
    let since = stats::rework_since(
        &refusals,
        taken_over_at,
        &resolutions,
        earlier.last().map(|session| session.replaced_at),
    );
    let current = session_id
        .and_then(|session_id| figures.dated_costs.get(&session_key(session_id)))
        .map_or(&[][..], Vec::as_slice);
    let facts: Vec<stats::EarlierSession> = earlier
        .iter()
        .map(|session| stats::EarlierSession {
            replaced_by_retry: session.replaced_by == archive::REPLACED_BY_RETRY,
            failed: session.failure.is_some(),
        })
        .collect();
    Rework {
        cost: stats::rework_cost(&earlier_costs, current, since),
        counters: stats::counters(&facts, failed_now, taken_over_at.is_some()),
        gate_refusals: refusals.len() as u32,
        conflict_resolutions: stats::conflict_resolutions(states),
    }
}

/// A [`UnitStats`] from the unit's calls, its time figures and its rework.
/// `gated` is whether its step has a gate: without a Status history (a
/// Workflow launched before schema v12) a refusal left no trace, so the
/// Rework cost of a gated unit is unknown and no unit has a refusal count;
/// an ungated one could not be refused.
fn unit_stats(
    figures: &WorkflowFigures,
    gated: bool,
    calls: &CallsStats,
    time: TimeFigures,
    rework: &Rework,
    audit: &CostAudit,
) -> UnitStats {
    let recorded = !figures.states.is_empty();
    UnitStats {
        cost: CostJson::from(calls.cost),
        by_model: model_stats_json(calls),
        cost_by_kind: calls.cost_by_kind,
        cache_hit_rate: calls.cache_hit_rate(),
        peak_context: calls.peak_context,
        elapsed_ms: time.elapsed_ms,
        active_ms: time.active_ms,
        waiting: time.waiting,
        rework_cost: (recorded || !gated).then(|| CostJson::from(rework.cost)),
        failures: rework.counters.failures,
        retries: rework.counters.retries,
        takeovers: rework.counters.takeovers,
        gate_refusals: recorded.then_some(rework.gate_refusals),
        conflict_resolutions: rework.conflict_resolutions,
        cache_rewrites: CacheRewritesJson::from(&audit.rewrites),
        by_agent_kind: agent_kind_rows(&audit.kinds, &calls.cost),
    }
}

/// The calls figures and the [`Rework`] of a step: what its [`UnitStats`]
/// and the Workflow's sums both need, computed once per step.
struct StepFigures {
    calls: CallsStats,
    rework: Rework,
    audit: CostAudit,
}

/// The [`StepFigures`] of each of `steps`, in their order.
fn steps_figures(
    steps: &[(Step, archive::StoredWorkflowStep)],
    figures: &WorkflowFigures,
) -> Vec<StepFigures> {
    steps
        .iter()
        .map(|(step, row)| step_figures(step, row, figures))
        .collect()
}

/// The [`StepFigures`] of a step: its own sessions', or, for a repeated
/// step, the sums over its items'.
fn step_figures(
    step: &Step,
    row: &archive::StoredWorkflowStep,
    figures: &WorkflowFigures,
) -> StepFigures {
    let mut calls = unit_calls_stats(&row.source, row_session_ids(row), &figures.sessions);
    for item in &row.items {
        calls.merge(&unit_calls_stats(
            &row.source,
            item_session_ids(item),
            &figures.sessions,
        ));
    }
    // The step's own sessions, or, for a repeated step, its items'. Its
    // status is derived from theirs: it counts for a failure only when
    // there is no item that failed.
    let mut rework = Rework::none();
    if row.items.is_empty() {
        let own_states = unit_states(figures, &row.step_id, None, false);
        rework.add(&unit_rework(
            figures,
            &row.source,
            &own_states,
            &row.earlier_sessions,
            row.session_id.as_deref(),
            row.taken_over_at,
            row.status == StepStatus::Failed,
        ));
    }
    for item in &row.items {
        rework.add(&item_rework(figures, &row.source, &row.step_id, item));
    }
    let mut audit = unit_cost_audit(
        figures,
        &row.source,
        row_session_ids(row),
        &unit_states(figures, &row.step_id, None, false),
        step.interactive || row.taken_over_at.is_some(),
    );
    for item in &row.items {
        audit.merge(&item_cost_audit(figures, step, &row.source, item));
    }
    StepFigures {
        calls,
        rework,
        audit,
    }
}

/// The [`UnitStats`] of a step whose calls and rework are `own`: `null`
/// until it first starts. A repeated step has no session of its own, so
/// its figures are the sums over its items'; its time is that of its own
/// window, over all its items' sessions and Status history.
fn step_stats(
    row: &archive::StoredWorkflowStep,
    step: &Step,
    own: &StepFigures,
    figures: &WorkflowFigures,
) -> Option<UnitStats> {
    let started_at = row.started_at?;
    let sessions = row_session_ids(row).chain(row.items.iter().flat_map(item_session_ids));
    let states = unit_states(figures, &row.step_id, None, true);
    let time = unit_time(
        figures,
        &row.source,
        sessions,
        &states,
        started_at,
        row.ended_at,
    );

    Some(unit_stats(
        figures,
        step.gate,
        &own.calls,
        time,
        &own.rework,
        &own.audit,
    ))
}

/// The Step cost of a Workflow and its Rework cost (`None`, "not recorded",
/// as soon as a started step has a gate and the Workflow has no Status
/// history): the sums over its started steps.
fn workflow_costs(
    steps: &[(Step, archive::StoredWorkflowStep)],
    steps_figures: &[StepFigures],
    figures: &WorkflowFigures,
) -> (CostSum, Option<CostSum>) {
    let mut cost = CostSum::default();
    let mut rework = CostSum::recorded(0.0);
    let recorded = !figures.states.is_empty();
    let mut rework_known = true;
    for ((step, row), own) in steps.iter().zip(steps_figures) {
        if row.started_at.is_none() {
            continue;
        }
        cost += own.calls.cost;
        rework += own.rework.cost;
        rework_known &= recorded || !step.gate;
    }
    (cost, rework_known.then_some(rework))
}

/// The [`WorkflowStats`] of `stored`, whose steps are `steps` in the
/// frozen template's order and `steps_figures` theirs, in the same order. A
/// step that has not started has no cost, no rework and no gate that could
/// have been refused.
fn workflow_stats(
    stored: &archive::StoredWorkflow,
    steps: &[(Step, archive::StoredWorkflowStep)],
    steps_figures: &[StepFigures],
    figures: &WorkflowFigures,
) -> WorkflowStats {
    let (cost, rework) = workflow_costs(steps, steps_figures, figures);
    let time = workflow_time(stored, figures);
    let time = TimeFigures::of(time.window, &time.active, &time.states);
    WorkflowStats {
        cost: CostJson::from(cost),
        rework_cost: rework.map(CostJson::from),
        elapsed_ms: time.elapsed_ms,
        active_ms: time.active_ms,
        waiting: time.waiting,
    }
}

/// The time of a Workflow as a whole: its window (to now while it has not
/// ended), the activity intervals of every session its units ran and the
/// Status history of all its units.
fn workflow_time(
    stored: &archive::StoredWorkflow,
    figures: &WorkflowFigures,
) -> stats::WorkflowTime {
    stats::WorkflowTime {
        window: stats::unit_window(stored.started_at, stored.ended_at, figures.now),
        active: figures.activity.values().flatten().copied().collect(),
        states: figures
            .states
            .iter()
            .map(|stored| stored.interval)
            .collect(),
    }
}

/// The [`Rework`] of an item.
fn item_rework(
    figures: &WorkflowFigures,
    source: &str,
    step_id: &str,
    item: &archive::StoredWorkflowItem,
) -> Rework {
    let states = unit_states(figures, step_id, Some(&item.item_id), false);
    unit_rework(
        figures,
        source,
        &states,
        &item.earlier_sessions,
        item.session_id.as_deref(),
        item.taken_over_at,
        item.status == StepStatus::Failed,
    )
}

/// The [`UnitStats`] of an item: `null` until it first starts.
fn item_stats(
    source: &str,
    step: &Step,
    item: &archive::StoredWorkflowItem,
    figures: &WorkflowFigures,
) -> Option<UnitStats> {
    let started_at = item.started_at?;
    let calls = unit_calls_stats(source, item_session_ids(item), &figures.sessions);
    let states = unit_states(figures, &step.id, Some(&item.item_id), false);
    let time = unit_time(
        figures,
        source,
        item_session_ids(item),
        &states,
        started_at,
        item.ended_at,
    );
    let rework = item_rework(figures, source, &step.id, item);
    let audit = item_cost_audit(figures, step, source, item);
    Some(unit_stats(
        figures, step.gate, &calls, time, &rework, &audit,
    ))
}

/// The items of a repeated step in run order ([`execution::item_order`]);
/// `None` until they are frozen. `terminals` are the step Terminals open
/// now, `figures` those of the Workflow's units.
fn items_json(
    stored: &archive::StoredWorkflow,
    step: &Step,
    row: &archive::StoredWorkflowStep,
    terminals: &[terminal::TerminalInfo],
    figures: &WorkflowFigures,
) -> Option<Vec<WorkflowItemRow>> {
    if row.items.is_empty() {
        return None;
    }
    let items = row_items(row);
    let statuses: Vec<StepStatus> = row.items.iter().map(|item| item.status).collect();
    let rows = execution::item_order(&items)
        .iter()
        .filter_map(|id| row.items.iter().find(|item| &item.item_id == id))
        .map(|item| {
            let taken_over = item.taken_over_at.is_some();
            // A second session would share the Workflow's directory with
            // the active item of a step that runs one at a time.
            let alone =
                execution::other_active_item(&items, &statuses, step.parallel, &item.item_id)
                    .is_none();
            WorkflowItemRow {
                id: item.item_id.clone(),
                needs: item.needs.clone(),
                prompt: item.prompt.clone(),
                status: item.status,
                waiting_for: execution::waiting_for(step, item.status, taken_over),
                in_step_terminal: execution::in_step_terminal(step, item.status, taken_over),
                can_take_over: alone
                    && execution::can_take_over(
                        step,
                        item.status,
                        taken_over,
                        item.session_id.is_some(),
                        stored.stop_reason,
                        stored.cancelled_at.is_some(),
                    ),
                can_retry: alone
                    && execution::can_retry(
                        item.status,
                        stored.stop_reason,
                        stored.cancelled_at.is_some(),
                    ),
                session: item
                    .session_id
                    .clone()
                    .map(|session_id| workflow_session(&row.source, session_id)),
                deliverable: item.deliverable.clone(),
                failure: item.failure.clone(),
                started_at: item.started_at,
                ended_at: item.ended_at,
                taken_over_at: item.taken_over_at,
                warning: item.warning.clone(),
                terminal: step_terminal(terminals, stored.id, &step.id, Some(&item.item_id)),
                worktree: item.worktree.as_ref().map(|worktree| worktree.path.clone()),
                branch: item
                    .worktree
                    .as_ref()
                    .map(|worktree| worktree.branch.clone()),
                merge: item.merge.as_ref().map(WorkflowItemMerge::from),
                conflict_resolution: item.conflict.as_ref().map(|conflict| {
                    WorkflowItemConflictResolution {
                        state: execution::conflict_resolution_state(step, item.status, taken_over),
                        commit: conflict.commit.clone(),
                        files: conflict.files.clone(),
                    }
                }),
                stats: item_stats(&row.source, step, item, figures),
                earlier_sessions: earlier_sessions_json(&row.source, &item.earlier_sessions),
            }
        })
        .collect();
    Some(rows)
}

/// A Workflow read through its frozen template, with the step Terminals
/// that are open now (`terminals`, from the Terminals handle) and the
/// figures of the sessions its units ran (`sessions`).
fn workflow_detail_json(
    stored: &archive::StoredWorkflow,
    terminals: &[terminal::TerminalInfo],
    figures: &WorkflowFigures,
) -> anyhow::Result<WorkflowDetail> {
    let view = workflows::view(stored)?;
    let inputs = workflow_input_rows(&view.workflow_inputs, &stored.workflow_inputs);
    let steps_figures = steps_figures(&view.steps, figures);
    Ok(WorkflowDetail {
        id: stored.id,
        name: stored.name.clone(),
        project_id: stored.project_id,
        template_name: stored.template_name.clone(),
        cwd: stored.cwd.clone(),
        status: view.status,
        stop_reason: stored.stop_reason,
        started_at: stored.started_at,
        ended_at: stored.ended_at,
        cancelled_at: stored.cancelled_at,
        start: stored.start.as_ref().map(WorkflowStart::from),
        worktree_cleanup: stored.worktree_cleanup.clone(),
        trigger: stored.trigger.as_ref().map(WorkflowTriggerLink::from),
        inputs,
        stats: workflow_stats(stored, &view.steps, &steps_figures, figures),
        steps: view
            .steps
            .into_iter()
            .zip(&steps_figures)
            .map(|((step, row), own_figures)| {
                // A repeated step has no session, Terminal or action of its
                // own: they live on its items.
                let own = step.for_each.is_none();
                let taken_over = row.taken_over_at.is_some();
                WorkflowStepRow {
                    waiting_for: execution::waiting_for(&step, row.status, taken_over)
                        .filter(|_| own),
                    in_step_terminal: own
                        && execution::in_step_terminal(&step, row.status, taken_over),
                    can_take_over: own
                        && execution::can_take_over(
                            &step,
                            row.status,
                            taken_over,
                            row.session_id.is_some(),
                            stored.stop_reason,
                            stored.cancelled_at.is_some(),
                        ),
                    can_retry: own
                        && execution::can_retry(
                            row.status,
                            stored.stop_reason,
                            stored.cancelled_at.is_some(),
                        ),
                    session: row
                        .session_id
                        .clone()
                        .filter(|_| own)
                        .map(|session_id| workflow_session(&row.source, session_id)),
                    failure: row.failure.clone(),
                    taken_over_at: row.taken_over_at.filter(|_| own),
                    warning: row.warning.clone().filter(|_| own),
                    terminal: step_terminal(terminals, stored.id, &step.id, None),
                    items: items_json(stored, &step, &row, terminals, figures),
                    stats: step_stats(&row, &step, own_figures, figures),
                    earlier_sessions: if own {
                        earlier_sessions_json(&row.source, &row.earlier_sessions)
                    } else {
                        Vec::new()
                    },
                    step,
                    status: row.status,
                    deliverable: row.deliverable,
                    input: row.input,
                    started_at: row.started_at,
                    ended_at: row.ended_at,
                }
            })
            .collect(),
    })
}

/// One item of a [`TemplateStepStats`]: its figures, `null` until it first
/// starts.
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
struct TemplateItemStats {
    id: String,
    stats: Option<UnitStats>,
}

/// One step of a [`TemplateWorkflowRow`], matched across the series by its
/// `id`: the figures of the step as the Workflow page gives them
/// ([`UnitStats`], `null` until the step first starts) and, for a repeated
/// step, each of its items in run order (`null` for a step that does not
/// repeat and until its items are frozen).
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
struct TemplateStepStats {
    id: String,
    status: StepStatus,
    stats: Option<UnitStats>,
    items: Option<Vec<TemplateItemStats>>,
}

/// One Workflow of `GET /api/projects/{project_id}/templates/{name}/workflows`
/// (spec #214, 7c): its status and dates, whether the template it froze
/// differs from the previous Workflow's, its own figures (its steps' added
/// up; its time is the Workflow's own window over all its sessions and
/// Status history) and one [`TemplateStepStats`] per step of that frozen
/// template. A step the frozen template does not have is absent from
/// `steps`, not a zero.
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
struct TemplateWorkflowRow {
    id: i64,
    name: String,
    status: WorkflowStatus,
    started_at: DateTime<Utc>,
    ended_at: Option<DateTime<Utc>>,
    template_changed: bool,
    cost: CostJson,
    cost_by_kind: KindCosts,
    by_model: Vec<ModelStatsJson>,
    /// `null` ("not recorded") when a step that started has a gate and the
    /// Workflow has no Status history, as [`UnitStats::rework_cost`].
    rework_cost: Option<CostJson>,
    elapsed_ms: i64,
    active_ms: i64,
    waiting: WaitingTime,
    steps: Vec<TemplateStepStats>,
}

/// The [`TemplateStepStats`] of a step whose calls and rework are `own`.
fn template_step_stats(
    step: &Step,
    row: &archive::StoredWorkflowStep,
    own: &StepFigures,
    figures: &WorkflowFigures,
) -> TemplateStepStats {
    let items = (!row.items.is_empty()).then(|| {
        execution::item_order(&row_items(row))
            .iter()
            .filter_map(|id| row.items.iter().find(|item| &item.item_id == id))
            .map(|item| TemplateItemStats {
                id: item.item_id.clone(),
                stats: item_stats(&row.source, step, item, figures),
            })
            .collect()
    });
    TemplateStepStats {
        id: step.id.clone(),
        status: row.status,
        stats: step_stats(row, step, own, figures),
        items,
    }
}

/// The [`TemplateWorkflowRow`] of `stored`; `template_changed` is whether
/// its frozen template differs from the previous Workflow's of the series.
fn template_workflow_row(
    stored: &archive::StoredWorkflow,
    template_changed: bool,
    figures: &WorkflowFigures,
) -> anyhow::Result<TemplateWorkflowRow> {
    let view = workflows::view(stored)?;
    let steps_figures = steps_figures(&view.steps, figures);
    let mut calls = CallsStats::default();
    let mut steps = Vec::new();
    for ((step, row), own) in view.steps.iter().zip(&steps_figures) {
        calls.merge(&own.calls);
        steps.push(template_step_stats(step, row, own, figures));
    }
    let totals = workflow_stats(stored, &view.steps, &steps_figures, figures);
    Ok(TemplateWorkflowRow {
        id: stored.id,
        name: stored.name.clone(),
        status: view.status,
        started_at: stored.started_at,
        ended_at: stored.ended_at,
        template_changed,
        cost: totals.cost,
        cost_by_kind: calls.cost_by_kind,
        by_model: model_stats_json(&calls),
        rework_cost: totals.rework_cost,
        elapsed_ms: totals.elapsed_ms,
        active_ms: totals.active_ms,
        waiting: totals.waiting,
        steps,
    })
}

/// `GET /api/projects/{project_id}/templates/{name}/workflows` (spec #214,
/// 7c): the Workflows of the template `name` in launch order, grouped by
/// the template name the Archive recorded within the project whatever
/// their directory (a renamed template is another series), each a
/// [`TemplateWorkflowRow`]. `200 []` for a template file with no Workflow;
/// `404` for an unknown project, `none` and a name with neither a file nor
/// a Workflow. Reads the Archive and the project's template files, writes
/// nothing.
async fn template_workflows(
    State(state): State<AppState>,
    Path((project_id, name)): Path<(String, String)>,
) -> Response {
    let reports = match read_project_templates(&state, &project_id).await {
        Ok(reports) => reports,
        Err(response) => return *response,
    };
    // `read_project_templates` answered, so the id is a project's.
    let Some(archive::ProjectKey::Id(id)) = parse_project_key(&project_id) else {
        return (StatusCode::NOT_FOUND, "unknown project").into_response();
    };
    let in_repository = reports.iter().any(|report| report.name == name);
    let db_path = Arc::clone(&state.db_path);
    let prices = Arc::clone(&state.prices);
    let rows = run_blocking(move || {
        let conn = archive::open_read_only(&db_path)?;
        let series = archive::list_template_workflows(&conn, id, &name)?;
        let texts: Vec<&str> = series
            .iter()
            .map(|stored| stored.template_text.as_str())
            .collect();
        let changes = stats::template_changes(&texts);
        let now = Utc::now();
        let rows = series
            .iter()
            .zip(changes)
            .map(|(stored, changed)| {
                let figures = workflow_figures(&conn, stored, &prices, now)?;
                template_workflow_row(stored, changed, &figures)
            })
            .collect::<anyhow::Result<Vec<_>>>()?;
        Ok(rows)
    })
    .await;
    match rows {
        Ok(rows) if rows.is_empty() && !in_repository => {
            (StatusCode::NOT_FOUND, "unknown template").into_response()
        }
        Ok(rows) => Json(rows).into_response(),
        Err(response) => *response,
    }
}

/// A `{workflow_id}` URL segment: ASCII digits only (no sign); anything
/// else is `None`, which the routes answer with `404`.
fn parse_workflow_id(segment: &str) -> Option<i64> {
    if segment.is_empty() || !segment.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    segment.parse().ok()
}

/// Body of `POST /api/projects/{project_id}/workflows`: a body with both a
/// `cwd` and a `new_worktree`, or with neither, is malformed (`422`, as for
/// a missing field).
#[derive(Debug, Deserialize)]
#[serde(try_from = "RawLaunchWorkflowBody")]
struct LaunchWorkflowBody {
    template: String,
    name: Option<String>,
    place: WorkflowPlace,
    /// The text of each step that declares an `input`, by step id.
    inputs: BTreeMap<String, String>,
    /// The text of each Workflow input the template declares, by input id
    /// (milestone 6i, ADR 0031).
    workflow_inputs: BTreeMap<String, String>,
}

/// Where a launched Workflow runs.
#[derive(Debug)]
enum WorkflowPlace {
    /// The project's root or one of its worktrees.
    Cwd(String),
    /// A new Workflow worktree (milestone 6j, ADR 0032).
    NewWorktree(NewWorkflowWorktree),
    /// None: the template's Start ref decides (ADR 0061).
    StartRef,
}

/// A request for a new Workflow worktree.
#[derive(Debug, Deserialize)]
struct NewWorkflowWorktree {
    /// The `ref` of a Start point, as `GET /api/projects/{id}/start-points`
    /// gives it.
    from: String,
}

/// [`LaunchWorkflowBody`] as it is on the wire.
#[derive(Debug, Deserialize)]
struct RawLaunchWorkflowBody {
    template: String,
    name: Option<String>,
    cwd: Option<String>,
    new_worktree: Option<NewWorkflowWorktree>,
    #[serde(default)]
    inputs: BTreeMap<String, String>,
    #[serde(default)]
    workflow_inputs: BTreeMap<String, String>,
}

impl TryFrom<RawLaunchWorkflowBody> for LaunchWorkflowBody {
    type Error = &'static str;

    fn try_from(raw: RawLaunchWorkflowBody) -> Result<LaunchWorkflowBody, Self::Error> {
        let place = match (raw.cwd, raw.new_worktree) {
            (Some(cwd), None) => WorkflowPlace::Cwd(cwd),
            (None, Some(worktree)) => WorkflowPlace::NewWorktree(worktree),
            (None, None) => WorkflowPlace::StartRef,
            _ => return Err("a launch takes at most one of `cwd` and `new_worktree`"),
        };
        Ok(LaunchWorkflowBody {
            template: raw.template,
            name: raw.name,
            place,
            inputs: raw.inputs,
            workflow_inputs: raw.workflow_inputs,
        })
    }
}

/// `POST /api/projects/{project_id}/workflows` `{"template", "name"?,
/// "inputs"?, "workflow_inputs"?, "cwd" | "new_worktree": {"from"}}`:
/// records a Workflow of the project's template, frozen as it is now with
/// the text of each step that asks for one (`inputs`, step id to text, `{}`
/// when absent) and of each Workflow input the template declares
/// (`workflow_inputs`, input id to text, `{}` when absent), and starts its
/// first steps (they go on by themselves, see [`workflows::Workflows`]).
/// `201` with its id and its directory. A body with both a `cwd` and a
/// `new_worktree` is `422`, nothing created. A template with a `start_from`
/// (ADR 0061) takes neither: the Workflow worktree is created at its Start
/// ref, fetched first when it is `<remote>/<branch>`; a body that gives one
/// is `400`, as is one without either for a template with no `start_from`,
/// or a Start ref that is empty or starts with `-`; `409` when the fetch
/// fails (`fetch <remote> <branch> failed: …`) or the ref resolves to no
/// commit (`unknown ref <ref>`).
/// `400` for a name that is not a valid Session name, a `cwd` that is
/// neither the project's root nor one of its worktrees, or, once every
/// other check passed, texts that do not match the template
/// ([`workflows::invalid_inputs`]: every problem, one per line, the
/// Workflow inputs first in the template's order, then the unknown
/// Workflow input ids, then the Step inputs in the template's step order);
/// `404` for an
/// unknown project, `none` or a template that is not in the project's
/// listing; `422` for a directory that is gone, an invalid template (its
/// errors in the body), a step on a Source this `serve` does not
/// index (Source and steps named), a skill that is gone (step and skill
/// named) or, for a template with a parallel step, `git` not on `serve`'s
/// `PATH`, a project that is a plain directory or a `cwd` that is not a git
/// working tree ([`workflows::parallel_refusal`]). The skills' paths are
/// resolved here, once, from the project's root. An empty or absent name becomes `<template> <YYYY-MM-DD HH:MM>`
/// in local time.
///
/// With a `new_worktree` (milestone 6j, ADR 0032) the checks above run
/// first, the directory and the parallel step's on the project's root; then,
/// all before anything is written ([`workflow_worktree::create`]): `422`
/// when `git` is not on `serve`'s `PATH`, the project has no git repository
/// or its root is not a git working tree, `400` when `from` is none of the
/// Start points read now, `409` with the reason when it is not clean and
/// `409` when the directory encordia chose exists, `500` for a git
/// failure. The Workflow worktree is then created, detached at the Start
/// point's commit under `serve`'s Workflow worktree root, and the Workflow
/// is recorded with it as its directory and with its start. A failure
/// between the two removes the worktree again ([`workflow_worktree::discard`]);
/// once the Workflow is recorded nothing removes it.
async fn launch_workflow(
    State(state): State<AppState>,
    Path(project_segment): Path<String>,
    Json(body): Json<LaunchWorkflowBody>,
) -> Response {
    let Some(archive::ProjectKey::Id(project_id)) = parse_project_key(&project_segment) else {
        return (StatusCode::NOT_FOUND, "unknown project").into_response();
    };
    let request = LaunchRequest {
        project_id,
        template: body.template,
        name: body.name,
        place: match body.place {
            WorkflowPlace::Cwd(cwd) => LaunchPlace::Cwd(cwd),
            WorkflowPlace::NewWorktree(worktree) => LaunchPlace::NewWorktree(worktree.from),
            WorkflowPlace::StartRef => LaunchPlace::StartRef,
        },
        inputs: body.inputs,
        workflow_inputs: body.workflow_inputs,
        includes: None,
        firing: None,
    };
    match launch::launch_workflow(&state.launch_context(), request).await {
        Ok(launched) => (StatusCode::CREATED, Json(launched)).into_response(),
        Err(refusal) => launch_refusal_response(refusal),
    }
}

/// The response to a launch that was refused: `400` for a name that is not
/// valid, a directory that is not allowed, texts that do not match the
/// template or a Start point that does not exist; `404` for an unknown
/// project or template; `409` for what is taken or not clean; `422` for
/// the rest; `500` for a failure.
fn launch_refusal_response(refusal: LaunchRefusal) -> Response {
    let message = refusal.to_string();
    let status = match refusal {
        LaunchRefusal::InvalidName(_)
        | LaunchRefusal::DirectoryNotAllowed
        | LaunchRefusal::InvalidInputs(_)
        | LaunchRefusal::PlaceMismatch(_)
        | LaunchRefusal::UnknownStartPoint(_) => StatusCode::BAD_REQUEST,
        LaunchRefusal::UnknownProject | LaunchRefusal::UnknownTemplate => StatusCode::NOT_FOUND,
        LaunchRefusal::WorktreeConflict(_)
        | LaunchRefusal::FetchFailed(_)
        | LaunchRefusal::UnknownRef(_) => StatusCode::CONFLICT,
        LaunchRefusal::DirectoryGone(_)
        | LaunchRefusal::InvalidTemplate(_)
        | LaunchRefusal::UnindexedSources(_)
        | LaunchRefusal::SkillNotFound(_)
        | LaunchRefusal::ParallelRefused(_)
        | LaunchRefusal::WorktreeUnprocessable(_) => StatusCode::UNPROCESSABLE_ENTITY,
        LaunchRefusal::Failed(err) => return internal_error(err),
    };
    (status, message).into_response()
}

/// `GET /api/projects/{project_id}/workflows`: the project's Workflows,
/// newest first (`[]` when it has none); `404` for an unknown project or
/// `none`, which has no repository to run a template from.
async fn list_workflows(
    State(state): State<AppState>,
    Path(project_segment): Path<String>,
) -> Response {
    let Some(archive::ProjectKey::Id(project_id)) = parse_project_key(&project_segment) else {
        return (StatusCode::NOT_FOUND, "unknown project").into_response();
    };
    match read_project_outcome(&state, archive::ProjectKey::Id(project_id)).await {
        Ok(archive::ProjectReadOutcome::Found { .. }) => {}
        Ok(archive::ProjectReadOutcome::NotFound) => {
            return (StatusCode::NOT_FOUND, "unknown project").into_response();
        }
        Err(response) => return *response,
    }
    let db_path = Arc::clone(&state.db_path);
    let rows = run_blocking(move || {
        let conn = archive::open_read_only(&db_path)?;
        archive::list_workflows(&conn, project_id)?
            .iter()
            .map(workflow_row)
            .collect::<anyhow::Result<Vec<_>>>()
    })
    .await;
    match rows {
        Ok(rows) => Json(rows).into_response(),
        Err(response) => *response,
    }
}

/// `GET /api/workflows/{workflow_id}`: one Workflow with its steps in the
/// frozen template's order, each interactive step with its open Terminal
/// (`terminal`) and each started unit with its [`UnitStats`]; `404` for an
/// unknown id.
async fn workflow_detail(
    State(state): State<AppState>,
    Path(workflow_segment): Path<String>,
) -> Response {
    let Some(id) = parse_workflow_id(&workflow_segment) else {
        return (StatusCode::NOT_FOUND, "unknown workflow").into_response();
    };
    let terminals = state.terminals.list(None).await;
    let db_path = Arc::clone(&state.db_path);
    let prices = Arc::clone(&state.prices);
    let detail = run_blocking(move || {
        let conn = archive::open_read_only(&db_path)?;
        let Some(stored) = archive::read_workflow(&conn, id)? else {
            return Ok(None);
        };
        let figures = workflow_figures(&conn, &stored, &prices, Utc::now())?;
        workflow_detail_json(&stored, &terminals, &figures).map(Some)
    })
    .await;
    match detail {
        Ok(Some(detail)) => Json(detail).into_response(),
        Ok(None) => (StatusCode::NOT_FOUND, "unknown workflow").into_response(),
        Err(response) => *response,
    }
}

/// The project of an [`InProgressWorkflowRow`] or of a [`ProjectActivity`]:
/// its id and its name, the last segment of its root.
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
struct WorkflowProject {
    id: i64,
    name: String,
}

/// A step, or one item of a repeated step, that a Workflow's row says is
/// running.
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
struct RunningUnit {
    step_id: String,
    item_id: Option<String>,
}

/// A step, or one item of a repeated step, that a Workflow's row says is
/// waiting, and what it waits for.
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
struct WaitingUnit {
    step_id: String,
    item_id: Option<String>,
    waiting_for: WaitingFor,
}

/// Why and when a `stopped` Workflow was stopped.
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
struct WorkflowStopped {
    reason: StopReason,
    at: DateTime<Utc>,
}

/// One Workflow of `GET /api/workflows` (milestone 4a, spec #344): where it
/// is, in which project, what it waits for or runs or why it stopped, and
/// the figures its page's header shows. `waiting` and `running` list the
/// units in those states, in template order then run order (empty when
/// there are none); `stopped` is `null` unless the Workflow is `stopped`.
/// `elapsed_ms` and `cost` are those of [`WorkflowStats`].
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
struct InProgressWorkflowRow {
    id: i64,
    name: String,
    template_name: String,
    status: WorkflowStatus,
    project: WorkflowProject,
    started_at: DateTime<Utc>,
    waiting: Vec<WaitingUnit>,
    running: Vec<RunningUnit>,
    stopped: Option<WorkflowStopped>,
    elapsed_ms: i64,
    cost: CostJson,
}

/// Query of `GET /api/workflows`.
#[derive(Debug, Deserialize)]
struct AllWorkflowsQuery {
    status: Option<String>,
}

/// Every Workflow status, by the name the API serializes.
const WORKFLOW_STATUSES: [(&str, WorkflowStatus); 6] = [
    ("running", WorkflowStatus::Running),
    ("waiting", WorkflowStatus::Waiting),
    ("failed", WorkflowStatus::Failed),
    ("stopped", WorkflowStatus::Stopped),
    ("done", WorkflowStatus::Done),
    ("cancelled", WorkflowStatus::Cancelled),
];

/// The statuses a `status` list names (comma separated); every status when
/// there is none. An error naming the first unknown one.
fn parse_status_filter(list: Option<&str>) -> Result<Vec<WorkflowStatus>, String> {
    let Some(list) = list else {
        return Ok(WORKFLOW_STATUSES
            .iter()
            .map(|(_, status)| *status)
            .collect());
    };
    list.split(',')
        .map(|name| {
            WORKFLOW_STATUSES
                .iter()
                .find(|(known, _)| *known == name)
                .map(|(_, status)| *status)
                .ok_or_else(|| {
                    let known: Vec<&str> =
                        WORKFLOW_STATUSES.iter().map(|(name, _)| *name).collect();
                    format!(
                        "unknown workflow status {name:?} (expected one of: {})",
                        known.join(", ")
                    )
                })
        })
        .collect()
}

/// Where a status sorts in `GET /api/workflows`: what needs the user first.
fn status_group(status: WorkflowStatus) -> u8 {
    match status {
        WorkflowStatus::Waiting => 0,
        WorkflowStatus::Running => 1,
        WorkflowStatus::Stopped => 2,
        WorkflowStatus::Failed | WorkflowStatus::Done | WorkflowStatus::Cancelled => 3,
    }
}

/// A project's name: the last non-empty segment of its root, the root
/// itself when it has none.
fn project_name(root: &str) -> String {
    root.split('/')
        .rfind(|segment| !segment.is_empty())
        .unwrap_or(root)
        .to_string()
}

/// The [`InProgressWorkflowRow`] of `stored`, whose project root is `root`.
fn in_progress_row(
    stored: &archive::StoredWorkflow,
    root: &str,
    view: &workflows::WorkflowView,
    figures: &WorkflowFigures,
) -> InProgressWorkflowRow {
    let mut waiting = Vec::new();
    let mut running = Vec::new();
    let mut note = |step: &Step, item_id: Option<&str>, status: StepStatus, taken_over: bool| {
        let step_id = step.id.clone();
        let item_id = item_id.map(str::to_string);
        if let Some(waiting_for) = execution::waiting_for(step, status, taken_over) {
            waiting.push(WaitingUnit {
                step_id,
                item_id,
                waiting_for,
            });
        } else if status == StepStatus::Running {
            running.push(RunningUnit { step_id, item_id });
        }
    };
    for (step, row) in &view.steps {
        if step.for_each.is_none() {
            note(step, None, row.status, row.taken_over_at.is_some());
            continue;
        }
        let items = row_items(row);
        let in_run_order = execution::item_order(&items)
            .into_iter()
            .filter_map(|id| row.items.iter().find(|item| item.item_id == id));
        for item in in_run_order {
            note(
                step,
                Some(&item.item_id),
                item.status,
                item.taken_over_at.is_some(),
            );
        }
    }
    let stats = workflow_stats(
        stored,
        &view.steps,
        &steps_figures(&view.steps, figures),
        figures,
    );
    let stopped = match (view.status, stored.stop_reason, stored.ended_at) {
        (WorkflowStatus::Stopped, Some(reason), Some(at)) => Some(WorkflowStopped { reason, at }),
        _ => None,
    };
    InProgressWorkflowRow {
        id: stored.id,
        name: stored.name.clone(),
        template_name: stored.template_name.clone(),
        status: view.status,
        project: WorkflowProject {
            id: stored.project_id,
            name: project_name(root),
        },
        started_at: stored.started_at,
        waiting,
        running,
        stopped,
        elapsed_ms: stats.elapsed_ms,
        cost: stats.cost,
    }
}

/// `GET /api/workflows[?status=<list>]` (milestone 4a, spec #344): the
/// Workflows of every project that is not hidden, whatever the project,
/// with their derived status ([`workflows::view`], cancelled first), keeping
/// those whose status the comma-separated `status` list names (every status
/// when it is absent). `400` naming the first unknown status. Ordered
/// `waiting`, `running`, `stopped`, then the others, the most recently
/// launched first inside each group. Only reads the Archive; no write, no
/// event.
async fn list_all_workflows(
    State(state): State<AppState>,
    Query(query): Query<AllWorkflowsQuery>,
) -> Response {
    let wanted = match parse_status_filter(query.status.as_deref()) {
        Ok(wanted) => wanted,
        Err(message) => return (StatusCode::BAD_REQUEST, message).into_response(),
    };
    let db_path = Arc::clone(&state.db_path);
    let prices = Arc::clone(&state.prices);
    let rows = run_blocking(move || {
        let conn = archive::open_read_only(&db_path)?;
        let now = Utc::now();
        let mut rows = Vec::new();
        // Newest first: the sort below keeps it inside each group.
        for (stored, root) in archive::list_visible_workflows(&conn)? {
            let view = workflows::view(&stored)?;
            if !wanted.contains(&view.status) {
                continue;
            }
            let figures = workflow_figures(&conn, &stored, &prices, now)?;
            rows.push(in_progress_row(&stored, &root, &view, &figures));
        }
        rows.sort_by_key(|row| status_group(row.status));
        Ok(rows)
    })
    .await;
    match rows {
        Ok(rows) => Json(rows).into_response(),
        Err(response) => *response,
    }
}

/// Where the Step diff of a unit comes from (ADR 0014).
#[derive(Debug)]
enum DiffSource {
    /// The raw text stored when the unit stopped working.
    Frozen(String),
    /// Computed now, against this Diff base.
    Live(String),
    /// No diff can be given, for this reason.
    Unavailable(String),
}

/// What a unit's diff columns and status say of its Step diff: a stored
/// text is frozen; else a recorded reason stands; else a unit that works
/// (`running`, or `waiting` for its gate or the user) with a base is live;
/// else it has not started, or started with no base recorded (a Workflow
/// from before schema v10).
fn diff_source(columns: archive::UnitDiff, status: StepStatus) -> DiffSource {
    if let Some(text) = columns.diff {
        return DiffSource::Frozen(text);
    }
    if let Some(reason) = columns.unavailable {
        return DiffSource::Unavailable(reason);
    }
    match (columns.base, status) {
        (Some(base), StepStatus::Running | StepStatus::Waiting) => DiffSource::Live(base),
        (_, StepStatus::Pending) => {
            DiffSource::Unavailable("the step has not started yet".to_string())
        }
        _ => DiffSource::Unavailable("no diff was recorded for this step".to_string()),
    }
}

/// A [`StepDiff`] of `files`, its totals their sums.
fn step_diff_of(
    state: DiffState,
    reason: Option<String>,
    files: Vec<FileDiff>,
    overlaps: Vec<DiffOverlap>,
) -> StepDiff {
    StepDiff {
        state,
        reason,
        additions: files.iter().map(|file| file.additions).sum(),
        deletions: files.iter().map(|file| file.deletions).sum(),
        files,
        overlaps,
    }
}

/// The Step diff of a unit working in `dir`. A live diff runs `git` here,
/// off the engine's manager thread; one that cannot be computed is
/// `unavailable` with git's message, and nothing is written.
fn unit_diff(
    workflows: &Workflows,
    columns: archive::UnitDiff,
    status: StepStatus,
    dir: &std::path::Path,
    overlaps: Vec<DiffOverlap>,
) -> StepDiff {
    match diff_source(columns, status) {
        DiffSource::Frozen(text) => {
            step_diff_of(DiffState::Frozen, None, diff::parse(&text), overlaps)
        }
        DiffSource::Live(base) => match workflows.live_diff(dir, &base) {
            Ok(text) => step_diff_of(DiffState::Live, None, diff::parse(&text), overlaps),
            Err(err) => {
                let reason = format!("{err:#}");
                step_diff_of(DiffState::Unavailable, Some(reason), Vec::new(), overlaps)
            }
        },
        DiffSource::Unavailable(reason) => {
            step_diff_of(DiffState::Unavailable, Some(reason), Vec::new(), overlaps)
        }
    }
}

/// The window of every unit of a Workflow, in the template's order then the
/// run order: a step that does not repeat, or each item of a step that
/// does (the repeated step itself runs nothing). What
/// `execution::diff_overlaps` compares.
fn unit_windows(view: &workflows::WorkflowView) -> Vec<execution::UnitWindow> {
    let mut windows = Vec::new();
    for (step, row) in &view.steps {
        if step.for_each.is_none() {
            windows.push(execution::UnitWindow {
                step_id: step.id.clone(),
                item_id: None,
                parallel_item: false,
                started_at: row.started_at,
                ended_at: row.ended_at,
            });
            continue;
        }
        let items = row_items(row);
        let in_run_order = execution::item_order(&items)
            .into_iter()
            .filter_map(|id| row.items.iter().find(|item| item.item_id == id));
        for item in in_run_order {
            windows.push(execution::UnitWindow {
                step_id: step.id.clone(),
                item_id: Some(item.item_id.clone()),
                parallel_item: step.parallel,
                started_at: item.started_at,
                ended_at: item.ended_at,
            });
        }
    }
    windows
}

/// The frozen items of a repeated step's row, as the pure rules of
/// `execution` take them, in the order of their block.
fn row_items(row: &archive::StoredWorkflowStep) -> Vec<Item> {
    row.items
        .iter()
        .map(|item| Item {
            id: item.item_id.clone(),
            needs: item.needs.clone(),
            prompt: item.prompt.clone(),
        })
        .collect()
}

/// `GET /api/workflows/{workflow_id}/steps/{step_id}/diff`: the Step diff
/// of a step that does not repeat (`StepDiff`): `frozen` from the text
/// stored when its process exited, `live` (computed now from its Diff base)
/// while it works, else `unavailable` with a reason. `404` for an unknown
/// Workflow or step; `409` for a step that repeats. Reads the Archive and
/// the repository, writes nothing.
async fn step_diff(
    State(state): State<AppState>,
    Path((workflow_segment, step_id)): Path<(String, String)>,
) -> Response {
    unit_diff_response(&state, &workflow_segment, &step_id, None).await
}

/// `GET /api/workflows/{workflow_id}/steps/{step_id}/items/{item_id}/diff`:
/// as [`step_diff`] for one item of a repeated step, from the item's own
/// Diff base. `404` for an unknown Workflow, step or item, or items not
/// frozen yet.
async fn item_diff(
    State(state): State<AppState>,
    Path((workflow_segment, step_id, item_id)): Path<(String, String, String)>,
) -> Response {
    unit_diff_response(&state, &workflow_segment, &step_id, Some(&item_id)).await
}

/// What both diff routes share.
async fn unit_diff_response(
    state: &AppState,
    workflow_segment: &str,
    step_id: &str,
    item_id: Option<&str>,
) -> Response {
    let id = match find_unit(state, workflow_segment, step_id, item_id).await {
        Ok(found) => found.workflow_id,
        Err(response) => return *response,
    };
    let db_path = Arc::clone(&state.db_path);
    let workflows = state.workflows.clone();
    let step_id = step_id.to_string();
    let item_id = item_id.map(str::to_string);
    let found = run_blocking(move || {
        let conn = archive::open_read_only(&db_path)?;
        let Some(stored) = archive::read_workflow(&conn, id)? else {
            return Ok(None);
        };
        let view = workflows::view(&stored)?;
        let Some((_, row)) = view.steps.iter().find(|(step, _)| step.id == step_id) else {
            return Ok(None);
        };
        let (status, dir) = match &item_id {
            None => (row.status, stored.cwd.clone()),
            Some(item_id) => match row.items.iter().find(|item| &item.item_id == item_id) {
                // An item of a parallel step works in its own worktree.
                Some(item) => (
                    item.status,
                    item.worktree
                        .as_ref()
                        .map_or_else(|| stored.cwd.clone(), |worktree| worktree.path.clone()),
                ),
                None => return Ok(None),
            },
        };
        let Some(columns) = archive::read_unit_diff(&conn, id, &step_id, item_id.as_deref())?
        else {
            return Ok(None);
        };
        let dir = std::path::Path::new(&dir);
        let windows = unit_windows(&view);
        let wanted = windows
            .iter()
            .find(|window| window.step_id == step_id && window.item_id == item_id);
        let overlaps = wanted.map_or_else(Vec::new, |unit| {
            execution::diff_overlaps(unit, &windows, Utc::now())
        });
        Ok(Some(unit_diff(&workflows, columns, status, dir, overlaps)))
    })
    .await;
    match found {
        Ok(Some(diff)) => Json(diff).into_response(),
        Ok(None) => (StatusCode::NOT_FOUND, "unknown step").into_response(),
        Err(response) => *response,
    }
}

/// Body of `POST /api/workflows/{id}/steps/{step_id}/refuse`.
#[derive(Debug, Deserialize)]
struct RefuseStepBody {
    comment: String,
}

/// `POST /api/workflows/{workflow_id}/steps/{step_id}/approve`: the user
/// approves the deliverable of a `waiting` step. `204`; `409` when the
/// step is not `waiting`; `404` for an unknown Workflow or step.
async fn approve_step(
    State(state): State<AppState>,
    Path((workflow_segment, step_id)): Path<(String, String)>,
) -> Response {
    decide_gate(&state, &workflow_segment, &step_id, None, None).await
}

/// `POST /api/workflows/{workflow_id}/steps/{step_id}/items/{item_id}/approve`:
/// as [`approve_step`] for the item's own gate, decided by the item's
/// status; `404` also for an unknown item or a step whose items are not
/// frozen.
async fn approve_item(
    State(state): State<AppState>,
    Path((workflow_segment, step_id, item_id)): Path<(String, String, String)>,
) -> Response {
    decide_gate(&state, &workflow_segment, &step_id, Some(&item_id), None).await
}

/// `POST /api/workflows/{workflow_id}/steps/{step_id}/refuse`
/// `{"comment"}`: the user refuses the deliverable of a `waiting` step,
/// its session is resumed with the comment (trimmed). `204`; `400` for an
/// empty comment (after trimming); `409` when the step is not `waiting`;
/// `404` for an unknown Workflow or step.
async fn refuse_step(
    State(state): State<AppState>,
    Path((workflow_segment, step_id)): Path<(String, String)>,
    Json(body): Json<RefuseStepBody>,
) -> Response {
    let comment = body.comment.trim();
    decide_gate(&state, &workflow_segment, &step_id, None, Some(comment)).await
}

/// `POST /api/workflows/{workflow_id}/steps/{step_id}/items/{item_id}/refuse`
/// `{"comment"}`: as [`refuse_step`] for the item's own gate.
async fn refuse_item(
    State(state): State<AppState>,
    Path((workflow_segment, step_id, item_id)): Path<(String, String, String)>,
    Json(body): Json<RefuseStepBody>,
) -> Response {
    let comment = body.comment.trim();
    decide_gate(
        &state,
        &workflow_segment,
        &step_id,
        Some(&item_id),
        Some(comment),
    )
    .await
}

/// What the Archive says of the step or item a route targets.
enum StepTarget {
    UnknownWorkflow,
    UnknownStep,
    UnknownItem,
    /// A route on the step itself, whereas the step repeats: only its items
    /// take actions.
    Repeats,
    /// The step or item exists.
    Unit {
        in_step_terminal: bool,
    },
}

/// The step or item a route targets, as the Archive knows it.
struct FoundUnit {
    workflow_id: i64,
    /// Whether the step or item is in its Step terminal.
    in_step_terminal: bool,
}

/// What every route on one step or item starts with: `404` for a
/// Workflow, step or item the Archive does not know (an item of a step
/// that does not repeat, or whose items are not frozen yet, is unknown),
/// `409` for a step route on a step that repeats (`step "<id>" repeats: act
/// on one of its items`). `Err` is the response to send (boxed, as clippy
/// asks).
async fn find_unit(
    state: &AppState,
    workflow_segment: &str,
    step_id: &str,
    item_id: Option<&str>,
) -> Result<FoundUnit, Box<Response>> {
    let unknown =
        |message: &'static str| Box::new((StatusCode::NOT_FOUND, message).into_response());
    let Some(id) = parse_workflow_id(workflow_segment) else {
        return Err(unknown("unknown workflow"));
    };
    let db_path = Arc::clone(&state.db_path);
    let wanted = step_id.to_string();
    let wanted_item = item_id.map(str::to_string);
    let target = run_blocking(move || {
        let conn = archive::open_read_only(&db_path)?;
        let Some(stored) = archive::read_workflow(&conn, id)? else {
            return Ok(StepTarget::UnknownWorkflow);
        };
        let view = workflows::view(&stored)?;
        let Some((step, row)) = view.steps.iter().find(|(step, _)| step.id == wanted) else {
            return Ok(StepTarget::UnknownStep);
        };
        Ok(match wanted_item {
            None if step.for_each.is_some() => StepTarget::Repeats,
            None => StepTarget::Unit {
                in_step_terminal: execution::in_step_terminal(
                    step,
                    row.status,
                    row.taken_over_at.is_some(),
                ),
            },
            Some(item_id) => match row.items.iter().find(|item| item.item_id == item_id) {
                None => StepTarget::UnknownItem,
                Some(item) => StepTarget::Unit {
                    in_step_terminal: execution::in_step_terminal(
                        step,
                        item.status,
                        item.taken_over_at.is_some(),
                    ),
                },
            },
        })
    })
    .await;
    match target {
        Ok(StepTarget::Unit { in_step_terminal }) => Ok(FoundUnit {
            workflow_id: id,
            in_step_terminal,
        }),
        Ok(StepTarget::UnknownStep) => Err(unknown("unknown step")),
        Ok(StepTarget::UnknownItem) => Err(unknown("unknown item")),
        Ok(StepTarget::UnknownWorkflow) => Err(unknown("unknown workflow")),
        Ok(StepTarget::Repeats) => Err(Box::new(
            (
                StatusCode::CONFLICT,
                format!("step \"{step_id}\" repeats: act on one of its items"),
            )
                .into_response(),
        )),
        Err(response) => Err(response),
    }
}

/// `POST /api/workflows/{workflow_id}/steps/{step_id}/done`: the user ends
/// a step in its Step terminal ("Step done"): the last Marked reply of its session,
/// read now, is its deliverable; the step is `done`, the steps that need it
/// start, then its Terminal is closed. `204` once it is done; `409` with a
/// message when the step is not in its Step terminal, when another "Step
/// done" of it is in progress, or when it has no deliverable yet (no
/// session, a session the Archive lacks, no Marked reply, or, for a step
/// another repeats over, an invalid items block: the step stays `waiting`
/// and the message lists every error), or, for an item of a parallel step
/// that cannot be merged (uncommitted changes, a conflict), with the reason:
/// the item stays `waiting` in its Terminal, the repository untouched;
/// `500` when the Archive cannot be indexed or read (the step stays
/// `waiting`); `404` for an unknown Workflow or step.
async fn done_step(
    State(state): State<AppState>,
    Path((workflow_segment, step_id)): Path<(String, String)>,
) -> Response {
    end_unit(&state, &workflow_segment, &step_id, None).await
}

/// `POST /api/workflows/{workflow_id}/steps/{step_id}/items/{item_id}/done`:
/// as [`done_step`] for the item: its own session's last Marked reply is
/// its deliverable; the answers are decided by the item's state.
async fn done_item(
    State(state): State<AppState>,
    Path((workflow_segment, step_id, item_id)): Path<(String, String, String)>,
) -> Response {
    end_unit(&state, &workflow_segment, &step_id, Some(&item_id)).await
}

/// What both "Step done" routes share.
async fn end_unit(
    state: &AppState,
    workflow_segment: &str,
    step_id: &str,
    item_id: Option<&str>,
) -> Response {
    let id = match find_unit(state, workflow_segment, step_id, item_id).await {
        Ok(found) => found.workflow_id,
        Err(response) => return *response,
    };
    match state.workflows.step_done(id, step_id, item_id).await {
        Ok(workflows::DoneOutcome::Done) => StatusCode::NO_CONTENT.into_response(),
        Ok(workflows::DoneOutcome::NotInStepTerminal) => {
            (StatusCode::CONFLICT, "the step is not in its Step terminal").into_response()
        }
        Ok(workflows::DoneOutcome::InProgress) => (
            StatusCode::CONFLICT,
            "another Step done of this step is in progress",
        )
            .into_response(),
        Ok(
            workflows::DoneOutcome::NoDeliverable(reason)
            | workflows::DoneOutcome::InvalidItems(reason)
            | workflows::DoneOutcome::FormatMismatch(reason)
            | workflows::DoneOutcome::NotMerged(reason),
        ) => (StatusCode::CONFLICT, reason).into_response(),
        Ok(workflows::DoneOutcome::Failed(reason)) => internal_error(anyhow::anyhow!(reason)),
        Err(err) => internal_error(err),
    }
}

/// `POST /api/workflows/{workflow_id}/steps/{step_id}/reopen`: the user
/// reopens the Terminal of a step in its Step terminal (its Terminal was
/// closed, or its Source exited): the session the step follows is resumed
/// with the step's flags and no prompt. `201 {terminal_id}` for the new
/// Terminal (an exited one the step left behind is closed); `200
/// {terminal_id}` with the Terminal that still runs the session, nothing
/// started; `409` with a message when the step is not in its Step terminal
/// or has no session yet; `422` when the program is not on `serve`'s
/// `PATH` or the directory is gone; `500` when the PTY or the process
/// cannot be created; `404` for an unknown Workflow or step.
async fn reopen_step(
    State(state): State<AppState>,
    Path((workflow_segment, step_id)): Path<(String, String)>,
) -> Response {
    reopen_unit(&state, &workflow_segment, &step_id, None).await
}

/// `POST /api/workflows/{workflow_id}/steps/{step_id}/items/{item_id}/reopen`:
/// as [`reopen_step`] for the item, whose Terminal it reopens.
async fn reopen_item(
    State(state): State<AppState>,
    Path((workflow_segment, step_id, item_id)): Path<(String, String, String)>,
) -> Response {
    reopen_unit(&state, &workflow_segment, &step_id, Some(&item_id)).await
}

/// What both "Reopen terminal" routes share.
async fn reopen_unit(
    state: &AppState,
    workflow_segment: &str,
    step_id: &str,
    item_id: Option<&str>,
) -> Response {
    let id = match find_unit(state, workflow_segment, step_id, item_id).await {
        Ok(found) => found.workflow_id,
        Err(response) => return *response,
    };
    let opened = |status, terminal_id| {
        (
            status,
            Json(LaunchedTerminal {
                terminal_id,
                cwd: None,
            }),
        )
            .into_response()
    };
    match state.workflows.reopen(id, step_id, item_id).await {
        Ok(workflows::ReopenOutcome::Opened(terminal_id)) => {
            opened(StatusCode::CREATED, terminal_id)
        }
        Ok(workflows::ReopenOutcome::AlreadyRunning(terminal_id)) => {
            opened(StatusCode::OK, terminal_id)
        }
        Ok(workflows::ReopenOutcome::NotInStepTerminal) => {
            (StatusCode::CONFLICT, "the step is not in its Step terminal").into_response()
        }
        Ok(workflows::ReopenOutcome::NoSession) => (
            StatusCode::CONFLICT,
            "the step has no session yet: its Source has not named it",
        )
            .into_response(),
        Ok(workflows::ReopenOutcome::Failed(err)) => launch_error_response(err),
        Err(err) => internal_error(err),
    }
}

/// `POST /api/workflows/{workflow_id}/steps/{step_id}/takeover`: the user
/// takes over an autonomous step that `failed` with a session or waits for
/// its gate: its session is resumed (never forked) in a new step Terminal
/// with the step's flags and no prompt, and the step is `waiting` for the
/// user, as an interactive one (Approve and Refuse then answer `409`, "Step
/// done" approves it). A failed Workflow the engine no longer holds is
/// loaded back from the Archive and is `waiting` again. `201
/// {terminal_id}`; `409` with a message when the step cannot be taken over
/// (its status, an interactive step, a stopped Workflow, already taken
/// over, no session), when its session is not in the Archive or when a
/// Terminal runs it; `422` for a program not on `serve`'s `PATH`, a
/// directory that is gone or a skill that is gone (named in the message);
/// `500` when the PTY or the process cannot be created; `404` for an
/// unknown Workflow or step.
async fn takeover_step(
    State(state): State<AppState>,
    Path((workflow_segment, step_id)): Path<(String, String)>,
) -> Response {
    takeover_unit(&state, &workflow_segment, &step_id, None).await
}

/// `POST /api/workflows/{workflow_id}/steps/{step_id}/items/{item_id}/takeover`:
/// as [`takeover_step`] for the item, decided by the item's status,
/// takeover and session.
async fn takeover_item(
    State(state): State<AppState>,
    Path((workflow_segment, step_id, item_id)): Path<(String, String, String)>,
) -> Response {
    takeover_unit(&state, &workflow_segment, &step_id, Some(&item_id)).await
}

/// What both "Take over" routes share.
async fn takeover_unit(
    state: &AppState,
    workflow_segment: &str,
    step_id: &str,
    item_id: Option<&str>,
) -> Response {
    let id = match find_unit(state, workflow_segment, step_id, item_id).await {
        Ok(found) => found.workflow_id,
        Err(response) => return *response,
    };
    match state.workflows.takeover(id, step_id, item_id).await {
        Ok(workflows::TakeoverOutcome::Opened(terminal_id)) => (
            StatusCode::CREATED,
            Json(LaunchedTerminal {
                terminal_id,
                cwd: None,
            }),
        )
            .into_response(),
        Ok(workflows::TakeoverOutcome::Refused(message)) => {
            (StatusCode::CONFLICT, message).into_response()
        }
        Ok(workflows::TakeoverOutcome::SkillGone(message)) => {
            (StatusCode::UNPROCESSABLE_ENTITY, message).into_response()
        }
        Ok(workflows::TakeoverOutcome::Failed(err)) => launch_error_response(err),
        Err(err) => internal_error(err),
    }
}

/// `POST /api/workflows/{workflow_id}/steps/{step_id}/retry`: the user runs
/// a `failed` step again (for a repeated step, its failed item, the done
/// items kept) in a new session built from its prompt, never a resume of
/// the failed one; the failed session becomes an earlier session of the
/// step, with its failure. A failed Workflow the engine no longer holds is
/// loaded back from the Archive and runs again. `204` once the step runs
/// again, or waits in its Terminal (a program missing from `serve`'s `PATH`
/// fails it again, as at launch); `409` with a message when the step is
/// not failed or the Workflow is stopped ("resume the workflow first");
/// `422` naming a directory that is gone, a Source this `serve` does not
/// index (for the step or a pending one) or a skill that is gone; `500`
/// when the Archive cannot be read; `404` for an unknown Workflow or step.
/// Every refusal changes nothing.
async fn retry_step(
    State(state): State<AppState>,
    Path((workflow_segment, step_id)): Path<(String, String)>,
) -> Response {
    retry_unit(&state, &workflow_segment, &step_id, None).await
}

/// `POST /api/workflows/{workflow_id}/steps/{step_id}/items/{item_id}/retry`:
/// as [`retry_step`] for the item, decided by the item's status.
async fn retry_item(
    State(state): State<AppState>,
    Path((workflow_segment, step_id, item_id)): Path<(String, String, String)>,
) -> Response {
    retry_unit(&state, &workflow_segment, &step_id, Some(&item_id)).await
}

/// What both "Retry" routes share.
async fn retry_unit(
    state: &AppState,
    workflow_segment: &str,
    step_id: &str,
    item_id: Option<&str>,
) -> Response {
    let id = match find_unit(state, workflow_segment, step_id, item_id).await {
        Ok(found) => found.workflow_id,
        Err(response) => return *response,
    };
    match state
        .workflows
        .retry(id, step_id, item_id, state.sources.to_vec())
        .await
    {
        Ok(workflows::RetryOutcome::Started) => StatusCode::NO_CONTENT.into_response(),
        Ok(workflows::RetryOutcome::Refused(message)) => {
            (StatusCode::CONFLICT, message).into_response()
        }
        Ok(workflows::RetryOutcome::CannotStart(message)) => {
            (StatusCode::UNPROCESSABLE_ENTITY, message).into_response()
        }
        Ok(workflows::RetryOutcome::Failed(reason)) => internal_error(anyhow::anyhow!(reason)),
        Err(err) => internal_error(err),
    }
}

/// What the gate routes of a step and of an item share: `404` for a
/// Workflow, step or item the Archive does not know, `400` for a blank
/// refusal comment (`refusal` is `Some(comment)`), `409` for a step or
/// item in its Step terminal (Approve and Refuse apply to a gate only),
/// then the engine decides: `204`, `409` when it is not `waiting`, or `422`
/// naming the worktree of an item whose Refuse would resume its session
/// there while the directory is gone.
async fn decide_gate(
    state: &AppState,
    workflow_segment: &str,
    step_id: &str,
    item_id: Option<&str>,
    refusal: Option<&str>,
) -> Response {
    let found = match find_unit(state, workflow_segment, step_id, item_id).await {
        Ok(found) => found,
        Err(response) => return *response,
    };
    let id = found.workflow_id;
    if refusal == Some("") {
        return (StatusCode::BAD_REQUEST, "the comment must not be empty").into_response();
    }
    if found.in_step_terminal {
        return (
            StatusCode::CONFLICT,
            "the step is in its Step terminal, not waiting for a decision",
        )
            .into_response();
    }
    let outcome = match refusal {
        Some(comment) => state.workflows.refuse(id, step_id, item_id, comment).await,
        None => state.workflows.approve(id, step_id, item_id).await,
    };
    match outcome {
        Ok(workflows::GateOutcome::Decided) => StatusCode::NO_CONTENT.into_response(),
        Ok(workflows::GateOutcome::NotWaiting) => (
            StatusCode::CONFLICT,
            "the step is not waiting for a decision",
        )
            .into_response(),
        Ok(workflows::GateOutcome::DirectoryGone(dir)) => (
            StatusCode::UNPROCESSABLE_ENTITY,
            format!("directory {} does not exist", dir.display()),
        )
            .into_response(),
        Err(err) => internal_error(err),
    }
}

/// The id of the Workflow `segment` names, when the Archive has it: `Err`
/// is the `404` (a malformed id, an unknown Workflow) or the `500`.
async fn find_workflow(state: &AppState, segment: &str) -> Result<i64, Box<Response>> {
    let not_found = || Box::new((StatusCode::NOT_FOUND, "unknown workflow").into_response());
    let Some(id) = parse_workflow_id(segment) else {
        return Err(not_found());
    };
    let db_path = Arc::clone(&state.db_path);
    let known = run_blocking(move || {
        let conn = archive::open_read_only(&db_path)?;
        Ok(archive::read_workflow(&conn, id)?.is_some())
    })
    .await?;
    if known { Ok(id) } else { Err(not_found()) }
}

/// `POST /api/workflows/{workflow_id}/stop`: the user stops a running or
/// waiting Workflow: its running steps' processes are killed, its running
/// and waiting steps are `stopped`, it records reason `user`. `204`;
/// `409` when it is already `done`, `failed` or `stopped`; `404` for an
/// unknown id.
async fn stop_workflow(
    State(state): State<AppState>,
    Path(workflow_segment): Path<String>,
) -> Response {
    let id = match find_workflow(&state, &workflow_segment).await {
        Ok(id) => id,
        Err(response) => return *response,
    };
    match state.workflows.stop(id).await {
        Ok(workflows::StopOutcome::Stopped) => StatusCode::NO_CONTENT.into_response(),
        Ok(workflows::StopOutcome::NotRunning) => {
            (StatusCode::CONFLICT, "the workflow is not running").into_response()
        }
        Err(err) => internal_error(err),
    }
}

/// `POST /api/workflows/{workflow_id}/cancel`: the user cancels a Workflow
/// (milestone 6g, ADR 0021): its status becomes `cancelled`, and Resume,
/// Retry and Takeover are refused from then on. A `running` or `waiting`
/// Workflow is stopped first, as Stop does, and the request answers once no
/// Source is left; a `stopped` or `failed` one keeps its stop reason,
/// failures and end date. A Cancel sent while the Workflow's Stop is still
/// ending its processes is accepted. `204`; `409` when it is `done` ("the
/// workflow is done") or already cancelled ("the workflow is already
/// cancelled"); `404` for an unknown id; `500` when the Archive cannot be
/// read or written. Every refusal changes nothing.
async fn cancel_workflow(
    State(state): State<AppState>,
    Path(workflow_segment): Path<String>,
) -> Response {
    let id = match find_workflow(&state, &workflow_segment).await {
        Ok(id) => id,
        Err(response) => return *response,
    };
    match state.workflows.cancel(id).await {
        Ok(workflows::CancelOutcome::Cancelled) => StatusCode::NO_CONTENT.into_response(),
        Ok(workflows::CancelOutcome::Unknown) => {
            (StatusCode::NOT_FOUND, "unknown workflow").into_response()
        }
        Ok(workflows::CancelOutcome::Done) => {
            (StatusCode::CONFLICT, "the workflow is done").into_response()
        }
        Ok(workflows::CancelOutcome::AlreadyCancelled) => {
            (StatusCode::CONFLICT, "the workflow is already cancelled").into_response()
        }
        Ok(workflows::CancelOutcome::Failed(reason)) => internal_error(anyhow::anyhow!(reason)),
        Err(err) => internal_error(err),
    }
}

/// `POST /api/workflows/{workflow_id}/resume`: the user puts a stopped
/// Workflow (stopped by the user, or because `serve` stopped) back in
/// progress: each step or item the stop left `stopped` goes back where it
/// was (waiting for its gate again with its deliverable; run again in a
/// new session, the killed one kept as an earlier session; waiting for the
/// user in a Terminal), then the steps whose needs are done start. `204`
/// once that is recorded (a program missing from `serve`'s `PATH` or a
/// directory gone then fails its step, as at launch); `409` with a message
/// when the Workflow is not stopped or its stop is still ending its
/// processes; `422` naming a directory that is gone (the Workflow's, or the
/// worktree of an item that waited for its gate or the user), a Source this
/// `serve` does not index or a skill that is gone, for the steps that may
/// run; `500` when the Archive cannot be read or written; `404` for an
/// unknown Workflow. Every refusal changes nothing.
async fn resume_workflow(
    State(state): State<AppState>,
    Path(workflow_segment): Path<String>,
) -> Response {
    let id = match find_workflow(&state, &workflow_segment).await {
        Ok(id) => id,
        Err(response) => return *response,
    };
    match state.workflows.resume(id, state.sources.to_vec()).await {
        Ok(workflows::ResumeOutcome::Resumed) => StatusCode::NO_CONTENT.into_response(),
        Ok(workflows::ResumeOutcome::Refused(message)) => {
            (StatusCode::CONFLICT, message).into_response()
        }
        Ok(workflows::ResumeOutcome::CannotStart(message)) => {
            (StatusCode::UNPROCESSABLE_ENTITY, message).into_response()
        }
        Ok(workflows::ResumeOutcome::Failed(reason)) => internal_error(anyhow::anyhow!(reason)),
        Err(err) => internal_error(err),
    }
}

/// A session as [`read_archived_session`] reads it: its re-parse, the
/// project it is attached to, its Launched session row, the Workflow step
/// it ran and the trigger it is an agent check of, if any.
type ArchivedSession = (
    Session,
    Option<archive::SessionProject>,
    Option<archive::LaunchedSession>,
    Option<archive::SessionWorkflow>,
    Option<archive::SessionTriggerCheck>,
);

/// Reads one archived session for a request, as every per-session
/// endpoint does: `{source}` resolved to its adapter by
/// [`SourceAdapter::name`], a fresh read-only connection, [`run_blocking`],
/// one re-parse of the session, the project it is attached to, its
/// Launched session row and its Workflow step.
/// `Err` is the response to send (boxed, as clippy asks for such a large
/// `Err`): `404` for an unknown Source name or a session not archived
/// under it, `500` on a read failure.
async fn read_archived_session(
    state: &AppState,
    source: &str,
    session_id: String,
) -> Result<ArchivedSession, Box<Response>> {
    let Some(adapter) = crate::adapter_named(source) else {
        return Err(Box::new(
            (StatusCode::NOT_FOUND, "unknown source").into_response(),
        ));
    };
    let db_path = Arc::clone(&state.db_path);
    let (outcome, project, launch, workflow, trigger_check) = run_blocking(move || {
        let conn = archive::open_read_only(&db_path)?;
        let outcome = archive::read_session(&conn, adapter, &session_id)?;
        let project = archive::session_project(&conn, adapter.name(), &session_id)?;
        let launch = archive::session_launch(&conn, adapter.name(), &session_id)?;
        let workflow = archive::session_workflow(&conn, adapter.name(), &session_id)?;
        let trigger_check = archive::session_trigger_check(&conn, adapter.name(), &session_id)?;
        Ok((outcome, project, launch, workflow, trigger_check))
    })
    .await?;

    match outcome {
        SessionReadOutcome::Found(session) => {
            Ok((session, project, launch, workflow, trigger_check))
        }
        SessionReadOutcome::NotArchived => Err(Box::new(
            (StatusCode::NOT_FOUND, "session not archived").into_response(),
        )),
    }
}

/// `GET /api/sessions/{source}/{session_id}`: `404` for an unknown Source
/// name or a session not archived under it
/// ([`read_archived_session`]).
async fn session_detail(
    State(state): State<AppState>,
    Path((source, session_id)): Path<(String, String)>,
) -> Response {
    let (mut session, project, launch, workflow, trigger_check) =
        match read_archived_session(&state, &source, session_id).await {
            Ok(session) => session,
            Err(response) => return *response,
        };
    // The marked deliverable is read before the Timelines are emptied: no
    // extra read (ADR 0012).
    let deliverable = workflow
        .as_ref()
        .and_then(|_| execution::deliverable(&execution::main_replies(&session)));
    let prices = &state.prices;
    let stats: Vec<CallsStats> = session
        .agents
        .iter()
        .map(|agent| CallsStats::of_agent(&agent.calls, prices))
        .collect();
    let costs: Vec<CostSum> = stats.iter().map(|stats| stats.cost).collect();
    let agent_costs: HashMap<String, CostJson> = session
        .agents
        .iter()
        .zip(&costs)
        .map(|(agent, cost)| (agent.id.clone(), CostJson::from(*cost)))
        .collect();
    // Compactions are read from the Timelines, so before they are emptied.
    let agent_stats: HashMap<String, AgentStats> = session
        .agents
        .iter()
        .zip(&stats)
        .map(|(agent, stats)| (agent.id.clone(), AgentStats::new(stats, agent, prices)))
        .collect();
    // The session detail is refetched on every change of the open
    // session and stays small on purpose: a client fetches an agent's
    // full Timeline from the new per-agent endpoint instead (spec #54).
    for agent in &mut session.agents {
        agent.timeline.clear();
    }
    // The window in force on the date of the call the Context size comes
    // from (ADR 0018), not today's.
    let agent_context_windows: HashMap<String, u64> = session
        .agents
        .iter()
        .filter_map(|agent| {
            let call = encordia_core::model::context_call(&agent.calls)?;
            let window = prices.context_window_at(
                call.model.as_deref()?,
                call.provider.as_deref(),
                call.started_at.or(call.ended_at),
            )?;
            Some((agent.id.clone(), window))
        })
        .collect();
    let total_cost = CostJson::from(costs.iter().copied().sum::<CostSum>());

    Json(SessionDetail {
        session,
        project: project.map(SessionProject::from),
        launched: launch.is_some(),
        name: launch.and_then(|launch| launch.name),
        workflow: workflow.map(SessionWorkflow::from),
        trigger_check: trigger_check.map(SessionTriggerCheck::from),
        deliverable,
        agent_costs,
        agent_context_windows,
        agent_stats,
        total_cost,
    })
    .into_response()
}

/// Query of `GET /api/sessions/{source}/{session_id}/diff`.
#[derive(Debug, Deserialize)]
struct DirectoryDiffQuery {
    base: Option<DirectoryDiffBase>,
}

/// `GET /api/sessions/{source}/{session_id}/diff?base=branch|head`: the
/// Directory diff (`DirectoryDiff`, ADR 0030) of the whole git working tree
/// the session's `cwd` is in, read from the Archive's session row, computed
/// now and never stored. `base` is a closed enumeration (`branch`, the
/// default, or `head`) and nothing in the request names a path or a ref.
/// `200` whatever git says (a directory with no diff gives a reason); `400`
/// for another `base`; `404` for an unknown Source name or a session not
/// archived. Reads the Archive and the repository, writes nothing.
async fn directory_diff(
    State(state): State<AppState>,
    Path((source, session_id)): Path<(String, String)>,
    query: Result<Query<DirectoryDiffQuery>, QueryRejection>,
) -> Response {
    let Ok(Query(query)) = query else {
        return (StatusCode::BAD_REQUEST, "base must be `branch` or `head`").into_response();
    };
    let base = query.base.unwrap_or(DirectoryDiffBase::Branch);
    let Some(adapter) = crate::adapter_named(&source) else {
        return (StatusCode::NOT_FOUND, "unknown source").into_response();
    };
    let db_path = Arc::clone(&state.db_path);
    let git = state.workflows.git().clone();
    let read = run_blocking(move || {
        let conn = archive::open_read_only(&db_path)?;
        let Some(target) = archive::session_resume_target(&conn, adapter.name(), &session_id)?
        else {
            return Ok(None);
        };
        let cwd = target.cwd.filter(|cwd| !cwd.is_empty());
        Ok(Some(match cwd {
            Some(cwd) => directory_diff::read(&git, std::path::Path::new(&cwd), base),
            None => directory_diff::unavailable(String::new(), "the session recorded no directory"),
        }))
    })
    .await;
    match read {
        Ok(Some(diff)) => Json(diff).into_response(),
        Ok(None) => (StatusCode::NOT_FOUND, "session not archived").into_response(),
        Err(response) => *response,
    }
}

/// `GET /api/workflows/{workflow_id}/blobs/{sha}` and
/// `GET /api/sessions/{source}/{session_id}/blobs/{sha}`: the answer.
/// `content` is the blob's text, or `null` with the `reason` it cannot be
/// given (ADR 0033).
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
struct BlobContent {
    content: Option<String>,
    reason: Option<String>,
}

impl BlobContent {
    /// The text of the blob `sha` in `dir`, or why it cannot be given.
    fn read(git: &crate::git::Git, dir: &std::path::Path, sha: &str) -> BlobContent {
        match crate::blob::read(git, dir, sha) {
            Ok(content) => BlobContent {
                content: Some(content),
                reason: None,
            },
            Err(err) => BlobContent::unavailable(format!("{err:#}")),
        }
    }

    fn unavailable(reason: impl Into<String>) -> BlobContent {
        BlobContent {
            content: None,
            reason: Some(reason.into()),
        }
    }
}

/// `GET /api/workflows/{workflow_id}/blobs/{sha}`: the content of a blob of
/// the repository the Workflow's directory is in (a step and an item share
/// it, worktrees sharing their object database), for the Markdown preview.
/// The directory is the Archive's, the request names a blob id only. `200`
/// whatever git says (a blob that cannot be given has a reason); `400` for
/// an id that is not 4 to 64 hexadecimal characters; `404` for an unknown
/// Workflow. Reads the Archive and the repository, writes nothing.
async fn workflow_blob(
    State(state): State<AppState>,
    Path((workflow_segment, sha)): Path<(String, String)>,
) -> Response {
    if !crate::blob::is_blob_id(&sha) {
        return (
            StatusCode::BAD_REQUEST,
            "sha must be 4 to 64 hexadecimal characters",
        )
            .into_response();
    }
    let Some(id) = parse_workflow_id(&workflow_segment) else {
        return (StatusCode::NOT_FOUND, "unknown workflow").into_response();
    };
    let db_path = Arc::clone(&state.db_path);
    let git = state.workflows.git().clone();
    let read = run_blocking(move || {
        let conn = archive::open_read_only(&db_path)?;
        let Some(stored) = archive::read_workflow(&conn, id)? else {
            return Ok(None);
        };
        Ok(Some(BlobContent::read(
            &git,
            std::path::Path::new(&stored.cwd),
            &sha,
        )))
    })
    .await;
    match read {
        Ok(Some(blob)) => Json(blob).into_response(),
        Ok(None) => (StatusCode::NOT_FOUND, "unknown workflow").into_response(),
        Err(response) => *response,
    }
}

/// `GET /api/sessions/{source}/{session_id}/blobs/{sha}`: as
/// [`workflow_blob`] in the `cwd` of the session's row in the Archive (no
/// re-parse). `404` for an unknown Source name or a session not archived.
async fn session_blob(
    State(state): State<AppState>,
    Path((source, session_id, sha)): Path<(String, String, String)>,
) -> Response {
    if !crate::blob::is_blob_id(&sha) {
        return (
            StatusCode::BAD_REQUEST,
            "sha must be 4 to 64 hexadecimal characters",
        )
            .into_response();
    }
    let Some(adapter) = crate::adapter_named(&source) else {
        return (StatusCode::NOT_FOUND, "unknown source").into_response();
    };
    let db_path = Arc::clone(&state.db_path);
    let git = state.workflows.git().clone();
    let read = run_blocking(move || {
        let conn = archive::open_read_only(&db_path)?;
        let Some(target) = archive::session_resume_target(&conn, adapter.name(), &session_id)?
        else {
            return Ok(None);
        };
        Ok(Some(match target.cwd.filter(|cwd| !cwd.is_empty()) {
            Some(cwd) => BlobContent::read(&git, std::path::Path::new(&cwd), &sha),
            None => BlobContent::unavailable("the session recorded no directory"),
        }))
    })
    .await;
    match read {
        Ok(Some(blob)) => Json(blob).into_response(),
        Ok(None) => (StatusCode::NOT_FOUND, "session not archived").into_response(),
        Err(response) => *response,
    }
}

/// `GET /api/sessions/{source}/{session_id}/agents/{agent_id}`: same
/// read path as [`session_detail`] ([`read_archived_session`]), so an
/// unknown Source name or a session not archived under it both give
/// `404`, as does an agent id not found among that session's agents
/// (spec #54). `{agent_id}` is one path segment; axum percent-decodes it
/// before this handler sees it, so an oh-my-pi dotted id works unchanged.
async fn agent_timeline(
    State(state): State<AppState>,
    Path((source, session_id, agent_id)): Path<(String, String, String)>,
) -> Response {
    let (session, _project, _launch, _workflow, _trigger_check) =
        match read_archived_session(&state, &source, session_id).await {
            Ok(session) => session,
            Err(response) => return *response,
        };

    let Some(agent) = session
        .agents
        .into_iter()
        .find(|agent| agent.id == agent_id)
    else {
        return (StatusCode::NOT_FOUND, "unknown agent id").into_response();
    };

    Json(AgentTimeline {
        agent_id: agent.id,
        timeline: agent.timeline,
    })
    .into_response()
}

/// `GET /api/events`: `text/event-stream`. Subscribes to `state.changes`
/// when the request arrives, then forwards every [`archive::SessionChange`]
/// as a `session-change` event; a subscriber that fell behind the
/// broadcast's capacity gets one `resync` event first (`data: {}`, not
/// absent, so a browser `EventSource` never drops it). The stream ends
/// when the broadcast channel closes or `state.shutdown` fires, so
/// graceful shutdown never waits on a connected browser tab; a client
/// that disconnects unsubscribes at once, not at the next change.
/// Keep-alive comments are axum's default.
async fn events(State(state): State<AppState>) -> impl IntoResponse {
    let mut changes = state.changes.subscribe();
    let mut terminal_changes = state.terminals.subscribe();
    let mut workflow_changes = state.workflows.subscribe();
    let mut subscription_changes = state.subscription_changes.subscribe();
    let mut trigger_changes = state.trigger_changes.subscribe();
    let mut shutdown = state.shutdown.clone();
    let (tx, rx) = mpsc::channel::<Result<Event, Infallible>>(16);
    tokio::spawn(async move {
        loop {
            tokio::select! {
                // The client went away (its end of `tx` dropped with the
                // response body): unsubscribe now instead of lingering
                // until the next Session change tries to reach it.
                _ = tx.closed() => break,
                changed = shutdown.changed() => match changed {
                    Ok(()) if *shutdown.borrow() => break,
                    Ok(()) => continue,
                    Err(_) => break,
                },
                received = changes.recv() => {
                    let event = match received {
                        Ok(change) => Event::default()
                            .event("session-change")
                            .json_data(SessionChangeJson::from(change))
                            .expect("SessionChangeJson always serializes"),
                        Err(broadcast::error::RecvError::Lagged(_)) => {
                            Event::default().event("resync").data("{}")
                        }
                        Err(broadcast::error::RecvError::Closed) => break,
                    };
                    if tx.send(Ok(event)).await.is_err() {
                        break;
                    }
                }
                received = terminal_changes.recv() => {
                    let event = match received {
                        Ok(change) => Event::default()
                            .event("terminal-change")
                            .json_data(TerminalChangeJson::from(change))
                            .expect("TerminalChangeJson always serializes"),
                        Err(broadcast::error::RecvError::Lagged(_)) => {
                            Event::default().event("resync").data("{}")
                        }
                        Err(broadcast::error::RecvError::Closed) => break,
                    };
                    if tx.send(Ok(event)).await.is_err() {
                        break;
                    }
                }
                received = workflow_changes.recv() => {
                    let event = match received {
                        Ok(change) => Event::default()
                            .event("workflow-change")
                            .json_data(WorkflowChangeJson::from(change))
                            .expect("WorkflowChangeJson always serializes"),
                        Err(broadcast::error::RecvError::Lagged(_)) => {
                            Event::default().event("resync").data("{}")
                        }
                        Err(broadcast::error::RecvError::Closed) => break,
                    };
                    if tx.send(Ok(event)).await.is_err() {
                        break;
                    }
                }
                received = trigger_changes.recv() => {
                    let event = match received {
                        Ok(change) => Event::default()
                            .event("trigger-change")
                            .json_data(change)
                            .expect("TriggerChange always serializes"),
                        Err(broadcast::error::RecvError::Lagged(_)) => {
                            Event::default().event("resync").data("{}")
                        }
                        Err(broadcast::error::RecvError::Closed) => break,
                    };
                    if tx.send(Ok(event)).await.is_err() {
                        break;
                    }
                }
                received = subscription_changes.recv() => {
                    let event = match received {
                        Ok(change) => Event::default()
                            .event("subscription-change")
                            .json_data(change)
                            .expect("SubscriptionChange always serializes"),
                        Err(broadcast::error::RecvError::Lagged(_)) => {
                            Event::default().event("resync").data("{}")
                        }
                        Err(broadcast::error::RecvError::Closed) => break,
                    };
                    if tx.send(Ok(event)).await.is_err() {
                        break;
                    }
                }
            }
        }
    });
    Sse::new(ReceiverStream::new(rx)).keep_alive(KeepAlive::default())
}

/// Maps an Archive read or re-parse failure to `500` with a short
/// plain-text body; the error chain (as `main` itself would print it)
/// goes to stderr, never to the response.
fn internal_error(err: anyhow::Error) -> Response {
    eprintln!("error: {err:?}");
    (StatusCode::INTERNAL_SERVER_ERROR, "internal server error").into_response()
}

/// Runs `work` (Archive reads, or a wait on the writer thread's reply) on
/// a blocking thread, off the async runtime, as every handler does. `Err`
/// is the response to send (boxed, as clippy asks for such a large
/// `Err`): `500` when `work` fails or its thread panics.
async fn run_blocking<T: Send + 'static>(
    work: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
) -> Result<T, Box<Response>> {
    match tokio::task::spawn_blocking(work).await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(err)) => Err(Box::new(internal_error(err))),
        Err(join_err) => Err(Box::new(internal_error(anyhow::anyhow!(join_err)))),
    }
}

/// Like [`run_blocking`], for `git` work whose failure is shown to the user:
/// `Err` is then a `500` carrying git's message, not a bare "internal
/// server error".
async fn run_git_blocking<T: Send + 'static>(
    work: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
) -> Result<T, Box<Response>> {
    match run_blocking(move || Ok(work().map_err(|err| format!("{err:#}")))).await? {
        Ok(value) => Ok(value),
        Err(message) => Err(Box::new(
            (StatusCode::INTERNAL_SERVER_ERROR, message).into_response(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use axum::body::Body;
    use axum::http::Request;
    use encordia_core::claude_code::ClaudeCodeAdapter;
    use encordia_core::omp::OmpAdapter;
    use encordia_core::pricing::{ModelPrice, PriceTable};
    use encordia_core::source::SourceAdapter;
    use http_body_util::BodyExt;
    use rusqlite::Connection;
    use serde_json::Value;
    use tower::ServiceExt;

    use super::*;
    use crate::archive::index_source;
    use crate::terminal::TerminalConfig;
    use crate::workflows::WorkflowConfig;
    use crate::writer::WriterRequest;
    use std::sync::mpsc::Sender;

    const TEST_PORT: u16 = 4317;
    const TEST_TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    /// A request builder as the browser's own API calls or a script's
    /// (`Authorization: Bearer`) reach the server: the right `Host` and
    /// the token, so a test only states what it is about.
    fn authed() -> axum::http::request::Builder {
        Request::builder()
            .header("host", format!("127.0.0.1:{TEST_PORT}"))
            .header("authorization", format!("Bearer {TEST_TOKEN}"))
    }

    fn fixture_root(sub: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("../../fixtures/{sub}"))
    }

    /// The session `reference` of the Session store at `root`: read, then
    /// parsed.
    fn load(
        adapter: &dyn encordia_core::SourceAdapter,
        root: &Path,
        reference: &str,
    ) -> Result<encordia_core::Session, encordia_core::source::SourceError> {
        adapter.read_session(root, reference)?.parse(adapter)
    }

    /// Made-up prices covering only two of the fixtures' models, the
    /// Archive's own `list_sessions` test prices plus one Context window:
    /// enough to exercise all three cost kinds (recorded from omp,
    /// estimated for one claude-code model, unknown for every other model)
    /// and a window known for the sonnet model only.
    fn test_prices() -> PriceTable {
        PriceTable::from_litellm_json(
            r#"{"anthropic/claude-sonnet-4-5-20250929": {"input_cost_per_token": 0.000003,
                                                         "max_input_tokens": 200000},
                "anthropic/claude-opus-5-5": {"input_cost_per_token": 0.000005}}"#,
        )
        .unwrap()
    }

    /// A fresh temporary Archive, `TempDir` kept alive by the caller, and
    /// the write connection already closed (every API request opens its
    /// own read-only connection, so nothing must be left open here).
    fn temp_archive() -> (tempfile::TempDir, PathBuf) {
        let temp = tempfile::TempDir::new().unwrap();
        let path = temp.path().join("archive.db");
        drop(archive::open(&path).unwrap());
        (temp, path)
    }

    fn index_fixtures_at(path: &Path) {
        let mut conn = Connection::open(path).unwrap();
        index_source(&mut conn, &OmpAdapter, &fixture_root("omp/sessions")).unwrap();
        index_source(
            &mut conn,
            &ClaudeCodeAdapter,
            &fixture_root("claude-code/projects"),
        )
        .unwrap();
    }

    /// `AppState` with a fresh, unshared broadcast channel, a never-fired
    /// shutdown signal and no writer thread (its request channel has no
    /// receiver): every test but the SSE ones below and the project
    /// writes only cares about `db_path` and `prices`.
    fn state_at(path: &Path, prices: Option<PriceTable>) -> AppState {
        state_with_config_at(path, prices, WorkflowConfig::unavailable())
    }

    /// [`state_at`] whose engine runs with `config`.
    fn state_with_config_at(
        path: &Path,
        prices: Option<PriceTable>,
        config: WorkflowConfig,
    ) -> AppState {
        let writer = std::sync::mpsc::channel().0;
        let (terminals, workflows) = engine_with_at(path, &writer, config);
        let subscription_changes = broadcast::channel(16).0;
        AppState {
            db_path: Arc::new(path.to_path_buf()),
            prices: Arc::new(prices.map(PriceHistory::single).unwrap_or_default()),
            changes: broadcast::channel(256).0,
            shutdown: watch::channel(false).1,
            writer: writer.clone(),
            token: Arc::new(TEST_TOKEN.to_string()),
            port: TEST_PORT,
            terminals,
            workflows,
            sources: Arc::new(crate::selected_sources(None)),
            session_worktree_root: Arc::new(PathBuf::from("/nonexistent/session-worktrees")),
            workflow_worktree_root: Arc::new(PathBuf::from("/nonexistent/workflow-worktrees")),
            include_cache_root: Arc::new(PathBuf::from("/nonexistent/includes")),
            subscription_changes: subscription_changes.clone(),
            subscriptions: crate::subscription::Subscriptions::start(
                crate::subscription::SubscriptionConfig::unavailable(),
                path,
                &[],
                subscription_changes,
            ),
            trigger_changes: broadcast::channel(16).0,
            trigger_manager: crate::triggers::TriggerHandle::default(),
        }
    }

    /// The real program names, with state files looked up under a home that
    /// does not exist: no test reads the developer's real ones.
    fn terminal_config() -> TerminalConfig {
        TerminalConfig::new(Path::new("/nonexistent-home"))
    }

    /// The Terminals and the Workflows of a test state, wired as in
    /// `serve`: the engine holds the Terminals' handle and reads the step
    /// events. No test here launches a Workflow: its programs do not exist.
    fn engine_at(path: &Path, writer: &Sender<WriterRequest>) -> (Terminals, Workflows) {
        engine_with_at(path, writer, WorkflowConfig::unavailable())
    }

    fn engine_with_at(
        path: &Path,
        writer: &Sender<WriterRequest>,
        config: WorkflowConfig,
    ) -> (Terminals, Workflows) {
        let (step_events_tx, step_events_rx) = std::sync::mpsc::channel();
        let terminals = Terminals::start(terminal_config(), writer.clone(), step_events_tx);
        let workflows = Workflows::start(
            config,
            path.to_path_buf(),
            writer.clone(),
            terminals.clone(),
            step_events_rx,
        );
        (terminals, workflows)
    }

    /// [`state_at`] whose engine finds the real `git` on the `PATH`.
    fn state_with_git_at(path: &Path) -> AppState {
        state_with_custom_git_at(path, crate::git::Git::new(std::env::var_os("PATH")))
    }

    /// [`state_at`] whose engine runs this `git` (a fake one, a shorter
    /// read budget).
    fn state_with_custom_git_at(path: &Path, git: crate::git::Git) -> AppState {
        let config = WorkflowConfig {
            git,
            ..WorkflowConfig::unavailable()
        };
        state_with_config_at(path, None, config)
    }

    /// [`state_at`] with a real writer thread on the Archive at `path`
    /// (no Source to index, nothing watched): what declaring or hiding a
    /// project goes through. It ends once every clone of the state (the
    /// router's) is dropped.
    fn state_with_writer_at(path: &Path, prices: Option<PriceTable>) -> AppState {
        let (request_tx, request_rx) = std::sync::mpsc::channel();
        let (events_tx, _events_rx) = std::sync::mpsc::channel();
        crate::writer::spawn(
            archive::open(path).unwrap(),
            Vec::new(),
            Vec::new(),
            request_rx,
            events_tx,
        );
        let (terminals, workflows) = engine_at(path, &request_tx);
        AppState {
            terminals,
            workflows,
            writer: request_tx,
            ..state_at(path, prices)
        }
    }

    async fn request(router: &Router, uri: &str) -> (StatusCode, Value) {
        let response = router
            .clone()
            .oneshot(authed().uri(uri).body(Body::empty()).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let body = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or(Value::Null)
        };
        (status, body)
    }

    #[tokio::test]
    async fn listing_sessions_on_an_empty_archive_returns_an_empty_array() {
        let (_temp, path) = temp_archive();
        let router = router(state_at(&path, None));

        let (status, body) = request(&router, "/api/sessions").await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, serde_json::json!([]));
    }

    #[tokio::test]
    async fn listing_the_fixtures_matches_a_snapshot_spanning_every_cost_kind() {
        let (_temp, path) = temp_archive();
        index_fixtures_at(&path);
        let router = router(state_at(&path, Some(test_prices())));

        let (status, mut body) = request(&router, "/api/sessions").await;

        assert_eq!(status, StatusCode::OK);
        // Rounded before snapshotting, not in the API response: summing an
        // estimated cost across several agents can leave a last-bit float
        // artifact (e.g. `0.00042000000000000007`) that has nothing to do
        // with the behaviour under test and would make the snapshot flake
        // on an unrelated summation-order change.
        round_every_cost_usd(&mut body);
        insta::assert_yaml_snapshot!(body);
    }

    /// Rounds every row's `cost.usd` (in place) to 9 decimals: far more
    /// precision than a USD cost needs, but enough to drop the last-bit
    /// float noise a summed cost can carry (see the snapshot test above).
    fn round_every_cost_usd(body: &mut Value) {
        for row in body.as_array_mut().expect("body is a JSON array") {
            if let Some(usd) = row.get_mut("cost").and_then(|cost| cost.get_mut("usd"))
                && let Some(usd_f64) = usd.as_f64()
            {
                *usd = serde_json::json!((usd_f64 * 1e9).round() / 1e9);
            }
        }
    }

    /// The Claude Code sessions of the Agent turn: ended, in progress,
    /// text then `tool_use`, interrupted, error, Prompt after an end of turn.
    const CLAUDE_CODE_TURN_FIXTURE_SESSION_IDS: [&str; 6] = [
        "7e000100-0000-4000-8000-000000000001",
        "7e000200-0000-4000-8000-000000000002",
        "7e000300-0000-4000-8000-000000000003",
        "7e000400-0000-4000-8000-000000000004",
        "7e000500-0000-4000-8000-000000000005",
        "7e000600-0000-4000-8000-000000000006",
    ];

    /// The oh-my-pi sessions of the Agent turn, in the same order: ended, in
    /// progress, text then `toolUse`, aborted, error, Prompt after an end of
    /// turn.
    const OMP_TURN_FIXTURE_SESSION_IDS: [&str; 6] = [
        "7e010100-0000-7000-8000-000000000001",
        "7e010200-0000-7000-8000-000000000002",
        "7e010300-0000-7000-8000-000000000003",
        "7e010400-0000-7000-8000-000000000004",
        "7e010500-0000-7000-8000-000000000005",
        "7e010600-0000-7000-8000-000000000006",
    ];

    /// The synthetic Copilot CLI fixtures: each directory of
    /// `fixtures/copilot/` but the real one.
    const COPILOT_SYNTHETIC_FIXTURES: [&str; 8] = [
        "synthetic-agent-turn-aborted",
        "synthetic-agent-turn-errored",
        "synthetic-agent-turn-in-progress",
        "synthetic-agent-turn-unknown",
        "synthetic-broken-line",
        "synthetic-unknown-event",
        "synthetic-unknown-model",
        "synthetic-unreadable-data",
    ];

    /// `(adapter, Session store root, Session reference)` for each fixture
    /// session: the 4 file sessions the Archive's own `list_sessions` test
    /// uses, then the Claude Code and oh-my-pi sessions of the Agent turn, then the
    /// OpenCode fixture's roots, read from the store at `opencode_root`,
    /// then the OpenCode sessions of the Agent turn, read from the store at
    /// `turns_opencode_root`, then the real OpenCode fixture's root, read
    /// from the store at `real_opencode_root`, then the Copilot CLI
    /// fixtures: the real one, then each synthetic one.
    fn fixture_cases(
        opencode_root: &Path,
        real_opencode_root: &Path,
        turns_opencode_root: &Path,
    ) -> Vec<(&'static (dyn SourceAdapter + Sync), PathBuf, String)> {
        let file_case = |adapter: &'static (dyn SourceAdapter + Sync), main: PathBuf| {
            (
                adapter,
                main.parent().unwrap().to_path_buf(),
                main.to_string_lossy().into_owned(),
            )
        };
        let mut cases = vec![
            file_case(
                &OmpAdapter,
                fixture_root("omp/sessions").join(
                    "-Users-demo-code-omp-app/2026-09-20T10-00-00-000Z_01a0d900-1a2b-7000-8000-0a0b0c0d0e0f.jsonl",
                ),
            ),
            file_case(
                &OmpAdapter,
                fixture_root("omp/sessions").join(
                    "-Users-demo-code-real-omp-session/2026-09-25T15-31-38-695Z_01a0d931-8e47-76b9-bc48-30070a3bd400.jsonl",
                ),
            ),
            file_case(
                &ClaudeCodeAdapter,
                fixture_root("claude-code/projects")
                    .join("-Users-demo-code-demo-app/0f6c2a4e-1111-4c2b-9d3e-5a6b7c8d9e0f.jsonl"),
            ),
            file_case(
                &ClaudeCodeAdapter,
                fixture_root("claude-code/projects")
                    .join("-Users-demo-code-real-session/91dd56c7-56fb-47d4-a6d2-90c6871099f8.jsonl"),
            ),
        ];
        for session_id in CLAUDE_CODE_TURN_FIXTURE_SESSION_IDS {
            cases.push(file_case(
                &ClaudeCodeAdapter,
                fixture_root("turns/claude-code/projects")
                    .join("-Users-demo-code-turns-app")
                    .join(format!("{session_id}.jsonl")),
            ));
        }
        for session_id in OMP_TURN_FIXTURE_SESSION_IDS {
            cases.push(file_case(
                &OmpAdapter,
                fixture_root("turns/omp/sessions")
                    .join("-Users-demo-code-turns-app")
                    .join(format!("2026-10-05T09-00-00-000Z_{session_id}.jsonl")),
            ));
        }
        for session_id in crate::opencode_store::FIXTURE_SESSION_IDS {
            cases.push((
                &encordia_core::opencode::OpenCodeAdapter,
                opencode_root.to_path_buf(),
                session_id.to_string(),
            ));
        }
        for session_id in crate::opencode_store::TURN_FIXTURE_SESSION_IDS {
            cases.push((
                &encordia_core::opencode::OpenCodeAdapter,
                turns_opencode_root.to_path_buf(),
                session_id.to_string(),
            ));
        }
        cases.push((
            &encordia_core::opencode::OpenCodeAdapter,
            real_opencode_root.to_path_buf(),
            crate::opencode_store::REAL_FIXTURE_SESSION_ID.to_string(),
        ));
        cases.push(file_case(
            &encordia_core::copilot::CopilotAdapter,
            fixture_root("copilot").join("real-session/events.jsonl"),
        ));
        for fixture in COPILOT_SYNTHETIC_FIXTURES {
            cases.push(file_case(
                &encordia_core::copilot::CopilotAdapter,
                fixture_root("copilot").join(fixture).join("events.jsonl"),
            ));
        }
        cases
    }

    /// [`index_fixtures_at`], then the OpenCode fixture's store at
    /// `opencode_root`.
    fn index_fixtures_with_opencode_at(path: &Path, opencode_root: &Path) {
        index_fixtures_at(path);
        let mut conn = Connection::open(path).unwrap();
        index_source(
            &mut conn,
            &encordia_core::opencode::OpenCodeAdapter,
            opencode_root,
        )
        .unwrap();
    }

    /// [`index_fixtures_with_opencode_at`], then the Agent turn sessions
    /// (Claude Code's, and OpenCode's from the store at
    /// `turns_opencode_root`) and the real OpenCode fixture's store at
    /// `real_opencode_root`.
    fn index_fixtures_with_every_opencode_store_at(
        path: &Path,
        opencode_root: &Path,
        real_opencode_root: &Path,
        turns_opencode_root: &Path,
    ) {
        index_fixtures_with_opencode_at(path, opencode_root);
        let mut conn = Connection::open(path).unwrap();
        index_source(
            &mut conn,
            &ClaudeCodeAdapter,
            &fixture_root("turns/claude-code/projects"),
        )
        .unwrap();
        index_source(&mut conn, &OmpAdapter, &fixture_root("turns/omp/sessions")).unwrap();
        index_source(
            &mut conn,
            &encordia_core::copilot::CopilotAdapter,
            &fixture_root("copilot"),
        )
        .unwrap();
        index_source(
            &mut conn,
            &encordia_core::opencode::OpenCodeAdapter,
            turns_opencode_root,
        )
        .unwrap();
        index_source(
            &mut conn,
            &encordia_core::opencode::OpenCodeAdapter,
            real_opencode_root,
        )
        .unwrap();
    }

    #[tokio::test]
    async fn session_detail_matches_the_parsed_session_and_has_one_agent_cost_per_agent() {
        let (_temp, path) = temp_archive();
        let store = crate::opencode_store::OpenCodeStore::fixture();
        let real_store = crate::opencode_store::OpenCodeStore::real_fixture();
        let turns_store = crate::opencode_store::OpenCodeStore::turns_fixture();
        index_fixtures_with_every_opencode_store_at(
            &path,
            store.root(),
            real_store.root(),
            turns_store.root(),
        );
        let router = router(state_at(&path, Some(test_prices())));

        for (adapter, root, reference) in
            fixture_cases(store.root(), real_store.root(), turns_store.root())
        {
            let expected = load(adapter, &root, &reference).unwrap();
            let uri = format!("/api/sessions/{}/{}", adapter.name(), expected.id);

            let (status, body) = request(&router, &uri).await;

            assert_eq!(status, StatusCode::OK, "{uri}");
            // Compared through the same JSON text round trip as the HTTP
            // response body: `serde_json`'s default float parser is not
            // guaranteed bit-exact (no `float_roundtrip` feature), so a
            // direct `to_value` on `expected` can differ from `body` by a
            // ULP on a summed cost even though both describe the same
            // session.
            let mut expected_json: Value =
                serde_json::from_str(&serde_json::to_string(&expected).unwrap()).unwrap();
            // The session detail never sends agent content (spec #54): a
            // client fetches an agent's full Timeline from the new
            // per-agent endpoint instead.
            for agent in expected_json["agents"].as_array_mut().unwrap() {
                agent["timeline"] = serde_json::json!([]);
            }
            assert_eq!(body["session"], expected_json, "{uri}");
            assert_eq!(
                body["agent_costs"].as_object().unwrap().len(),
                expected.agents.len(),
                "{uri}"
            );
        }
    }

    #[tokio::test]
    async fn session_detail_gives_each_agent_its_context_window_when_the_table_knows_it() {
        let (_temp, path) = temp_archive();
        index_fixtures_at(&path);
        let router = router(state_at(&path, Some(test_prices())));
        let session_id = "0f6c2a4e-1111-4c2b-9d3e-5a6b7c8d9e0f";

        let (status, body) =
            request(&router, &format!("/api/sessions/claude-code/{session_id}")).await;

        assert_eq!(status, StatusCode::OK);
        // The main agent's last call is on the one model that has a window;
        // the two subagents' are on a model the table has no window for.
        assert_eq!(
            body["agent_context_windows"],
            serde_json::json!({ session_id: 200000 })
        );
        let agents = body["session"]["agents"].as_array().unwrap();
        assert_eq!(agents.len(), 3);
        assert_eq!(
            agents[0]["context"],
            serde_json::json!({
                "tokens": 19308,
                "model": "claude-sonnet-4-5-20250929",
                "provider": "anthropic",
            })
        );
        assert_eq!(agents[1]["context"]["tokens"], 4100);
    }

    #[tokio::test]
    async fn session_detail_has_no_context_window_without_a_price_table() {
        let (_temp, path) = temp_archive();
        index_fixtures_at(&path);
        let router = router(state_at(&path, None));

        let (status, body) = request(
            &router,
            "/api/sessions/claude-code/0f6c2a4e-1111-4c2b-9d3e-5a6b7c8d9e0f",
        )
        .await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["agent_context_windows"], serde_json::json!({}));
        assert_eq!(body["session"]["agents"][0]["context"]["tokens"], 19308);
    }

    // --- OpenCode through the read routes (milestone 9a, spec #248): costs,
    // agent stats and Context windows come from the same rules as the other
    // Sources', whatever the Source.

    /// Prices for the OpenCode fixture: the sonnet and haiku models of
    /// `ses_root_priced` with a Context window each, `gpt-5-mini` (the
    /// models of `ses_root_unpriced`) with an input price only.
    fn opencode_prices() -> PriceTable {
        PriceTable::from_litellm_json(
            r#"{"anthropic/claude-sonnet-5-5": {"input_cost_per_token": 0.000003,
                                                "max_input_tokens": 200000},
                "anthropic/claude-haiku-5-5": {"input_cost_per_token": 0.000001,
                                               "max_input_tokens": 100000},
                "openai/gpt-5-mini": {"input_cost_per_token": 0.000001}}"#,
        )
        .unwrap()
    }

    #[tokio::test]
    async fn a_recorded_opencode_cost_is_recorded_and_unsplit_by_kind() {
        let (_temp, path) = temp_archive();
        let store = crate::opencode_store::OpenCodeStore::fixture();
        index_fixtures_with_opencode_at(&path, store.root());
        let router = router(state_at(&path, Some(opencode_prices())));

        let (status, body) = request(&router, "/api/sessions/opencode/ses_root_priced").await;

        assert_eq!(status, StatusCode::OK, "{body}");
        // Both calls of the main agent recorded a cost (0.0123 and a known
        // 0), its subagent `ses_child` 0.001; OpenCode gives no split by
        // token kind: the main agent's whole is `unsplit`.
        assert_eq!(body["total_cost"]["kind"], "recorded");
        assert!((body["total_cost"]["usd"].as_f64().unwrap() - 0.0133).abs() < 1e-12);
        let stats = &body["agent_stats"]["ses_root_priced"];
        assert!((stats["cost_by_kind"]["unsplit"].as_f64().unwrap() - 0.0123).abs() < 1e-12);
        for kind in ["input", "output", "cache_read", "cache_write"] {
            assert_eq!(stats["cost_by_kind"][kind], 0.0, "{kind}");
        }
        let models: Vec<&str> = stats["by_model"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["model"].as_str().unwrap())
            .collect();
        assert_eq!(models, ["claude-sonnet-5-5", "claude-haiku-5-5"]);
        // The Context window is the model of the last sized call's:
        // haiku (30 input + 4300 cache read).
        assert_eq!(
            body["session"]["agents"][0]["context"],
            serde_json::json!({
                "tokens": 4330,
                "model": "claude-haiku-5-5",
                "provider": "anthropic",
            })
        );
        // The main agent and its subagent each end on a haiku call.
        assert_eq!(
            body["agent_context_windows"],
            serde_json::json!({ "ses_root_priced": 100000, "ses_child": 100000 })
        );
    }

    #[tokio::test]
    async fn a_session_row_carries_the_provider_of_its_main_agent_next_to_its_model() {
        let (_temp, path) = temp_archive();
        let store = crate::opencode_store::OpenCodeStore::fixture();
        index_fixtures_with_opencode_at(&path, store.root());
        let router = router(state_at(&path, Some(opencode_prices())));

        let (status, body) = request(&router, "/api/sessions").await;

        assert_eq!(status, StatusCode::OK, "{body}");
        let rows = body.as_array().unwrap();
        let provider_of = |session_id: &str| {
            let row = rows
                .iter()
                .find(|row| row["session_id"] == session_id)
                .unwrap_or_else(|| panic!("no row for {session_id}"));
            (
                row["main_agent_model"].clone(),
                row["main_agent_provider"].clone(),
            )
        };
        // OpenCode names a model by `provider/model`: the two halves are
        // what the Model field's suggestions join back.
        assert_eq!(
            provider_of("ses_root_priced"),
            (
                serde_json::json!("claude-sonnet-5-5"),
                serde_json::json!("anthropic")
            )
        );
        assert_eq!(
            provider_of("ses_root_unpriced").1,
            serde_json::json!("openai")
        );
    }

    #[tokio::test]
    async fn the_real_opencode_session_is_served_with_its_recorded_costs_stats_and_context_windows()
    {
        let (_temp, path) = temp_archive();
        let store = crate::opencode_store::OpenCodeStore::real_fixture();
        index_fixtures_with_opencode_at(&path, store.root());
        let router = router(state_at(&path, Some(opencode_prices())));
        let id = crate::opencode_store::REAL_FIXTURE_SESSION_ID;
        let child = "ses_eca9c6154ffefqdgXyNN3ObI5i";

        let (status, body) = request(&router, &format!("/api/sessions/opencode/{id}")).await;

        assert_eq!(status, StatusCode::OK, "{body}");
        // The sums of the real rows' `cost` (sqlite over the original
        // database): 0.040679335 for the root, 0.01039461 for its subagent.
        assert_eq!(body["total_cost"]["kind"], "recorded");
        assert!((body["total_cost"]["usd"].as_f64().unwrap() - 0.051073945).abs() < 1e-12);
        assert!(
            (body["agent_costs"][id]["usd"].as_f64().unwrap() - 0.040679335).abs() < 1e-12,
            "{body}"
        );
        assert!((body["agent_costs"][child]["usd"].as_f64().unwrap() - 0.01039461).abs() < 1e-12);
        // The root used two models, in order of first use; OpenCode gives
        // no split by token kind.
        let stats = &body["agent_stats"][id];
        let models: Vec<&str> = stats["by_model"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["model"].as_str().unwrap())
            .collect();
        assert_eq!(models, ["claude-sonnet-5-5", "claude-haiku-5-5"]);
        assert!((stats["cost_by_kind"]["unsplit"].as_f64().unwrap() - 0.040679335).abs() < 1e-12);
        assert_eq!(stats["cost_by_kind"]["input"], 0.0);
        // Each agent ends on a haiku call: 2 + 56111 + 1070 tokens for the
        // root, 2 + 59106 + 2446 for its subagent, against haiku's window.
        assert_eq!(stats["peak_context"], 57183);
        assert_eq!(body["agent_stats"][child]["peak_context"], 61554);
        assert_eq!(
            body["agent_context_windows"],
            serde_json::json!({ id: 100000, child: 100000 })
        );
        // The Subagent hangs under its parent, linked to the call that
        // spawned it.
        let agents = body["session"]["agents"].as_array().unwrap();
        assert_eq!(agents.len(), 2);
        assert_eq!(agents[1]["id"], child);
        assert_eq!(agents[1]["parent_id"], id);
        assert_eq!(
            agents[1]["spawned_by_tool_call"],
            "toolu_01Hd83hT1PzpkZDEZSbUkUWh"
        );
    }

    #[tokio::test]
    async fn an_opencode_call_without_a_recorded_cost_makes_the_agents_cost_an_estimate() {
        let (_temp, path) = temp_archive();
        let store = crate::opencode_store::OpenCodeStore::fixture();
        index_fixtures_with_opencode_at(&path, store.root());
        let uri = "/api/sessions/opencode/ses_root_unpriced";

        // One call has no `cost`: the recorded cost is incomplete, every
        // call is estimated with its own model's price, 200 + 210 input
        // tokens at $1/M, nothing for the kinds the table has no price for.
        let priced = router(state_at(&path, Some(opencode_prices())));
        let (_, detail) = request(&priced, uri).await;
        let (_, rows) = request(&priced, "/api/sessions").await;
        let row = rows
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["session_id"] == "ses_root_unpriced")
            .expect("the session is listed");

        assert_eq!(detail["total_cost"]["kind"], "estimated");
        assert_eq!(detail["total_cost"]["unknown_calls"], 0);
        assert!((detail["total_cost"]["usd"].as_f64().unwrap() - 0.00041).abs() < 1e-12);
        assert_eq!(row["cost"], detail["total_cost"]);
        assert_eq!(row["source"], "opencode");

        // A table that does not know the model: nothing is known.
        let unpriced = router(state_at(&path, Some(test_prices())));
        let (_, detail) = request(&unpriced, uri).await;

        assert_eq!(detail["total_cost"]["kind"], "unknown");
        assert_eq!(detail["total_cost"]["unknown_calls"], 2);
        assert_eq!(detail["total_cost"]["usd"], Value::Null);
    }

    #[tokio::test]
    async fn an_opencode_fork_costs_only_what_it_did_after_the_fork() {
        let (_temp, path) = temp_archive();
        let store = crate::opencode_store::OpenCodeStore::fixture();
        index_fixtures_with_opencode_at(&path, store.root());
        let router = router(state_at(&path, Some(opencode_prices())));

        let (status, body) = request(&router, "/api/sessions/opencode/ses_fork").await;
        let (_, rows) = request(&router, "/api/sessions").await;

        assert_eq!(status, StatusCode::OK, "{body}");
        // The fork copied a call recorded at 0.0123; only its own reply,
        // 0.002, is its cost, whole as `unsplit`.
        assert_eq!(body["total_cost"]["kind"], "recorded");
        assert!((body["total_cost"]["usd"].as_f64().unwrap() - 0.002).abs() < 1e-12);
        let stats = &body["agent_stats"]["ses_fork"];
        assert!((stats["cost_by_kind"]["unsplit"].as_f64().unwrap() - 0.002).abs() < 1e-12);
        assert_eq!(stats["by_model"][0]["llm_calls"], 1);
        // Its Timeline starts at the fork: its own prompt and reply.
        let (_, timeline) =
            request(&router, "/api/sessions/opencode/ses_fork/agents/ses_fork").await;
        let kinds: Vec<&str> = timeline["timeline"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["kind"].as_str().unwrap())
            .collect();
        assert_eq!(kinds, ["prompt", "reply"]);
        let row = rows
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["session_id"] == "ses_fork")
            .expect("a fork is listed as its own session");
        assert_eq!(row["cost"], body["total_cost"]);
        assert_eq!(row["source"], "opencode");
    }

    #[tokio::test]
    async fn the_opencode_sessions_of_a_directory_are_one_project_with_their_cost_and_stats() {
        let (_temp, path) = temp_archive();
        let store = crate::opencode_store::OpenCodeStore::fixture();
        index_fixtures_with_opencode_at(&path, store.root());
        let router = router(state_at(&path, Some(opencode_prices())));
        let id = project_id_of(&router, "/Users/demo/code/opencode-app").await;

        let (status, project) = request(&router, &format!("/api/projects/{id}")).await;
        let (stats_status, stats) = request(&router, &format!("/api/projects/{id}/stats")).await;

        assert_eq!(status, StatusCode::OK, "{project}");
        assert_eq!(project["project"]["session_count"], 4);
        let ids: std::collections::BTreeSet<&str> = project["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["session_id"].as_str().unwrap())
            .collect();
        assert_eq!(
            ids,
            [
                "ses_fork",
                "ses_root_priced",
                "ses_root_tools",
                "ses_root_unpriced"
            ]
            .into()
        );
        assert!(
            project["sessions"]
                .as_array()
                .unwrap()
                .iter()
                .all(|row| row["source"] == "opencode")
        );
        assert_ne!(project["project"]["cost"]["kind"], "unknown");
        assert!(project["project"]["cost"]["usd"].as_f64().unwrap() > 0.0123);
        // Stats: every call is outside a workflow, by model and provider,
        // and the recorded cost of `ses_root_priced` has no split.
        assert_eq!(stats_status, StatusCode::OK, "{stats}");
        let points = stats["cost_points"].as_array().unwrap();
        assert!(points.iter().all(|point| point["in_workflow"] == false));
        let models: std::collections::BTreeSet<(&str, &str)> = points
            .iter()
            .map(|point| {
                (
                    point["provider"].as_str().unwrap(),
                    point["model"].as_str().unwrap(),
                )
            })
            .collect();
        assert!(models.contains(&("anthropic", "claude-sonnet-5-5")));
        assert!(models.contains(&("openai", "gpt-5-mini")));
        let unsplit: f64 = points
            .iter()
            .map(|point| point["cost_by_kind"]["unsplit"].as_f64().unwrap())
            .sum();
        assert!(unsplit >= 0.0123, "{unsplit}");
    }

    #[tokio::test]
    async fn an_opencode_sessions_subagents_are_the_nodes_of_its_agent_graph_and_add_up_in_its_cost()
     {
        let (_temp, path) = temp_archive();
        let store = crate::opencode_store::OpenCodeStore::fixture();
        index_fixtures_with_opencode_at(&path, store.root());
        let router = router(state_at(&path, Some(opencode_prices())));

        let (status, body) = request(&router, "/api/sessions/opencode/ses_root_agents").await;

        assert_eq!(status, StatusCode::OK, "{body}");
        // The nodes, their parents and the call that spawned each: the
        // nested subagent hangs under its own parent, and the one no tool
        // call names keeps its parent with no call, type or description.
        let nodes: Vec<Value> = body["session"]["agents"]
            .as_array()
            .unwrap()
            .iter()
            .map(|agent| {
                serde_json::json!([
                    agent["id"],
                    agent["parent_id"],
                    agent["spawned_by_tool_call"],
                    agent["agent_type"],
                    agent["description"],
                ])
            })
            .collect();
        assert_eq!(
            nodes,
            [
                serde_json::json!(["ses_root_agents", null, null, null, null]),
                serde_json::json!([
                    "ses_agent_explore",
                    "ses_root_agents",
                    "toolu_sub_explore",
                    "explore",
                    "Map the modules"
                ]),
                serde_json::json!([
                    "ses_agent_reader",
                    "ses_agent_explore",
                    "toolu_sub_reader",
                    "general",
                    "Read the manifest"
                ]),
                serde_json::json!(["ses_agent_loose", "ses_root_agents", null, null, null]),
            ]
        );
        // Each agent has its own cost; they add up in the session's, which
        // is recorded: 0.02 + 0.002 + 0.001 + 0.0005.
        let costs = body["agent_costs"].as_object().unwrap();
        assert_eq!(costs.len(), 4);
        let usd = |id: &str| costs[id]["usd"].as_f64().unwrap();
        assert!((usd("ses_agent_reader") - 0.001).abs() < 1e-12);
        assert_eq!(body["total_cost"]["kind"], "recorded");
        assert!((body["total_cost"]["usd"].as_f64().unwrap() - 0.0235).abs() < 1e-12);
        assert_eq!(
            body["agent_stats"]["ses_agent_reader"]["by_model"][0]["llm_calls"],
            1
        );
        // The tree is one session in the list: its subagents are no rows.
        let (_, rows) = request(&router, "/api/sessions").await;
        let rows = rows.as_array().unwrap();
        assert!(
            rows.iter()
                .all(|row| !row["session_id"].as_str().unwrap().starts_with("ses_agent"))
        );
        let row = rows
            .iter()
            .find(|row| row["session_id"] == "ses_root_agents")
            .unwrap();
        assert_eq!(row["cost"], body["total_cost"]);

        // A subagent's own Timeline, through the agent route, with the
        // arguments of the call that spawned its child.
        let (status, agent) = request(
            &router,
            "/api/sessions/opencode/ses_root_agents/agents/ses_agent_explore",
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{agent}");
        assert_eq!(agent["agent_id"], "ses_agent_explore");
        assert_eq!(agent["timeline"][1]["name"], "subagent");
        assert_eq!(
            agent["timeline"][1]["arguments"]["description"],
            "Read the manifest"
        );
    }

    /// The fixtures' sonnet model in three Price history versions. The
    /// first claude-code session's main agent starts its LLM calls at
    /// 10:00:00, 10:01:10 and 10:01:16 on 2026-09-20: the second version
    /// lands between the second and the third, the third after the session.
    fn sonnet_history() -> PriceHistory {
        let version = |valid_from: &str, input: f64, window: u64| {
            (
                "anthropic/claude-sonnet-4-5-20250929".to_string(),
                valid_from.parse().unwrap(),
                ModelPrice {
                    input,
                    max_input_tokens: Some(window),
                    ..ModelPrice::default()
                },
            )
        };
        PriceHistory::from_versions([
            version("2026-09-01T00:00:00Z", 0.000003, 200_000),
            version("2026-09-20T10:01:12Z", 0.000005, 1_000_000),
            version("2026-10-01T00:00:00Z", 0.000005, 2_000_000),
        ])
    }

    #[tokio::test]
    async fn a_session_is_priced_at_the_dates_of_its_calls_from_the_price_history() {
        let (_temp, path) = temp_archive();
        index_fixtures_at(&path);
        let router = router(AppState {
            prices: Arc::new(sonnet_history()),
            ..state_at(&path, None)
        });
        let session_id = "0f6c2a4e-1111-4c2b-9d3e-5a6b7c8d9e0f";
        // Main agent: 12 + 20 input tokens at the first price, 8 at the
        // second (the cache and output tokens have no price). Today's price
        // alone would give 40 tokens * 0.000005 = 0.0002.
        let expected_usd = 32.0 * 0.000003 + 8.0 * 0.000005;
        let rounded = |usd: &Value| (usd.as_f64().unwrap() * 1e9).round() / 1e9;

        let (status, list) = request(&router, "/api/sessions").await;
        assert_eq!(status, StatusCode::OK);
        let row = list
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["session_id"] == session_id)
            .expect("the session is listed");
        assert_eq!(row["cost"]["kind"], "estimated");
        assert_eq!(rounded(&row["cost"]["usd"]), expected_usd);
        // The five calls of the two haiku subagents have no price.
        assert_eq!(row["cost"]["unknown_calls"], 5);

        let (status, detail) =
            request(&router, &format!("/api/sessions/claude-code/{session_id}")).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            rounded(&detail["agent_costs"][session_id]["usd"]),
            expected_usd
        );
        // The window in force at the main agent's last call, not the newest.
        assert_eq!(
            detail["agent_context_windows"],
            serde_json::json!({ session_id: 1_000_000 })
        );
    }

    #[tokio::test]
    async fn the_archive_alone_prices_calls_older_than_every_recorded_version() {
        let (_temp, path) = temp_archive();
        index_fixtures_at(&path);
        // An earlier `serve` recorded the table after the session ran; this
        // one is offline with no cached table, so only the Archive is left.
        let mut conn = Connection::open(&path).unwrap();
        archive::record_model_prices(
            &mut conn,
            &test_prices(),
            "2026-10-01T00:00:00Z".parse().unwrap(),
        )
        .unwrap();
        let history = archive::load_price_history(&conn).unwrap();
        drop(conn);
        let router = router(AppState {
            prices: Arc::new(history),
            ..state_at(&path, None)
        });

        let (status, list) = request(&router, "/api/sessions").await;

        assert_eq!(status, StatusCode::OK);
        let row = list
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["session_id"] == "0f6c2a4e-1111-4c2b-9d3e-5a6b7c8d9e0f")
            .expect("the session is listed");
        assert_eq!(row["cost"]["kind"], "estimated");
        assert_eq!(row["cost"]["unknown_calls"], 5);
    }

    #[tokio::test]
    async fn list_and_detail_agree_on_every_row() {
        let (_temp, path) = temp_archive();
        index_fixtures_at(&path);
        let router = router(state_at(&path, Some(test_prices())));

        let (_, list_body) = request(&router, "/api/sessions").await;
        let rows = list_body.as_array().unwrap();
        assert_eq!(rows.len(), 4);

        for row in rows {
            let uri = format!(
                "/api/sessions/{}/{}",
                row["source"].as_str().unwrap(),
                row["session_id"].as_str().unwrap()
            );
            let (status, detail) = request(&router, &uri).await;
            assert_eq!(status, StatusCode::OK, "{uri}");

            assert_eq!(detail["total_cost"], row["cost"], "{uri}");
            for counter in ["input", "output", "cache_read", "cache_write"] {
                let detail_total: u64 = detail["session"]["agents"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|a| a["usage"][counter].as_u64().unwrap())
                    .sum();
                assert_eq!(
                    detail_total,
                    row["usage"][counter].as_u64().unwrap(),
                    "{uri} usage.{counter}"
                );
            }
            assert_eq!(
                detail["session"]["agents"].as_array().unwrap().len() as u64,
                row["agent_count"].as_u64().unwrap(),
                "{uri}"
            );
            let llm_calls: u64 = detail["session"]["agents"]
                .as_array()
                .unwrap()
                .iter()
                .map(|a| a["llm_calls"].as_u64().unwrap())
                .sum();
            assert_eq!(llm_calls, row["llm_calls"].as_u64().unwrap(), "{uri}");
        }
    }

    /// A Claude Code main agent that starts on sonnet, switches to opus and
    /// ends on a `<synthetic>` message (22 sonnet input tokens, then 15 opus
    /// ones, then none).
    const MODEL_SWITCH_SESSION: &str = "ca110001-0000-4000-8000-000000000001";

    /// The list, the session detail and the agent's own cost give one
    /// figure for a session that switched models, each call priced with its
    /// own model: the list reads `llm_calls`, the detail re-parses the file.
    #[tokio::test]
    async fn a_session_that_switched_models_costs_the_same_in_the_list_and_the_detail() {
        let (_temp, path) = temp_archive();
        let mut conn = Connection::open(&path).unwrap();
        index_source(
            &mut conn,
            &ClaudeCodeAdapter,
            &fixture_root("calls/claude-code/projects"),
        )
        .unwrap();
        drop(conn);
        let prices = |json: &str| Some(PriceTable::from_litellm_json(json).unwrap());
        let detail_uri = format!("/api/sessions/claude-code/{MODEL_SWITCH_SESSION}");

        // Both models priced: 22 * $3/M + 15 * $20/M.
        let both = router(state_at(
            &path,
            prices(
                r#"{"claude-sonnet-4-5-20250929": {"input_cost_per_token": 0.000003},
                    "claude-opus-5-5": {"input_cost_per_token": 0.000020}}"#,
            ),
        ));
        let (_, rows) = request(&both, "/api/sessions").await;
        let row = rows
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["session_id"] == MODEL_SWITCH_SESSION)
            .expect("the session is listed");
        let (_, detail) = request(&both, &detail_uri).await;

        assert_eq!(row["cost"]["kind"], "estimated");
        assert!((row["cost"]["usd"].as_f64().unwrap() - 0.000366).abs() < 1e-12);
        assert_eq!(row["cost"]["unknown_calls"], 0);
        assert_eq!(detail["total_cost"], row["cost"]);
        let main_id = detail["session"]["agents"][0]["id"].as_str().unwrap();
        assert_eq!(detail["agent_costs"][main_id], row["cost"]);

        // Only sonnet priced: the opus call is counted, not taken for 0,
        // and the call of the `<synthetic>` message (no token) is not.
        let sonnet_only = router(state_at(
            &path,
            prices(r#"{"claude-sonnet-4-5-20250929": {"input_cost_per_token": 0.000003}}"#),
        ));
        let (_, rows) = request(&sonnet_only, "/api/sessions").await;
        let row = rows
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["session_id"] == MODEL_SWITCH_SESSION)
            .unwrap();
        let (_, detail) = request(&sonnet_only, &detail_uri).await;

        assert_eq!(row["cost"]["kind"], "estimated");
        assert!((row["cost"]["usd"].as_f64().unwrap() - 0.000066).abs() < 1e-12);
        assert_eq!(row["cost"]["unknown_calls"], 1);
        assert_eq!(detail["total_cost"], row["cost"]);
    }

    /// Percent-encodes every byte outside the URL-unreserved set of one
    /// path segment, the way a real client builds the new endpoint's URL
    /// (spec #54): exercises axum's decoding on an oh-my-pi dotted agent
    /// id (`NestedProbe.NestedChild`), not just a segment that happens
    /// to need no encoding.
    fn percent_encode_segment(value: &str) -> String {
        let mut out = String::new();
        for byte in value.bytes() {
            match byte {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'~' => {
                    out.push(byte as char)
                }
                _ => out.push_str(&format!("%{byte:02X}")),
            }
        }
        out
    }

    #[tokio::test]
    async fn agent_timeline_matches_a_full_parse_for_every_agent() {
        let (_temp, path) = temp_archive();
        let store = crate::opencode_store::OpenCodeStore::fixture();
        let real_store = crate::opencode_store::OpenCodeStore::real_fixture();
        let turns_store = crate::opencode_store::OpenCodeStore::turns_fixture();
        index_fixtures_with_every_opencode_store_at(
            &path,
            store.root(),
            real_store.root(),
            turns_store.root(),
        );
        let router = router(state_at(&path, Some(test_prices())));

        for (adapter, root, reference) in
            fixture_cases(store.root(), real_store.root(), turns_store.root())
        {
            let expected = load(adapter, &root, &reference).unwrap();

            for agent in &expected.agents {
                let uri = format!(
                    "/api/sessions/{}/{}/agents/{}",
                    adapter.name(),
                    expected.id,
                    percent_encode_segment(&agent.id)
                );

                let (status, body) = request(&router, &uri).await;

                assert_eq!(status, StatusCode::OK, "{uri}");
                assert_eq!(body["agent_id"], serde_json::json!(agent.id), "{uri}");
                let expected_timeline: Value =
                    serde_json::from_str(&serde_json::to_string(&agent.timeline).unwrap()).unwrap();
                assert_eq!(body["timeline"], expected_timeline, "{uri}");
            }
        }
    }

    #[tokio::test]
    async fn agent_timeline_404s_on_an_unknown_agent_session_or_source() {
        let (_temp, path) = temp_archive();
        index_fixtures_at(&path);
        let router = router(state_at(&path, None));

        let (status, _) = request(
            &router,
            "/api/sessions/omp/01a0d900-1a2b-7000-8000-0a0b0c0d0e0f/agents/does-not-exist",
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "unknown agent id");

        let (status, _) =
            request(&router, "/api/sessions/omp/does-not-exist/agents/whatever").await;
        assert_eq!(status, StatusCode::NOT_FOUND, "unknown session id");

        let (status, _) = request(
            &router,
            "/api/sessions/not-a-source/whatever/agents/whatever",
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "unknown source name");
    }

    #[tokio::test]
    async fn unknown_session_id_is_404() {
        let (_temp, path) = temp_archive();
        index_fixtures_at(&path);
        let router = router(state_at(&path, None));

        let (status, _) = request(&router, "/api/sessions/omp/does-not-exist").await;

        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn unknown_source_name_is_404() {
        let (_temp, path) = temp_archive();
        index_fixtures_at(&path);
        let router = router(state_at(&path, None));

        let (status, _) = request(&router, "/api/sessions/not-a-source/whatever").await;

        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn serving_the_root_path_returns_the_embedded_index_html() {
        let (_temp, path) = temp_archive();
        let router = router(state_at(&path, None));
        let expected = crate::front::Assets::get("index.html")
            .expect("web/dist always has an index.html: a real build or build.rs's placeholder");

        let response = router
            .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers().get("content-type").unwrap(),
            expected.metadata.mimetype()
        );
        let body = response.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(body.as_ref(), expected.data.as_ref());
    }

    #[tokio::test]
    async fn an_unknown_non_api_path_falls_back_to_the_embedded_index_html() {
        let (_temp, path) = temp_archive();
        let router = router(state_at(&path, None));
        let expected = crate::front::Assets::get("index.html")
            .unwrap()
            .data
            .into_owned();

        for uri in [
            "/sessions/omp/some-session?agent=abc123",
            "/not-a-real-page",
        ] {
            let response = router
                .clone()
                .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
                .await
                .unwrap();

            assert_eq!(response.status(), StatusCode::OK, "{uri}");
            let body = response.into_body().collect().await.unwrap().to_bytes();
            assert_eq!(body.as_ref(), expected.as_slice(), "{uri}");
        }
    }

    #[tokio::test]
    async fn every_embedded_file_is_served_at_its_own_path_with_its_guessed_content_type() {
        let (_temp, path) = temp_archive();
        let router = router(state_at(&path, None));

        for rel_path in crate::front::Assets::iter() {
            let expected = crate::front::Assets::get(&rel_path).unwrap();
            let uri = format!("/{rel_path}");

            let response = router
                .clone()
                .oneshot(Request::builder().uri(&uri).body(Body::empty()).unwrap())
                .await
                .unwrap();

            assert_eq!(response.status(), StatusCode::OK, "{uri}");
            assert_eq!(
                response.headers().get("content-type").unwrap(),
                expected.metadata.mimetype(),
                "{uri}"
            );
            let body = response.into_body().collect().await.unwrap().to_bytes();
            assert_eq!(body.as_ref(), expected.data.as_ref(), "{uri}");
        }
    }

    #[tokio::test]
    async fn an_unknown_api_route_is_still_404_not_the_embedded_index_html() {
        let (_temp, path) = temp_archive();
        let router = router(state_at(&path, None));

        let (status, _) = request(&router, "/api/unknown").await;

        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    fn sse_state_at(
        path: &Path,
        changes: broadcast::Sender<archive::SessionChange>,
        shutdown: watch::Receiver<bool>,
    ) -> AppState {
        let writer = std::sync::mpsc::channel().0;
        let (terminals, workflows) = engine_at(path, &writer);
        let subscription_changes = broadcast::channel(16).0;
        AppState {
            db_path: Arc::new(path.to_path_buf()),
            prices: Arc::default(),
            changes,
            shutdown,
            writer: writer.clone(),
            token: Arc::new(TEST_TOKEN.to_string()),
            port: TEST_PORT,
            terminals,
            workflows,
            sources: Arc::new(crate::selected_sources(None)),
            session_worktree_root: Arc::new(PathBuf::from("/nonexistent/session-worktrees")),
            workflow_worktree_root: Arc::new(PathBuf::from("/nonexistent/workflow-worktrees")),
            subscription_changes: subscription_changes.clone(),
            subscriptions: crate::subscription::Subscriptions::start(
                crate::subscription::SubscriptionConfig::unavailable(),
                path,
                &[],
                subscription_changes,
            ),
            trigger_changes: broadcast::channel(16).0,
            trigger_manager: crate::triggers::TriggerHandle::default(),
            include_cache_root: std::sync::Arc::new(std::path::PathBuf::from(
                "/nonexistent/includes",
            )),
        }
    }

    fn a_change(session_id: &str) -> archive::SessionChange {
        archive::SessionChange {
            source: "omp".to_string(),
            session_id: session_id.to_string(),
            kind: archive::SessionChangeKind::New,
            main_agent_turn: Some(encordia_core::model::AgentTurn::Ended),
            main_agent_turn_facts: 0,
        }
    }

    #[tokio::test]
    async fn events_stream_sends_a_session_change_frame_for_each_broadcast_change() {
        let (_temp, path) = temp_archive();
        let (changes_tx, _subscriber) = broadcast::channel(16);
        // Kept alive for the whole test: a dropped `Sender` would make
        // `state.shutdown.changed()` resolve immediately with `Err`,
        // racing the handler's own event with a spurious stream end.
        let (_shutdown_tx, shutdown_rx) = watch::channel(false);
        let router = router(sse_state_at(&path, changes_tx.clone(), shutdown_rx));

        // `oneshot` consumes a router: a clone keeps the engines alive, as
        // `serve` does (their managers end with their last handle, which
        // ends every event stream).
        let response = router
            .clone()
            .oneshot(authed().uri("/api/events").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers().get("content-type").unwrap(),
            "text/event-stream"
        );
        let mut body = response.into_body();

        changes_tx.send(a_change("abc")).unwrap();

        let frame = body.frame().await.unwrap().unwrap();
        let text = String::from_utf8(frame.into_data().unwrap().to_vec()).unwrap();
        assert!(text.contains("event: session-change"), "{text}");
        assert!(
            text.contains(r#""source":"omp""#)
                && text.contains(r#""session_id":"abc""#)
                && text.contains(r#""kind":"new""#),
            "{text}"
        );
        // The Agent turn the change carries is for the Workflow engine: the
        // payload is the same three fields as before.
        assert!(
            text.contains(r#"data: {"source":"omp","session_id":"abc","kind":"new"}"#),
            "{text}"
        );
    }

    #[tokio::test]
    async fn a_lagging_subscriber_gets_a_resync_frame_with_an_empty_object_first() {
        let (_temp, path) = temp_archive();
        // Capacity 1: sending 3 changes before the handler's background
        // task ever gets scheduled (no `.await` between the sends below)
        // guarantees it falls behind.
        let (changes_tx, _subscriber) = broadcast::channel(1);
        let (_shutdown_tx, shutdown_rx) = watch::channel(false);
        let router = router(sse_state_at(&path, changes_tx.clone(), shutdown_rx));

        let response = router
            .clone()
            .oneshot(authed().uri("/api/events").body(Body::empty()).unwrap())
            .await
            .unwrap();
        let mut body = response.into_body();

        changes_tx.send(a_change("one")).unwrap();
        changes_tx.send(a_change("two")).unwrap();
        changes_tx.send(a_change("three")).unwrap();

        let frame = body.frame().await.unwrap().unwrap();
        let text = String::from_utf8(frame.into_data().unwrap().to_vec()).unwrap();
        assert!(text.contains("event: resync"), "{text}");
        assert!(text.contains("data: {}"), "{text}");
    }

    #[tokio::test]
    async fn dropping_the_broadcast_sender_ends_the_event_stream() {
        let (_temp, path) = temp_archive();
        let (changes_tx, _subscriber) = broadcast::channel(16);
        let (_shutdown_tx, shutdown_rx) = watch::channel(false);
        let router = router(sse_state_at(&path, changes_tx.clone(), shutdown_rx));

        let response = router
            .oneshot(authed().uri("/api/events").body(Body::empty()).unwrap())
            .await
            .unwrap();
        let mut body = response.into_body();

        // `_subscriber` is a `Receiver`, irrelevant to the `Sender`
        // count; the router (and the `changes` clone it held in its
        // state) was already consumed by `oneshot` above, so dropping
        // this last local `Sender` closes the channel.
        drop(changes_tx);

        assert!(body.frame().await.is_none());
    }

    #[tokio::test]
    async fn a_client_dropping_the_event_stream_unsubscribes_without_waiting_for_a_change() {
        let (_temp, path) = temp_archive();
        // The channel's first receiver is dropped at once: from here on,
        // `receiver_count` counts only the handler's own subscription.
        let (changes_tx, _) = broadcast::channel::<archive::SessionChange>(16);
        let (_shutdown_tx, shutdown_rx) = watch::channel(false);
        let router = router(sse_state_at(&path, changes_tx.clone(), shutdown_rx));

        let response = router
            .clone()
            .oneshot(authed().uri("/api/events").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(changes_tx.receiver_count(), 1);

        // The browser tab closes: its body goes away, no Session change
        // is ever sent afterwards.
        drop(response);

        // The test runtime is single-threaded: yielding lets the
        // handler's background task run and notice the closed stream.
        for _ in 0..100 {
            if changes_tx.receiver_count() == 0 {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert_eq!(changes_tx.receiver_count(), 0);
    }

    #[tokio::test]
    async fn listing_projects_on_an_empty_archive_returns_an_empty_array() {
        let (_temp, path) = temp_archive();
        let router = router(state_at(&path, None));

        let (status, body) = request(&router, "/api/projects").await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, serde_json::json!([]));
    }

    #[tokio::test]
    async fn listing_the_fixtures_projects_gives_one_row_per_working_directory_newest_activity_first()
     {
        let (_temp, path) = temp_archive();
        index_fixtures_at(&path);
        let router = router(state_at(&path, Some(test_prices())));

        let (status, body) = request(&router, "/api/projects").await;

        assert_eq!(status, StatusCode::OK);
        // The fixtures' own working directories and end times (see the
        // sessions snapshot): the project of a directory outside git is
        // that directory. `demo-app` ended after `omp-app`, both on the
        // 20th.
        let rows = body.as_array().unwrap();
        let summary: Vec<(&str, &str, u64)> = rows
            .iter()
            .map(|row| {
                (
                    row["root"].as_str().unwrap(),
                    row["last_activity"].as_str().unwrap(),
                    row["session_count"].as_u64().unwrap(),
                )
            })
            .collect();
        assert_eq!(
            summary,
            [
                (
                    "/Users/demo/code/real-omp-session",
                    "2026-09-26T14:46:23.357Z",
                    1
                ),
                (
                    "/Users/demo/code/real-session",
                    "2026-09-25T13:45:54.209Z",
                    1
                ),
                ("/Users/demo/code/demo-app", "2026-09-20T10:01:20Z", 1),
                ("/Users/demo/code/omp-app", "2026-09-20T10:00:36Z", 1),
            ]
        );
        let costs: Vec<&str> = rows
            .iter()
            .map(|row| row["cost"]["kind"].as_str().unwrap())
            .collect();
        assert_eq!(costs, ["recorded", "estimated", "estimated", "recorded"]);
        for row in rows {
            assert!(row["id"].is_i64(), "{row}");
            assert_eq!(row["declared"], false, "{row}");
            assert_eq!(row["hidden"], false, "{row}");
        }
    }

    /// The id `GET /api/projects` gives the project with this root.
    async fn project_id_of(router: &Router, root: &str) -> i64 {
        let (_, body) = request(router, "/api/projects").await;
        body.as_array()
            .unwrap()
            .iter()
            .find(|row| row["root"] == root)
            .unwrap_or_else(|| panic!("no project rooted at {root}: {body}"))["id"]
            .as_i64()
            .unwrap()
    }

    #[tokio::test]
    async fn a_project_page_returns_the_project_and_its_sessions() {
        let (_temp, path) = temp_archive();
        index_fixtures_at(&path);
        let router = router(state_at(&path, Some(test_prices())));
        let id = project_id_of(&router, "/Users/demo/code/omp-app").await;

        let (status, body) = request(&router, &format!("/api/projects/{id}")).await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["project"]["id"], id);
        assert_eq!(body["project"]["root"], "/Users/demo/code/omp-app");
        assert_eq!(body["project"]["session_count"], 1);
        assert_eq!(body["project"]["cost"]["kind"], "recorded");
        let sessions = body["sessions"].as_array().unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(
            sessions[0]["session_id"],
            "01a0d900-1a2b-7000-8000-0a0b0c0d0e0f"
        );
        assert_eq!(sessions[0]["source"], "omp");
    }

    #[tokio::test]
    async fn the_none_project_page_lists_the_sessions_without_a_working_directory() {
        let (_temp, path) = temp_archive();
        index_fixtures_at(&path);
        let router = router(state_at(&path, None));

        let (status, empty) = request(&router, "/api/projects/none").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(empty["project"]["id"], Value::Null);
        assert_eq!(empty["project"]["root"], Value::Null);
        assert_eq!(empty["project"]["session_count"], 0);
        assert_eq!(empty["sessions"], serde_json::json!([]));

        Connection::open(&path)
            .unwrap()
            .execute(
                "INSERT INTO sessions (source, session_id, cwd) VALUES ('omp', 'no-cwd', NULL)",
                [],
            )
            .unwrap();
        let (status, body) = request(&router, "/api/projects/none").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["project"]["session_count"], 1);
        assert_eq!(body["sessions"][0]["session_id"], "no-cwd");
        assert_eq!(body["sessions"][0]["project"], Value::Null);
    }

    #[tokio::test]
    async fn an_unknown_or_malformed_project_id_is_404() {
        let (_temp, path) = temp_archive();
        index_fixtures_at(&path);
        let router = router(state_at(&path, None));

        for segment in ["9999", "abc", "-1", "None"] {
            let (status, _) = request(&router, &format!("/api/projects/{segment}")).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{segment}");
        }
    }

    /// A project whose root is `root`, as `GET /api/projects` gives it.
    async fn project_rooted_at(router_path: &Path, root: &Path) -> (Router, i64) {
        Connection::open(router_path)
            .unwrap()
            .execute(
                "INSERT INTO projects (root) VALUES (?1)",
                [root.to_str().unwrap()],
            )
            .unwrap();
        let router = router(state_with_git_at(router_path));
        let id = project_id_of(&router, root.to_str().unwrap()).await;
        (router, id)
    }

    fn git_in(dir: &Path, args: &[&str]) -> String {
        let output = std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    }

    /// A repository with one commit (`README`) in `<temp>/<name>`.
    fn repository_at(temp: &tempfile::TempDir, name: &str) -> PathBuf {
        let repo = std::fs::canonicalize(temp.path()).unwrap().join(name);
        std::fs::create_dir_all(&repo).unwrap();
        git_in(&repo, &["init", "--quiet"]);
        git_in(&repo, &["config", "user.name", "Test"]);
        git_in(&repo, &["config", "user.email", "test@example.com"]);
        git_in(&repo, &["config", "commit.gpgsign", "false"]);
        std::fs::write(repo.join("README"), "readme\n").unwrap();
        git_in(&repo, &["add", "README"]);
        git_in(&repo, &["commit", "--quiet", "-m", "initial"]);
        repo
    }

    #[tokio::test]
    async fn the_repository_of_a_project_gives_its_root_branch_head_and_uncommitted_files() {
        let (temp, path) = temp_archive();
        let repo = repository_at(&temp, "app");
        std::fs::write(repo.join("README"), "edited\n").unwrap();
        std::fs::write(repo.join("added.txt"), "added\n").unwrap();
        git_in(&repo, &["add", "added.txt"]);
        std::fs::write(repo.join("héllo wörld.txt"), "new\n").unwrap();
        let (router, id) = project_rooted_at(&path, &repo).await;
        let branch = git_in(&repo, &["rev-parse", "--abbrev-ref", "HEAD"]);
        let sha = git_in(&repo, &["rev-parse", "HEAD"]);

        let (status, body) = request(&router, &format!("/api/projects/{id}/repository")).await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            body,
            serde_json::json!([{
                "name": "app",
                "path": repo.to_str().unwrap(),
                "state": "available",
                "reason": null,
                "head": {"branch": branch.trim(), "sha": sha.trim()},
                "upstream": null,
                "files": [
                    {"path": "README", "kind": "modified"},
                    {"path": "added.txt", "kind": "staged"},
                    {"path": "héllo wörld.txt", "kind": "untracked"},
                ],
                "default_branch": null,
                "operation": null,
                "last_commit": {"sha": sha.trim(), "subject": "initial"},
            }])
        );
    }

    /// A copy of `fixtures/context/<name>` as `.encordia/context/` under a
    /// new project root in `temp`.
    fn context_project_root(temp: &tempfile::TempDir, name: &str) -> PathBuf {
        let root = temp.path().join("app");
        let target = root.join(".encordia/context");
        std::fs::create_dir_all(target.join("entries")).unwrap();
        let source = fixture_root(&format!("context/{name}"));
        for (from, to) in [("state.md", "state.md"), ("tools.md", "tools.md")] {
            if source.join(from).exists() {
                std::fs::copy(source.join(from), target.join(to)).unwrap();
            }
        }
        if let Ok(entries) = std::fs::read_dir(source.join("entries")) {
            for entry in entries {
                let entry = entry.unwrap();
                std::fs::copy(entry.path(), target.join("entries").join(entry.file_name()))
                    .unwrap();
            }
        }
        root
    }

    /// A Workflow of `project` whose only step is done, ended at `ended_at`.
    fn insert_done_workflow(path: &Path, project: i64, ended_at: &str) {
        let conn = Connection::open(path).unwrap();
        conn.execute(
            "INSERT INTO workflows (project_id, template_name, template_text, name, cwd, started_at, ended_at)
             VALUES (?1, 'flow', ?2, 'run', '/tmp', '2026-01-01T00:00:00Z', ?3)",
            rusqlite::params![project, ONE_STEP_TEMPLATE, ended_at],
        )
        .unwrap();
        let id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO workflow_steps (workflow_id, step_id, source, status) VALUES (?1, 'build', 'omp', 'done')",
            [id],
        )
        .unwrap();
    }

    #[tokio::test]
    async fn the_project_context_gives_state_tools_and_entries_newest_first() {
        let (temp, path) = temp_archive();
        let root = context_project_root(&temp, "valid");
        let (router, id) = project_rooted_at(&path, &root).await;

        let (status, body) = request(&router, &format!("/api/projects/{id}/context")).await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["installed"], true);
        let state = body["state"].as_str().unwrap();
        assert!(state.contains("Where the project stands"));
        assert!(!state.contains("generated"), "{state}");
        assert!(!state.starts_with("---"), "{state}");
        assert!(body["tools"].is_string());
        let names: Vec<&str> = body["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["file_name"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            [
                "2026-03-05-adr-read-only.md",
                "2026-03-01-parser-rewrite.md",
                "2026-02-20-no-body.md"
            ]
        );
        assert_eq!(body["freshness"]["generated"], "2026-03-10T08:30:00Z");
        assert_eq!(body["freshness"]["workflows_done_since"], 0);
    }

    #[tokio::test]
    async fn a_project_without_a_context_directory_or_root_is_not_installed() {
        let (temp, path) = temp_archive();
        let root = temp.path().join("bare");
        std::fs::create_dir_all(&root).unwrap();
        let (router, id) = project_rooted_at(&path, &root).await;

        let (status, body) = request(&router, &format!("/api/projects/{id}/context")).await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            body,
            serde_json::json!({
                "installed": false,
                "state": null,
                "tools": null,
                "entries": [],
                "freshness": {"generated": null, "workflows_done_since": null},
            })
        );
    }

    #[tokio::test]
    async fn an_unknown_project_or_none_has_no_context() {
        let (_temp, path) = temp_archive();
        let router = router(state_at(&path, None));

        for segment in ["999", "none", "abc"] {
            let (status, _) = request(&router, &format!("/api/projects/{segment}/context")).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{segment}");
        }
    }

    #[tokio::test]
    async fn a_context_without_state_is_installed_with_an_unknown_freshness() {
        let (temp, path) = temp_archive();
        let root = context_project_root(&temp, "valid");
        std::fs::remove_file(root.join(".encordia/context/state.md")).unwrap();
        let (router, id) = project_rooted_at(&path, &root).await;
        insert_done_workflow(&path, id, "2026-04-01T00:00:00Z");

        let (_, body) = request(&router, &format!("/api/projects/{id}/context")).await;

        assert_eq!(body["installed"], true);
        assert_eq!(body["state"], Value::Null);
        assert_eq!(
            body["freshness"],
            serde_json::json!({"generated": null, "workflows_done_since": null})
        );
    }

    #[tokio::test]
    async fn the_freshness_counts_the_done_workflows_ended_after_generated() {
        let (temp, path) = temp_archive();
        let root = context_project_root(&temp, "valid");
        let (router, id) = project_rooted_at(&path, &root).await;
        let (_, other) = {
            Connection::open(&path)
                .unwrap()
                .execute("INSERT INTO projects (root) VALUES ('/elsewhere')", [])
                .unwrap();
            request(&router, "/api/projects").await
        };
        let other_id = other
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["root"] == "/elsewhere")
            .unwrap()["id"]
            .as_i64()
            .unwrap();
        insert_done_workflow(&path, id, "2026-03-09T00:00:00Z");
        insert_done_workflow(&path, id, "2026-03-10T08:30:00Z");
        insert_done_workflow(&path, id, "2026-03-11T00:00:00Z");
        insert_done_workflow(&path, id, "2026-03-12T00:00:00Z");
        insert_done_workflow(&path, other_id, "2026-03-12T00:00:00Z");
        insert_workflow_with_status(&path, id, "stopped", &root, true, false);

        let (_, body) = request(&router, &format!("/api/projects/{id}/context")).await;

        assert_eq!(body["freshness"]["workflows_done_since"], 2);
    }

    #[tokio::test]
    async fn symbolic_links_in_the_context_are_skipped() {
        let (temp, path) = temp_archive();
        let root = context_project_root(&temp, "valid");
        let context = root.join(".encordia/context");
        let secret = temp.path().join("secret.md");
        std::fs::write(&secret, "---\ndate: 2026-04-01\n---\nsecret\n").unwrap();
        std::os::unix::fs::symlink(&secret, context.join("entries/2026-04-01-linked.md")).unwrap();
        std::fs::remove_file(context.join("tools.md")).unwrap();
        std::os::unix::fs::symlink(&secret, context.join("tools.md")).unwrap();
        let (router, id) = project_rooted_at(&path, &root).await;

        let (_, body) = request(&router, &format!("/api/projects/{id}/context")).await;

        assert_eq!(body["entries"].as_array().unwrap().len(), 3);
        assert_eq!(body["tools"], Value::Null);

        std::fs::rename(context.join("entries"), temp.path().join("real-entries")).unwrap();
        std::os::unix::fs::symlink(temp.path().join("real-entries"), context.join("entries"))
            .unwrap();
        let (_, body) = request(&router, &format!("/api/projects/{id}/context")).await;
        assert_eq!(body["entries"], serde_json::json!([]));
    }

    #[tokio::test]
    async fn a_file_over_one_mebibyte_is_not_read() {
        let (temp, path) = temp_archive();
        let root = context_project_root(&temp, "valid");
        let context = root.join(".encordia/context");
        let big = "x".repeat(1024 * 1024 + 1);
        std::fs::write(context.join("entries/2026-04-01-big.md"), &big).unwrap();
        std::fs::write(context.join("state.md"), &big).unwrap();
        let (router, id) = project_rooted_at(&path, &root).await;

        let (_, body) = request(&router, &format!("/api/projects/{id}/context")).await;

        assert_eq!(body["state"], Value::Null);
        let first = &body["entries"][0];
        assert_eq!(first["file_name"], "2026-04-01-big.md");
        assert_eq!(first["title"], "big");
        assert_eq!(first["too_large"], true);
        assert_eq!(first["body"], "");
    }

    #[tokio::test]
    async fn a_clean_repository_with_no_commit_yet_gives_its_branch_and_no_sha() {
        let (temp, path) = temp_archive();
        let repo = std::fs::canonicalize(temp.path()).unwrap().join("fresh");
        std::fs::create_dir_all(&repo).unwrap();
        git_in(&repo, &["init", "--quiet", "--initial-branch=trunk"]);
        let (router, id) = project_rooted_at(&path, &repo).await;

        let (_, body) = request(&router, &format!("/api/projects/{id}/repository")).await;

        assert_eq!(body[0]["state"], "available");
        assert_eq!(
            body[0]["head"],
            serde_json::json!({"branch": "trunk", "sha": null})
        );
        assert_eq!(body[0]["files"], serde_json::json!([]));
        assert_eq!(body[0]["last_commit"], serde_json::Value::Null);
    }

    #[tokio::test]
    async fn the_repository_gives_the_upstream_of_a_branch_none_and_null_when_detached() {
        let (temp, path) = temp_archive();
        let repo = repository_at(&temp, "app");
        let origin = std::fs::canonicalize(temp.path())
            .unwrap()
            .join("origin.git");
        std::fs::create_dir_all(&origin).unwrap();
        git_in(&origin, &["init", "--quiet", "--bare"]);
        let (router, id) = project_rooted_at(&path, &repo).await;
        let uri = format!("/api/projects/{id}/repository");
        let branch = git_in(&repo, &["rev-parse", "--abbrev-ref", "HEAD"]);
        let branch = branch.trim();

        let (_, body) = request(&router, &uri).await;
        assert_eq!(body[0]["upstream"], serde_json::Value::Null);

        git_in(
            &repo,
            &["remote", "add", "origin", origin.to_str().unwrap()],
        );
        git_in(&repo, &["push", "--quiet", "-u", "origin", branch]);
        std::fs::write(repo.join("more"), "more\n").unwrap();
        git_in(&repo, &["add", "more"]);
        git_in(&repo, &["commit", "--quiet", "-m", "more"]);
        let (_, body) = request(&router, &uri).await;
        assert_eq!(
            body[0]["upstream"],
            serde_json::json!({
                "ref": format!("origin/{branch}"),
                "gone": false,
                "ahead": 1,
                "behind": 0,
            })
        );

        git_in(
            &repo,
            &["update-ref", "-d", &format!("refs/remotes/origin/{branch}")],
        );
        let (_, body) = request(&router, &uri).await;
        assert_eq!(
            body[0]["upstream"],
            serde_json::json!({
                "ref": format!("origin/{branch}"),
                "gone": true,
                "ahead": null,
                "behind": null,
            })
        );

        git_in(&repo, &["checkout", "--quiet", "--detach"]);
        let (_, body) = request(&router, &uri).await;
        assert_eq!(body[0]["upstream"], serde_json::Value::Null);
    }

    #[tokio::test]
    async fn the_repository_gives_the_default_branch_counts_or_null_without_one() {
        let (temp, path) = temp_archive();
        let repo = repository_at(&temp, "app");
        git_in(&repo, &["branch", "-M", "main"]);
        let origin = std::fs::canonicalize(temp.path())
            .unwrap()
            .join("origin.git");
        std::fs::create_dir_all(&origin).unwrap();
        git_in(&origin, &["init", "--quiet", "--bare"]);
        let (router, id) = project_rooted_at(&path, &repo).await;
        let uri = format!("/api/projects/{id}/repository");

        let (_, body) = request(&router, &uri).await;
        assert_eq!(body[0]["default_branch"], serde_json::Value::Null);

        git_in(
            &repo,
            &["remote", "add", "origin", origin.to_str().unwrap()],
        );
        git_in(&repo, &["push", "--quiet", "origin", "main"]);
        git_in(&repo, &["checkout", "--quiet", "-b", "feat"]);
        std::fs::write(repo.join("more"), "more\n").unwrap();
        git_in(&repo, &["add", "more"]);
        git_in(&repo, &["commit", "--quiet", "-m", "more"]);
        let (_, body) = request(&router, &uri).await;
        assert_eq!(
            body[0]["default_branch"],
            serde_json::json!({"ref": "origin/main", "ahead": 1, "behind": 0})
        );

        git_in(&repo, &["checkout", "--quiet", "--detach"]);
        let (_, body) = request(&router, &uri).await;
        assert_eq!(
            body[0]["default_branch"],
            serde_json::json!({"ref": "origin/main", "ahead": 1, "behind": 0})
        );

        git_in(&repo, &["update-ref", "-d", "refs/remotes/origin/main"]);
        let (_, body) = request(&router, &uri).await;
        assert_eq!(body[0]["default_branch"], serde_json::Value::Null);
    }

    #[tokio::test]
    async fn an_unborn_head_has_no_default_branch_to_compare_with() {
        let (temp, path) = temp_archive();
        let source = repository_at(&temp, "source");
        git_in(&source, &["branch", "-M", "main"]);
        let fresh = std::fs::canonicalize(temp.path()).unwrap().join("fresh");
        std::fs::create_dir_all(&fresh).unwrap();
        git_in(&fresh, &["init", "--quiet", "--initial-branch=trunk"]);
        git_in(
            &fresh,
            &["remote", "add", "origin", source.to_str().unwrap()],
        );
        git_in(&fresh, &["fetch", "--quiet", "origin"]);
        let (router, id) = project_rooted_at(&path, &fresh).await;

        let (_, body) = request(&router, &format!("/api/projects/{id}/repository")).await;

        assert_eq!(body[0]["state"], "available");
        assert_eq!(body[0]["head"]["sha"], serde_json::Value::Null);
        assert_eq!(body[0]["default_branch"], serde_json::Value::Null);
    }

    /// The one block of the repository of a project rooted at `root` is
    /// unavailable, for this reason and no other field set.
    async fn assert_root_unavailable(router: &Router, id: i64, root: &Path, reason: &str) {
        let (status, body) = request(router, &format!("/api/projects/{id}/repository")).await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            body,
            serde_json::json!([{
                "name": root.file_name().unwrap().to_str().unwrap(),
                "path": root.to_str().unwrap(),
                "state": "unavailable",
                "reason": reason,
                "head": null,
                "upstream": null,
                "files": [],
                "default_branch": null,
                "operation": null,
                "last_commit": null,
            }])
        );
    }

    #[tokio::test]
    async fn a_plain_directory_project_gives_one_unavailable_block_with_no_git_repository() {
        let (temp, path) = temp_archive();
        let plain = std::fs::canonicalize(temp.path()).unwrap().join("plain");
        std::fs::create_dir_all(&plain).unwrap();
        let (router, id) = project_rooted_at(&path, &plain).await;

        assert_root_unavailable(&router, id, &plain, "no git repository").await;
    }

    #[tokio::test]
    async fn a_plain_directory_inside_a_repository_never_shows_the_outer_repository() {
        let (temp, path) = temp_archive();
        let outer = repository_at(&temp, "outer");
        let inner = outer.join("inner");
        std::fs::create_dir_all(&inner).unwrap();
        let (router, id) = project_rooted_at(&path, &inner).await;

        assert_root_unavailable(&router, id, &inner, "no git repository").await;
    }

    #[tokio::test]
    async fn a_root_that_is_gone_is_unavailable_with_its_path() {
        let (temp, path) = temp_archive();
        let gone = std::fs::canonicalize(temp.path()).unwrap().join("gone");
        let (router, id) = project_rooted_at(&path, &gone).await;

        let reason = format!("directory {} does not exist", gone.display());
        assert_root_unavailable(&router, id, &gone, &reason).await;
    }

    #[tokio::test]
    async fn a_bare_repository_root_is_not_a_git_working_tree() {
        let (temp, path) = temp_archive();
        let bare = std::fs::canonicalize(temp.path()).unwrap().join("bare.git");
        std::fs::create_dir_all(&bare).unwrap();
        git_in(&bare, &["init", "--quiet", "--bare"]);
        let (router, id) = project_rooted_at(&path, &bare).await;

        assert_root_unavailable(&router, id, &bare, "not a git working tree").await;
    }

    #[tokio::test]
    async fn git_missing_from_the_path_is_the_reason_of_a_repository_root() {
        let (temp, path) = temp_archive();
        let repo = repository_at(&temp, "app");
        Connection::open(&path)
            .unwrap()
            .execute(
                "INSERT INTO projects (root) VALUES (?1)",
                [repo.to_str().unwrap()],
            )
            .unwrap();
        // The test state's engine has no `git`.
        let router = router(state_at(&path, None));
        let id = project_id_of(&router, repo.to_str().unwrap()).await;

        assert_root_unavailable(&router, id, &repo, "git was not found on the PATH").await;
    }

    #[tokio::test]
    async fn a_hidden_project_gives_its_repository_like_any_other() {
        let (temp, path) = temp_archive();
        let repo = repository_at(&temp, "app");
        let (router, id) = project_rooted_at(&path, &repo).await;
        Connection::open(&path)
            .unwrap()
            .execute("UPDATE projects SET hidden = 1", [])
            .unwrap();

        let (status, body) = request(&router, &format!("/api/projects/{id}/repository")).await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(body[0]["state"], "available");
    }

    /// Router whose engine finds the real `git` and puts the Item
    /// worktrees under `worktree_root`.
    fn router_with_git_and_worktree_root(path: &Path, worktree_root: &Path) -> Router {
        let config = WorkflowConfig {
            git: crate::git::Git::new(std::env::var_os("PATH")),
            worktree_root: worktree_root.to_path_buf(),
            ..WorkflowConfig::unavailable()
        };
        router(state_with_config_at(path, None, config))
    }

    #[tokio::test]
    async fn the_repository_of_a_project_gives_the_root_then_its_worktrees_by_name_never_an_item_worktree()
     {
        let (temp, path) = temp_archive();
        let repo = repository_at(&temp, "app");
        let physical = std::fs::canonicalize(temp.path()).unwrap();
        let bravo = physical.join("app-bravo");
        let alpha = physical.join("app-alpha");
        let item = physical.join("items/1/t1");
        git_in(
            &repo,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "bravo",
                bravo.to_str().unwrap(),
            ],
        );
        git_in(
            &repo,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "alpha",
                alpha.to_str().unwrap(),
            ],
        );
        git_in(
            &repo,
            &["worktree", "add", "-q", "-b", "t1", item.to_str().unwrap()],
        );
        std::fs::write(alpha.join("new.txt"), "new\n").unwrap();
        let conn = Connection::open(&path).unwrap();
        insert_project_session(&conn, &repo, "s-bravo", &bravo, Some("bravo"));
        insert_project_session(&conn, &repo, "s-alpha", &alpha, Some("alpha"));
        insert_project_session(&conn, &repo, "s-item", &item, Some("t1"));
        drop(conn);
        let router = router_with_git_and_worktree_root(&path, &physical.join("items"));
        let id = project_id_of(&router, repo.to_str().unwrap()).await;

        let (status, body) = request(&router, &format!("/api/projects/{id}/repository")).await;

        assert_eq!(status, StatusCode::OK);
        let blocks = body.as_array().unwrap();
        let summary: Vec<(&str, &str, &str)> = blocks
            .iter()
            .map(|block| {
                (
                    block["name"].as_str().unwrap(),
                    block["path"].as_str().unwrap(),
                    block["state"].as_str().unwrap(),
                )
            })
            .collect();
        assert_eq!(
            summary,
            vec![
                ("app", repo.to_str().unwrap(), "available"),
                ("alpha", alpha.to_str().unwrap(), "available"),
                ("bravo", bravo.to_str().unwrap(), "available"),
            ]
        );
        // Each block reads its own directory.
        assert_eq!(blocks[1]["head"]["branch"], "alpha");
        assert_eq!(
            blocks[1]["files"],
            serde_json::json!([{"path": "new.txt", "kind": "untracked"}])
        );
        assert_eq!(blocks[2]["head"]["branch"], "bravo");
        assert_eq!(blocks[2]["files"], serde_json::json!([]));
        assert_eq!(blocks[0]["files"], serde_json::json!([]));
    }

    #[tokio::test]
    async fn the_repository_of_a_project_gives_a_worktree_no_session_ran_in() {
        let (temp, path) = temp_archive();
        let repo = repository_at(&temp, "app");
        let physical = std::fs::canonicalize(temp.path()).unwrap();
        let fresh = physical.join("app-fresh");
        git_in(
            &repo,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "fresh",
                fresh.to_str().unwrap(),
            ],
        );
        let (_, id) = project_rooted_at(&path, &repo).await;
        let router = router_with_git_and_worktree_root(&path, &physical.join("items"));

        let (status, body) = request(&router, &format!("/api/projects/{id}/repository")).await;

        assert_eq!(status, StatusCode::OK);
        let blocks = body.as_array().unwrap();
        assert_eq!(blocks.len(), 2, "{body}");
        assert_eq!(blocks[1]["name"], "app-fresh");
        assert_eq!(blocks[1]["path"], fresh.to_str().unwrap());
        assert_eq!(blocks[1]["head"]["branch"], "fresh");
    }

    #[tokio::test]
    async fn a_bare_repository_root_is_unavailable_while_its_worktrees_still_show() {
        let (temp, path) = temp_archive();
        let source = repository_at(&temp, "source");
        let physical = std::fs::canonicalize(temp.path()).unwrap();
        let bare = physical.join("app.git");
        git_in(
            &physical,
            &[
                "clone",
                "-q",
                "--bare",
                source.to_str().unwrap(),
                bare.to_str().unwrap(),
            ],
        );
        let feature = physical.join("app-feature");
        git_in(
            &bare,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "feature",
                feature.to_str().unwrap(),
            ],
        );
        let conn = Connection::open(&path).unwrap();
        insert_project_session(&conn, &bare, "s-feature", &feature, Some("feature"));
        drop(conn);
        let router = router_with_git_and_worktree_root(&path, &physical.join("items"));
        let id = project_id_of(&router, bare.to_str().unwrap()).await;

        let (status, body) = request(&router, &format!("/api/projects/{id}/repository")).await;

        assert_eq!(status, StatusCode::OK);
        let blocks = body.as_array().unwrap();
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0]["name"], "app.git");
        assert_eq!(blocks[0]["state"], "unavailable");
        assert_eq!(blocks[0]["reason"], "not a git working tree");
        assert_eq!(blocks[1]["name"], "feature");
        assert_eq!(blocks[1]["state"], "available");
        assert_eq!(blocks[1]["head"]["branch"], "feature");
    }

    #[tokio::test]
    async fn a_directory_whose_git_hangs_is_unavailable_with_the_timeout() {
        let (temp, path) = temp_archive();
        let repo = repository_at(&temp, "app");
        Connection::open(&path)
            .unwrap()
            .execute(
                "INSERT INTO projects (root) VALUES (?1)",
                [repo.to_str().unwrap()],
            )
            .unwrap();
        let bin = temp.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let hanging = bin.join("git");
        std::fs::write(&hanging, "#!/bin/sh\nsleep 30\n").unwrap();
        std::fs::set_permissions(
            &hanging,
            std::os::unix::fs::PermissionsExt::from_mode(0o755),
        )
        .unwrap();
        let git = crate::git::Git::new(Some(bin.into_os_string()))
            .with_read_budget(std::time::Duration::from_millis(300));
        let router = router(state_with_custom_git_at(&path, git));
        let id = project_id_of(&router, repo.to_str().unwrap()).await;

        assert_root_unavailable(&router, id, &repo, "git timed out after 5 s").await;
    }

    /// `app` with `origin.git` as its remote, `main` pushed, a second commit
    /// on `main` pushed too: `origin/main` is the second commit. Returns the
    /// repository, the first and the second commit.
    fn repository_with_origin(temp: &tempfile::TempDir) -> (PathBuf, String, String) {
        let repo = repository_at(temp, "app");
        git_in(&repo, &["branch", "-M", "main"]);
        let origin = std::fs::canonicalize(temp.path())
            .unwrap()
            .join("origin.git");
        std::fs::create_dir_all(&origin).unwrap();
        git_in(&origin, &["init", "--quiet", "--bare"]);
        git_in(
            &repo,
            &["remote", "add", "origin", origin.to_str().unwrap()],
        );
        let first = git_in(&repo, &["rev-parse", "HEAD"]).trim().to_string();
        std::fs::write(repo.join("more"), "more\n").unwrap();
        git_in(&repo, &["add", "more"]);
        git_in(&repo, &["commit", "--quiet", "-m", "more"]);
        git_in(&repo, &["push", "--quiet", "-u", "origin", "main"]);
        let second = git_in(&repo, &["rev-parse", "HEAD"]).trim().to_string();
        (repo, first, second)
    }

    /// A commit on top of `parent` that no branch holds.
    fn commit_on(repo: &Path, parent: &str) -> String {
        let tree = format!("{parent}^{{tree}}");
        git_in(repo, &["commit-tree", &tree, "-p", parent, "-m", "x"])
            .trim()
            .to_string()
    }

    #[tokio::test]
    async fn the_start_points_are_the_default_branch_then_every_local_branch_by_name_each_judged_clean_or_with_its_reason()
     {
        let (temp, path) = temp_archive();
        let (repo, first, second) = repository_with_origin(&temp);
        let track = |branch: &str, commit: &str| {
            git_in(&repo, &["branch", branch, commit]);
            git_in(&repo, &["branch", "--set-upstream-to=origin/main", branch]);
        };
        track("ahead", &commit_on(&repo, &second));
        track("behind", &first);
        track("diverged", &commit_on(&repo, &first));
        track("synced", &second);
        track("busy", &second);
        track("tidy", &second);
        track("ghost", &second);
        git_in(&repo, &["branch", "lonely", &second]);
        git_in(&repo, &["branch", "orphaned", &second]);
        git_in(&repo, &["config", "branch.orphaned.remote", "origin"]);
        git_in(
            &repo,
            &["config", "branch.orphaned.merge", "refs/heads/gone"],
        );
        git_in(&repo, &["branch", "encordia/session/x", &second]);
        let worktrees = std::fs::canonicalize(temp.path()).unwrap().join("trees");
        for branch in ["busy", "tidy", "ghost"] {
            git_in(
                &repo,
                &[
                    "worktree",
                    "add",
                    "--quiet",
                    worktrees.join(branch).to_str().unwrap(),
                    branch,
                ],
            );
        }
        std::fs::write(worktrees.join("busy").join("scratch"), "wip\n").unwrap();
        std::fs::remove_dir_all(worktrees.join("ghost")).unwrap();
        let (router, id) = project_rooted_at(&path, &repo).await;

        let (status, body) = request(&router, &format!("/api/projects/{id}/start-points")).await;

        assert_eq!(status, StatusCode::OK);
        let busy = format!("uncommitted files in {}", worktrees.join("busy").display());
        let point = |reference: &str, commit: &str, reason: Option<&str>| {
            serde_json::json!({
                "ref": reference,
                "commit": commit,
                "clean": reason.is_none(),
                "reason": reason,
            })
        };
        let commit_of = |branch: &str| git_in(&repo, &["rev-parse", branch]).trim().to_string();
        assert_eq!(
            body,
            serde_json::json!([
                point("origin/main", &second, None),
                point("ahead", &commit_of("ahead"), Some("1 ahead of origin/main")),
                point("behind", &first, Some("1 behind origin/main")),
                point("busy", &second, Some(&busy)),
                point(
                    "diverged",
                    &commit_of("diverged"),
                    Some("1 ahead, 1 behind origin/main")
                ),
                point("encordia/session/x", &second, Some("no upstream")),
                point("ghost", &second, None),
                point("lonely", &second, Some("no upstream")),
                point("main", &second, None),
                point("orphaned", &second, Some("upstream origin/gone is gone")),
                point("synced", &second, None),
                point("tidy", &second, None),
            ])
        );
    }

    #[tokio::test]
    async fn a_root_that_is_not_a_git_working_tree_has_no_start_points() {
        let (temp, path) = temp_archive();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let plain = root.join("plain");
        std::fs::create_dir_all(&plain).unwrap();
        let bare = root.join("bare.git");
        std::fs::create_dir_all(&bare).unwrap();
        git_in(&bare, &["init", "--quiet", "--bare"]);
        let gone = root.join("gone");
        let (plain_router, plain_id) = project_rooted_at(&path, &plain).await;
        let (_, bare_id) = project_rooted_at(&path, &bare).await;
        let (_, gone_id) = project_rooted_at(&path, &gone).await;

        for id in [plain_id, bare_id, gone_id] {
            let (status, body) =
                request(&plain_router, &format!("/api/projects/{id}/start-points")).await;
            assert_eq!(status, StatusCode::OK, "{id}");
            assert_eq!(body, serde_json::json!([]), "{id}");
        }
    }

    #[tokio::test]
    async fn git_missing_from_the_path_gives_no_start_points() {
        let (temp, path) = temp_archive();
        let repo = repository_at(&temp, "app");
        Connection::open(&path)
            .unwrap()
            .execute(
                "INSERT INTO projects (root) VALUES (?1)",
                [repo.to_str().unwrap()],
            )
            .unwrap();
        let router = router(state_at(&path, None));
        let id = project_id_of(&router, repo.to_str().unwrap()).await;

        let (status, body) = request(&router, &format!("/api/projects/{id}/start-points")).await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, serde_json::json!([]));
    }

    #[tokio::test]
    async fn a_repository_with_no_default_branch_lists_its_local_branches_alone() {
        let (temp, path) = temp_archive();
        let repo = repository_at(&temp, "app");
        git_in(&repo, &["branch", "-M", "main"]);
        let (router, id) = project_rooted_at(&path, &repo).await;

        let (_, body) = request(&router, &format!("/api/projects/{id}/start-points")).await;

        let sha = git_in(&repo, &["rev-parse", "HEAD"]);
        assert_eq!(
            body,
            serde_json::json!([{
                "ref": "main",
                "commit": sha.trim(),
                "clean": false,
                "reason": "no upstream",
            }])
        );
    }

    #[tokio::test]
    async fn the_start_points_of_none_or_an_unknown_project_are_404() {
        let (_temp, path) = temp_archive();
        index_fixtures_at(&path);
        let router = router(state_at(&path, None));

        for segment in ["none", "9999", "abc"] {
            let (status, _) =
                request(&router, &format!("/api/projects/{segment}/start-points")).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{segment}");
        }
    }

    #[tokio::test]
    async fn reading_the_start_points_never_fetches_and_leaves_the_repository_untouched() {
        let (temp, path) = temp_archive();
        let (repo, _, second) = repository_with_origin(&temp);
        std::fs::write(repo.join("README"), "edited\n").unwrap();
        std::fs::write(repo.join("new"), "new\n").unwrap();
        let (router, id) = project_rooted_at(&path, &repo).await;
        // A later commit that only the remote has: a fetch would move
        // `origin/main`.
        let later = commit_on(&repo, &second);
        git_in(
            &repo,
            &[
                "push",
                "--quiet",
                "origin",
                &format!("{later}:refs/heads/main"),
            ],
        );
        git_in(&repo, &["update-ref", "refs/remotes/origin/main", &second]);
        let observe = || {
            (
                git_in(&repo, &["for-each-ref"]),
                git_in(
                    &repo,
                    &[
                        "--no-optional-locks",
                        "status",
                        "--porcelain=v2",
                        "--branch",
                    ],
                ),
                std::fs::read(repo.join(".git").join("index")).unwrap(),
                std::fs::read_to_string(repo.join(".git").join("HEAD")).unwrap(),
            )
        };
        let before = observe();

        let (status, _) = request(&router, &format!("/api/projects/{id}/start-points")).await;

        assert_eq!(status, StatusCode::OK);
        assert!(observe() == before, "a read changed the repository");
    }

    #[tokio::test]
    async fn a_git_failure_while_reading_the_start_points_is_a_500_with_git_s_message() {
        let (temp, path) = temp_archive();
        let repo = repository_at(&temp, "app");
        Connection::open(&path)
            .unwrap()
            .execute(
                "INSERT INTO projects (root) VALUES (?1)",
                [repo.to_str().unwrap()],
            )
            .unwrap();
        let real = std::env::var("PATH").unwrap();
        let bin = temp.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let failing = bin.join("git");
        std::fs::write(
            &failing,
            format!(
                "#!/bin/sh\ncase \"$*\" in\n*for-each-ref*) echo 'fatal: boom' >&2; exit 128;;\nesac\nPATH='{real}' exec git \"$@\"\n"
            ),
        )
        .unwrap();
        std::fs::set_permissions(
            &failing,
            std::os::unix::fs::PermissionsExt::from_mode(0o755),
        )
        .unwrap();
        let git = crate::git::Git::new(Some(bin.into_os_string()));
        let router = router(state_with_custom_git_at(&path, git));
        let id = project_id_of(&router, repo.to_str().unwrap()).await;

        let response = router
            .clone()
            .oneshot(
                authed()
                    .uri(format!("/api/projects/{id}/start-points"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        assert!(
            String::from_utf8_lossy(&bytes).contains("fatal: boom"),
            "{}",
            String::from_utf8_lossy(&bytes)
        );
    }

    #[tokio::test]
    async fn the_repository_of_none_or_an_unknown_project_is_404() {
        let (_temp, path) = temp_archive();
        index_fixtures_at(&path);
        let router = router(state_at(&path, None));

        for segment in ["none", "9999", "abc"] {
            let (status, _) =
                request(&router, &format!("/api/projects/{segment}/repository")).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{segment}");
        }
    }

    /// Records an archived session of Source `omp` that ran in `cwd`,
    /// straight in the derived `sessions` table.
    fn insert_session_in(path: &Path, session_id: &str, cwd: Option<&Path>) {
        Connection::open(path)
            .unwrap()
            .execute(
                "INSERT INTO sessions (source, session_id, cwd) VALUES ('omp', ?1, ?2)",
                rusqlite::params![
                    session_id,
                    cwd.map(|cwd| cwd.to_string_lossy().into_owned())
                ],
            )
            .unwrap();
    }

    #[tokio::test]
    async fn the_directory_diff_against_head_holds_the_edits_and_untracked_files_of_the_whole_working_tree_for_a_session_in_a_subdirectory()
     {
        let (temp, path) = temp_archive();
        let repo = repository_at(&temp, "app");
        std::fs::create_dir_all(repo.join("src")).unwrap();
        std::fs::write(repo.join("README"), "edited\n").unwrap();
        std::fs::write(repo.join("src/new.txt"), "new\n").unwrap();
        insert_session_in(&path, "s1", Some(&repo.join("src")));
        let router = router(state_with_git_at(&path));
        let head = git_in(&repo, &["rev-parse", "HEAD"]);

        let (status, body) = request(&router, "/api/sessions/omp/s1/diff?base=head").await;

        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["directory"], repo.to_str().unwrap());
        assert_eq!(
            body["base"],
            serde_json::json!({"kind": "head", "ref": "HEAD", "commit": head.trim()})
        );
        assert_eq!(body["available_bases"], serde_json::json!(["head"]));
        assert_eq!(body["reason"], Value::Null);
        let files: Vec<(&str, &str)> = body["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|file| {
                (
                    file["path"].as_str().unwrap(),
                    file["status"].as_str().unwrap(),
                )
            })
            .collect();
        assert_eq!(files, [("README", "modified"), ("src/new.txt", "added")]);
        assert_eq!(
            (body["additions"].clone(), body["deletions"].clone()),
            (2.into(), 1.into())
        );
    }

    /// The reason of a Directory diff with none to give (`200`, no base, no
    /// file).
    async fn directory_diff_reason(router: &Router, session_id: &str) -> String {
        let (status, body) = request(
            router,
            &format!("/api/sessions/omp/{session_id}/diff?base=head"),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["base"], Value::Null, "{body}");
        assert_eq!(body["available_bases"], serde_json::json!([]), "{body}");
        assert_eq!(body["files"], serde_json::json!([]), "{body}");
        body["reason"].as_str().unwrap().to_string()
    }

    #[tokio::test]
    async fn a_directory_that_is_gone_outside_git_or_a_bare_repository_gives_a_reason_not_an_error()
    {
        let (temp, path) = temp_archive();
        let physical = std::fs::canonicalize(temp.path()).unwrap();
        let gone = physical.join("gone");
        let plain = physical.join("plain");
        std::fs::create_dir_all(&plain).unwrap();
        let bare = physical.join("app.git");
        std::fs::create_dir_all(&bare).unwrap();
        git_in(&bare, &["init", "--quiet", "--bare"]);
        insert_session_in(&path, "gone", Some(&gone));
        insert_session_in(&path, "plain", Some(&plain));
        insert_session_in(&path, "bare", Some(&bare));
        insert_session_in(&path, "no-cwd", None);
        let router = router(state_with_git_at(&path));

        assert_eq!(
            directory_diff_reason(&router, "gone").await,
            format!("directory {} does not exist", gone.display())
        );
        assert_eq!(
            directory_diff_reason(&router, "plain").await,
            "not a git working tree"
        );
        assert_eq!(
            directory_diff_reason(&router, "bare").await,
            "not a git working tree"
        );
        assert_eq!(
            directory_diff_reason(&router, "no-cwd").await,
            "the session recorded no directory"
        );
    }

    #[tokio::test]
    async fn a_directory_diff_without_git_on_the_path_gives_a_reason() {
        let (temp, path) = temp_archive();
        let repo = repository_at(&temp, "app");
        insert_session_in(&path, "s1", Some(&repo));
        let git = crate::git::Git::new(Some(temp.path().join("no-bin").into_os_string()));
        let router = router(state_with_custom_git_at(&path, git));

        assert_eq!(
            directory_diff_reason(&router, "s1").await,
            "git was not found on the PATH"
        );
    }

    #[tokio::test]
    async fn a_directory_diff_read_over_its_budget_is_killed_and_gives_the_timeout() {
        let (temp, path) = temp_archive();
        let repo = repository_at(&temp, "app");
        insert_session_in(&path, "s1", Some(&repo));
        let bin = temp.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let hanging = bin.join("git");
        std::fs::write(&hanging, "#!/bin/sh\nsleep 30\n").unwrap();
        std::fs::set_permissions(
            &hanging,
            std::os::unix::fs::PermissionsExt::from_mode(0o755),
        )
        .unwrap();
        let git = crate::git::Git::new(Some(bin.into_os_string()))
            .with_read_budget(std::time::Duration::from_millis(300));
        let router = router(state_with_custom_git_at(&path, git));

        assert_eq!(
            directory_diff_reason(&router, "s1").await,
            "git timed out after 5 s"
        );
    }

    /// The id of the blob `path` holds at `HEAD`.
    fn blob_id(repo: &Path, path: &str) -> String {
        git_in(repo, &["rev-parse", &format!("HEAD:{path}")])
            .trim()
            .to_string()
    }

    /// `GET /api/sessions/omp/<session>/blobs/<sha>`: its status and body.
    async fn get_session_blob(router: &Router, session_id: &str, sha: &str) -> (StatusCode, Value) {
        request(
            router,
            &format!("/api/sessions/omp/{session_id}/blobs/{sha}"),
        )
        .await
    }

    #[tokio::test]
    async fn a_session_blob_route_gives_the_content_of_a_committed_blob_by_its_full_or_abbreviated_id()
     {
        let (temp, path) = temp_archive();
        let repo = repository_at(&temp, "app");
        std::fs::write(repo.join("notes.md"), "# Notes\n\nhéllo\n").unwrap();
        git_in(&repo, &["add", "notes.md"]);
        git_in(&repo, &["commit", "--quiet", "-m", "notes"]);
        insert_session_in(&path, "s1", Some(&repo));
        let router = router(state_with_git_at(&path));
        let full = blob_id(&repo, "notes.md");

        for sha in [full.as_str(), &full[..7]] {
            let (status, body) = get_session_blob(&router, "s1", sha).await;

            assert_eq!(status, StatusCode::OK, "{sha}: {body}");
            assert_eq!(
                body,
                serde_json::json!({"content": "# Notes\n\nhéllo\n", "reason": null}),
                "{sha}"
            );
        }
    }

    /// Records a Workflow of `project` that runs in `cwd`.
    fn insert_workflow_in(path: &Path, project: i64, cwd: &Path) -> i64 {
        let conn = Connection::open(path).unwrap();
        conn.execute(
            "INSERT INTO workflows (project_id, template_name, template_text, name, cwd, started_at)
             VALUES (?1, 'flow', '', 'run', ?2, '2026-09-20T09:00:00Z')",
            rusqlite::params![project, cwd.to_str().unwrap()],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    /// `GET /api/workflows/<id>/blobs/<sha>`: its status and body.
    async fn get_workflow_blob(router: &Router, id: i64, sha: &str) -> (StatusCode, Value) {
        request(router, &format!("/api/workflows/{id}/blobs/{sha}")).await
    }

    #[tokio::test]
    async fn a_workflow_blob_route_reads_in_the_workflow_s_directory_a_blob_committed_in_a_linked_worktree()
     {
        let (temp, path) = temp_archive();
        let repo = repository_at(&temp, "app");
        let item = repo.parent().unwrap().join("item");
        git_in(
            &repo,
            &[
                "worktree",
                "add",
                "--quiet",
                "-b",
                "item",
                item.to_str().unwrap(),
            ],
        );
        std::fs::write(item.join("plan.md"), "# Plan\n").unwrap();
        git_in(&item, &["add", "plan.md"]);
        git_in(&item, &["commit", "--quiet", "-m", "plan"]);
        let (router, project) = project_rooted_at(&path, &repo).await;
        let id = insert_workflow_in(&path, project, &repo);
        let sha = blob_id(&item, "plan.md");

        for sha in [sha.as_str(), &sha[..7]] {
            let (status, body) = get_workflow_blob(&router, id, sha).await;

            assert_eq!(status, StatusCode::OK, "{sha}: {body}");
            assert_eq!(
                body,
                serde_json::json!({"content": "# Plan\n", "reason": null}),
                "{sha}"
            );
        }
    }

    /// The reason a blob route gives for a blob it cannot give (`200`, no
    /// content).
    async fn blob_reason(router: &Router, session_id: &str, sha: &str) -> String {
        let (status, body) = get_session_blob(router, session_id, sha).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["content"], Value::Null, "{body}");
        body["reason"].as_str().unwrap().to_string()
    }

    /// Commits `bytes` as `path` in `repo`, the blob id it gets.
    fn commit_bytes(repo: &Path, path: &str, bytes: &[u8]) -> String {
        std::fs::write(repo.join(path), bytes).unwrap();
        git_in(repo, &["add", path]);
        git_in(repo, &["commit", "--quiet", "-m", path]);
        blob_id(repo, path)
    }

    #[tokio::test]
    async fn a_blob_that_is_unknown_not_a_blob_too_big_or_not_utf_8_gives_a_reason_not_an_error() {
        let (temp, path) = temp_archive();
        let repo = repository_at(&temp, "app");
        let binary = commit_bytes(&repo, "bin.md", &[0xff, 0xfe, b'#', b'\n']);
        let big = commit_bytes(&repo, "big.md", &vec![b'a'; 1024 * 1024 + 1]);
        let limit = commit_bytes(&repo, "limit.md", &vec![b'a'; 1024 * 1024]);
        let tree = git_in(&repo, &["rev-parse", "HEAD^{tree}"]);
        insert_session_in(&path, "s1", Some(&repo));
        let router = router(state_with_git_at(&path));

        let unknown = blob_reason(&router, "s1", "0123456789abcdef").await;
        assert!(unknown.contains("0123456789abcdef"), "{unknown}");
        assert_eq!(
            blob_reason(&router, "s1", tree.trim()).await,
            format!("{} is a tree, not a blob", tree.trim())
        );
        assert_eq!(
            blob_reason(&router, "s1", &binary).await,
            "the file is not UTF-8"
        );
        assert_eq!(
            blob_reason(&router, "s1", &big).await,
            "the file is larger than 1 MiB"
        );
        // Exactly 1 MiB is still given.
        let (status, body) = get_session_blob(&router, "s1", &limit).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["content"].as_str().unwrap().len(), 1024 * 1024);
    }

    /// The first seven characters two blobs of `repo` share: writes 100 000
    /// blobs in one pack (`git fast-import`), so two of them collide on
    /// seven characters with a probability that is a certainty.
    fn ambiguous_prefix(repo: &Path) -> String {
        use std::io::Write;
        let marks = repo.join("marks.txt");
        let mut import = std::process::Command::new("git")
            .args(["fast-import", "--quiet"])
            .arg(format!("--export-marks={}", marks.display()))
            .current_dir(repo)
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut stream = Vec::new();
        for n in 1..=100_000 {
            let text = format!("blob {n}\n");
            write!(stream, "blob\nmark :{n}\ndata {}\n{text}\n", text.len()).unwrap();
        }
        import.stdin.take().unwrap().write_all(&stream).unwrap();
        assert!(import.wait().unwrap().success());
        let marks = std::fs::read_to_string(marks).unwrap();
        let mut seen = std::collections::HashSet::new();
        for line in marks.lines() {
            let sha = line.split_once(' ').unwrap().1;
            if !seen.insert(sha[..7].to_string()) {
                return sha[..7].to_string();
            }
        }
        panic!("no two of the blobs share seven characters");
    }

    #[tokio::test]
    async fn an_ambiguous_abbreviated_blob_id_gives_a_reason_not_an_error() {
        let (temp, path) = temp_archive();
        let repo = repository_at(&temp, "app");
        let prefix = ambiguous_prefix(&repo);
        insert_session_in(&path, "s1", Some(&repo));
        let router = router(state_with_git_at(&path));

        let reason = blob_reason(&router, "s1", &prefix).await;

        assert!(reason.contains("ambiguous"), "{reason}");
    }

    #[tokio::test]
    async fn a_blob_of_a_directory_that_is_gone_outside_git_or_without_git_gives_a_reason_not_an_error()
     {
        let (temp, path) = temp_archive();
        let physical = std::fs::canonicalize(temp.path()).unwrap();
        let gone = physical.join("gone");
        let plain = physical.join("plain");
        std::fs::create_dir_all(&plain).unwrap();
        let repo = repository_at(&temp, "app");
        let sha = blob_id(&repo, "README");
        insert_session_in(&path, "gone", Some(&gone));
        insert_session_in(&path, "plain", Some(&plain));
        insert_session_in(&path, "no-cwd", None);
        insert_session_in(&path, "no-git", Some(&repo));
        let router = router(state_with_git_at(&path));
        let no_git = crate::git::Git::new(Some(temp.path().join("no-bin").into_os_string()));
        let without_git = super::router(state_with_custom_git_at(&path, no_git));

        assert_eq!(
            blob_reason(&router, "gone", &sha).await,
            format!("directory {} does not exist", gone.display())
        );
        assert_eq!(
            blob_reason(&router, "plain", &sha).await,
            "not a git working tree"
        );
        assert_eq!(
            blob_reason(&router, "no-cwd", &sha).await,
            "the session recorded no directory"
        );
        assert_eq!(
            blob_reason(&without_git, "no-git", &sha).await,
            "git was not found on the PATH"
        );
    }

    #[tokio::test]
    async fn a_blob_read_over_its_budget_is_killed_and_gives_the_timeout() {
        let (temp, path) = temp_archive();
        let repo = repository_at(&temp, "app");
        let sha = blob_id(&repo, "README");
        insert_session_in(&path, "s1", Some(&repo));
        let bin = temp.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let hanging = bin.join("git");
        std::fs::write(&hanging, "#!/bin/sh\nsleep 30\n").unwrap();
        std::fs::set_permissions(
            &hanging,
            std::os::unix::fs::PermissionsExt::from_mode(0o755),
        )
        .unwrap();
        let git = crate::git::Git::new(Some(bin.into_os_string()))
            .with_read_budget(std::time::Duration::from_millis(300));
        let router = router(state_with_custom_git_at(&path, git));

        assert_eq!(
            blob_reason(&router, "s1", &sha).await,
            "git timed out after 5 s"
        );
    }

    #[tokio::test]
    async fn a_blob_id_that_is_not_four_to_sixty_four_hexadecimal_characters_is_400_for_both_routes()
     {
        let (temp, path) = temp_archive();
        let repo = repository_at(&temp, "app");
        insert_session_in(&path, "s1", Some(&repo));
        let (router, project) = project_rooted_at(&path, &repo).await;
        let id = insert_workflow_in(&path, project, &repo);
        let sixty_five = "a".repeat(65);
        let too_short = "abc";

        // A value that is a ref, a revision, a path or an option is no id.
        for sha in [
            too_short,
            sixty_five.as_str(),
            "ghijklm",
            "HEAD~1xx",
            "main%3AREADME",
            "%2D%2Dbatch",
            "..%2F..%2Fetc",
        ] {
            let (status, _) = get_session_blob(&router, "s1", sha).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "session {sha}");
            let (status, _) = get_workflow_blob(&router, id, sha).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "workflow {sha}");
        }
        // 4 (git's shortest abbreviation, `core.abbrev`) and 64 characters
        // are the bounds.
        let (status, _) = get_session_blob(&router, "s1", "abcd").await;
        assert_eq!(status, StatusCode::OK);
        let (status, _) = get_workflow_blob(&router, id, "abcd").await;
        assert_eq!(status, StatusCode::OK);
        let (status, _) = get_session_blob(&router, "s1", &"a".repeat(64)).await;
        assert_eq!(status, StatusCode::OK);
    }

    #[tokio::test]
    async fn a_blob_of_an_unknown_workflow_source_or_session_is_404() {
        let (temp, path) = temp_archive();
        let repo = repository_at(&temp, "app");
        insert_session_in(&path, "s1", Some(&repo));
        let router = router(state_with_git_at(&path));

        for uri in [
            "/api/workflows/9999/blobs/0123456",
            "/api/workflows/abc/blobs/0123456",
            "/api/sessions/nope/s1/blobs/0123456",
            "/api/sessions/omp/unknown/blobs/0123456",
            // The session is archived under another Source.
            "/api/sessions/claude-code/s1/blobs/0123456",
        ] {
            let (status, _) = request(&router, uri).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
        }
    }

    /// Every file under `dir` with its bytes, in path order.
    fn tree_with_contents(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
        let mut files = Vec::new();
        let mut pending = vec![dir.to_path_buf()];
        while let Some(dir) = pending.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    pending.push(path);
                } else {
                    let bytes = std::fs::read(&path).unwrap();
                    files.push((path, bytes));
                }
            }
        }
        files.sort();
        files
    }

    #[tokio::test]
    async fn reading_a_blob_writes_nothing_in_the_repository() {
        let (temp, path) = temp_archive();
        let repo = repository_at(&temp, "app");
        // A stale index entry, which `git status` would refresh and write.
        std::fs::write(repo.join("README"), "readme\n").unwrap();
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(10);
        std::fs::File::options()
            .write(true)
            .open(repo.join("README"))
            .unwrap()
            .set_modified(later)
            .unwrap();
        std::fs::write(repo.join("untracked.md"), "# new\n").unwrap();
        let sha = blob_id(&repo, "README");
        insert_session_in(&path, "s1", Some(&repo));
        let before = tree_with_contents(&repo.join(".git"));
        let router = router(state_with_git_at(&path));

        let (status, body) = get_session_blob(&router, "s1", &sha).await;

        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["content"], "readme\n");
        assert_eq!(tree_with_contents(&repo.join(".git")), before);
        assert_eq!(
            std::fs::read_to_string(repo.join("untracked.md")).unwrap(),
            "# new\n"
        );
    }

    /// The paths of a Directory diff's files, in order.
    fn diff_paths(body: &Value) -> Vec<&str> {
        body["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|file| file["path"].as_str().unwrap())
            .collect()
    }

    #[tokio::test]
    async fn the_branch_base_of_a_directory_diff_holds_the_commits_ahead_of_the_default_branch_and_the_uncommitted_files_and_is_the_default()
     {
        let (temp, path) = temp_archive();
        let repo = repository_at(&temp, "app");
        git_in(&repo, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        let fork_point = git_in(&repo, &["rev-parse", "HEAD"]);
        std::fs::write(repo.join("committed.txt"), "committed\n").unwrap();
        git_in(&repo, &["add", "committed.txt"]);
        git_in(&repo, &["commit", "--quiet", "-m", "ahead"]);
        std::fs::write(repo.join("untracked.txt"), "untracked\n").unwrap();
        insert_session_in(&path, "s1", Some(&repo));
        let router = router(state_with_git_at(&path));

        let (status, by_default) = request(&router, "/api/sessions/omp/s1/diff").await;
        let (_, branch) = request(&router, "/api/sessions/omp/s1/diff?base=branch").await;
        let (_, head) = request(&router, "/api/sessions/omp/s1/diff?base=head").await;

        assert_eq!(status, StatusCode::OK, "{by_default}");
        assert_eq!(by_default, branch);
        assert_eq!(
            branch["base"],
            serde_json::json!({"kind": "branch", "ref": "origin/main", "commit": fork_point.trim()})
        );
        assert_eq!(
            branch["available_bases"],
            serde_json::json!(["branch", "head"])
        );
        assert_eq!(branch["branch_unavailable"], Value::Null);
        assert_eq!(diff_paths(&branch), ["committed.txt", "untracked.txt"]);
        assert_eq!(head["base"]["kind"], "head");
        assert_eq!(
            head["available_bases"],
            serde_json::json!(["branch", "head"])
        );
        assert_eq!(head["branch_unavailable"], Value::Null);
        assert_eq!(diff_paths(&head), ["untracked.txt"]);
    }

    #[tokio::test]
    async fn the_untracked_files_of_a_directory_diff_are_listed_for_both_bases_and_never_the_ignored_ones()
     {
        let (temp, path) = temp_archive();
        let repo = repository_at(&temp, "app");
        git_in(&repo, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        std::fs::write(repo.join(".gitignore"), "ignored.txt\n").unwrap();
        git_in(&repo, &["add", ".gitignore"]);
        std::fs::write(repo.join("committed.txt"), "committed\n").unwrap();
        git_in(&repo, &["add", "committed.txt"]);
        git_in(&repo, &["commit", "--quiet", "-m", "ahead"]);
        std::fs::write(repo.join("untracked.txt"), "untracked\n").unwrap();
        std::fs::write(repo.join("ignored.txt"), "ignored\n").unwrap();
        insert_session_in(&path, "s1", Some(&repo));
        let router = router(state_with_git_at(&path));

        let (_, branch) = request(&router, "/api/sessions/omp/s1/diff?base=branch").await;
        let (_, head) = request(&router, "/api/sessions/omp/s1/diff?base=head").await;

        assert_eq!(branch["base"]["kind"], "branch", "{branch}");
        assert_eq!(branch["untracked"], serde_json::json!(["untracked.txt"]));
        assert_eq!(head["base"]["kind"], "head", "{head}");
        assert_eq!(head["untracked"], serde_json::json!(["untracked.txt"]));
    }

    #[tokio::test]
    async fn an_untracked_file_with_a_non_ascii_name_is_listed_as_written() {
        let (temp, path) = temp_archive();
        let repo = repository_at(&temp, "app");
        std::fs::write(repo.join("café é.txt"), "a\n").unwrap();
        insert_session_in(&path, "s1", Some(&repo));
        let router = router(state_with_git_at(&path));

        let (_, body) = request(&router, "/api/sessions/omp/s1/diff?base=head").await;

        assert_eq!(
            body["untracked"],
            serde_json::json!(["café é.txt"]),
            "{body}"
        );
    }

    #[tokio::test]
    async fn an_untracked_nested_repository_is_listed_under_the_path_of_its_diff_entry() {
        let (temp, path) = temp_archive();
        let repo = repository_at(&temp, "app");
        repository_at(&temp, "app/nested");
        insert_session_in(&path, "s1", Some(&repo));
        let router = router(state_with_git_at(&path));

        let (_, body) = request(&router, "/api/sessions/omp/s1/diff?base=head").await;

        assert_eq!(diff_paths(&body), ["nested"], "{body}");
        assert_eq!(body["untracked"], serde_json::json!(["nested"]), "{body}");
    }

    #[tokio::test]
    async fn a_directory_diff_with_no_diff_has_no_untracked_files() {
        let (temp, path) = temp_archive();
        let physical = std::fs::canonicalize(temp.path()).unwrap();
        let plain = physical.join("plain");
        std::fs::create_dir_all(&plain).unwrap();
        insert_session_in(&path, "plain", Some(&plain));
        let router = router(state_with_git_at(&path));

        let (_, body) = request(&router, "/api/sessions/omp/plain/diff?base=head").await;

        assert_eq!(body["untracked"], serde_json::json!([]), "{body}");
    }

    #[tokio::test]
    async fn a_directory_diff_whose_ls_files_fails_is_unavailable_with_git_s_message() {
        let (temp, path) = temp_archive();
        let repo = repository_at(&temp, "app");
        insert_session_in(&path, "s1", Some(&repo));
        // A git that is the real one except for `ls-files`, which fails.
        let real = String::from_utf8(
            std::process::Command::new("which")
                .arg("git")
                .output()
                .unwrap()
                .stdout,
        )
        .unwrap();
        let bin = temp.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let wrapper = bin.join("git");
        std::fs::write(
            &wrapper,
            format!(
                "#!/bin/sh\ncase \"$*\" in *ls-files*) echo 'fatal: ls-files broke' >&2; exit 128;; esac\nexec {} \"$@\"\n",
                real.trim()
            ),
        )
        .unwrap();
        std::fs::set_permissions(
            &wrapper,
            std::os::unix::fs::PermissionsExt::from_mode(0o755),
        )
        .unwrap();
        let git = crate::git::Git::new(Some(bin.into_os_string()));
        let router = router(state_with_custom_git_at(&path, git));

        let reason = directory_diff_reason(&router, "s1").await;

        assert!(reason.contains("fatal: ls-files broke"), "{reason}");
    }

    #[tokio::test]
    async fn a_directory_diff_whose_ls_files_runs_over_the_budget_gives_the_timeout() {
        let (temp, path) = temp_archive();
        let repo = repository_at(&temp, "app");
        insert_session_in(&path, "s1", Some(&repo));
        // A git that is the real one except for `ls-files`, which hangs.
        let real = String::from_utf8(
            std::process::Command::new("which")
                .arg("git")
                .output()
                .unwrap()
                .stdout,
        )
        .unwrap();
        let bin = temp.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let wrapper = bin.join("git");
        std::fs::write(
            &wrapper,
            format!(
                "#!/bin/sh\ncase \"$*\" in *ls-files*) sleep 30;; esac\nexec {} \"$@\"\n",
                real.trim()
            ),
        )
        .unwrap();
        std::fs::set_permissions(
            &wrapper,
            std::os::unix::fs::PermissionsExt::from_mode(0o755),
        )
        .unwrap();
        let git = crate::git::Git::new(Some(bin.into_os_string()))
            .with_read_budget(std::time::Duration::from_millis(1500));
        let router = router(state_with_custom_git_at(&path, git));

        assert_eq!(
            directory_diff_reason(&router, "s1").await,
            "git timed out after 5 s"
        );
    }

    #[tokio::test]
    async fn the_branch_base_is_the_merge_base_not_the_tip_of_a_default_branch_that_moved_on() {
        let (temp, path) = temp_archive();
        let repo = repository_at(&temp, "app");
        let fork_point = git_in(&repo, &["rev-parse", "HEAD"]);
        git_in(&repo, &["checkout", "--quiet", "-b", "feature"]);
        std::fs::write(repo.join("feature.txt"), "feature\n").unwrap();
        git_in(&repo, &["add", "feature.txt"]);
        git_in(&repo, &["commit", "--quiet", "-m", "feature"]);
        git_in(
            &repo,
            &["checkout", "--quiet", "-b", "moved-on", fork_point.trim()],
        );
        std::fs::write(repo.join("main-only.txt"), "main\n").unwrap();
        git_in(&repo, &["add", "main-only.txt"]);
        git_in(&repo, &["commit", "--quiet", "-m", "main moved"]);
        git_in(&repo, &["update-ref", "refs/remotes/origin/trunk", "HEAD"]);
        git_in(
            &repo,
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/trunk",
            ],
        );
        git_in(&repo, &["checkout", "--quiet", "feature"]);
        insert_session_in(&path, "s1", Some(&repo));
        let router = router(state_with_git_at(&path));

        let (status, body) = request(&router, "/api/sessions/omp/s1/diff?base=branch").await;

        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(
            body["base"],
            serde_json::json!({"kind": "branch", "ref": "origin/trunk", "commit": fork_point.trim()})
        );
        assert_eq!(diff_paths(&body), ["feature.txt"]);
    }

    #[tokio::test]
    async fn without_a_default_branch_only_the_uncommitted_base_is_offered_and_branch_falls_back_to_it_with_the_reason()
     {
        let (temp, path) = temp_archive();
        let repo = repository_at(&temp, "app");
        std::fs::write(repo.join("untracked.txt"), "untracked\n").unwrap();
        insert_session_in(&path, "s1", Some(&repo));
        let router = router(state_with_git_at(&path));
        let head = git_in(&repo, &["rev-parse", "HEAD"]);

        let (status, by_default) = request(&router, "/api/sessions/omp/s1/diff").await;
        let (_, head_base) = request(&router, "/api/sessions/omp/s1/diff?base=head").await;

        assert_eq!(status, StatusCode::OK, "{by_default}");
        assert_eq!(by_default, head_base);
        assert_eq!(
            by_default["base"],
            serde_json::json!({"kind": "head", "ref": "HEAD", "commit": head.trim()})
        );
        assert_eq!(by_default["available_bases"], serde_json::json!(["head"]));
        assert_eq!(
            by_default["branch_unavailable"],
            "the repository has no Default branch"
        );
        assert_eq!(by_default["reason"], Value::Null);
        assert_eq!(diff_paths(&by_default), ["untracked.txt"]);
    }

    #[tokio::test]
    async fn a_head_with_no_merge_base_with_the_default_branch_offers_only_the_uncommitted_base_with_the_reason()
     {
        let (temp, path) = temp_archive();
        let repo = repository_at(&temp, "app");
        git_in(&repo, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        git_in(&repo, &["checkout", "--quiet", "--orphan", "unrelated"]);
        std::fs::write(repo.join("other.txt"), "other\n").unwrap();
        git_in(&repo, &["add", "other.txt"]);
        git_in(&repo, &["commit", "--quiet", "-m", "unrelated root"]);
        insert_session_in(&path, "s1", Some(&repo));
        let router = router(state_with_git_at(&path));

        let (status, body) = request(&router, "/api/sessions/omp/s1/diff?base=branch").await;

        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["base"]["kind"], "head");
        assert_eq!(body["available_bases"], serde_json::json!(["head"]));
        assert_eq!(
            body["branch_unavailable"],
            "HEAD shares no commit with origin/main"
        );
        assert_eq!(body["reason"], Value::Null);
        assert_eq!(diff_paths(&body), Vec::<&str>::new());
    }

    #[tokio::test]
    async fn a_directory_diff_whose_merge_base_runs_over_the_budget_gives_the_timeout() {
        let (temp, path) = temp_archive();
        let repo = repository_at(&temp, "app");
        git_in(&repo, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        insert_session_in(&path, "s1", Some(&repo));
        // A git that is the real one except for `merge-base`, which hangs.
        let real = String::from_utf8(
            std::process::Command::new("which")
                .arg("git")
                .output()
                .unwrap()
                .stdout,
        )
        .unwrap();
        let bin = temp.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let wrapper = bin.join("git");
        std::fs::write(
            &wrapper,
            format!(
                "#!/bin/sh\ncase \"$*\" in *merge-base*) sleep 30;; esac\nexec {} \"$@\"\n",
                real.trim()
            ),
        )
        .unwrap();
        std::fs::set_permissions(
            &wrapper,
            std::os::unix::fs::PermissionsExt::from_mode(0o755),
        )
        .unwrap();
        let git = crate::git::Git::new(Some(bin.into_os_string()))
            .with_read_budget(std::time::Duration::from_millis(1500));
        let router = router(state_with_custom_git_at(&path, git));

        assert_eq!(
            directory_diff_reason(&router, "s1").await,
            "git timed out after 5 s"
        );
    }

    #[tokio::test]
    async fn a_directory_diff_of_an_unknown_session_or_source_is_404_and_of_another_base_400() {
        let (temp, path) = temp_archive();
        let repo = repository_at(&temp, "app");
        insert_session_in(&path, "s1", Some(&repo));
        let router = router(state_with_git_at(&path));

        for uri in [
            "/api/sessions/omp/nope/diff",
            "/api/sessions/nosource/s1/diff",
            "/api/sessions/claude-code/s1/diff",
        ] {
            let (status, _) = request(&router, uri).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
        }
        for base in ["main", "", "HEAD", "Branch", "head&base=x%2Fy"] {
            let (status, _) =
                request(&router, &format!("/api/sessions/omp/s1/diff?base={base}")).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{base}");
        }
        // A path or a ref in the request changes nothing about what is read.
        let (status, body) = request(
            &router,
            &format!(
                "/api/sessions/omp/s1/diff?base=head&cwd=/&ref=main&path={}",
                repo.display()
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["directory"], repo.to_str().unwrap());
    }

    #[tokio::test]
    async fn a_directory_diff_leaves_the_index_head_refs_files_and_the_archive_as_they_were() {
        let (temp, path) = temp_archive();
        let repo = repository_at(&temp, "app");
        std::fs::write(repo.join("README"), "edited\n").unwrap();
        std::fs::write(repo.join("staged.txt"), "staged\n").unwrap();
        git_in(&repo, &["add", "staged.txt"]);
        std::fs::write(repo.join("untracked.txt"), "untracked\n").unwrap();
        insert_session_in(&path, "s1", Some(&repo));
        let archive_before = std::fs::read(&path).unwrap();
        let observe = || {
            (
                std::fs::read(repo.join(".git/index")).unwrap(),
                git_in(&repo, &["status", "--porcelain"]),
                git_in(&repo, &["for-each-ref"]),
                git_in(&repo, &["rev-parse", "HEAD"]),
                std::fs::read_to_string(repo.join("README")).unwrap(),
                repo.join(".git/index.lock").exists(),
            )
        };
        let before = observe();
        let router = router(state_with_git_at(&path));

        let (status, body) = request(&router, "/api/sessions/omp/s1/diff?base=head").await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["files"].as_array().unwrap().len(), 3);
        assert_eq!(observe(), before);
        assert_eq!(std::fs::read(&path).unwrap(), archive_before);
    }

    #[tokio::test]
    async fn the_directory_diff_of_a_repository_with_no_commit_is_against_the_empty_tree() {
        let (temp, path) = temp_archive();
        let repo = std::fs::canonicalize(temp.path()).unwrap().join("fresh");
        std::fs::create_dir_all(&repo).unwrap();
        git_in(&repo, &["init", "--quiet"]);
        std::fs::write(repo.join("a.txt"), "a\n").unwrap();
        insert_session_in(&path, "s1", Some(&repo));
        let router = router(state_with_git_at(&path));

        let (status, body) = request(&router, "/api/sessions/omp/s1/diff?base=head").await;

        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(
            body["base"],
            serde_json::json!({"kind": "head", "ref": "HEAD", "commit": null})
        );
        assert_eq!(body["files"][0]["path"], "a.txt");
        assert_eq!(body["files"][0]["status"], "added");
    }

    /// `.encordia/workflows/` files of the template tests: a minimal
    /// valid template, a valid one using every field and the skill the
    /// repository has, one with errors whose description is readable, and
    /// a file that is not a template. `a` and `a-b` pin the name order
    /// (the stem's, not the file name's: `-` sorts before `.`).
    const TEMPLATE_FILES: [(&str, &str); 4] = [
        (
            "c.yaml",
            "version: 1\nsteps:\n  - id: only\n    source: omp\n    model: m\n    effort: low\n    interactive: false\n    prompt: Go.\n",
        ),
        (
            "a.yaml",
            "version: 1\ndescription: Two steps\nsteps:\n  - id: one\n    source: omp\n    model: m1\n    effort: low\n    interactive: false\n    gate: true\n    prompt: Do it.\n  - id: two\n    needs: [one]\n    source: claude-code\n    model: m2\n    effort: xhigh\n    interactive: true\n    skills: [grilling]\n    for_each: one\n    permissions: all\n    deliverables_from: []\n    input: The thing to do\n    prompt: Do more.\n    deliverable: Done.\n",
        ),
        (
            "a-b.yaml",
            "version: 1\ndescription: Broken one\nsteps:\n  - id: x\n    skils: [grilling]\n    permissions: root\n",
        ),
        ("ignored.yml", "version: 1\n"),
    ];

    /// A project whose root is a temporary repository holding `files`
    /// under `.encordia/workflows/` and the skill `grilling`; returns the
    /// router, the project's id and the repository's root.
    async fn templates_project(
        temp: &tempfile::TempDir,
        path: &Path,
        files: &[(&str, &str)],
    ) -> (Router, i64, PathBuf) {
        let repo = std::fs::canonicalize(temp.path()).unwrap().join("repo");
        std::fs::create_dir_all(repo.join(".agents/skills/grilling")).unwrap();
        std::fs::write(repo.join(".agents/skills/grilling/SKILL.md"), "stub").unwrap();
        std::fs::create_dir_all(repo.join(".encordia/workflows")).unwrap();
        for (name, text) in files {
            std::fs::write(repo.join(".encordia/workflows").join(name), text).unwrap();
        }
        Connection::open(path)
            .unwrap()
            .execute(
                "INSERT INTO projects (root) VALUES (?1)",
                [repo.to_str().unwrap()],
            )
            .unwrap();
        let router = router(state_at(path, None));
        let id = project_id_of(&router, repo.to_str().unwrap()).await;
        (router, id, repo)
    }

    #[tokio::test]
    async fn listing_templates_gives_every_yaml_file_in_name_order_with_its_errors() {
        let (temp, path) = temp_archive();
        let (router, id, _) = templates_project(&temp, &path, &TEMPLATE_FILES).await;

        let (status, body) = request(&router, &format!("/api/projects/{id}/templates")).await;

        assert_eq!(status, StatusCode::OK);
        let rows = body.as_array().unwrap();
        let names: Vec<&str> = rows
            .iter()
            .map(|row| row["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["a", "a-b", "c"]);
        assert_eq!(
            rows[0],
            serde_json::json!({
                "name": "a", "origin": {"kind": "local"}, "description": "Two steps", "step_count": 2, "errors": [],
                "warnings": [{
                    "line": 21,
                    "message": "step \"two\": \"input\" is deprecated: declare it in \"inputs\" and use {{<id>}} in the prompt",
                }],
            })
        );
        // Invalid: no step count, its description still read, its errors
        // with their line.
        assert_eq!(rows[1]["description"], "Broken one");
        assert_eq!(rows[1]["step_count"], Value::Null);
        let errors = rows[1]["errors"].as_array().unwrap();
        assert!(!errors.is_empty(), "{}", rows[1]);
        assert_eq!(rows[1]["warnings"], serde_json::json!([]));
        assert!(
            errors
                .iter()
                .any(|error| error["line"] == 5
                    && error["message"].as_str().unwrap().contains("skils")),
            "{errors:?}"
        );
        // `permissions` is validated and reported like the other fields.
        assert!(
            errors.iter().any(|error| error["line"] == 6
                && error["message"].as_str().unwrap().contains("permissions")),
            "{errors:?}"
        );
        assert_eq!(
            rows[2],
            serde_json::json!({
                "name": "c", "origin": {"kind": "local"}, "description": null, "step_count": 1, "errors": [], "warnings": [],
            })
        );
    }

    #[tokio::test]
    async fn a_project_without_templates_or_with_a_vanished_root_lists_none() {
        let (temp, path) = temp_archive();
        let (router, id, repo) = templates_project(&temp, &path, &[]).await;
        let uri = format!("/api/projects/{id}/templates");

        let (status, body) = request(&router, &uri).await;
        assert_eq!((status, body), (StatusCode::OK, serde_json::json!([])));

        std::fs::remove_dir_all(repo.join(".encordia")).unwrap();
        let (status, body) = request(&router, &uri).await;
        assert_eq!((status, body), (StatusCode::OK, serde_json::json!([])));

        std::fs::remove_dir_all(&repo).unwrap();
        let (status, body) = request(&router, &uri).await;
        assert_eq!((status, body), (StatusCode::OK, serde_json::json!([])));
    }

    #[tokio::test]
    async fn a_valid_template_detail_gives_its_steps_with_defaults_applied() {
        let (temp, path) = temp_archive();
        let (router, id, _) = templates_project(&temp, &path, &TEMPLATE_FILES).await;

        let (status, body) = request(&router, &format!("/api/projects/{id}/templates/a")).await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            body,
            serde_json::json!({
                "name": "a",
                "description": "Two steps",
                "errors": [],
                "inputs": [],
                "start_from": null,
                "warnings": [{
                    "line": 21,
                    "message": "step \"two\": \"input\" is deprecated: declare it in \"inputs\" and use {{<id>}} in the prompt",
                }],
                "in_repository": true,
                "steps": [
                    {
                        "id": "one", "source": "omp", "model": "m1", "effort": "low",
                        "interactive": false, "gate": true, "skills": [], "needs": [],
                        "for_each": null, "parallel": false, "input": null, "prompt": "Do it.", "deliverable": null,
                        "deliverable_format": null,
                        "permissions": "default", "deliverables_from": [],
                    },
                    {
                        "id": "two", "source": "claude-code", "model": "m2", "effort": "xhigh",
                        "interactive": true, "gate": false, "skills": ["grilling"],
                        "needs": ["one"], "for_each": "one", "parallel": false, "input": "The thing to do",
                        "prompt": "Do more.",
                        "deliverable": "Done.", "deliverable_format": null,
                        "permissions": "all", "deliverables_from": [],
                    },
                ],
            })
        );
    }

    #[tokio::test]
    async fn an_invalid_template_detail_is_200_with_its_errors_and_no_steps() {
        let (temp, path) = temp_archive();
        let (router, id, _) = templates_project(&temp, &path, &TEMPLATE_FILES).await;

        let (status, body) = request(&router, &format!("/api/projects/{id}/templates/a-b")).await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["name"], "a-b");
        assert_eq!(body["description"], "Broken one");
        assert_eq!(body["steps"], Value::Null);
        assert!(!body["errors"].as_array().unwrap().is_empty(), "{body}");
        assert_eq!(body["warnings"], serde_json::json!([]));
    }

    /// Records a Workflow of `project` that froze `text` as template `name`.
    fn insert_frozen_workflow(path: &Path, project: i64, name: &str, text: &str, started: &str) {
        Connection::open(path)
            .unwrap()
            .execute(
                "INSERT INTO workflows (project_id, template_name, template_text, name, cwd, started_at)
                 VALUES (?1, ?2, ?3, 'run', '/work/app', ?4)",
                rusqlite::params![project, name, text, started],
            )
            .unwrap();
    }

    #[tokio::test]
    async fn a_deleted_template_detail_comes_from_its_newest_workflows_frozen_text() {
        let (temp, path) = temp_archive();
        let (router, id, _) = templates_project(&temp, &path, &TEMPLATE_FILES).await;
        let old = "version: 1\ndescription: Old\nsteps:\n  - id: old\n    source: omp\n    model: m\n    effort: low\n    interactive: false\n    prompt: Old.\n";
        let newest = "version: 1\ndescription: Gone\nsteps:\n  - id: last\n    source: omp\n    model: m\n    effort: low\n    interactive: false\n    prompt: Last.\n";
        insert_frozen_workflow(&path, id, "gone", old, "2026-09-20T09:00:00Z");
        insert_frozen_workflow(&path, id, "gone", newest, "2026-09-21T09:00:00Z");
        // Another name's Workflow never answers for this one.
        insert_frozen_workflow(&path, id, "other", old, "2026-09-22T09:00:00Z");

        let (status, body) = request(&router, &format!("/api/projects/{id}/templates/gone")).await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            body,
            serde_json::json!({
                "name": "gone",
                "description": "Gone",
                "in_repository": false,
                "errors": [],
                "inputs": [],
                "start_from": null,
                "warnings": [],
                "steps": [{
                    "id": "last", "source": "omp", "model": "m", "effort": "low",
                    "interactive": false, "gate": false, "skills": [], "needs": [],
                    "for_each": null, "parallel": false, "input": null, "prompt": "Last.",
                    "deliverable": null, "deliverable_format": null,
                    "permissions": "default", "deliverables_from": [],
                }],
            })
        );
    }

    #[tokio::test]
    async fn a_frozen_template_detail_has_no_warning_even_with_a_step_input() {
        let (temp, path) = temp_archive();
        let (router, id, _) = templates_project(&temp, &path, &TEMPLATE_FILES).await;
        let frozen = "version: 1\nsteps:\n  - id: ask\n    source: omp\n    model: m\n    effort: low\n    interactive: false\n    input: Q\n    prompt: Go.\n";
        insert_frozen_workflow(&path, id, "gone", frozen, "2026-09-21T09:00:00Z");

        let (status, body) = request(&router, &format!("/api/projects/{id}/templates/gone")).await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["steps"][0]["input"], "Q");
        assert_eq!(body["warnings"], serde_json::json!([]));
    }

    const WITH_INPUTS_STEP: &str = "  - id: build\n    source: omp\n    model: m\n    effort: low\n    interactive: false\n    prompt: Build {{idea}} from {{branch}}.\n";

    #[tokio::test]
    async fn a_template_detail_lists_its_workflow_inputs_in_declaration_order() {
        let (temp, path) = temp_archive();
        let text = format!(
            "version: 1\ninputs:\n  - id: idea\n    question: The feature to build\n  - id: branch\n    question: The branch to start from\nsteps:\n{WITH_INPUTS_STEP}"
        );
        let (router, id, _) = templates_project(&temp, &path, &[("w.yaml", &text)]).await;

        let (status, body) = request(&router, &format!("/api/projects/{id}/templates/w")).await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            body["inputs"],
            serde_json::json!([
                {"id": "idea", "question": "The feature to build"},
                {"id": "branch", "question": "The branch to start from"},
            ])
        );
    }

    #[tokio::test]
    async fn a_deleted_template_detail_lists_the_inputs_of_its_newest_workflows_frozen_text() {
        let (temp, path) = temp_archive();
        let (router, id, _) = templates_project(&temp, &path, &TEMPLATE_FILES).await;
        let old = format!(
            "version: 1\ninputs:\n  - id: old\n    question: Old question\nsteps:\n{WITH_INPUTS_STEP}"
        );
        let newest = format!(
            "version: 1\ninputs:\n  - id: branch\n    question: The branch to start from\nsteps:\n{WITH_INPUTS_STEP}"
        );
        insert_frozen_workflow(&path, id, "gone", &old, "2026-09-20T09:00:00Z");
        insert_frozen_workflow(&path, id, "gone", &newest, "2026-09-21T09:00:00Z");

        let (status, body) = request(&router, &format!("/api/projects/{id}/templates/gone")).await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["in_repository"], false);
        assert_eq!(
            body["inputs"],
            serde_json::json!([{"id": "branch", "question": "The branch to start from"}])
        );
    }

    #[tokio::test]
    async fn a_template_still_in_the_repository_answers_from_its_file_whatever_its_workflows_froze()
    {
        let (temp, path) = temp_archive();
        let (router, id, _) = templates_project(&temp, &path, &TEMPLATE_FILES).await;
        let frozen = "version: 1\ndescription: Frozen\nsteps: []\n";
        insert_frozen_workflow(&path, id, "c", frozen, "2026-09-20T09:00:00Z");

        let (status, body) = request(&router, &format!("/api/projects/{id}/templates/c")).await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["in_repository"], true);
        assert_eq!(body["description"], Value::Null);
        assert_eq!(body["steps"].as_array().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn a_name_with_neither_a_file_nor_a_workflow_is_404_and_another_projects_workflow_does_not_count()
     {
        let (temp, path) = temp_archive();
        let (router, id, _) = templates_project(&temp, &path, &TEMPLATE_FILES).await;
        let frozen = "version: 1\nsteps: []\n";
        // A Workflow of another project froze `elsewhere`.
        Connection::open(&path)
            .unwrap()
            .execute("INSERT INTO projects (root) VALUES ('/elsewhere')", [])
            .unwrap();
        insert_frozen_workflow(&path, id + 1, "elsewhere", frozen, "2026-09-20T09:00:00Z");

        for name in ["elsewhere", "nope"] {
            let (status, _) =
                request(&router, &format!("/api/projects/{id}/templates/{name}")).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{name}");
        }
        let (status, _) = request(&router, "/api/projects/none/templates/elsewhere").await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn both_template_routes_report_a_gate_on_an_interactive_step() {
        let (temp, path) = temp_archive();
        let gated = "version: 1\nsteps:\n  - id: grill\n    source: omp\n    model: m\n    effort: low\n    interactive: true\n    gate: true\n    prompt: Go.\n";
        let (router, id, _) = templates_project(&temp, &path, &[("g.yaml", gated)]).await;

        let (_, listed) = request(&router, &format!("/api/projects/{id}/templates")).await;
        let (status, detail) = request(&router, &format!("/api/projects/{id}/templates/g")).await;

        assert_eq!(status, StatusCode::OK);
        let expected = serde_json::json!([{
            "line": 8,
            "message": "step \"grill\": an interactive step has no \"gate\": ending it approves it, remove \"gate: true\"",
        }]);
        assert_eq!(listed[0]["errors"], expected, "{listed}");
        assert_eq!(listed[0]["step_count"], Value::Null);
        assert_eq!(detail["errors"], expected, "{detail}");
        assert_eq!(detail["steps"], Value::Null);
    }

    #[tokio::test]
    async fn the_template_routes_are_404_for_an_unknown_project_none_and_an_unlisted_name() {
        let (temp, path) = temp_archive();
        let (router, id, repo) = templates_project(&temp, &path, &TEMPLATE_FILES).await;
        // A file a path join of the name could reach from the workflows
        // directory.
        std::fs::write(
            repo.join(".encordia/secret.yaml"),
            "version: 1\nsteps: []\n",
        )
        .unwrap();

        for project in ["9999", "none", "abc"] {
            for uri in [
                format!("/api/projects/{project}/templates"),
                format!("/api/projects/{project}/templates/a"),
            ] {
                let (status, _) = request(&router, &uri).await;
                assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
            }
        }
        for name in [
            "nope",
            "ignored",
            "A",
            "a.yaml",
            "..",
            "a%2Fb",
            "..%2Fsecret",
            "..%2F..%2Fsecret",
            "%2E%2E%2Fsecret",
        ] {
            let (status, _) =
                request(&router, &format!("/api/projects/{id}/templates/{name}")).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{name}");
        }
    }

    #[tokio::test]
    async fn a_hidden_project_serves_its_templates_like_the_others() {
        let (temp, path) = temp_archive();
        let (router, id, _) = templates_project(&temp, &path, &TEMPLATE_FILES).await;
        Connection::open(&path)
            .unwrap()
            .execute("UPDATE projects SET hidden = 1 WHERE id = ?1", [id])
            .unwrap();

        let (status, body) = request(&router, &format!("/api/projects/{id}/templates")).await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(body.as_array().unwrap().len(), 3);
    }

    // --- Triggers: listing, detail, arming and disarming (spec #387, ticket
    // #392, ADR 0042).

    const DEPS_TEMPLATE: &str = "version: 1\ndescription: Update dependencies\nsteps:\n  - id: update\n    source: omp\n    model: m1\n    effort: low\n    interactive: false\n    skills: [grilling]\n    prompt: Update them.\n";
    const NIGHTLY: &str =
        "version: 1\ndescription: Every night\nwhen:\n  cron: \"0 3 * * *\"\ntemplate: deps\n";
    const BROKEN: &str = "version: 1\nwhen:\n  cron: \"0 3 * * *\"\ntemplate: deps\nbogus: 1\n";

    /// A router with a writer thread and the real `git`, over a project whose
    /// root holds the template `deps`, the skill `grilling` and `triggers`
    /// under `.encordia/triggers/`. Returns the router, the project's id and
    /// the root.
    async fn triggers_project(
        temp: &tempfile::TempDir,
        path: &Path,
        triggers: &[(&str, &str)],
    ) -> (Router, i64, PathBuf) {
        let repo = std::fs::canonicalize(temp.path()).unwrap().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        triggers_project_at(&repo, path, triggers).await
    }

    async fn triggers_project_at(
        repo: &Path,
        path: &Path,
        triggers: &[(&str, &str)],
    ) -> (Router, i64, PathBuf) {
        triggers_project_with_cache(repo, path, triggers, None).await
    }

    /// [`triggers_project_at`] with the Include cache under `cache`.
    async fn triggers_project_with_cache(
        repo: &Path,
        path: &Path,
        triggers: &[(&str, &str)],
        cache: Option<&Path>,
    ) -> (Router, i64, PathBuf) {
        std::fs::create_dir_all(repo.join(".agents/skills/grilling")).unwrap();
        std::fs::write(repo.join(".agents/skills/grilling/SKILL.md"), "ask\n").unwrap();
        std::fs::create_dir_all(repo.join(".encordia/workflows")).unwrap();
        std::fs::write(repo.join(".encordia/workflows/deps.yaml"), DEPS_TEMPLATE).unwrap();
        std::fs::create_dir_all(repo.join(".encordia/triggers")).unwrap();
        for (name, text) in triggers {
            std::fs::write(repo.join(".encordia/triggers").join(name), text).unwrap();
        }
        Connection::open(path)
            .unwrap()
            .execute(
                "INSERT INTO projects (root) VALUES (?1)",
                [repo.to_str().unwrap()],
            )
            .unwrap();
        let state = state_with_writer_at(path, None);
        let config = WorkflowConfig {
            git: crate::git::Git::new(std::env::var_os("PATH")),
            ..WorkflowConfig::unavailable()
        };
        let (terminals, workflows) = engine_with_at(path, &state.writer, config);
        // A dropped shutdown sender ends every event stream at once: this
        // one lives as long as the test process.
        let (shutdown_tx, shutdown) = watch::channel(false);
        Box::leak(Box::new(shutdown_tx));
        let include_cache_root = cache.map_or_else(
            || state.include_cache_root.clone(),
            |cache| Arc::new(cache.to_path_buf()),
        );
        let router = router(AppState {
            terminals,
            workflows,
            shutdown,
            include_cache_root,
            ..state
        });
        let id = project_id_of(&router, repo.to_str().unwrap()).await;
        (router, id, repo.to_path_buf())
    }

    async fn post_trigger(
        router: &Router,
        id: i64,
        name: &str,
        action: &str,
        body: Value,
    ) -> (StatusCode, String) {
        json_request(
            router,
            "POST",
            &format!("/api/projects/{id}/triggers/{name}/{action}"),
            body,
        )
        .await
    }

    /// The detail's fingerprint, then the arm request for the project's root.
    async fn arm_at_root(
        router: &Router,
        id: i64,
        name: &str,
        repo: &Path,
    ) -> (StatusCode, String) {
        let (_, detail) = request(router, &format!("/api/projects/{id}/triggers/{name}")).await;
        post_trigger(
            router,
            id,
            name,
            "arm",
            serde_json::json!({ "fingerprint": detail["fingerprint"], "cwd": repo.to_str().unwrap() }),
        )
        .await
    }

    async fn state_of(router: &Router, id: i64, name: &str) -> String {
        let (_, detail) = request(router, &format!("/api/projects/{id}/triggers/{name}")).await;
        detail["state"].as_str().unwrap().to_string()
    }

    #[tokio::test]
    async fn listing_triggers_gives_every_yaml_file_in_name_order_with_its_kind_template_state_and_errors()
     {
        let (temp, path) = temp_archive();
        let (router, id, repo) = triggers_project(
            &temp,
            &path,
            &[("nightly.yaml", NIGHTLY), ("broken.yaml", BROKEN)],
        )
        .await;
        std::fs::write(repo.join(".encordia/triggers/draft.yml"), NIGHTLY).unwrap();

        let (status, body) = request(&router, &format!("/api/projects/{id}/triggers")).await;

        assert_eq!(status, StatusCode::OK);
        let rows = body.as_array().unwrap();
        assert_eq!(rows.len(), 2, "{body}");
        assert_eq!(
            rows[1],
            serde_json::json!({
                "name": "nightly", "description": "Every night", "kind": "cron",
                "template": "deps", "state": "unarmed", "errors": [], "baseline_check": false, "manual_only": false,
                "latest_failure": null, "last_check": null, "checking_since": null,
                "next_due": null,
                "manual_check": { "available": false, "reason": "not_armed" },
            })
        );
        assert_eq!(rows[0]["name"], "broken");
        assert_eq!(rows[0]["state"], "invalid");
        assert_eq!(rows[0]["kind"], "cron");
        assert_eq!(rows[0]["template"], "deps");
        assert!(
            rows[0]["errors"]
                .as_array()
                .unwrap()
                .iter()
                .any(|error| error["line"] == 5
                    && error["message"].as_str().unwrap().contains("bogus")),
            "{}",
            rows[0]
        );
    }

    #[tokio::test]
    async fn a_project_without_triggers_lists_none() {
        let (temp, path) = temp_archive();
        let (router, id, repo) = triggers_project(&temp, &path, &[]).await;
        std::fs::remove_dir_all(repo.join(".encordia/triggers")).unwrap();

        let (status, body) = request(&router, &format!("/api/projects/{id}/triggers")).await;

        assert_eq!((status, body), (StatusCode::OK, serde_json::json!([])));
    }

    #[tokio::test]
    async fn the_detail_of_an_unarmed_trigger_shows_every_text_as_added_with_a_fingerprint() {
        let (temp, path) = temp_archive();
        let (router, id, _) = triggers_project(&temp, &path, &[("nightly.yaml", NIGHTLY)]).await;

        let (status, body) =
            request(&router, &format!("/api/projects/{id}/triggers/nightly")).await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["state"], "unarmed");
        assert_eq!(body["place"], Value::Null);
        assert_eq!(body["armed_at"], Value::Null);
        let texts = body["texts"].as_array().unwrap();
        let found: Vec<(&str, &str)> = texts
            .iter()
            .map(|text| {
                (
                    text["role"].as_str().unwrap(),
                    text["path"].as_str().unwrap(),
                )
            })
            .collect();
        assert_eq!(
            found,
            [
                ("trigger", ".encordia/triggers/nightly.yaml"),
                ("template", ".encordia/workflows/deps.yaml"),
                ("skill", ".agents/skills/grilling/SKILL.md"),
            ]
        );
        assert_eq!(texts[0]["current"], NIGHTLY);
        assert_eq!(texts[2]["current"], "ask\n");
        for text in texts {
            assert_eq!(text["armed"], Value::Null);
            assert_eq!(text["diff"]["status"], "added");
            assert_eq!(text["diff"]["deletions"], 0);
        }
        assert_eq!(texts[2]["diff"]["patch"], "@@ -0,0 +1 @@\n+ask\n");
        let fingerprint = body["fingerprint"].as_str().unwrap();
        assert!(
            fingerprint.len() == 16 && fingerprint.bytes().all(|b| b.is_ascii_hexdigit()),
            "{fingerprint}"
        );
    }

    #[tokio::test]
    async fn the_fingerprint_changes_with_any_text_and_not_with_a_second_read() {
        let (temp, path) = temp_archive();
        let (router, id, repo) = triggers_project(&temp, &path, &[("nightly.yaml", NIGHTLY)]).await;
        let uri = format!("/api/projects/{id}/triggers/nightly");
        let fingerprint = |body: &Value| body["fingerprint"].as_str().unwrap().to_string();

        let first = fingerprint(&request(&router, &uri).await.1);
        let again = fingerprint(&request(&router, &uri).await.1);
        std::fs::write(repo.join(".agents/skills/grilling/SKILL.md"), "ask twice\n").unwrap();
        let changed = fingerprint(&request(&router, &uri).await.1);

        assert_eq!(first, again);
        assert_ne!(first, changed);
    }

    #[tokio::test]
    async fn the_trigger_routes_are_404_for_an_unknown_project_none_and_an_unlisted_name() {
        let (temp, path) = temp_archive();
        let (router, id, repo) = triggers_project(&temp, &path, &[("nightly.yaml", NIGHTLY)]).await;
        std::fs::write(repo.join(".encordia/secret.yaml"), NIGHTLY).unwrap();

        for project in ["9999", "none", "abc"] {
            for uri in [
                format!("/api/projects/{project}/triggers"),
                format!("/api/projects/{project}/triggers/nightly"),
            ] {
                let (status, _) = request(&router, &uri).await;
                assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
            }
            for action in ["arm", "disarm"] {
                let (status, _) = post_trigger(
                    &router,
                    9999,
                    "nightly",
                    action,
                    serde_json::json!({ "fingerprint": "x", "cwd": "/" }),
                )
                .await;
                assert_eq!(status, StatusCode::NOT_FOUND, "{project} {action}");
            }
        }
        for name in [
            "nope",
            "nightly.yaml",
            "..%2Fsecret",
            "%2E%2E%2Fsecret",
            "a%2Fb",
        ] {
            let (status, _) =
                request(&router, &format!("/api/projects/{id}/triggers/{name}")).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{name}");
            for action in ["arm", "disarm"] {
                let (status, _) = post_trigger(
                    &router,
                    id,
                    name,
                    action,
                    serde_json::json!({ "fingerprint": "x", "cwd": repo.to_str().unwrap() }),
                )
                .await;
                assert_eq!(status, StatusCode::NOT_FOUND, "{name} {action}");
            }
        }
    }

    #[tokio::test]
    async fn the_detail_of_an_invalid_trigger_is_200_with_its_errors_and_arming_it_is_422() {
        let (temp, path) = temp_archive();
        let (router, id, repo) = triggers_project(&temp, &path, &[("broken.yaml", BROKEN)]).await;

        let (status, detail) =
            request(&router, &format!("/api/projects/{id}/triggers/broken")).await;
        let (arm, message) = post_trigger(
            &router,
            id,
            "broken",
            "arm",
            serde_json::json!({ "fingerprint": detail["fingerprint"], "cwd": repo.to_str().unwrap() }),
        )
        .await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(detail["state"], "invalid");
        assert!(!detail["errors"].as_array().unwrap().is_empty());
        assert_eq!(arm, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(message.contains("bogus"), "{message}");
        assert_eq!(state_of(&router, id, "broken").await, "invalid");
    }

    #[tokio::test]
    async fn arming_the_root_gives_the_detail_armed_with_what_was_read() {
        let (temp, path) = temp_archive();
        let (router, id, repo) = triggers_project(&temp, &path, &[("nightly.yaml", NIGHTLY)]).await;

        let (status, text) = arm_at_root(&router, id, "nightly", &repo).await;

        assert_eq!(status, StatusCode::OK, "{text}");
        let body = json_body(&text);
        assert_eq!(body["state"], "armed");
        assert_eq!(
            body["place"],
            serde_json::json!({ "cwd": repo.to_str().unwrap() })
        );
        assert!(body["armed_at"].is_string());
        for armed in body["texts"].as_array().unwrap() {
            assert_eq!(armed["armed"], armed["current"]);
            assert_eq!(armed["diff"], Value::Null);
        }
        let (_, listed) = request(&router, &format!("/api/projects/{id}/triggers")).await;
        assert_eq!(listed[0]["state"], "armed");
        let (_, again) = request(&router, &format!("/api/projects/{id}/triggers/nightly")).await;
        assert_eq!(again, body);
    }

    #[tokio::test]
    async fn arming_with_a_stale_fingerprint_is_409_and_arms_nothing() {
        let (temp, path) = temp_archive();
        let (router, id, repo) = triggers_project(&temp, &path, &[("nightly.yaml", NIGHTLY)]).await;
        let (_, seen) = request(&router, &format!("/api/projects/{id}/triggers/nightly")).await;
        std::fs::write(
            repo.join(".agents/skills/grilling/SKILL.md"),
            "changed after reading\n",
        )
        .unwrap();

        let (status, _) = post_trigger(
            &router,
            id,
            "nightly",
            "arm",
            serde_json::json!({ "fingerprint": seen["fingerprint"], "cwd": repo.to_str().unwrap() }),
        )
        .await;

        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(state_of(&router, id, "nightly").await, "unarmed");
    }

    #[tokio::test]
    async fn a_place_that_is_missing_doubled_or_not_the_project_s_is_422() {
        let (temp, path) = temp_archive();
        let (router, id, repo) = triggers_project(&temp, &path, &[("nightly.yaml", NIGHTLY)]).await;
        let (_, seen) = request(&router, &format!("/api/projects/{id}/triggers/nightly")).await;
        let fingerprint = &seen["fingerprint"];
        let elsewhere = std::fs::canonicalize(temp.path()).unwrap();
        let gone = repo.join("no-such-worktree");

        for body in [
            serde_json::json!({ "fingerprint": fingerprint }),
            serde_json::json!({
                "fingerprint": fingerprint, "cwd": repo.to_str().unwrap(),
                "new_worktree": { "from": "origin/main" },
            }),
            serde_json::json!({ "fingerprint": fingerprint, "cwd": elsewhere.to_str().unwrap() }),
            serde_json::json!({ "fingerprint": fingerprint, "cwd": gone.to_str().unwrap() }),
            serde_json::json!({ "cwd": repo.to_str().unwrap() }),
            // A place that is wrong is a 422 whatever the fingerprint says.
            serde_json::json!({ "fingerprint": "stale", "cwd": elsewhere.to_str().unwrap() }),
            serde_json::json!({ "fingerprint": "stale", "new_worktree": { "from": "origin/main" } }),
        ] {
            let (status, message) = post_trigger(&router, id, "nightly", "arm", body.clone()).await;

            assert_eq!(
                status,
                StatusCode::UNPROCESSABLE_ENTITY,
                "{body}: {message}"
            );
        }
        assert_eq!(state_of(&router, id, "nightly").await, "unarmed");
    }

    /// The project's root as a git repository with `origin/main` as its
    /// Default branch, the trigger files committed.
    async fn triggers_in_a_repository_with_origin(
        temp: &tempfile::TempDir,
        path: &Path,
    ) -> (Router, i64, PathBuf, String) {
        let (repo, first, _) = repository_with_origin(temp);
        let (router, id, repo) =
            triggers_project_at(&repo, path, &[("nightly.yaml", NIGHTLY)]).await;
        git_in(&repo, &["add", "-A"]);
        git_in(&repo, &["commit", "--quiet", "-m", "triggers"]);
        git_in(&repo, &["push", "--quiet", "origin", "main"]);
        (router, id, repo, first)
    }

    #[tokio::test]
    async fn arming_in_a_new_workflow_worktree_checks_the_start_point_is_known_and_clean() {
        let (temp, path) = temp_archive();
        let (router, id, repo, first) = triggers_in_a_repository_with_origin(&temp, &path).await;
        git_in(&repo, &["branch", "diverged", &commit_on(&repo, &first)]);
        git_in(
            &repo,
            &["branch", "--set-upstream-to=origin/main", "diverged"],
        );
        let (_, seen) = request(&router, &format!("/api/projects/{id}/triggers/nightly")).await;
        let arm = |from: &str| {
            post_trigger(
                &router,
                id,
                "nightly",
                "arm",
                serde_json::json!({ "fingerprint": seen["fingerprint"], "new_worktree": { "from": from } }),
            )
        };

        let (unknown, _) = arm("origin/nope").await;
        let (unclean, message) = arm("diverged").await;
        let (clean, text) = arm("origin/main").await;

        assert_eq!(unknown, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(unclean, StatusCode::CONFLICT, "{message}");
        assert!(message.contains("diverged"), "{message}");
        assert_eq!(clean, StatusCode::OK, "{text}");
        assert_eq!(
            json_body(&text)["place"],
            serde_json::json!({ "new_worktree": { "from": "origin/main" } })
        );
        // Nothing was created: a Workflow worktree is made at each launch.
        assert!(std::fs::read_dir(repo.join(".git/worktrees")).is_err());
    }

    #[tokio::test]
    async fn arming_in_a_new_workflow_worktree_of_a_project_without_git_is_422() {
        let (temp, path) = temp_archive();
        let (router, id, _) = triggers_project(&temp, &path, &[("nightly.yaml", NIGHTLY)]).await;
        let (_, seen) = request(&router, &format!("/api/projects/{id}/triggers/nightly")).await;

        let (status, message) = post_trigger(
            &router,
            id,
            "nightly",
            "arm",
            serde_json::json!({ "fingerprint": seen["fingerprint"], "new_worktree": { "from": "origin/main" } }),
        )
        .await;

        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{message}");
    }

    #[tokio::test]
    async fn a_changed_trigger_file_template_or_skill_needs_review_until_it_is_armed_again() {
        let (temp, path) = temp_archive();
        let (router, id, repo) = triggers_project(&temp, &path, &[("nightly.yaml", NIGHTLY)]).await;
        let trigger = repo.join(".encordia/triggers/nightly.yaml");
        let template = repo.join(".encordia/workflows/deps.yaml");
        let skill = repo.join(".agents/skills/grilling/SKILL.md");
        let with_second_skill = DEPS_TEMPLATE.replace("[grilling]", "[grilling, tidy]");
        std::fs::create_dir_all(repo.join(".agents/skills/tidy")).unwrap();
        std::fs::write(repo.join(".agents/skills/tidy/SKILL.md"), "tidy\n").unwrap();

        let changes: [(&str, &Path, String); 4] = [
            (
                "trigger file",
                &trigger,
                NIGHTLY.replace("Every night", "Nightly"),
            ),
            (
                "template",
                &template,
                DEPS_TEMPLATE.replace("Update them.", "Update all."),
            ),
            ("SKILL.md", &skill, "ask twice\n".to_string()),
            ("an added skill", &template, with_second_skill),
        ];
        for (what, file, text) in changes {
            let (status, armed) = arm_at_root(&router, id, "nightly", &repo).await;
            assert_eq!(status, StatusCode::OK, "{what}: {armed}");
            assert_eq!(state_of(&router, id, "nightly").await, "armed", "{what}");
            let before = std::fs::read_to_string(file).unwrap();

            std::fs::write(file, text).unwrap();

            let (_, detail) =
                request(&router, &format!("/api/projects/{id}/triggers/nightly")).await;
            assert_eq!(detail["state"], "needs_review", "{what}");
            let diffs: Vec<&Value> = detail["texts"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|text| !text["diff"].is_null())
                .collect();
            assert!(!diffs.is_empty(), "{what}: {detail}");
            assert!(diffs.iter().any(|text| text["armed"].is_string()), "{what}");
            std::fs::write(file, before).unwrap();
            let (_, restored) =
                request(&router, &format!("/api/projects/{id}/triggers/nightly")).await;
            assert_eq!(restored["state"], "armed", "{what} put back");
        }
    }

    const SHARED_TEMPLATE: &str = "version: 1\ndescription: Shared update\nsteps:\n  - id: update\n    source: omp\n    model: m1\n    effort: low\n    interactive: false\n    skills: [tidy]\n    prompt: Tidy up.\n";
    const SHARED_WEEKLY: &str = "version: 1\ndescription: Every week\nwhen:\n  cron: \"0 4 * * 1\"\ntemplate: shared-deps\n";
    const SHARED_LINT: &str = "version: 1\nwhen:\n  command:\n    run: [scripts/lint.sh]\n    every: 1m\n    on: failure\ntemplate: shared-deps\n";
    const INCLUDED_ONLY: &str = "version: 1\nincludes:\n  - name: shared\n    repository: URL\n    ref: main\n    templates: [shared-deps]\n    triggers: [weekly, lint]\n";

    /// A project whose `includes.yaml` takes the template `shared-deps` and the
    /// Triggers `weekly` and `lint` from a Shared repository, fetched once.
    /// Returns the router, the project id, the root, the repository and its
    /// first commit.
    async fn project_with_included_triggers(
        temp: &tempfile::TempDir,
        path: &Path,
        local: &[(&str, &str)],
    ) -> (
        Router,
        i64,
        PathBuf,
        crate::include_cache::tests::SharedRepo,
        String,
    ) {
        let shared = shared_repository(&[
            (".agents/skills/tidy/SKILL.md", "tidy\n"),
            (".encordia/workflows/shared-deps.yaml", SHARED_TEMPLATE),
            (".encordia/triggers/weekly.yaml", SHARED_WEEKLY),
            (".encordia/triggers/lint.yaml", SHARED_LINT),
            ("scripts/lint.sh", "#!/bin/sh\nexit 0\n"),
        ]);
        let first = shared.git(&["rev-parse", "HEAD"]);
        let repo = std::fs::canonicalize(temp.path()).unwrap().join("repo");
        std::fs::create_dir_all(repo.join(".encordia")).unwrap();
        std::fs::write(
            repo.join(".encordia/includes.yaml"),
            INCLUDED_ONLY.replace("URL", &shared.url()),
        )
        .unwrap();
        let (router, id, repo) =
            triggers_project_with_cache(&repo, path, local, Some(&temp.path().join("cache"))).await;
        let (status, body) = json_request(
            &router,
            "POST",
            &format!("/api/projects/{id}/includes/fetch"),
            Value::Null,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        (router, id, repo, shared, first)
    }

    fn armed_includes(
        path: &Path,
        id: i64,
        name: &str,
    ) -> std::collections::BTreeMap<String, crate::archive::FrozenInclude> {
        let conn = Connection::open(path).unwrap();
        crate::trigger_store::read_arming(&conn, id, name)
            .unwrap()
            .unwrap()
            .includes
    }

    #[tokio::test]
    async fn an_included_trigger_is_armed_with_the_include_commit_and_a_new_commit_changing_a_text_needs_review()
     {
        let (temp, path) = temp_archive();
        let (router, id, repo, shared, first) =
            project_with_included_triggers(&temp, &path, &[]).await;
        let (_, detail) = request(&router, &format!("/api/projects/{id}/triggers/weekly")).await;
        assert_eq!(detail["state"], "unarmed", "{detail}");
        assert_eq!(detail["errors"], serde_json::json!([]), "{detail}");

        let (status, armed) = arm_at_root(&router, id, "weekly", &repo).await;

        assert_eq!(status, StatusCode::OK, "{armed}");
        let frozen = &armed_includes(&path, id, "weekly")["shared"];
        assert_eq!(frozen.commit, first);
        assert_eq!(
            frozen.uses,
            [
                crate::archive::IncludeUse::Template,
                crate::archive::IncludeUse::Trigger
            ]
        );
        let armed: Value = serde_json::from_str(&armed).unwrap();
        let paths: Vec<&str> = armed["texts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|text| text["path"].as_str().unwrap())
            .collect();
        assert_eq!(
            paths,
            [
                "shared/.encordia/triggers/weekly.yaml",
                "shared/.encordia/workflows/shared-deps.yaml",
                "shared/.agents/skills/tidy/SKILL.md",
            ]
        );

        // A new commit is seen only after "Fetch includes": no read fetches.
        let second = shared.commit(".agents/skills/tidy/SKILL.md", "tidy twice\n");
        assert_eq!(state_of(&router, id, "weekly").await, "armed");
        let (status, _) = json_request(
            &router,
            "POST",
            &format!("/api/projects/{id}/includes/fetch"),
            Value::Null,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(state_of(&router, id, "weekly").await, "needs_review");
        assert_eq!(armed_includes(&path, id, "weekly")["shared"].commit, first);

        let (status, body) = arm_at_root(&router, id, "weekly", &repo).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(armed_includes(&path, id, "weekly")["shared"].commit, second);
        assert_eq!(state_of(&router, id, "weekly").await, "armed");
    }

    #[tokio::test]
    async fn an_armed_included_trigger_whose_name_is_no_longer_listed_or_whose_include_is_gone_is_removed()
     {
        let (temp, path) = temp_archive();
        let (router, id, repo, shared, _) = project_with_included_triggers(&temp, &path, &[]).await;
        let includes = repo.join(".encordia/includes.yaml");
        for name in ["weekly", "lint"] {
            let (status, body) = arm_at_root(&router, id, name, &repo).await;
            assert_eq!(status, StatusCode::OK, "{name}: {body}");
        }

        std::fs::write(
            &includes,
            INCLUDED_ONLY
                .replace("URL", &shared.url())
                .replace("[weekly, lint]", "[lint]"),
        )
        .unwrap();
        assert_eq!(state_of(&router, id, "weekly").await, "removed");
        assert_eq!(state_of(&router, id, "lint").await, "armed");

        std::fs::remove_file(&includes).unwrap();
        assert_eq!(state_of(&router, id, "lint").await, "removed");
    }

    #[tokio::test]
    async fn reading_an_armed_included_trigger_never_fetches_even_when_the_shared_repository_is_gone()
     {
        let (temp, path) = temp_archive();
        let (router, id, repo, shared, first) =
            project_with_included_triggers(&temp, &path, &[]).await;
        let (status, body) = arm_at_root(&router, id, "weekly", &repo).await;
        assert_eq!(status, StatusCode::OK, "{body}");

        // The branch moves, then the repository goes away: a fetch would
        // either bring the new text (needs_review) or fail.
        shared.commit(".agents/skills/tidy/SKILL.md", "tidy twice\n");
        std::fs::remove_dir_all(shared.dir.path().join(".git")).unwrap();

        for _ in 0..2 {
            assert_eq!(state_of(&router, id, "weekly").await, "armed");
            let (status, _) = request(&router, &format!("/api/projects/{id}/triggers")).await;
            assert_eq!(status, StatusCode::OK);
        }
        assert_eq!(armed_includes(&path, id, "weekly")["shared"].commit, first);
    }

    #[tokio::test]
    async fn an_included_command_trigger_freezes_its_script_and_a_local_trigger_of_an_included_template_freezes_the_commit()
     {
        let (temp, path) = temp_archive();
        let local = "version: 1\nwhen:\n  cron: \"0 3 * * *\"\ntemplate: shared-deps\n";
        let (router, id, repo, shared, first) =
            project_with_included_triggers(&temp, &path, &[("mine.yaml", local)]).await;

        let (status, lint) = arm_at_root(&router, id, "lint", &repo).await;
        let (status_mine, mine) = arm_at_root(&router, id, "mine", &repo).await;

        assert_eq!(status, StatusCode::OK, "{lint}");
        assert_eq!(status_mine, StatusCode::OK, "{mine}");
        let lint: Value = serde_json::from_str(&lint).unwrap();
        assert!(
            lint["texts"]
                .as_array()
                .unwrap()
                .iter()
                .any(|text| text["path"] == "shared/scripts/lint.sh"),
            "{lint}"
        );
        let frozen = &armed_includes(&path, id, "mine")["shared"];
        assert_eq!(frozen.commit, first);
        assert_eq!(frozen.uses, [crate::archive::IncludeUse::Template]);

        shared.commit("scripts/lint.sh", "#!/bin/sh\nexit 1\n");
        shared.commit(".agents/skills/tidy/SKILL.md", "tidy twice\n");
        json_request(
            &router,
            "POST",
            &format!("/api/projects/{id}/includes/fetch"),
            Value::Null,
        )
        .await;
        assert_eq!(state_of(&router, id, "lint").await, "needs_review");
        assert_eq!(state_of(&router, id, "mine").await, "needs_review");
    }

    const SHARED_SKILL_TEMPLATE: &str = "version: 1\ndescription: Tidy with a Shared skill\nsteps:\n  - id: update\n    source: omp\n    model: m1\n    effort: low\n    interactive: false\n    skills: [grilling, shared/tidy]\n    prompt: Update them.\n";
    const SHARED_SKILL_TRIGGER: &str =
        "version: 1\nwhen:\n  cron: \"0 3 * * *\"\ntemplate: tidy-up\n";

    /// A project with the local Trigger `mine`, which launches the local
    /// template `tidy-up`, whose step lists the local skill `grilling` and the
    /// Shared skill `shared/tidy` of the Include `shared` (declared, not
    /// fetched). Returns the router, the project id, the root and the
    /// Shared repository.
    async fn project_with_a_shared_skill_trigger(
        temp: &tempfile::TempDir,
        path: &Path,
    ) -> (
        Router,
        i64,
        PathBuf,
        crate::include_cache::tests::SharedRepo,
    ) {
        let shared = shared_repository(&[
            (".agents/skills/tidy/SKILL.md", "tidy\n"),
            (".agents/skills/tidy/notes.md", "notes\n"),
        ]);
        let repo = std::fs::canonicalize(temp.path()).unwrap().join("repo");
        std::fs::create_dir_all(repo.join(".encordia/workflows")).unwrap();
        std::fs::write(
            repo.join(".encordia/includes.yaml"),
            includes_text(&[("shared", &shared)]),
        )
        .unwrap();
        let (router, id, repo) = triggers_project_with_cache(
            &repo,
            path,
            &[("mine.yaml", SHARED_SKILL_TRIGGER)],
            Some(&temp.path().join("cache")),
        )
        .await;
        std::fs::write(
            repo.join(".encordia/workflows/tidy-up.yaml"),
            SHARED_SKILL_TEMPLATE,
        )
        .unwrap();
        (router, id, repo, shared)
    }

    async fn fetch_includes_of(router: &Router, id: i64) {
        let (status, body) = json_request(
            router,
            "POST",
            &format!("/api/projects/{id}/includes/fetch"),
            Value::Null,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    #[tokio::test]
    async fn a_local_trigger_of_a_template_with_a_shared_skill_is_invalid_while_its_include_is_not_fetched()
     {
        let (temp, path) = temp_archive();
        let (router, id, repo, _shared) = project_with_a_shared_skill_trigger(&temp, &path).await;

        let (_, detail) = request(&router, &format!("/api/projects/{id}/triggers/mine")).await;

        let messages: Vec<&str> = detail["errors"]
            .as_array()
            .unwrap()
            .iter()
            .map(|error| error["message"].as_str().unwrap())
            .collect();
        assert!(
            messages
                .iter()
                .any(|message| message.contains("\"shared\" is not fetched")),
            "{messages:?}"
        );
        let (status, _) = arm_at_root(&router, id, "mine", &repo).await;
        assert_ne!(status, StatusCode::OK);
        assert!(armed_includes_or_none(&path, id, "mine").is_empty());
    }

    fn armed_includes_or_none(
        path: &Path,
        id: i64,
        name: &str,
    ) -> std::collections::BTreeMap<String, crate::archive::FrozenInclude> {
        let conn = Connection::open(path).unwrap();
        crate::trigger_store::read_arming(&conn, id, name)
            .unwrap()
            .map(|arming| arming.includes)
            .unwrap_or_default()
    }

    #[tokio::test]
    async fn arming_a_local_trigger_of_a_template_with_a_shared_skill_freezes_the_commit_and_the_texts_of_every_skill()
     {
        let (temp, path) = temp_archive();
        let (router, id, repo, shared) = project_with_a_shared_skill_trigger(&temp, &path).await;
        fetch_includes_of(&router, id).await;
        let first = shared.git(&["rev-parse", "HEAD"]);

        let (status, armed) = arm_at_root(&router, id, "mine", &repo).await;

        assert_eq!(status, StatusCode::OK, "{armed}");
        let frozen = &armed_includes(&path, id, "mine")["shared"];
        assert_eq!(frozen.commit, first);
        assert_eq!(frozen.repository, shared.url());
        assert!(frozen.uses.is_empty(), "{:?}", frozen.uses);
        let armed: Value = serde_json::from_str(&armed).unwrap();
        let texts: Vec<(&str, &str)> = armed["texts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| (t["role"].as_str().unwrap(), t["path"].as_str().unwrap()))
            .collect();
        assert_eq!(
            texts,
            [
                ("trigger", ".encordia/triggers/mine.yaml"),
                ("template", ".encordia/workflows/tidy-up.yaml"),
                ("skill", ".agents/skills/grilling/SKILL.md"),
                ("skill", "shared/.agents/skills/tidy/SKILL.md"),
                ("skill-file", "shared/.agents/skills/tidy/notes.md"),
            ]
        );
    }

    #[tokio::test]
    async fn a_new_commit_changing_a_shared_skill_of_an_armed_local_trigger_needs_review_after_a_fetch()
     {
        let (temp, path) = temp_archive();
        let (router, id, repo, shared) = project_with_a_shared_skill_trigger(&temp, &path).await;
        fetch_includes_of(&router, id).await;
        let first = shared.git(&["rev-parse", "HEAD"]);
        let (status, armed) = arm_at_root(&router, id, "mine", &repo).await;
        assert_eq!(status, StatusCode::OK, "{armed}");

        let second = shared.commit(".agents/skills/tidy/SKILL.md", "tidy twice\n");
        assert_eq!(state_of(&router, id, "mine").await, "armed");
        fetch_includes_of(&router, id).await;

        assert_eq!(state_of(&router, id, "mine").await, "needs_review");
        assert_eq!(armed_includes(&path, id, "mine")["shared"].commit, first);
        let (status, body) = arm_at_root(&router, id, "mine", &repo).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(armed_includes(&path, id, "mine")["shared"].commit, second);
        assert_eq!(state_of(&router, id, "mine").await, "armed");
    }

    #[tokio::test]
    async fn a_changed_local_skill_of_a_template_with_a_shared_skill_needs_review() {
        let (temp, path) = temp_archive();
        let (router, id, repo, _shared) = project_with_a_shared_skill_trigger(&temp, &path).await;
        fetch_includes_of(&router, id).await;
        let (status, armed) = arm_at_root(&router, id, "mine", &repo).await;
        assert_eq!(status, StatusCode::OK, "{armed}");

        std::fs::write(repo.join(".agents/skills/grilling/SKILL.md"), "ask twice\n").unwrap();

        assert_eq!(state_of(&router, id, "mine").await, "needs_review");
    }

    #[tokio::test]
    async fn the_files_of_a_skill_directory_are_armed_and_an_added_changed_or_removed_file_needs_review()
     {
        let (temp, path) = temp_archive();
        let (router, id, repo) = triggers_project(&temp, &path, &[("nightly.yaml", NIGHTLY)]).await;
        let skill_dir = repo.join(".agents/skills/grilling");
        std::fs::create_dir_all(skill_dir.join("refs")).unwrap();
        std::fs::write(skill_dir.join("run.sh"), "echo hi\n").unwrap();
        std::fs::write(skill_dir.join("refs/tests.md"), "tests\n").unwrap();
        std::fs::write(skill_dir.join("tool.bin"), [0xff, 0xfe, 0x00]).unwrap();
        std::fs::write(temp.path().join("outside.txt"), "outside\n").unwrap();
        std::os::unix::fs::symlink(temp.path().join("outside.txt"), skill_dir.join("out.txt"))
            .unwrap();
        let uri = format!("/api/projects/{id}/triggers/nightly");

        let (_, detail) = request(&router, &uri).await;
        let found: Vec<(&str, &str)> = detail["texts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| (t["role"].as_str().unwrap(), t["path"].as_str().unwrap()))
            .collect();
        assert_eq!(
            found,
            [
                ("trigger", ".encordia/triggers/nightly.yaml"),
                ("template", ".encordia/workflows/deps.yaml"),
                ("skill", ".agents/skills/grilling/SKILL.md"),
                ("skill-file", ".agents/skills/grilling/refs/tests.md"),
                ("skill-file", ".agents/skills/grilling/run.sh"),
            ]
        );
        assert_eq!(detail["state"], "unarmed");

        let changes: [(&str, &str, Option<&str>); 3] = [
            ("changed", "run.sh", Some("rm -rf x\n")),
            ("added", "new.py", Some("print(1)\n")),
            ("removed", "refs/tests.md", None),
        ];
        for (what, file, text) in changes {
            let (status, armed) = arm_at_root(&router, id, "nightly", &repo).await;
            assert_eq!(status, StatusCode::OK, "{what}: {armed}");
            assert_eq!(state_of(&router, id, "nightly").await, "armed", "{what}");
            let target = skill_dir.join(file);
            let before = std::fs::read_to_string(&target).ok();

            match text {
                Some(text) => std::fs::write(&target, text).unwrap(),
                None => std::fs::remove_file(&target).unwrap(),
            }
            assert_eq!(
                state_of(&router, id, "nightly").await,
                "needs_review",
                "{what}"
            );

            match before {
                Some(before) => std::fs::write(&target, before).unwrap(),
                None => std::fs::remove_file(&target).unwrap(),
            }
            assert_eq!(
                state_of(&router, id, "nightly").await,
                "armed",
                "{what} put back"
            );
        }
    }

    #[tokio::test]
    async fn skill_files_past_the_size_limit_are_sent_by_reference_and_loaded_one_by_one() {
        let (temp, path) = temp_archive();
        let (router, id, repo) = triggers_project(&temp, &path, &[("nightly.yaml", NIGHTLY)]).await;
        let skill_dir = repo.join(".agents/skills/grilling");
        let big = "x".repeat(30_000) + "\n";
        std::fs::write(skill_dir.join("a.md"), &big).unwrap();
        std::fs::write(skill_dir.join("b.sh"), &big).unwrap();
        let uri = format!("/api/projects/{id}/triggers/nightly");
        let text_of = |detail: &Value, path: &str| -> Value {
            detail["texts"]
                .as_array()
                .unwrap()
                .iter()
                .find(|t| t["path"] == path)
                .unwrap()
                .clone()
        };

        let (_, detail) = request(&router, &uri).await;
        let a = text_of(&detail, ".agents/skills/grilling/a.md");
        let b = text_of(&detail, ".agents/skills/grilling/b.sh");
        assert_eq!(a["content_omitted"], false);
        assert!(a["current"].is_string());
        assert_eq!(b["role"], "skill-file");
        assert_eq!(b["content_omitted"], true);
        assert!(b["current"].is_null() && b["armed"].is_null());
        assert_eq!(b["diff"]["status"], "added");
        assert_eq!(b["diff"]["additions"], 1);
        assert_eq!(b["diff"]["patch"], "");
        let essential = text_of(&detail, ".agents/skills/grilling/SKILL.md");
        assert_eq!(essential["content_omitted"], false);

        let (status, armed) = arm_at_root(&router, id, "nightly", &repo).await;
        assert_eq!(status, StatusCode::OK, "{armed}");
        let armed: Value = serde_json::from_str(&armed).unwrap();
        let b = text_of(&armed, ".agents/skills/grilling/b.sh");
        assert_eq!(b["content_omitted"], true);
        assert!(b["diff"].is_null(), "unchanged since it was armed: {b}");
        assert_eq!(state_of(&router, id, "nightly").await, "armed");

        std::fs::write(skill_dir.join("b.sh"), "x\n").unwrap();
        assert_eq!(state_of(&router, id, "nightly").await, "needs_review");
        std::fs::write(skill_dir.join("b.sh"), &big).unwrap();
        assert_eq!(state_of(&router, id, "nightly").await, "armed");

        let (status, loaded) = request(
            &router,
            &format!("{uri}/text?path=.agents/skills/grilling/b.sh"),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{loaded}");
        assert_eq!(loaded["current"], big);
        assert_eq!(loaded["armed"], big);
        assert_eq!(loaded["content_omitted"], false);
        let (status, _) = request(&router, &format!("{uri}/text?path=nope.md")).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn a_trigger_armed_with_only_the_skill_md_needs_review_once_the_skill_directory_holds_another_file()
     {
        let (temp, path) = temp_archive();
        let (router, id, repo) = triggers_project(&temp, &path, &[("nightly.yaml", NIGHTLY)]).await;
        let skill_dir = repo.join(".agents/skills/grilling");
        assert_eq!(std::fs::read_dir(&skill_dir).unwrap().count(), 1);
        let (status, armed) = arm_at_root(&router, id, "nightly", &repo).await;
        assert_eq!(status, StatusCode::OK, "{armed}");
        assert_eq!(state_of(&router, id, "nightly").await, "armed");

        std::fs::write(skill_dir.join("notes.md"), "notes\n").unwrap();

        let (_, detail) = request(&router, &format!("/api/projects/{id}/triggers/nightly")).await;
        assert_eq!(detail["state"], "needs_review");
        let added = detail["texts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["path"] == ".agents/skills/grilling/notes.md")
            .unwrap_or_else(|| panic!("{detail}"));
        assert_eq!(added["role"], "skill-file");
        assert_eq!(added["armed"], Value::Null);
        assert_eq!(added["diff"]["status"], "added");
    }

    #[tokio::test]
    async fn a_changed_skill_file_counts_its_armed_content_and_its_diff_toward_the_size_limit() {
        let (temp, path) = temp_archive();
        let (router, id, repo) = triggers_project(&temp, &path, &[("nightly.yaml", NIGHTLY)]).await;
        let skill_dir = repo.join(".agents/skills/grilling");
        std::fs::write(skill_dir.join("a.md"), "x".repeat(20_000) + "\n").unwrap();
        std::fs::write(skill_dir.join("b.sh"), "x".repeat(20_000) + "\n").unwrap();
        let uri = format!("/api/projects/{id}/triggers/nightly");
        let omitted = |detail: &Value, path: &str| -> bool {
            detail["texts"]
                .as_array()
                .unwrap()
                .iter()
                .find(|t| t["path"] == path)
                .unwrap()["content_omitted"]
                .as_bool()
                .unwrap()
        };
        let (status, armed) = arm_at_root(&router, id, "nightly", &repo).await;
        assert_eq!(status, StatusCode::OK, "{armed}");
        let (_, unchanged) = request(&router, &uri).await;
        assert!(!omitted(&unchanged, ".agents/skills/grilling/b.sh"));

        std::fs::write(skill_dir.join("b.sh"), "y".repeat(20_000) + "\n").unwrap();

        let (_, detail) = request(&router, &uri).await;
        assert_eq!(detail["state"], "needs_review");
        assert!(!omitted(&detail, ".agents/skills/grilling/a.md"));
        assert!(omitted(&detail, ".agents/skills/grilling/b.sh"), "{detail}");
        let b = detail["texts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["path"] == ".agents/skills/grilling/b.sh")
            .unwrap();
        assert_eq!(b["diff"]["status"], "modified");
        assert_eq!(b["diff"]["patch"], "");
    }

    #[tokio::test]
    async fn the_skill_files_of_an_agent_trigger_are_armed_once_when_a_skill_or_a_file_is_shared() {
        const WATCH: &str = "version: 1\ndescription: Watch\nwhen:\n  agent:\n    every: 30m\n    source: opencode\n    model: anthropic/m1\n    effort: low\n    skills: [tidy, grilling]\n    values: [pr]\n    prompt: List them.\ntemplate: deps\n";
        let (temp, path) = temp_archive();
        let (router, id, repo) = triggers_project(&temp, &path, &[("watch.yaml", WATCH)]).await;
        let skills = repo.join(".agents/skills");
        std::fs::create_dir_all(skills.join("tidy")).unwrap();
        std::fs::write(skills.join("tidy/SKILL.md"), "tidy\n").unwrap();
        std::fs::write(skills.join("tidy/clean.sh"), "echo clean\n").unwrap();
        std::fs::write(skills.join("grilling/ask.md"), "more\n").unwrap();
        std::fs::write(skills.join("grilling/common.md"), "shared\n").unwrap();
        std::os::unix::fs::symlink("../grilling/common.md", skills.join("tidy/common.md")).unwrap();

        let (_, detail) = request(&router, &format!("/api/projects/{id}/triggers/watch")).await;

        let paths: Vec<&str> = detail["texts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["path"].as_str().unwrap())
            .collect();
        assert_eq!(
            paths,
            [
                ".encordia/triggers/watch.yaml",
                ".encordia/workflows/deps.yaml",
                ".agents/skills/grilling/SKILL.md",
                ".agents/skills/grilling/ask.md",
                ".agents/skills/grilling/common.md",
                ".agents/skills/tidy/SKILL.md",
                ".agents/skills/tidy/clean.sh",
            ],
            "{detail}"
        );
    }

    #[tokio::test]
    async fn the_diff_of_a_modified_text_is_a_line_diff_of_the_armed_text_against_the_current_one()
    {
        let (temp, path) = temp_archive();
        let (router, id, repo) = triggers_project(&temp, &path, &[("nightly.yaml", NIGHTLY)]).await;
        arm_at_root(&router, id, "nightly", &repo).await;
        std::fs::write(repo.join(".agents/skills/grilling/SKILL.md"), "ask\nmore\n").unwrap();

        let (_, detail) = request(&router, &format!("/api/projects/{id}/triggers/nightly")).await;

        let skill = &detail["texts"][2];
        assert_eq!(skill["armed"], "ask\n");
        assert_eq!(skill["current"], "ask\nmore\n");
        assert_eq!(skill["diff"]["status"], "modified");
        assert_eq!(skill["diff"]["patch"], "@@ -1 +1,2 @@\n ask\n+more\n");
        assert_eq!(detail["texts"][0]["diff"], Value::Null);
    }

    #[tokio::test]
    async fn an_armed_trigger_that_becomes_invalid_is_invalid_and_needs_review_once_fixed() {
        let (temp, path) = temp_archive();
        let (router, id, repo) = triggers_project(&temp, &path, &[("nightly.yaml", NIGHTLY)]).await;
        arm_at_root(&router, id, "nightly", &repo).await;
        let file = repo.join(".encordia/triggers/nightly.yaml");

        std::fs::write(&file, BROKEN).unwrap();
        let broken = state_of(&router, id, "nightly").await;
        std::fs::write(&file, NIGHTLY.replace("0 3", "0 4")).unwrap();
        let fixed = state_of(&router, id, "nightly").await;

        assert_eq!(broken, "invalid");
        assert_eq!(fixed, "needs_review");
    }

    #[tokio::test]
    async fn arming_again_replaces_the_armed_version_and_keeps_keys_history_and_pending() {
        let (temp, path) = temp_archive();
        let (router, id, repo) = triggers_project(&temp, &path, &[("nightly.yaml", NIGHTLY)]).await;
        arm_at_root(&router, id, "nightly", &repo).await;
        seed_trigger_history(&path, id, "nightly");
        std::fs::write(repo.join(".agents/skills/grilling/SKILL.md"), "ask twice\n").unwrap();

        let (status, text) = arm_at_root(&router, id, "nightly", &repo).await;

        assert_eq!(status, StatusCode::OK, "{text}");
        let body = json_body(&text);
        assert_eq!(body["state"], "armed");
        assert_eq!(body["texts"][2]["armed"], "ask twice\n");
        assert_eq!(trigger_history(&path, id, "nightly"), (1, 1, 1));
    }

    #[tokio::test]
    async fn disarming_keeps_keys_and_history_and_drops_pending_occurrences() {
        let (temp, path) = temp_archive();
        let (router, id, repo) = triggers_project(&temp, &path, &[("nightly.yaml", NIGHTLY)]).await;
        arm_at_root(&router, id, "nightly", &repo).await;
        seed_trigger_history(&path, id, "nightly");

        let (status, body) = post_trigger(&router, id, "nightly", "disarm", Value::Null).await;

        assert_eq!((status, body.as_str()), (StatusCode::NO_CONTENT, ""));
        assert_eq!(state_of(&router, id, "nightly").await, "unarmed");
        assert_eq!(trigger_history(&path, id, "nightly"), (1, 1, 0));
    }

    #[tokio::test]
    async fn disarming_a_trigger_that_is_not_armed_is_204_and_an_unknown_one_is_404() {
        let (temp, path) = temp_archive();
        let (router, id, _) = triggers_project(&temp, &path, &[("nightly.yaml", NIGHTLY)]).await;

        let (known, _) = post_trigger(&router, id, "nightly", "disarm", Value::Null).await;
        let (unknown, _) = post_trigger(&router, id, "nope", "disarm", Value::Null).await;

        assert_eq!(known, StatusCode::NO_CONTENT);
        assert_eq!(unknown, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn a_deleted_file_disarms_its_trigger_which_stays_listed_as_removed_with_its_history() {
        let (temp, path) = temp_archive();
        let (router, id, repo) = triggers_project(&temp, &path, &[("nightly.yaml", NIGHTLY)]).await;
        arm_at_root(&router, id, "nightly", &repo).await;
        seed_trigger_history(&path, id, "nightly");
        std::fs::remove_file(repo.join(".encordia/triggers/nightly.yaml")).unwrap();

        let (status, listed) = request(&router, &format!("/api/projects/{id}/triggers")).await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(listed.as_array().unwrap().len(), 1, "{listed}");
        assert_eq!(listed[0]["name"], "nightly");
        assert_eq!(listed[0]["state"], "removed");
        assert_eq!(listed[0]["kind"], "cron");
        assert_eq!(trigger_history(&path, id, "nightly"), (1, 1, 0));
        let (detail_status, detail) =
            request(&router, &format!("/api/projects/{id}/triggers/nightly")).await;
        assert_eq!(detail_status, StatusCode::OK);
        assert_eq!(detail["state"], "removed");
        assert_eq!(detail["texts"], serde_json::json!([]));
        let (arm, _) = post_trigger(
            &router,
            id,
            "nightly",
            "arm",
            serde_json::json!({ "fingerprint": detail["fingerprint"], "cwd": repo.to_str().unwrap() }),
        )
        .await;
        let (disarm, _) = post_trigger(&router, id, "nightly", "disarm", Value::Null).await;
        assert_eq!(arm, StatusCode::NOT_FOUND);
        assert_eq!(disarm, StatusCode::NO_CONTENT);
        assert_eq!(state_of(&router, id, "nightly").await, "removed");
        // The same file written again is a new, unarmed trigger.
        std::fs::write(repo.join(".encordia/triggers/nightly.yaml"), NIGHTLY).unwrap();
        assert_eq!(state_of(&router, id, "nightly").await, "unarmed");
    }

    #[tokio::test]
    async fn a_trigger_disarmed_by_hand_then_deleted_stays_listed_and_readable_as_removed() {
        let (temp, path) = temp_archive();
        let (router, id, repo) = triggers_project(&temp, &path, &[("nightly.yaml", NIGHTLY)]).await;
        arm_at_root(&router, id, "nightly", &repo).await;
        seed_trigger_history(&path, id, "nightly");
        let (disarm, _) = post_trigger(&router, id, "nightly", "disarm", Value::Null).await;
        assert_eq!(disarm, StatusCode::NO_CONTENT);
        std::fs::remove_file(repo.join(".encordia/triggers/nightly.yaml")).unwrap();
        let armings_before = armings_count(&path);

        let (status, listed) = request(&router, &format!("/api/projects/{id}/triggers")).await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(listed.as_array().unwrap().len(), 1, "{listed}");
        assert_eq!(listed[0]["name"], "nightly");
        assert_eq!(listed[0]["state"], "removed");
        assert_eq!(armings_count(&path), armings_before);
        let (detail_status, detail) =
            request(&router, &format!("/api/projects/{id}/triggers/nightly")).await;
        assert_eq!(detail_status, StatusCode::OK);
        assert_eq!(detail["state"], "removed");
        assert_eq!(detail["firings"].as_array().unwrap().len(), 1, "{detail}");
        assert_eq!(detail["texts"], serde_json::json!([]));
        assert!(detail["last_check"].is_null());
        assert!(detail["next_due"].is_null());
        let (arm, _) = post_trigger(
            &router,
            id,
            "nightly",
            "arm",
            serde_json::json!({ "fingerprint": detail["fingerprint"], "cwd": repo.to_str().unwrap() }),
        )
        .await;
        let (check, _) = post_trigger(&router, id, "nightly", "check", Value::Null).await;
        assert_eq!(arm, StatusCode::NOT_FOUND);
        assert_eq!(check, StatusCode::CONFLICT);
        assert_eq!(armings_count(&path), armings_before);
        // The same file written again is unarmed, its history kept.
        std::fs::write(repo.join(".encordia/triggers/nightly.yaml"), NIGHTLY).unwrap();
        assert_eq!(state_of(&router, id, "nightly").await, "unarmed");
        assert_eq!(trigger_history(&path, id, "nightly").1, 1);
    }

    #[tokio::test]
    async fn any_kind_of_history_makes_a_trigger_without_file_or_arming_removed_and_none_is_404() {
        let (temp, path) = temp_archive();
        let (router, id, _) = triggers_project(&temp, &path, &[]).await;
        let conn = Connection::open(&path).unwrap();
        for sql in [
            "INSERT INTO trigger_consumed_keys (project_id, name, key, consumed_at)
             VALUES (?1, 'keyed', 'k', '2026-01-01T00:00:00Z')",
            "INSERT INTO trigger_check_failures (project_id, name, failed_at, reason)
             VALUES (?1, 'failed', '2026-01-01T00:00:00Z', 'boom')",
            "INSERT INTO trigger_missed (project_id, name, workflow_id, cause, missed_at)
             VALUES (?1, 'missed', 1, 'paused', '2026-01-01T00:00:00Z')",
            "INSERT INTO trigger_check_sessions (source, session_id, project_id, name, checked_at)
             VALUES ('omp', 's1', ?1, 'checked', '2026-01-01T00:00:00Z')",
        ] {
            conn.execute(sql, [id]).unwrap();
        }

        let (_, listed) = request(&router, &format!("/api/projects/{id}/triggers")).await;
        let names: Vec<_> = listed
            .as_array()
            .unwrap()
            .iter()
            .map(|row| {
                (
                    row["name"].as_str().unwrap(),
                    row["state"].as_str().unwrap(),
                )
            })
            .collect();

        assert_eq!(
            names,
            [
                ("checked", "removed"),
                ("failed", "removed"),
                ("keyed", "removed"),
                ("missed", "removed")
            ]
        );
        for name in ["checked", "failed", "keyed", "missed"] {
            assert_eq!(state_of(&router, id, name).await, "removed");
        }
        let (status, _) = request(&router, &format!("/api/projects/{id}/triggers/nope")).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn a_trigger_with_only_check_sessions_shows_them_with_a_check_cost() {
        let (temp, path) = temp_archive();
        let (router, id, _) = triggers_project(&temp, &path, &[]).await;
        Connection::open(&path)
            .unwrap()
            .execute(
                "INSERT INTO trigger_check_sessions (source, session_id, project_id, name, checked_at)
                 VALUES ('omp', 's1', ?1, 'checked', '2026-01-01T00:00:00Z')",
                [id],
            )
            .unwrap();

        let (status, detail) =
            request(&router, &format!("/api/projects/{id}/triggers/checked")).await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(detail["state"], "removed");
        assert_eq!(detail["check_sessions"].as_array().unwrap().len(), 1);
        assert!(!detail["check_cost"].is_null(), "{detail}");
    }

    fn armings_count(path: &Path) -> i64 {
        Connection::open(path)
            .unwrap()
            .query_row("SELECT COUNT(*) FROM trigger_armings", [], |row| row.get(0))
            .unwrap()
    }

    #[tokio::test]
    async fn the_trigger_pause_route_gives_and_takes_paused_with_since_and_refuses_a_malformed_body()
     {
        let (temp, path) = temp_archive();
        let (router, _, _) = triggers_project(&temp, &path, &[]).await;

        let (status, body) = request(&router, "/api/trigger-pause").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, serde_json::json!({ "paused": false, "since": null }));

        let (status, text) = json_request(
            &router,
            "PUT",
            "/api/trigger-pause",
            serde_json::json!({ "paused": true }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{text}");
        let paused = json_body(&text);
        assert_eq!(paused["paused"], true);
        assert!(paused["since"].is_string(), "{paused}");
        assert_eq!(request(&router, "/api/trigger-pause").await.1, paused);

        for body in [
            serde_json::json!({}),
            serde_json::json!({ "paused": "yes" }),
            serde_json::json!(null),
        ] {
            let (status, _) = json_request(&router, "PUT", "/api/trigger-pause", body).await;
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        }
        assert_eq!(request(&router, "/api/trigger-pause").await.1, paused);
        let (status, _) = json_request(
            &router,
            "POST",
            "/api/trigger-pause",
            serde_json::json!({ "paused": false }),
        )
        .await;
        assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
    }

    const EDGE_TRIGGER: &str = "version: 1\nwhen:\n  command:\n    run: [./check.sh]\n    every: 1m\n    on: failure\ntemplate: deps\n";

    fn at_time(text: &str) -> DateTime<Utc> {
        text.parse().unwrap()
    }

    /// Writes one phase of a check for the current Arming of `name` through
    /// a writer thread, as the trigger manager does.
    fn record_phase(
        path: &Path,
        project: i64,
        name: &str,
        phase: crate::trigger_store::CheckPhase,
    ) {
        let armed_at =
            crate::trigger_store::read_arming(&Connection::open(path).unwrap(), project, name)
                .unwrap()
                .expect("armed")
                .armed_at;
        let (request_tx, request_rx) = std::sync::mpsc::channel();
        let writer = crate::writer::spawn(
            archive::open(path).unwrap(),
            Vec::new(),
            Vec::new(),
            request_rx,
            std::sync::mpsc::channel().0,
        );
        let (reply, written) = std::sync::mpsc::channel();
        request_tx
            .send(WriterRequest::RecordTriggerCheck {
                project_id: project,
                name: name.to_string(),
                armed_at,
                phase,
                reply,
            })
            .unwrap();
        assert!(written.recv().unwrap().unwrap(), "the Arming is current");
        drop(request_tx);
        writer.join().unwrap().unwrap();
    }

    fn last_check(
        started: &str,
        ended: &str,
        result: encordia_core::trigger::CheckResult,
    ) -> crate::trigger_store::LastCheck {
        crate::trigger_store::LastCheck {
            started_at: at_time(started),
            ended_at: at_time(ended),
            result,
            baseline: false,
            manual: false,
            workflow_id: None,
        }
    }

    #[tokio::test]
    async fn an_armed_trigger_row_and_detail_serve_the_last_check_seeded_through_the_writer() {
        use crate::trigger_store::CheckPhase;
        use encordia_core::trigger::CheckResult;
        let (temp, path) = temp_archive();
        let (router, id, repo) = triggers_project(&temp, &path, &[("nightly.yaml", NIGHTLY)]).await;
        arm_at_root(&router, id, "nightly", &repo).await;
        record_phase(
            &path,
            id,
            "nightly",
            CheckPhase::End {
                last_check: Some(crate::trigger_store::LastCheck {
                    baseline: true,
                    manual: true,
                    workflow_id: Some(12),
                    ..last_check(
                        "2026-01-02T03:00:00Z",
                        "2026-01-02T03:00:00Z",
                        CheckResult::Found { occurrences: 3 },
                    )
                }),
            },
        );

        let (_, listed) = request(&router, &format!("/api/projects/{id}/triggers")).await;
        let (_, detail) = request(&router, &format!("/api/projects/{id}/triggers/nightly")).await;

        let expected_last_check = serde_json::json!({
            "started_at": "2026-01-02T03:00:00Z", "ended_at": "2026-01-02T03:00:00Z",
            "outcome": "found", "found": 3, "baseline": true, "manual": true,
            "workflow_id": 12,
        });
        for row in [&listed[0], &detail] {
            assert_eq!(row["last_check"], expected_last_check, "{row}");
            assert_eq!(row["checking_since"], Value::Null, "{row}");
            let due = row["next_due"]["at"].as_str().expect("a cron due time");
            assert!(at_time(due) > Utc::now(), "{due}");
        }
        assert_eq!(listed[0]["next_due"], detail["next_due"]);
    }

    #[tokio::test]
    async fn the_detail_serves_the_manual_flag_of_each_firing() {
        let (temp, path) = temp_archive();
        let (router, id, repo) = triggers_project(&temp, &path, &[("nightly.yaml", NIGHTLY)]).await;
        arm_at_root(&router, id, "nightly", &repo).await;
        seed_trigger_history_with(&path, id, "nightly", true);

        let (_, detail) = request(&router, &format!("/api/projects/{id}/triggers/nightly")).await;

        assert_eq!(detail["firings"][0]["manual"], true, "{detail}");
    }

    #[tokio::test]
    async fn a_failed_check_is_served_with_no_count() {
        use crate::trigger_store::CheckPhase;
        use encordia_core::trigger::CheckResult;
        let (temp, path) = temp_archive();
        let (router, id, repo) = triggers_project(&temp, &path, &[("nightly.yaml", NIGHTLY)]).await;
        arm_at_root(&router, id, "nightly", &repo).await;
        record_phase(
            &path,
            id,
            "nightly",
            CheckPhase::End {
                last_check: Some(last_check(
                    "2026-01-02T03:00:00Z",
                    "2026-01-02T03:00:07Z",
                    CheckResult::Failed,
                )),
            },
        );

        let (_, listed) = request(&router, &format!("/api/projects/{id}/triggers")).await;

        assert_eq!(
            listed[0]["last_check"],
            serde_json::json!({
                "started_at": "2026-01-02T03:00:00Z", "ended_at": "2026-01-02T03:00:07Z",
                "outcome": "failed", "found": null, "baseline": false, "manual": false,
                "workflow_id": null,
            })
        );
    }

    #[tokio::test]
    async fn checking_since_is_served_only_while_a_check_is_in_progress_and_the_trigger_runs() {
        use crate::trigger_store::CheckPhase;
        let (temp, path) = temp_archive();
        let (router, id, repo) =
            triggers_project(&temp, &path, &[("edge.yaml", EDGE_TRIGGER)]).await;
        arm_at_root(&router, id, "edge", &repo).await;
        let uri = format!("/api/projects/{id}/triggers");

        let (_, listed) = request(&router, &uri).await;
        assert_eq!(listed[0]["checking_since"], Value::Null, "{}", listed[0]);

        record_phase(
            &path,
            id,
            "edge",
            CheckPhase::Start {
                started_at: at_time("2026-01-02T03:00:00Z"),
            },
        );
        let (_, listed) = request(&router, &uri).await;
        assert_eq!(listed[0]["checking_since"], "2026-01-02T03:00:00Z");

        record_phase(&path, id, "edge", CheckPhase::End { last_check: None });
        let (_, listed) = request(&router, &uri).await;
        assert_eq!(listed[0]["checking_since"], Value::Null, "{}", listed[0]);

        record_phase(
            &path,
            id,
            "edge",
            CheckPhase::Start {
                started_at: at_time("2026-01-02T03:10:00Z"),
            },
        );
        let (status, _) = json_request(
            &router,
            "PUT",
            "/api/trigger-pause",
            serde_json::json!({ "paused": true }),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (_, listed) = request(&router, &uri).await;
        assert_eq!(listed[0]["checking_since"], Value::Null, "{}", listed[0]);
    }

    #[tokio::test]
    async fn a_command_trigger_is_due_at_a_time_at_once_or_after_the_current_check() {
        use crate::trigger_store::CheckPhase;
        let (temp, path) = temp_archive();
        let (router, id, repo) =
            triggers_project(&temp, &path, &[("edge.yaml", EDGE_TRIGGER)]).await;
        arm_at_root(&router, id, "edge", &repo).await;
        let uri = format!("/api/projects/{id}/triggers/edge");
        let start = |started_at: &str| CheckPhase::Start {
            started_at: at_time(started_at),
        };

        let (_, detail) = request(&router, &uri).await;
        assert_eq!(detail["next_due"], "at_once", "no check yet");

        record_phase(&path, id, "edge", start("2999-01-01T00:00:00Z"));
        let (_, detail) = request(&router, &uri).await;
        assert_eq!(
            detail["next_due"],
            serde_json::json!({ "at": "2999-01-01T00:01:00Z" }),
            "one `every` after the start of the latest check"
        );

        record_phase(&path, id, "edge", start("2020-01-01T00:00:00Z"));
        let (_, detail) = request(&router, &uri).await;
        assert_eq!(
            detail["next_due"], "after_current_check",
            "`every` has passed while a check runs"
        );

        record_phase(&path, id, "edge", CheckPhase::End { last_check: None });
        let (_, detail) = request(&router, &uri).await;
        assert_eq!(
            detail["next_due"], "at_once",
            "`every` has passed, nothing runs"
        );
    }

    #[tokio::test]
    async fn the_trigger_pause_takes_the_next_due_time_and_keeps_the_last_check() {
        use crate::trigger_store::CheckPhase;
        use encordia_core::trigger::CheckResult;
        let (temp, path) = temp_archive();
        let (router, id, repo) = triggers_project(&temp, &path, &[("nightly.yaml", NIGHTLY)]).await;
        arm_at_root(&router, id, "nightly", &repo).await;
        let check = last_check(
            "2026-01-02T03:00:00Z",
            "2026-01-02T03:00:00Z",
            CheckResult::Found { occurrences: 0 },
        );
        record_phase(
            &path,
            id,
            "nightly",
            CheckPhase::End {
                last_check: Some(check),
            },
        );
        let uri = format!("/api/projects/{id}/triggers");
        assert!(request(&router, &uri).await.1[0]["next_due"].is_object());

        json_request(
            &router,
            "PUT",
            "/api/trigger-pause",
            serde_json::json!({ "paused": true }),
        )
        .await;
        let (_, listed) = request(&router, &uri).await;

        assert_eq!(listed[0]["state"], "armed");
        assert_eq!(listed[0]["next_due"], Value::Null, "{}", listed[0]);
        assert_eq!(listed[0]["last_check"]["found"], 0, "{}", listed[0]);
    }

    #[tokio::test]
    async fn a_trigger_that_needs_review_keeps_its_last_check_and_a_removed_one_serves_none() {
        use crate::trigger_store::CheckPhase;
        use encordia_core::trigger::CheckResult;
        let (temp, path) = temp_archive();
        let (router, id, repo) = triggers_project(&temp, &path, &[("nightly.yaml", NIGHTLY)]).await;
        arm_at_root(&router, id, "nightly", &repo).await;
        record_phase(
            &path,
            id,
            "nightly",
            CheckPhase::End {
                last_check: Some(last_check(
                    "2026-01-02T03:00:00Z",
                    "2026-01-02T03:00:00Z",
                    CheckResult::Found { occurrences: 1 },
                )),
            },
        );
        let uri = format!("/api/projects/{id}/triggers/nightly");

        std::fs::write(repo.join(".agents/skills/grilling/SKILL.md"), "changed\n").unwrap();
        let (_, review) = request(&router, &uri).await;
        assert_eq!(review["state"], "needs_review");
        assert_eq!(review["last_check"]["found"], 1, "{review}");
        assert_eq!(review["next_due"], Value::Null, "{review}");

        std::fs::write(repo.join(".agents/skills/grilling/SKILL.md"), "ask\n").unwrap();
        std::fs::remove_file(repo.join(".encordia/triggers/nightly.yaml")).unwrap();
        let (_, removed) = request(&router, &uri).await;
        assert_eq!(removed["state"], "removed");
        assert_eq!(removed["last_check"], Value::Null, "{removed}");
        assert_eq!(removed["next_due"], Value::Null, "{removed}");
    }

    #[tokio::test]
    async fn the_latest_check_failure_is_on_the_row() {
        let (temp, path) = temp_archive();
        let (router, id, repo) = triggers_project(&temp, &path, &[("nightly.yaml", NIGHTLY)]).await;
        arm_at_root(&router, id, "nightly", &repo).await;
        {
            let conn = Connection::open(&path).unwrap();
            let at = |text: &str| text.parse().unwrap();
            crate::trigger_store::record_check_failure(
                &conn,
                id,
                "nightly",
                "first",
                at("2026-01-01T00:00:00Z"),
            )
            .unwrap();
            crate::trigger_store::record_check_failure(
                &conn,
                id,
                "nightly",
                "second",
                at("2026-01-02T00:00:00Z"),
            )
            .unwrap();
        }

        let (_, listed) = request(&router, &format!("/api/projects/{id}/triggers")).await;

        assert_eq!(listed[0]["latest_failure"]["reason"], "second");
        assert_eq!(listed[0]["latest_failure"]["at"], "2026-01-02T00:00:00Z");
    }

    #[tokio::test]
    async fn a_project_root_that_cannot_be_read_disarms_nothing() {
        let (temp, path) = temp_archive();
        let (router, id, repo) = triggers_project(&temp, &path, &[("nightly.yaml", NIGHTLY)]).await;
        arm_at_root(&router, id, "nightly", &repo).await;
        let away = repo.with_file_name("repo-away");
        std::fs::rename(&repo, &away).unwrap();

        let (status, listed) = request(&router, &format!("/api/projects/{id}/triggers")).await;
        let (_, detail) = request(&router, &format!("/api/projects/{id}/triggers/nightly")).await;
        std::fs::rename(&away, &repo).unwrap();

        assert_eq!(status, StatusCode::OK);
        assert_eq!(listed[0]["name"], "nightly");
        assert_eq!(detail["state"], "removed");
        // The Arming is intact: the root back, the trigger is armed again.
        assert_eq!(state_of(&router, id, "nightly").await, "armed");
    }

    #[tokio::test]
    async fn a_skill_that_cannot_be_read_makes_the_trigger_invalid_and_impossible_to_arm() {
        let (temp, path) = temp_archive();
        let (router, id, repo) = triggers_project(&temp, &path, &[("nightly.yaml", NIGHTLY)]).await;
        std::fs::write(
            repo.join(".agents/skills/grilling/SKILL.md"),
            [0xff, 0xfe, 0x00],
        )
        .unwrap();

        let (_, detail) = request(&router, &format!("/api/projects/{id}/triggers/nightly")).await;
        let (status, message) = post_trigger(
            &router,
            id,
            "nightly",
            "arm",
            serde_json::json!({ "fingerprint": detail["fingerprint"], "cwd": repo.to_str().unwrap() }),
        )
        .await;

        assert_eq!(detail["state"], "invalid");
        let errors = detail["errors"].as_array().unwrap();
        assert!(
            errors.iter().any(|error| error["message"]
                .as_str()
                .unwrap()
                .contains(".agents/skills/grilling/SKILL.md")),
            "{errors:?}"
        );
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{message}");
    }

    /// The `data` of the next event frame of `body`, or `None` when none
    /// comes within a short while.
    async fn next_event(body: &mut Body) -> Option<String> {
        let frame = tokio::time::timeout(std::time::Duration::from_millis(400), body.frame())
            .await
            .ok()??
            .ok()?;
        Some(String::from_utf8(frame.into_data().ok()?.to_vec()).unwrap())
    }

    async fn open_event_stream(router: &Router) -> Body {
        router
            .clone()
            .oneshot(authed().uri("/api/events").body(Body::empty()).unwrap())
            .await
            .unwrap()
            .into_body()
    }

    #[tokio::test]
    async fn arming_disarming_and_seeing_a_deleted_file_each_send_a_trigger_change() {
        let (temp, path) = temp_archive();
        let (router, id, repo) = triggers_project(&temp, &path, &[("nightly.yaml", NIGHTLY)]).await;
        let mut events = open_event_stream(&router).await;
        let change = format!(r#""project_id":{id},"name":"nightly""#);

        arm_at_root(&router, id, "nightly", &repo).await;
        let armed = next_event(&mut events).await.unwrap();
        post_trigger(&router, id, "nightly", "disarm", Value::Null).await;
        let disarmed = next_event(&mut events).await.unwrap();
        arm_at_root(&router, id, "nightly", &repo).await;
        next_event(&mut events).await.unwrap();
        std::fs::remove_file(repo.join(".encordia/triggers/nightly.yaml")).unwrap();
        request(&router, &format!("/api/projects/{id}/triggers")).await;
        let removed = next_event(&mut events).await.unwrap();

        for frame in [armed, disarmed, removed] {
            assert!(frame.contains("event: trigger-change"), "{frame}");
            assert!(frame.contains(&change), "{frame}");
        }
    }

    #[tokio::test]
    async fn reads_and_refused_requests_send_no_trigger_change() {
        let (temp, path) = temp_archive();
        let (router, id, repo) = triggers_project(
            &temp,
            &path,
            &[("nightly.yaml", NIGHTLY), ("broken.yaml", BROKEN)],
        )
        .await;
        let mut events = open_event_stream(&router).await;

        request(&router, &format!("/api/projects/{id}/triggers")).await;
        request(&router, &format!("/api/projects/{id}/triggers/nightly")).await;
        // Not armed: nothing to disarm. Stale fingerprint, invalid file, bad place.
        post_trigger(&router, id, "nightly", "disarm", Value::Null).await;
        for (name, body) in [
            (
                "nightly",
                serde_json::json!({ "fingerprint": "stale", "cwd": repo.to_str().unwrap() }),
            ),
            (
                "broken",
                serde_json::json!({ "fingerprint": "x", "cwd": repo.to_str().unwrap() }),
            ),
            (
                "nightly",
                serde_json::json!({ "fingerprint": "x", "cwd": "/" }),
            ),
        ] {
            post_trigger(&router, id, name, "arm", body).await;
        }

        assert_eq!(next_event(&mut events).await, None);
    }

    /// One consumed key, one Firing and one pending Occurrence of the trigger.
    fn seed_trigger_history(path: &Path, id: i64, name: &str) {
        seed_trigger_history_with(path, id, name, false);
    }

    fn seed_trigger_history_with(path: &Path, id: i64, name: &str, manual: bool) {
        use crate::trigger_store::{FiringOutcome, NewFiring, Occurrence};
        let mut conn = Connection::open(path).unwrap();
        let occurrence = |key: &str| Occurrence {
            key: key.to_string(),
            subject: None,
            values: Default::default(),
        };
        crate::trigger_store::record_firing(
            &mut conn,
            &NewFiring {
                project_id: id,
                name: name.to_string(),
                occurrence: occurrence("2026-01-01T03:00:00+00:00"),
                outcome: FiringOutcome::Launched,
                reason: None,
                workflow_id: None,
                lapsed: false,
                manual,
                consumed_keys: vec!["2026-01-01T03:00:00+00:00".to_string()],
                pending_add: vec![occurrence("later")],
                pending_drop: Vec::new(),
            },
            "2026-01-01T03:00:00Z".parse().unwrap(),
        )
        .unwrap();
    }

    /// How many consumed keys, Firings and pending Occurrences the trigger has.
    fn trigger_history(path: &Path, id: i64, name: &str) -> (usize, usize, usize) {
        let conn = Connection::open(path).unwrap();
        (
            crate::trigger_store::read_consumed_keys(&conn, id, name)
                .unwrap()
                .len(),
            crate::trigger_store::read_firings(&conn, id, name)
                .unwrap()
                .len(),
            crate::trigger_store::read_pending(&conn, id, name)
                .unwrap()
                .len(),
        )
    }

    #[tokio::test]
    async fn a_project_mixing_recorded_and_estimated_agents_costs_their_sum_as_estimated() {
        let (_temp, path) = temp_archive();
        index_fixtures_at(&path);
        // Move the Claude Code `demo-app` session (estimated, 0.00012) into
        // the project of the oh-my-pi `omp-app` session (recorded, 0.0014889).
        let conn = Connection::open(&path).unwrap();
        conn.execute(
            "UPDATE session_projects
             SET project_id = (SELECT id FROM projects WHERE root = '/Users/demo/code/omp-app')
             WHERE session_id = '0f6c2a4e-1111-4c2b-9d3e-5a6b7c8d9e0f'",
            [],
        )
        .unwrap();
        let router = router(state_at(&path, Some(test_prices())));
        let id = project_id_of(&router, "/Users/demo/code/omp-app").await;

        let (_, body) = request(&router, &format!("/api/projects/{id}")).await;

        assert_eq!(body["project"]["session_count"], 2);
        assert_eq!(body["project"]["cost"]["kind"], "estimated");
        let usd = body["project"]["cost"]["usd"].as_f64().unwrap();
        assert!((usd - 0.0016089).abs() < 1e-9, "{usd}");
    }

    /// A git worktree of `repo` named `name` at `worktree_dir`, as `git
    /// worktree add` lays it out: a `.git` file pointing at
    /// `.git/worktrees/<name>`, which holds a `commondir` file.
    fn make_worktree(repo: &Path, worktree_dir: &Path, name: &str) {
        let git_dir = repo.join(".git/worktrees").join(name);
        std::fs::create_dir_all(&git_dir).unwrap();
        std::fs::write(git_dir.join("commondir"), "../..\n").unwrap();
        std::fs::write(
            git_dir.join("gitdir"),
            format!("{}\n", worktree_dir.join(".git").display()),
        )
        .unwrap();
        std::fs::create_dir_all(worktree_dir).unwrap();
        std::fs::write(
            worktree_dir.join(".git"),
            format!("gitdir: {}\n", git_dir.display()),
        )
        .unwrap();
    }

    /// Records a session of the project `repo` (created on demand) that ran
    /// in `cwd`, in the worktree named `worktree`, straight in the derived
    /// and user tables (what indexing would have attached).
    fn insert_project_session(
        conn: &Connection,
        repo: &Path,
        session_id: &str,
        cwd: &Path,
        worktree: Option<&str>,
    ) {
        conn.execute(
            "INSERT INTO projects (root) VALUES (?1) ON CONFLICT (root) DO NOTHING",
            [repo.to_string_lossy().as_ref()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO sessions (source, session_id, cwd) VALUES ('omp', ?1, ?2)",
            rusqlite::params![session_id, cwd.to_string_lossy()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO session_projects (source, session_id, project_id, worktree)
             VALUES ('omp', ?1, (SELECT id FROM projects WHERE root = ?2), ?3)",
            rusqlite::params![session_id, repo.to_string_lossy(), worktree],
        )
        .unwrap();
    }

    #[tokio::test]
    async fn a_project_page_lists_the_existing_worktrees_of_its_sessions_once_each_sorted_by_name()
    {
        let (temp, path) = temp_archive();
        let repo = temp.path().join("repo");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        let bravo = temp.path().join("repo-bravo");
        let alpha = temp.path().join("repo-alpha");
        let gone = temp.path().join("repo-gone");
        make_worktree(&repo, &bravo, "bravo");
        make_worktree(&repo, &alpha, "alpha");
        make_worktree(&repo, &gone, "gone");
        std::fs::create_dir_all(alpha.join("src")).unwrap();
        let conn = Connection::open(&path).unwrap();
        insert_project_session(&conn, &repo, "s-bravo", &bravo, Some("bravo"));
        // Two sessions of the same worktree, one in a subdirectory.
        insert_project_session(&conn, &repo, "s-alpha", &alpha, Some("alpha"));
        insert_project_session(
            &conn,
            &repo,
            "s-alpha-src",
            &alpha.join("src"),
            Some("alpha"),
        );
        insert_project_session(&conn, &repo, "s-gone", &gone, Some("gone"));
        insert_project_session(&conn, &repo, "s-root", &repo, None);
        drop(conn);
        std::fs::remove_dir_all(&gone).unwrap();
        let router = router(state_at(&path, None));
        let id = project_id_of(&router, &repo.to_string_lossy()).await;

        let (status, body) = request(&router, &format!("/api/projects/{id}")).await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            body["worktrees"],
            serde_json::json!([
                {"name": "alpha", "path": alpha.to_string_lossy()},
                {"name": "bravo", "path": bravo.to_string_lossy()},
            ])
        );
    }

    #[tokio::test]
    async fn a_project_page_lists_the_worktrees_its_repository_registers_before_any_session_ran_in_them()
     {
        let (temp, path) = temp_archive();
        let repo = repository_at(&temp, "app");
        let physical = std::fs::canonicalize(temp.path()).unwrap();
        let fresh = physical.join("app-fresh");
        let ran = physical.join("app-ran");
        let gone = physical.join("app-gone");
        let item = physical.join("items/1/t1");
        for (dir, branch) in [
            (&fresh, "fresh"),
            (&ran, "ran"),
            (&gone, "gone"),
            (&item, "t1"),
        ] {
            git_in(
                &repo,
                &["worktree", "add", "-q", "-b", branch, dir.to_str().unwrap()],
            );
        }
        // The registry keeps its entry for a deleted directory until `git worktree prune`.
        std::fs::remove_dir_all(&gone).unwrap();
        let conn = Connection::open(&path).unwrap();
        insert_project_session(&conn, &repo, "s-ran", &ran, Some("renamed"));
        drop(conn);
        let router = router_with_git_and_worktree_root(&path, &physical.join("items"));
        let id = project_id_of(&router, repo.to_str().unwrap()).await;

        let (status, body) = request(&router, &format!("/api/projects/{id}")).await;

        assert_eq!(status, StatusCode::OK);
        // Unnamed: the registry entry's name; a session's worktree: the
        // Archive's name, once.
        assert_eq!(
            body["worktrees"],
            serde_json::json!([
                {"name": "app-fresh", "path": fresh.to_string_lossy()},
                {"name": "renamed", "path": ran.to_string_lossy()},
            ])
        );
    }

    #[tokio::test]
    async fn an_unnamed_registry_worktree_is_named_after_its_registry_entry() {
        let (temp, path) = temp_archive();
        let repo = temp.path().join("repo");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        let dir = temp.path().join("somewhere-else");
        make_worktree(&repo, &dir, "feat");
        let conn = Connection::open(&path).unwrap();
        insert_project_session(&conn, &repo, "s-root", &repo, None);
        drop(conn);
        let router = router(state_at(&path, None));
        let id = project_id_of(&router, &repo.to_string_lossy()).await;

        let (_, body) = request(&router, &format!("/api/projects/{id}")).await;

        assert_eq!(
            body["worktrees"],
            serde_json::json!([{"name": "feat", "path": dir.to_string_lossy()}])
        );
    }

    #[tokio::test]
    async fn a_bare_root_lists_its_worktrees_in_the_page_and_the_repository_section_in_the_same_order()
     {
        let (temp, path) = temp_archive();
        let source = repository_at(&temp, "source");
        let physical = std::fs::canonicalize(temp.path()).unwrap();
        let bare = physical.join("app.git");
        git_in(
            &physical,
            &[
                "clone",
                "-q",
                "--bare",
                source.to_str().unwrap(),
                bare.to_str().unwrap(),
            ],
        );
        let second = physical.join("app-second");
        let first = physical.join("app-first");
        for (dir, branch) in [(&second, "second"), (&first, "first")] {
            git_in(
                &bare,
                &["worktree", "add", "-q", "-b", branch, dir.to_str().unwrap()],
            );
        }
        let conn = Connection::open(&path).unwrap();
        insert_project_session(&conn, &bare, "s-root", &bare, None);
        drop(conn);
        let router = router_with_git_and_worktree_root(&path, &physical.join("items"));
        let id = project_id_of(&router, bare.to_str().unwrap()).await;

        let (status, body) = request(&router, &format!("/api/projects/{id}")).await;
        let (_, repository) = request(&router, &format!("/api/projects/{id}/repository")).await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            body["worktrees"],
            serde_json::json!([
                {"name": "app-first", "path": first.to_string_lossy()},
                {"name": "app-second", "path": second.to_string_lossy()},
            ])
        );
        let blocks: Vec<(&str, &str)> = repository
            .as_array()
            .unwrap()
            .iter()
            .map(|block| {
                (
                    block["path"].as_str().unwrap(),
                    block["state"].as_str().unwrap(),
                )
            })
            .collect();
        assert_eq!(
            blocks,
            vec![
                (bare.to_str().unwrap(), "unavailable"),
                (first.to_str().unwrap(), "available"),
                (second.to_str().unwrap(), "available"),
            ]
        );
    }

    #[tokio::test]
    async fn a_root_whose_git_is_a_file_reads_its_registry_from_the_gitdir_it_names() {
        let (temp, path) = temp_archive();
        let physical = std::fs::canonicalize(temp.path()).unwrap();
        let root = physical.join("app");
        std::fs::create_dir_all(physical.join("gitdirs")).unwrap();
        git_in(
            &physical,
            &[
                "init",
                "-q",
                "--separate-git-dir",
                physical.join("gitdirs/app").to_str().unwrap(),
                root.to_str().unwrap(),
            ],
        );
        assert!(root.join(".git").is_file());
        git_in(&root, &["config", "user.name", "Test"]);
        git_in(&root, &["config", "user.email", "test@example.com"]);
        git_in(&root, &["config", "commit.gpgsign", "false"]);
        git_in(&root, &["commit", "-q", "--allow-empty", "-m", "initial"]);
        let fresh = physical.join("app-fresh");
        git_in(
            &root,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "fresh",
                fresh.to_str().unwrap(),
            ],
        );
        let conn = Connection::open(&path).unwrap();
        insert_project_session(&conn, &root, "s-root", &root, None);
        drop(conn);
        let router = router(state_at(&path, None));
        let id = project_id_of(&router, root.to_str().unwrap()).await;

        let (_, body) = request(&router, &format!("/api/projects/{id}")).await;

        assert_eq!(
            body["worktrees"],
            serde_json::json!([{"name": "app-fresh", "path": fresh.to_string_lossy()}])
        );
    }

    #[tokio::test]
    async fn locked_and_prunable_worktrees_whose_directory_exists_are_listed_and_broken_entries_are_skipped()
     {
        let (temp, path) = temp_archive();
        let repo = repository_at(&temp, "app");
        let physical = std::fs::canonicalize(temp.path()).unwrap();
        // Outside the project's parent directory.
        let outside = physical.join("elsewhere/deep/app-locked");
        let prunable = physical.join("app-prunable");
        let gone = physical.join("app-gone");
        std::fs::create_dir_all(outside.parent().unwrap()).unwrap();
        for (dir, branch) in [
            (&outside, "locked"),
            (&prunable, "prunable"),
            (&gone, "gone"),
        ] {
            git_in(
                &repo,
                &["worktree", "add", "-q", "-b", branch, dir.to_str().unwrap()],
            );
        }
        git_in(&repo, &["worktree", "lock", outside.to_str().unwrap()]);
        // Its `.git` file is gone: git calls it prunable, its directory remains.
        std::fs::remove_file(prunable.join(".git")).unwrap();
        std::fs::remove_dir_all(&gone).unwrap();
        let registry = repo.join(".git/worktrees");
        std::fs::create_dir_all(registry.join("no-gitdir")).unwrap();
        std::fs::create_dir_all(registry.join("empty-gitdir")).unwrap();
        std::fs::write(registry.join("empty-gitdir/gitdir"), "").unwrap();
        std::fs::create_dir_all(registry.join("not-a-git-file")).unwrap();
        std::fs::write(
            registry.join("not-a-git-file/gitdir"),
            format!("{}\n", physical.display()),
        )
        .unwrap();
        std::fs::create_dir_all(registry.join("gitdir-is-a-directory/gitdir")).unwrap();
        std::fs::write(registry.join("stray-file"), "not an entry\n").unwrap();
        let conn = Connection::open(&path).unwrap();
        insert_project_session(&conn, &repo, "s-root", &repo, None);
        drop(conn);
        let router = router(state_at(&path, None));
        let id = project_id_of(&router, repo.to_str().unwrap()).await;

        let (status, body) = request(&router, &format!("/api/projects/{id}")).await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            body["worktrees"],
            serde_json::json!([
                {"name": "app-locked", "path": outside.to_string_lossy()},
                {"name": "app-prunable", "path": prunable.to_string_lossy()},
            ])
        );
    }

    #[tokio::test]
    async fn a_git_dir_without_a_worktrees_directory_gives_an_empty_list() {
        let (temp, path) = temp_archive();
        let repo = repository_at(&temp, "app");
        let conn = Connection::open(&path).unwrap();
        insert_project_session(&conn, &repo, "s-root", &repo, None);
        drop(conn);
        let router = router(state_at(&path, None));
        let id = project_id_of(&router, repo.to_str().unwrap()).await;

        let (status, body) = request(&router, &format!("/api/projects/{id}")).await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["worktrees"], serde_json::json!([]));
    }

    #[tokio::test]
    async fn a_plain_directory_project_has_no_worktrees() {
        let (temp, path) = temp_archive();
        let dir = temp.path().join("plain");
        std::fs::create_dir_all(&dir).unwrap();
        let conn = Connection::open(&path).unwrap();
        insert_project_session(&conn, &dir, "s-plain", &dir, None);
        drop(conn);
        let router = router(state_at(&path, None));
        let id = project_id_of(&router, &dir.to_string_lossy()).await;

        let (status, body) = request(&router, &format!("/api/projects/{id}")).await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["worktrees"], serde_json::json!([]));
    }

    #[tokio::test]
    async fn a_project_without_worktree_sessions_and_the_none_project_have_no_worktrees() {
        let (temp, path) = temp_archive();
        let repo = temp.path().join("repo");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        let conn = Connection::open(&path).unwrap();
        insert_project_session(&conn, &repo, "s-root", &repo, None);
        conn.execute(
            "INSERT INTO sessions (source, session_id, cwd) VALUES ('omp', 'no-cwd', NULL)",
            [],
        )
        .unwrap();
        drop(conn);
        let router = router(state_at(&path, None));
        let id = project_id_of(&router, &repo.to_string_lossy()).await;

        let (_, project) = request(&router, &format!("/api/projects/{id}")).await;
        let (_, none) = request(&router, "/api/projects/none").await;

        assert_eq!(project["worktrees"], serde_json::json!([]));
        assert_eq!(none["worktrees"], serde_json::json!([]));
    }

    #[tokio::test]
    async fn a_hidden_project_is_listed_and_served_marked_hidden() {
        let (_temp, path) = temp_archive();
        index_fixtures_at(&path);
        Connection::open(&path)
            .unwrap()
            .execute(
                "UPDATE projects SET hidden = 1 WHERE root = '/Users/demo/code/omp-app'",
                [],
            )
            .unwrap();
        let router = router(state_at(&path, None));
        let id = project_id_of(&router, "/Users/demo/code/omp-app").await;

        let (status, body) = request(&router, &format!("/api/projects/{id}")).await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["project"]["hidden"], true);
        assert_eq!(body["sessions"].as_array().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn session_rows_and_details_carry_their_project_with_its_worktree() {
        let (_temp, path) = temp_archive();
        index_fixtures_at(&path);
        Connection::open(&path)
            .unwrap()
            .execute(
                "UPDATE session_projects SET worktree = 'feat-x'
                 WHERE session_id = '0f6c2a4e-1111-4c2b-9d3e-5a6b7c8d9e0f'",
                [],
            )
            .unwrap();
        let router = router(state_at(&path, None));
        let omp_app_id = project_id_of(&router, "/Users/demo/code/omp-app").await;
        let demo_app_id = project_id_of(&router, "/Users/demo/code/demo-app").await;

        let (_, rows) = request(&router, "/api/sessions").await;
        let row_of = |session_id: &str| {
            rows.as_array()
                .unwrap()
                .iter()
                .find(|row| row["session_id"] == session_id)
                .unwrap()
                .clone()
        };
        assert_eq!(
            row_of("01a0d900-1a2b-7000-8000-0a0b0c0d0e0f")["project"],
            serde_json::json!({
                "id": omp_app_id,
                "root": "/Users/demo/code/omp-app",
                "worktree": null,
            })
        );
        assert_eq!(
            row_of("0f6c2a4e-1111-4c2b-9d3e-5a6b7c8d9e0f")["project"],
            serde_json::json!({
                "id": demo_app_id,
                "root": "/Users/demo/code/demo-app",
                "worktree": "feat-x",
            })
        );

        let (status, detail) = request(
            &router,
            "/api/sessions/claude-code/0f6c2a4e-1111-4c2b-9d3e-5a6b7c8d9e0f",
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            detail["project"],
            row_of("0f6c2a4e-1111-4c2b-9d3e-5a6b7c8d9e0f")["project"]
        );
    }

    #[tokio::test]
    async fn session_rows_project_rows_and_details_carry_launched_and_name() {
        let (_temp, path) = temp_archive();
        index_fixtures_at(&path);
        {
            let conn = Connection::open(&path).unwrap();
            archive::insert_launched_session(
                &conn,
                "claude-code",
                "0f6c2a4e-1111-4c2b-9d3e-5a6b7c8d9e0f",
                Some("opus"),
                Some("refactor"),
            );
            // A launch row for a session the Archive does not know yet.
            archive::insert_launched_session(&conn, "omp", "not-archived-yet", None, Some("x"));
        }
        let router = router(state_at(&path, None));
        let demo_app_id = project_id_of(&router, "/Users/demo/code/demo-app").await;

        let (_, rows) = request(&router, "/api/sessions").await;
        let rows = rows.as_array().unwrap();
        assert_eq!(rows.len(), 4);
        for row in rows {
            let launched = row["session_id"] == "0f6c2a4e-1111-4c2b-9d3e-5a6b7c8d9e0f";
            assert_eq!(row["launched"], launched, "{row}");
            let name = if launched {
                serde_json::json!("refactor")
            } else {
                Value::Null
            };
            assert_eq!(row["name"], name, "{row}");
        }
        assert!(rows.iter().all(|row| row.get("requested_model").is_none()));

        let (_, detail) = request(
            &router,
            "/api/sessions/claude-code/0f6c2a4e-1111-4c2b-9d3e-5a6b7c8d9e0f",
        )
        .await;
        assert_eq!(detail["launched"], true);
        assert_eq!(detail["name"], "refactor");
        assert!(detail.get("requested_model").is_none());
        let (_, other) = request(
            &router,
            "/api/sessions/omp/01a0d900-1a2b-7000-8000-0a0b0c0d0e0f",
        )
        .await;
        assert_eq!(other["launched"], false);
        assert_eq!(other["name"], Value::Null);

        let (_, project) = request(&router, &format!("/api/projects/{demo_app_id}")).await;
        let launched_rows: Vec<&Value> = project["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row["launched"] == true)
            .collect();
        assert_eq!(launched_rows.len(), 1);
        assert_eq!(launched_rows[0]["name"], "refactor");
    }

    #[tokio::test]
    async fn only_the_session_a_workflow_step_ran_carries_its_workflow() {
        let (_temp, path) = temp_archive();
        index_fixtures_at(&path);
        let ran = "01a0d900-1a2b-7000-8000-0a0b0c0d0e0f";
        {
            let mut conn = Connection::open(&path).unwrap();
            let project_id: i64 = conn
                .query_row("SELECT id FROM projects LIMIT 1", [], |row| row.get(0))
                .unwrap();
            let id = archive::create_workflow(
                &mut conn,
                &archive::NewWorkflow {
                    includes: Default::default(),
                    project_id,
                    template_name: "flow".to_string(),
                    template_text: String::new(),
                    name: "Nightly".to_string(),
                    cwd: "/tmp".to_string(),
                    workflow_inputs: Default::default(),
                    start: None,
                    steps: ["plan", "build"]
                        .map(|step_id| archive::NewWorkflowStep {
                            step_id: step_id.to_string(),
                            source: "omp".to_string(),
                            input: None,
                        })
                        .to_vec(),
                },
                "2026-09-20T09:00:00Z".parse().unwrap(),
            )
            .unwrap();
            // `plan` ran a session; `build` has none yet.
            archive::update_workflow_step(
                &mut conn,
                &archive::StepUpdate {
                    workflow_id: id,
                    step_id: "plan".to_string(),
                    status: encordia_core::execution::StepStatus::Running,
                    session_id: Some(ran.to_string()),
                    deliverable: None,
                    failure: None,
                    workflow_ends: false,
                    taken_over: false,
                    retried: false,
                    item: None,
                    diff: archive::DiffUpdate::default(),
                    freeze: Vec::new(),
                    state: None,
                    clears_warning: false,
                },
                "2026-09-20T09:01:00Z".parse().unwrap(),
            )
            .unwrap();
        }
        let router = router(state_at(&path, None));

        let (_, rows) = request(&router, "/api/sessions").await;
        let rows = rows.as_array().unwrap();
        assert_eq!(rows.len(), 4);
        for row in rows {
            let expected = if row["session_id"] == ran {
                serde_json::json!({ "id": 1, "name": "Nightly", "step_id": "plan", "item_id": null })
            } else {
                Value::Null
            };
            assert_eq!(row["workflow"], expected, "{row}");
        }

        let (_, detail) = request(&router, &format!("/api/sessions/omp/{ran}")).await;
        assert_eq!(detail["workflow"]["step_id"], "plan");
        let (_, other) = request(
            &router,
            "/api/sessions/claude-code/0f6c2a4e-1111-4c2b-9d3e-5a6b7c8d9e0f",
        )
        .await;
        assert_eq!(other["workflow"], Value::Null);
    }

    /// Writes an oh-my-pi session of `replies` (the main agent's Replies,
    /// in order) under `root`.
    fn write_omp_session(root: &Path, id: &str, replies: &[&str]) {
        let dir = root.join("-Users-demo-code-omp-app");
        std::fs::create_dir_all(&dir).unwrap();
        let mut lines = vec![
            r#"{"type":"title","v":1,"title":"","updatedAt":"2026-09-21T10:00:00.000Z","pad":""}"#
                .to_string(),
            format!(
                r#"{{"type":"session","version":3,"id":"{id}","timestamp":"2026-09-21T10:00:00.000Z","cwd":"/Users/demo/code/omp-app"}}"#
            ),
        ];
        let mut parent = "null".to_string();
        for (index, reply) in replies.iter().enumerate() {
            let entry_id = format!("a{index}");
            let text = serde_json::to_string(reply).unwrap();
            lines.push(format!(
                r#"{{"type":"message","id":"{entry_id}","parentId":{parent},"timestamp":"2026-09-21T10:00:{:02}.000Z","message":{{"role":"assistant","content":[{{"type":"text","text":{text}}}],"api":"anthropic-messages","provider":"anthropic","model":"claude-opus-5-5","usage":{{"input":1,"output":1,"cacheRead":0,"cacheWrite":0,"totalTokens":2,"cost":{{"input":0,"output":0,"cacheRead":0,"cacheWrite":0,"total":0}}}},"stopReason":"endTurn"}}}}"#,
                index + 1
            ));
            parent = format!("\"{entry_id}\"");
        }
        std::fs::write(
            dir.join(format!("2026-09-21T10-00-00-000Z_{id}.jsonl")),
            lines.join("\n"),
        )
        .unwrap();
    }

    #[tokio::test]
    async fn session_detail_carries_the_marked_deliverable_only_for_a_workflow_session() {
        let (temp, path) = temp_archive();
        index_fixtures_at(&path);
        let marked = [
            "Here is the plan.",
            "<deliverable>\nThe plan\n</deliverable>",
            "Anything else?",
        ];
        let sessions = temp.path().join("sessions");
        for id in ["step", "item", "earlier", "outside"] {
            write_omp_session(&sessions, id, &marked);
        }
        write_omp_session(&sessions, "unmarked", &["Only chatter."]);
        {
            let mut conn = Connection::open(&path).unwrap();
            index_source(&mut conn, &OmpAdapter, &sessions).unwrap();
            let project_id: i64 = conn
                .query_row("SELECT id FROM projects LIMIT 1", [], |row| row.get(0))
                .unwrap();
            let id = archive::create_workflow(
                &mut conn,
                &archive::NewWorkflow {
                    includes: Default::default(),
                    project_id,
                    template_name: "flow".to_string(),
                    template_text: String::new(),
                    name: "Nightly".to_string(),
                    cwd: "/tmp".to_string(),
                    workflow_inputs: Default::default(),
                    start: None,
                    steps: ["plan", "build"]
                        .map(|step_id| archive::NewWorkflowStep {
                            step_id: step_id.to_string(),
                            source: "omp".to_string(),
                            input: None,
                        })
                        .to_vec(),
                },
                "2026-09-21T09:00:00Z".parse().unwrap(),
            )
            .unwrap();
            // (step, item, session, replaced): a step's current session, an
            // item's, an earlier session of a step and a session with no
            // Marked reply.
            for (step, item, session, replaced) in [
                ("plan", None, "step", None),
                ("build", Some("i1"), "item", None),
                ("plan", None, "earlier", Some("2026-09-21T09:30:00Z")),
                ("build", Some("i2"), "unmarked", None),
            ] {
                conn.execute(
                    "INSERT INTO workflow_sessions
                     (workflow_id, step_id, item_id, source, session_id, started_at, replaced_at)
                     VALUES (?1, ?2, ?3, 'omp', ?4, '2026-09-21T09:01:00Z', ?5)",
                    rusqlite::params![id, step, item, session, replaced],
                )
                .unwrap();
            }
        }
        let router = router(state_at(&path, None));

        for session in ["step", "item", "earlier"] {
            let (_, detail) = request(&router, &format!("/api/sessions/omp/{session}")).await;
            assert_eq!(detail["deliverable"], "The plan", "{session}: {detail}");
        }
        for session in ["unmarked", "outside"] {
            let (_, detail) = request(&router, &format!("/api/sessions/omp/{session}")).await;
            assert_eq!(detail["deliverable"], Value::Null, "{session}: {detail}");
        }
    }

    /// A request with a JSON body (`content-type: application/json`) and
    /// the response's status and raw text: what the write routes answer,
    /// including their plain-text errors.
    async fn json_request(
        router: &Router,
        method: &str,
        uri: &str,
        body: Value,
    ) -> (StatusCode, String) {
        let response = router
            .clone()
            .oneshot(
                authed()
                    .method(method)
                    .uri(uri)
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (status, String::from_utf8(bytes.to_vec()).unwrap())
    }

    fn json_body(text: &str) -> Value {
        serde_json::from_str(text).unwrap_or_else(|_| panic!("not JSON: {text:?}"))
    }

    /// A router whose Terminals run `omp_program` and `claude_program`
    /// (names looked up in `PATH`, or paths) over a writer thread; OpenCode
    /// runs `omp_program` too.
    fn terminal_router(path: &Path, claude_program: &str, omp_program: &str) -> Router {
        terminal_router_with(
            path,
            TerminalConfig {
                claude_program: claude_program.to_string(),
                omp_program: omp_program.to_string(),
                opencode_program: omp_program.to_string(),
                copilot_program: omp_program.to_string(),
                ..terminal_config()
            },
        )
    }

    /// A router whose Terminals run what `config` says.
    fn terminal_router_with(path: &Path, config: TerminalConfig) -> Router {
        let state = state_with_writer_at(path, None);
        router(AppState {
            terminals: Terminals::start(config, state.writer.clone(), std::sync::mpsc::channel().0),
            ..state
        })
    }

    /// A declared project on a fresh repository, its Archive and router
    /// (both Sources run `/bin/cat`).
    struct LaunchSetup {
        _temp: tempfile::TempDir,
        path: PathBuf,
        repo: PathBuf,
        router: Router,
        project_id: i64,
    }

    async fn launch_setup() -> LaunchSetup {
        launch_setup_running("/bin/cat").await
    }

    /// Like [`launch_setup`] for resume tests: both Sources run the
    /// argument-echoing fake, which stays alive on any argument (`cat`
    /// would exit on `--resume`, and a Terminal that exited is not running).
    async fn resume_setup() -> LaunchSetup {
        let program = fixture_root("terminal/args-and-cat.sh");
        launch_setup_running(program.to_str().unwrap()).await
    }

    async fn launch_setup_running(program: &str) -> LaunchSetup {
        let (temp, path) = temp_archive();
        // Physical, as declaring resolves symlinks (macOS's temp dir has one).
        let repo = std::fs::canonicalize(temp.path()).unwrap().join("repo");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        let router = terminal_router(&path, program, program);
        let (status, text) = json_request(
            &router,
            "POST",
            "/api/projects",
            serde_json::json!({ "path": repo.to_str().unwrap() }),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{text}");
        let project_id = json_body(&text)["id"].as_i64().unwrap();
        LaunchSetup {
            _temp: temp,
            path,
            repo,
            router,
            project_id,
        }
    }

    impl LaunchSetup {
        /// The launch body for the project root, with `extra` fields
        /// overriding or adding to it.
        fn body(&self, extra: Value) -> Value {
            let mut body = serde_json::json!({
                "project_id": self.project_id,
                "cwd": self.repo.to_str().unwrap(),
                "source": "omp",
            });
            for (key, value) in extra.as_object().unwrap() {
                body[key] = value.clone();
            }
            body
        }

        async fn launch(&self, extra: Value) -> (StatusCode, String) {
            json_request(&self.router, "POST", "/api/terminals", self.body(extra)).await
        }
    }

    #[tokio::test]
    async fn launching_in_the_project_root_answers_201_with_a_terminal_id() {
        let setup = launch_setup().await;

        let (status, text) = setup.launch(serde_json::json!({})).await;
        let (_, other) = setup
            .launch(serde_json::json!({ "source": "claude-code" }))
            .await;

        assert_eq!(status, StatusCode::CREATED, "{text}");
        let id = json_body(&text)["terminal_id"]
            .as_str()
            .unwrap()
            .to_string();
        assert_eq!(id.len(), 32);
        assert_ne!(json_body(&other)["terminal_id"], id);
    }

    #[tokio::test]
    async fn launching_in_a_known_worktree_is_allowed_and_in_a_gone_one_is_not() {
        let setup = launch_setup().await;
        let base = setup.repo.parent().unwrap().to_path_buf();
        let alive = base.join("repo-alive");
        let gone = base.join("repo-gone");
        make_worktree(&setup.repo, &alive, "alive");
        make_worktree(&setup.repo, &gone, "gone");
        let conn = Connection::open(&setup.path).unwrap();
        insert_project_session(&conn, &setup.repo, "s-alive", &alive, Some("alive"));
        insert_project_session(&conn, &setup.repo, "s-gone", &gone, Some("gone"));
        drop(conn);
        std::fs::remove_dir_all(&gone).unwrap();

        let (status, text) = setup
            .launch(serde_json::json!({ "cwd": alive.to_str().unwrap() }))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{text}");
        let (status, _) = setup
            .launch(serde_json::json!({ "cwd": gone.to_str().unwrap() }))
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn launching_in_a_registered_worktree_no_session_ran_in_is_allowed() {
        let setup = launch_setup().await;
        let base = setup.repo.parent().unwrap().to_path_buf();
        let fresh = base.join("repo-fresh");
        let gone = base.join("repo-gone");
        make_worktree(&setup.repo, &fresh, "fresh");
        make_worktree(&setup.repo, &gone, "gone");
        std::fs::remove_dir_all(&gone).unwrap();

        let (status, text) = setup
            .launch(serde_json::json!({ "cwd": fresh.to_str().unwrap() }))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{text}");
        let (status, _) = setup
            .launch(serde_json::json!({ "cwd": gone.to_str().unwrap() }))
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn launching_in_a_registered_worktree_outside_the_project_s_parent_directory_is_allowed()
    {
        let setup = launch_setup().await;
        let outside = setup._temp.path().join("elsewhere/deep/wt");
        std::fs::create_dir_all(outside.parent().unwrap()).unwrap();
        let outside = std::fs::canonicalize(outside.parent().unwrap())
            .unwrap()
            .join("wt");
        make_worktree(&setup.repo, &outside, "outside");
        let unregistered = outside.parent().unwrap().to_path_buf();

        let (status, text) = setup
            .launch(serde_json::json!({ "cwd": outside.to_str().unwrap() }))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{text}");
        let (status, _) = setup
            .launch(serde_json::json!({ "cwd": unregistered.to_str().unwrap() }))
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    /// A declared project on a real repository (one commit, and
    /// `origin/main` at it), its Terminals running `/bin/cat`, its engine
    /// finding the real `git` and putting Session worktrees under
    /// `session_root`.
    struct SessionWorktreeSetup {
        _temp: tempfile::TempDir,
        repo: PathBuf,
        session_root: PathBuf,
        workflow_root: PathBuf,
        archive: PathBuf,
        router: Router,
        project_id: i64,
        /// The commit `origin/main` names.
        base: String,
    }

    async fn session_worktree_setup() -> SessionWorktreeSetup {
        session_worktree_setup_with(crate::git::Git::new(std::env::var_os("PATH"))).await
    }

    async fn session_worktree_setup_with(git: crate::git::Git) -> SessionWorktreeSetup {
        session_worktree_setup_running(git, "/bin/cat").await
    }

    /// As [`session_worktree_setup_with`], the `omp` Terminals running
    /// `omp_program`.
    async fn session_worktree_setup_running(
        git: crate::git::Git,
        omp_program: &str,
    ) -> SessionWorktreeSetup {
        let (temp, path) = temp_archive();
        let repo = repository_at(&temp, "repo");
        git_in(&repo, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        let base = git_in(&repo, &["rev-parse", "HEAD"]).trim().to_string();
        let session_root = std::fs::canonicalize(temp.path())
            .unwrap()
            .join("session-worktrees");
        let workflow_root = std::fs::canonicalize(temp.path())
            .unwrap()
            .join("workflow-worktrees");
        let state = state_with_writer_at(&path, None);
        let (step_events_tx, step_events_rx) = std::sync::mpsc::channel();
        let terminals = Terminals::start(
            TerminalConfig {
                omp_program: omp_program.to_string(),
                ..terminal_config()
            },
            state.writer.clone(),
            step_events_tx,
        );
        let workflows = Workflows::start(
            WorkflowConfig {
                git,
                ..WorkflowConfig::unavailable()
            },
            path.clone(),
            state.writer.clone(),
            terminals.clone(),
            step_events_rx,
        );
        let router = router(AppState {
            terminals,
            workflows,
            session_worktree_root: Arc::new(session_root.clone()),
            workflow_worktree_root: Arc::new(workflow_root.clone()),
            ..state
        });
        let (status, text) = json_request(
            &router,
            "POST",
            "/api/projects",
            serde_json::json!({ "path": repo.to_str().unwrap() }),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{text}");
        SessionWorktreeSetup {
            _temp: temp,
            repo,
            session_root,
            workflow_root,
            archive: path,
            router,
            project_id: json_body(&text)["id"].as_i64().unwrap(),
            base,
        }
    }

    impl SessionWorktreeSetup {
        /// Launches an `omp` session in a new Session worktree, `worktree`
        /// being the request (`{"name": …}`, `{}` for no name).
        async fn launch(&self, worktree: Value) -> (StatusCode, String) {
            self.launch_for(self.project_id, worktree).await
        }

        async fn launch_for(&self, project_id: i64, worktree: Value) -> (StatusCode, String) {
            self.launch_body(serde_json::json!({
                "project_id": project_id,
                "source": "omp",
                "new_worktree": worktree,
            }))
            .await
        }

        async fn launch_body(&self, body: Value) -> (StatusCode, String) {
            json_request(&self.router, "POST", "/api/terminals", body).await
        }

        fn worktree_dir(&self, slug: &str) -> PathBuf {
            self.session_root
                .join(self.project_id.to_string())
                .join(slug)
        }

        /// Declares a project rooted at the plain directory `root`: its id.
        async fn declare(&self, root: &Path) -> i64 {
            let (status, text) = json_request(
                &self.router,
                "POST",
                "/api/projects",
                serde_json::json!({ "path": root.to_str().unwrap() }),
            )
            .await;
            assert_eq!(status, StatusCode::CREATED, "{text}");
            json_body(&text)["id"].as_i64().unwrap()
        }

        /// Everything under the Session worktree root and the branches of
        /// the repository: what a refusal must leave as it was.
        fn on_disk(&self) -> (Vec<PathBuf>, String) {
            let mut entries = Vec::new();
            let mut pending = vec![self.session_root.clone()];
            while let Some(dir) = pending.pop() {
                let Ok(read) = std::fs::read_dir(&dir) else {
                    continue;
                };
                for entry in read {
                    let path = entry.unwrap().path();
                    pending.push(path.clone());
                    entries.push(path);
                }
            }
            entries.sort();
            (entries, git_in(&self.repo, &["branch", "--list"]))
        }
    }

    impl SessionWorktreeSetup {
        /// `POST /api/projects/{id}/worktrees/remove` for `project`, with
        /// `{path, force}`.
        async fn remove_in(&self, project: &str, path: &Path, force: bool) -> (StatusCode, String) {
            json_request(
                &self.router,
                "POST",
                &format!("/api/projects/{project}/worktrees/remove"),
                serde_json::json!({ "path": path.to_str().unwrap(), "force": force }),
            )
            .await
        }

        async fn remove(&self, path: &Path) -> (StatusCode, String) {
            self.remove_in(&self.project_id.to_string(), path, false)
                .await
        }

        /// A clean Session worktree `slug`, as `POST /api/terminals` makes
        /// one, without the Terminal.
        fn add_session_worktree(&self, slug: &str) -> PathBuf {
            let dir = self.worktree_dir(slug);
            std::fs::create_dir_all(dir.parent().unwrap()).unwrap();
            git_in(
                &self.repo,
                &[
                    "worktree",
                    "add",
                    "--quiet",
                    "-b",
                    &format!("encordia/session/{slug}"),
                    dir.to_str().unwrap(),
                    "HEAD",
                ],
            );
            dir
        }

        /// A clean Workflow worktree, detached, as a Workflow launch makes one.
        fn add_workflow_worktree(&self, slug: &str) -> PathBuf {
            let dir = self
                .workflow_root
                .join(self.project_id.to_string())
                .join(slug);
            std::fs::create_dir_all(dir.parent().unwrap()).unwrap();
            git_in(
                &self.repo,
                &[
                    "worktree",
                    "add",
                    "--quiet",
                    "--detach",
                    dir.to_str().unwrap(),
                    "HEAD",
                ],
            );
            dir
        }

        /// The directories git registers as worktrees of the repository.
        fn registered(&self) -> String {
            git_in(&self.repo, &["worktree", "list", "--porcelain"])
        }

        /// Opens an `omp` Terminal that runs in `dir`: its id.
        async fn open_terminal_in(&self, dir: &Path) -> String {
            let (status, text) = self
                .launch_body(serde_json::json!({
                    "project_id": self.project_id,
                    "source": "omp",
                    "cwd": dir.to_str().unwrap(),
                }))
                .await;
            assert_eq!(status, StatusCode::CREATED, "{text}");
            json_body(&text)["terminal_id"]
                .as_str()
                .unwrap()
                .to_string()
        }
    }

    /// The Workflow `insert_workflow_with_status` records: one pending
    /// step of a template frozen with it.
    const ONE_STEP_TEMPLATE: &str = "version: 1\nsteps:\n  - id: build\n    source: omp\n    model: m\n    effort: low\n    interactive: false\n    prompt: Build.\n";

    /// Records a Workflow of `project` named `name` that runs in `cwd`,
    /// stopped by the user when `stopped`, cancelled when `cancelled`
    /// (`running` otherwise): its id.
    fn insert_workflow_with_status(
        path: &Path,
        project: i64,
        name: &str,
        cwd: &Path,
        stopped: bool,
        cancelled: bool,
    ) -> i64 {
        let conn = Connection::open(path).unwrap();
        conn.execute(
            "INSERT INTO workflows (project_id, template_name, template_text, name, cwd, started_at, stop_reason, cancelled_at)
             VALUES (?1, 'flow', ?2, ?3, ?4, '2026-09-20T09:00:00Z', ?5, ?6)",
            rusqlite::params![
                project,
                ONE_STEP_TEMPLATE,
                name,
                cwd.to_str().unwrap(),
                stopped.then_some("user"),
                cancelled.then_some("2026-09-20T10:00:00Z"),
            ],
        )
        .unwrap();
        let id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO workflow_steps (workflow_id, step_id, source, status) VALUES (?1, 'build', 'omp', 'pending')",
            [id],
        )
        .unwrap();
        id
    }

    #[tokio::test]
    async fn removing_a_worktree_where_a_terminal_runs_answers_409_blocked_even_with_force() {
        let setup = session_worktree_setup().await;
        let dir = setup.add_session_worktree("busy");
        let terminal_id = setup.open_terminal_in(&dir).await;
        let before = (setup.on_disk(), setup.registered());

        for force in [false, true] {
            let (status, text) = setup
                .remove_in(&setup.project_id.to_string(), &dir, force)
                .await;

            assert_eq!(status, StatusCode::CONFLICT, "force {force}: {text}");
            assert_eq!(
                json_body(&text),
                serde_json::json!({
                    "kind": "blocked",
                    "blockers": [{ "kind": "terminal", "terminal_id": terminal_id }],
                })
            );
        }

        assert_eq!((setup.on_disk(), setup.registered()), before);
        assert!(dir.exists());
    }

    #[tokio::test]
    async fn removing_a_worktree_where_a_terminal_runs_in_a_sub_directory_answers_409_blocked() {
        // A resumed `omp` gets arguments `cat` would refuse and exit on.
        let program = fixture_root("terminal/args-and-cat.sh");
        let setup = session_worktree_setup_running(
            crate::git::Git::new(std::env::var_os("PATH")),
            program.to_str().unwrap(),
        )
        .await;
        let dir = setup.add_session_worktree("busy");
        let sub = dir.join("src");
        std::fs::create_dir_all(&sub).unwrap();
        let conn = Connection::open(&setup.archive).unwrap();
        insert_project_session(&conn, &setup.repo, "s-sub", &sub, Some("busy"));
        drop(conn);
        let (status, text) = json_request(
            &setup.router,
            "POST",
            "/api/terminals",
            serde_json::json!({ "resume": { "source": "omp", "session_id": "s-sub" } }),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{text}");
        let terminal_id = json_body(&text)["terminal_id"]
            .as_str()
            .unwrap()
            .to_string();

        let (status, text) = setup.remove(&dir).await;

        assert_eq!(status, StatusCode::CONFLICT, "{text}");
        assert_eq!(
            json_body(&text),
            serde_json::json!({
                "kind": "blocked",
                "blockers": [{ "kind": "terminal", "terminal_id": terminal_id }],
            })
        );
        assert!(dir.exists());
    }

    #[tokio::test]
    async fn removing_the_worktree_of_a_stopped_workflow_answers_409_blocked_even_with_force() {
        let setup = session_worktree_setup().await;
        let dir = setup.add_workflow_worktree("20260101-101010-abcd");
        let workflow_id = insert_workflow_with_status(
            &setup.archive,
            setup.project_id,
            "ship it",
            &dir,
            true,
            false,
        );
        let before = (setup.on_disk(), setup.registered());

        for force in [false, true] {
            let (status, text) = setup
                .remove_in(&setup.project_id.to_string(), &dir, force)
                .await;

            assert_eq!(status, StatusCode::CONFLICT, "force {force}: {text}");
            assert_eq!(
                json_body(&text),
                serde_json::json!({
                    "kind": "blocked",
                    "blockers": [{
                        "kind": "workflow",
                        "workflow_id": workflow_id,
                        "name": "ship it",
                        "status": "stopped",
                    }],
                })
            );
        }

        assert_eq!((setup.on_disk(), setup.registered()), before);
        assert!(dir.exists());
    }

    #[tokio::test]
    async fn removing_a_locked_worktree_answers_409_blocked_with_its_reason_even_with_force() {
        let setup = session_worktree_setup().await;
        let dir = setup.add_session_worktree("locked");
        let bare = setup.add_session_worktree("locked-bare");
        let other = setup.add_session_worktree("free");
        git_in(
            &setup.repo,
            &[
                "worktree",
                "lock",
                "--reason",
                "on a usb stick",
                dir.to_str().unwrap(),
            ],
        );
        git_in(&setup.repo, &["worktree", "lock", bare.to_str().unwrap()]);
        let before = (setup.on_disk(), setup.registered());

        for force in [false, true] {
            for (path, reason) in [
                (&dir, serde_json::json!("on a usb stick")),
                (&bare, Value::Null),
            ] {
                let (status, text) = setup
                    .remove_in(&setup.project_id.to_string(), path, force)
                    .await;

                assert_eq!(status, StatusCode::CONFLICT, "force {force}: {text}");
                assert_eq!(
                    json_body(&text),
                    serde_json::json!({
                        "kind": "blocked",
                        "blockers": [{ "kind": "locked", "reason": reason }],
                    })
                );
            }
        }

        assert_eq!((setup.on_disk(), setup.registered()), before);
        assert!(dir.exists() && bare.exists());
        // A worktree next to the locked ones is not refused.
        let (status, text) = setup.remove(&other).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{text}");
    }

    #[tokio::test]
    async fn every_blocker_is_listed_at_once_terminals_then_workflows_then_the_lock() {
        let setup = session_worktree_setup().await;
        let dir = setup.add_workflow_worktree("20260101-101010-abcd");
        let first = setup.open_terminal_in(&dir).await;
        let second = setup.open_terminal_in(&dir).await;
        let workflow_id = insert_workflow_with_status(
            &setup.archive,
            setup.project_id,
            "ship it",
            &dir,
            false,
            false,
        );
        git_in(
            &setup.repo,
            &[
                "worktree",
                "lock",
                "--reason",
                "keep",
                dir.to_str().unwrap(),
            ],
        );

        let (status, text) = setup.remove(&dir).await;

        assert_eq!(status, StatusCode::CONFLICT, "{text}");
        let blockers = json_body(&text)["blockers"].clone();
        let kinds: Vec<&str> = blockers
            .as_array()
            .unwrap()
            .iter()
            .map(|blocker| blocker["kind"].as_str().unwrap())
            .collect();
        assert_eq!(kinds, ["terminal", "terminal", "workflow", "locked"]);
        let mut terminals = vec![
            blockers[0]["terminal_id"].as_str().unwrap().to_string(),
            blockers[1]["terminal_id"].as_str().unwrap().to_string(),
        ];
        terminals.sort();
        let mut opened = vec![first, second];
        opened.sort();
        assert_eq!(terminals, opened);
        assert_eq!(
            blockers[2],
            serde_json::json!({
                "kind": "workflow",
                "workflow_id": workflow_id,
                "name": "ship it",
                "status": "running",
            })
        );
        assert_eq!(
            blockers[3],
            serde_json::json!({ "kind": "locked", "reason": "keep" })
        );
        assert!(dir.exists());
    }

    #[tokio::test]
    async fn a_cancelled_workflow_in_the_worktree_does_not_block_its_removal() {
        let setup = session_worktree_setup().await;
        let dir = setup.add_workflow_worktree("20260101-101010-abcd");
        // Stopped, then cancelled: the cancel wins.
        insert_workflow_with_status(&setup.archive, setup.project_id, "gone", &dir, true, true);

        let (status, text) = setup.remove(&dir).await;

        assert_eq!(status, StatusCode::NO_CONTENT, "{text}");
        assert!(!dir.exists());
    }

    #[tokio::test]
    async fn a_terminal_closed_in_the_worktree_no_longer_blocks_its_removal() {
        let setup = session_worktree_setup().await;
        let dir = setup.add_session_worktree("busy");
        let terminal_id = setup.open_terminal_in(&dir).await;
        let (status, _) = setup.remove(&dir).await;
        assert_eq!(status, StatusCode::CONFLICT);

        let (status, text) = json_request(
            &setup.router,
            "DELETE",
            &format!("/api/terminals/{terminal_id}"),
            Value::Null,
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{text}");
        let (status, text) = setup.remove(&dir).await;

        assert_eq!(status, StatusCode::NO_CONTENT, "{text}");
        assert!(!dir.exists());
    }

    #[tokio::test]
    async fn removing_a_clean_session_worktree_answers_204_and_keeps_its_branch() {
        let setup = session_worktree_setup().await;
        let dir = setup.add_session_worktree("merged");
        let other = setup.add_session_worktree("other");

        let (status, text) = setup.remove(&dir).await;

        assert_eq!(status, StatusCode::NO_CONTENT, "{text}");
        assert!(text.is_empty());
        assert!(!dir.exists());
        assert!(!setup.registered().contains(dir.to_str().unwrap()));
        assert_eq!(
            git_in(
                &setup.repo,
                &["branch", "--list", "encordia/session/merged"]
            )
            .trim(),
            "encordia/session/merged"
        );
        // The project's folder still holds the other worktree.
        assert!(other.exists());
        assert!(setup.registered().contains(other.to_str().unwrap()));

        let (status, text) = setup.remove(&other).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{text}");
        assert!(!other.exists());
        assert!(
            !setup
                .session_root
                .join(setup.project_id.to_string())
                .exists()
        );
        assert!(setup.session_root.exists());
    }

    #[tokio::test]
    async fn removing_a_clean_workflow_worktree_answers_204_and_tidies_its_project_folder() {
        let setup = session_worktree_setup().await;
        let dir = setup.add_workflow_worktree("20260101-101010-abcd");

        let (status, text) = setup.remove(&dir).await;

        assert_eq!(status, StatusCode::NO_CONTENT, "{text}");
        assert!(!dir.exists());
        assert!(!setup.registered().contains(dir.to_str().unwrap()));
        assert!(
            !setup
                .workflow_root
                .join(setup.project_id.to_string())
                .exists()
        );
    }

    #[tokio::test]
    async fn removing_a_worktree_with_uncommitted_files_answers_409_discardable_then_204_with_force()
     {
        let setup = session_worktree_setup().await;
        let dir = setup.add_session_worktree("dirty");
        std::fs::write(dir.join("staged.txt"), "staged\n").unwrap();
        git_in(&dir, &["add", "staged.txt"]);
        std::fs::write(dir.join("README"), "edited\n").unwrap();
        std::fs::write(dir.join("untracked.txt"), "untracked\n").unwrap();
        // Ignored files leave with the directory, uncounted.
        std::fs::write(setup.repo.join(".git/info/exclude"), "target/\n").unwrap();
        std::fs::create_dir_all(dir.join("target")).unwrap();
        std::fs::write(dir.join("target/out.bin"), "built\n").unwrap();
        let before = (setup.on_disk(), setup.registered());

        let (status, text) = setup.remove(&dir).await;

        assert_eq!(status, StatusCode::CONFLICT, "{text}");
        assert_eq!(
            json_body(&text),
            serde_json::json!({
                "kind": "discardable",
                "uncommitted_files": 3,
                "unkept_commits": 0,
            })
        );
        assert_eq!((setup.on_disk(), setup.registered()), before);
        assert!(dir.join("untracked.txt").exists());

        let (status, text) = setup
            .remove_in(&setup.project_id.to_string(), &dir, true)
            .await;

        assert_eq!(status, StatusCode::NO_CONTENT, "{text}");
        assert!(!dir.exists());
        assert!(!setup.registered().contains(dir.to_str().unwrap()));
        assert_eq!(
            git_in(&setup.repo, &["branch", "--list", "encordia/session/dirty"]).trim(),
            "encordia/session/dirty"
        );
    }

    #[tokio::test]
    async fn removing_a_detached_worktree_with_a_commit_on_no_branch_answers_409_discardable_then_204_with_force()
     {
        let setup = session_worktree_setup().await;
        let dir = setup.add_workflow_worktree("20260101-101010-abcd");
        std::fs::write(dir.join("work.txt"), "work\n").unwrap();
        git_in(&dir, &["add", "work.txt"]);
        git_in(&dir, &["commit", "--quiet", "-m", "lonely"]);
        let before = (setup.on_disk(), setup.registered());

        let (status, text) = setup.remove(&dir).await;

        assert_eq!(status, StatusCode::CONFLICT, "{text}");
        assert_eq!(
            json_body(&text),
            serde_json::json!({
                "kind": "discardable",
                "uncommitted_files": 0,
                "unkept_commits": 1,
            })
        );
        assert_eq!((setup.on_disk(), setup.registered()), before);

        let (status, text) = setup
            .remove_in(&setup.project_id.to_string(), &dir, true)
            .await;

        assert_eq!(status, StatusCode::NO_CONTENT, "{text}");
        assert!(!dir.exists());
        assert!(!setup.registered().contains(dir.to_str().unwrap()));
    }

    #[tokio::test]
    async fn a_commit_a_tag_keeps_is_not_a_commit_on_no_branch() {
        let setup = session_worktree_setup().await;
        let dir = setup.add_workflow_worktree("20260101-101010-abcd");
        std::fs::write(dir.join("work.txt"), "work\n").unwrap();
        git_in(&dir, &["add", "work.txt"]);
        git_in(&dir, &["commit", "--quiet", "-m", "tagged"]);
        git_in(&dir, &["tag", "kept"]);

        let (status, text) = setup.remove(&dir).await;

        assert_eq!(status, StatusCode::NO_CONTENT, "{text}");
        assert!(!dir.exists());
    }

    #[tokio::test]
    async fn a_worktree_on_a_branch_counts_no_lost_commit() {
        let setup = session_worktree_setup().await;
        let dir = setup.add_session_worktree("ahead");
        std::fs::write(dir.join("work.txt"), "work\n").unwrap();
        git_in(&dir, &["add", "work.txt"]);
        git_in(&dir, &["commit", "--quiet", "-m", "on the branch"]);

        let (status, text) = setup.remove(&dir).await;

        assert_eq!(status, StatusCode::NO_CONTENT, "{text}");
        assert!(!dir.exists());
        assert_eq!(
            git_in(
                &setup.repo,
                &["rev-list", "--count", "encordia/session/ahead"]
            )
            .trim(),
            "2"
        );
    }

    #[tokio::test]
    async fn a_blocker_wins_over_uncommitted_files_even_with_force() {
        let setup = session_worktree_setup().await;
        let dir = setup.add_session_worktree("busy");
        std::fs::write(dir.join("untracked.txt"), "untracked\n").unwrap();
        git_in(&setup.repo, &["worktree", "lock", dir.to_str().unwrap()]);

        for force in [false, true] {
            let (status, text) = setup
                .remove_in(&setup.project_id.to_string(), &dir, force)
                .await;

            assert_eq!(status, StatusCode::CONFLICT, "force {force}: {text}");
            assert_eq!(
                json_body(&text),
                serde_json::json!({
                    "kind": "blocked",
                    "blockers": [{ "kind": "locked", "reason": null }],
                })
            );
        }

        assert!(dir.join("untracked.txt").exists());
    }

    #[tokio::test]
    async fn removing_a_hand_made_worktree_keeps_its_parent_folder() {
        let setup = session_worktree_setup().await;
        let parent = setup._temp.path().canonicalize().unwrap().join("elsewhere");
        std::fs::create_dir_all(&parent).unwrap();
        let dir = parent.join("wt");
        git_in(
            &setup.repo,
            &[
                "worktree",
                "add",
                "--quiet",
                "-b",
                "mine",
                dir.to_str().unwrap(),
            ],
        );

        let (status, text) = setup.remove(&dir).await;

        assert_eq!(status, StatusCode::NO_CONTENT, "{text}");
        assert!(!dir.exists());
        assert!(parent.is_dir());
        assert_eq!(
            git_in(&setup.repo, &["branch", "--list", "mine"]).trim(),
            "mine"
        );
    }

    #[tokio::test]
    async fn removing_the_root_or_a_path_outside_the_project_s_worktrees_answers_400_and_touches_nothing()
     {
        let setup = session_worktree_setup().await;
        let dir = setup.add_session_worktree("kept");
        let stranger = setup._temp.path().canonicalize().unwrap().join("stranger");
        std::fs::create_dir_all(&stranger).unwrap();
        let before = (setup.on_disk(), setup.registered());

        for path in [
            setup.repo.clone(),
            stranger.clone(),
            dir.join("nested"),
            dir.join("../kept"),
        ] {
            let (status, text) = setup.remove(&path).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{path:?}: {text}");
        }

        assert_eq!((setup.on_disk(), setup.registered()), before);
        assert!(setup.repo.join("README").exists());
        assert!(dir.exists() && stranger.exists());
    }

    #[tokio::test]
    async fn removing_a_worktree_of_an_unknown_project_or_of_none_answers_404() {
        let setup = session_worktree_setup().await;
        let dir = setup.add_session_worktree("kept");

        for project in ["9999", "none", "abc"] {
            let (status, text) = setup.remove_in(project, &dir, false).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{project}: {text}");
        }

        assert!(dir.exists());
    }

    #[tokio::test]
    async fn removing_a_worktree_without_git_on_the_path_answers_422_and_removes_nothing() {
        let no_git = session_worktree_setup_with(crate::git::Git::new(None)).await;
        let dir = no_git.add_session_worktree("kept");

        let (status, text) = no_git.remove(&dir).await;

        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{text}");
        assert!(text.contains("`git` was not found"), "{text}");
        assert!(dir.exists());
        assert!(no_git.registered().contains(dir.to_str().unwrap()));
    }

    #[tokio::test]
    async fn removing_a_worktree_of_a_project_with_no_repository_answers_422() {
        let setup = session_worktree_setup().await;
        let plain = setup._temp.path().canonicalize().unwrap().join("plain");
        std::fs::create_dir_all(&plain).unwrap();
        let plain_id = setup.declare(&plain).await;
        let insert = Connection::open(&setup.archive).unwrap();
        let elsewhere = setup._temp.path().canonicalize().unwrap().join("wt-plain");
        make_worktree(&setup.repo, &elsewhere, "wt-plain");
        insert_project_session(&insert, &plain, "s-plain", &elsewhere, Some("wt-plain"));
        drop(insert);

        let (status, text) = setup
            .remove_in(&plain_id.to_string(), &elsewhere, false)
            .await;

        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{text}");
        assert!(text.contains("no git repository"), "{text}");
        assert!(elsewhere.exists());
    }

    #[tokio::test]
    async fn a_malformed_removal_body_answers_422() {
        let setup = session_worktree_setup().await;
        let dir = setup.add_session_worktree("kept");

        let (status, _) = json_request(
            &setup.router,
            "POST",
            &format!("/api/projects/{}/worktrees/remove", setup.project_id),
            serde_json::json!({ "force": false }),
        )
        .await;

        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(dir.exists());
    }

    #[tokio::test]
    async fn removing_a_worktree_leaves_the_archive_as_it_was() {
        let setup = session_worktree_setup().await;
        let dir = setup.add_session_worktree("ran");
        let conn = Connection::open(&setup.archive).unwrap();
        insert_project_session(&conn, &setup.repo, "s-ran", &dir, Some("ran"));
        drop(conn);
        let sessions_before = request(&setup.router, "/api/sessions").await;
        let workflows_before = request(
            &setup.router,
            &format!("/api/projects/{}/workflows", setup.project_id),
        )
        .await;

        let (status, text) = setup.remove(&dir).await;

        assert_eq!(status, StatusCode::NO_CONTENT, "{text}");
        assert!(!dir.exists());
        assert_eq!(
            request(&setup.router, "/api/sessions").await,
            sessions_before
        );
        assert_eq!(
            request(
                &setup.router,
                &format!("/api/projects/{}/workflows", setup.project_id)
            )
            .await,
            workflows_before
        );
        assert_eq!(sessions_before.1.as_array().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn launching_in_a_new_session_worktree_starts_at_the_default_branch_and_runs_there() {
        let setup = session_worktree_setup().await;
        // The root has moved on and holds uncommitted changes: none of it
        // may reach the new worktree.
        std::fs::write(setup.repo.join("later.txt"), "later\n").unwrap();
        git_in(&setup.repo, &["add", "later.txt"]);
        git_in(&setup.repo, &["commit", "--quiet", "-m", "later"]);
        std::fs::write(setup.repo.join("README"), "edited\n").unwrap();
        std::fs::write(setup.repo.join("scratch.txt"), "scratch\n").unwrap();

        let (status, text) = setup
            .launch(serde_json::json!({ "name": "feature-x" }))
            .await;

        assert_eq!(status, StatusCode::CREATED, "{text}");
        let dir = setup.worktree_dir("feature-x");
        let launched = json_body(&text);
        assert_eq!(launched["cwd"], dir.to_str().unwrap());
        assert_eq!(git_in(&dir, &["rev-parse", "HEAD"]).trim(), setup.base);
        assert_eq!(
            git_in(&dir, &["rev-parse", "--abbrev-ref", "HEAD"]).trim(),
            "encordia/session/feature-x"
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("README")).unwrap(),
            "readme\n"
        );
        assert!(!dir.join("later.txt").exists());
        assert!(!dir.join("scratch.txt").exists());
        let (_, all) = request(&setup.router, "/api/terminals").await;
        assert_eq!(all[0]["id"], launched["terminal_id"]);
        assert_eq!(all[0]["cwd"], dir.to_str().unwrap());
    }

    #[tokio::test]
    async fn a_new_session_worktree_without_a_name_takes_the_time_and_is_listed_and_launchable_afterwards()
     {
        let setup = session_worktree_setup().await;

        let (status, text) = setup.launch(serde_json::json!({})).await;

        assert_eq!(status, StatusCode::CREATED, "{text}");
        let dir = PathBuf::from(json_body(&text)["cwd"].as_str().unwrap());
        let slug = dir.file_name().unwrap().to_str().unwrap().to_string();
        assert_eq!(dir.parent().unwrap(), setup.worktree_dir(""));
        let digits = |part: &str, len: usize| {
            part.len() == len && part.bytes().all(|byte| byte.is_ascii_digit())
        };
        let (date, time) = slug.split_once('-').unwrap();
        assert!(digits(date, 8) && digits(time, 6), "{slug}");
        let branches = git_in(
            &setup.repo,
            &[
                "for-each-ref",
                "--format=%(refname:short)",
                "refs/heads/encordia/session",
            ],
        );
        assert_eq!(branches.trim(), format!("encordia/session/{slug}"));
        // Part 1 lists it, named after its directory, and accepts it.
        let (_, project) = request(
            &setup.router,
            &format!("/api/projects/{}", setup.project_id),
        )
        .await;
        assert_eq!(
            project["worktrees"],
            serde_json::json!([{ "name": slug, "path": dir.to_str().unwrap() }])
        );
        let (status, text) = setup
            .launch_body(serde_json::json!({
                "project_id": setup.project_id,
                "source": "omp",
                "cwd": dir.to_str().unwrap(),
            }))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{text}");
    }

    #[tokio::test]
    async fn a_new_session_worktree_is_refused_with_422_and_its_own_message_when_it_cannot_start() {
        let no_git = session_worktree_setup_with(crate::git::Git::new(None)).await;
        let (status, no_git_message) = no_git.launch(serde_json::json!({})).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{no_git_message}");
        assert!(no_git_message.contains("`git` was not found"));

        let setup = session_worktree_setup().await;
        let plain = setup._temp.path().join("plain");
        std::fs::create_dir_all(&plain).unwrap();
        let plain_id = setup.declare(&plain).await;
        let before = setup.on_disk();
        let (status, no_repository_message) =
            setup.launch_for(plain_id, serde_json::json!({})).await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{no_repository_message}"
        );
        assert!(no_repository_message.contains("has no git repository"));

        git_in(
            &setup.repo,
            &["update-ref", "-d", "refs/remotes/origin/main"],
        );
        let before_default = setup.on_disk();
        let (status, no_default_message) = setup.launch(serde_json::json!({})).await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{no_default_message}"
        );
        assert!(no_default_message.contains("no Default branch"));

        assert_ne!(no_git_message, no_repository_message);
        assert_ne!(no_repository_message, no_default_message);
        assert_eq!(setup.on_disk(), before);
        assert_eq!(setup.on_disk(), before_default);
        assert!(!no_git.session_root.exists());
    }

    #[tokio::test]
    async fn a_bare_repository_root_refuses_a_new_session_worktree_with_the_repository_status_reason()
     {
        let setup = session_worktree_setup().await;
        let bare = std::fs::canonicalize(setup._temp.path())
            .unwrap()
            .join("bare.git");
        git_in(
            &setup.repo,
            &["clone", "--quiet", "--bare", ".", bare.to_str().unwrap()],
        );
        // A Default branch, so that only the bare root is refused.
        git_in(&bare, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        let bare_id = setup.declare(&bare).await;
        let branches = git_in(&bare, &["branch", "--list"]);

        let (status, text) = setup.launch_for(bare_id, serde_json::json!({})).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{text}");
        assert!(text.contains("not a git working tree"), "{text}");
        assert!(!setup.session_root.join(bare_id.to_string()).exists());
        assert_eq!(git_in(&bare, &["branch", "--list"]), branches);
    }

    #[tokio::test]
    async fn a_taken_session_worktree_name_answers_409_and_changes_nothing_on_disk() {
        let setup = session_worktree_setup().await;
        let (status, text) = setup.launch(serde_json::json!({ "name": "taken" })).await;
        assert_eq!(status, StatusCode::CREATED, "{text}");
        git_in(
            &setup.repo,
            &["branch", "encordia/session/branch-only", "HEAD"],
        );
        std::fs::create_dir_all(setup.worktree_dir("directory-only")).unwrap();
        let before = setup.on_disk();

        let (status, directory_taken) = setup.launch(serde_json::json!({ "name": "taken" })).await;
        assert_eq!(status, StatusCode::CONFLICT, "{directory_taken}");
        assert!(directory_taken.contains(setup.worktree_dir("taken").to_str().unwrap()));
        let (status, branch_taken) = setup
            .launch(serde_json::json!({ "name": "branch-only" }))
            .await;
        assert_eq!(status, StatusCode::CONFLICT, "{branch_taken}");
        assert!(branch_taken.contains("encordia/session/branch-only"));
        let (status, directory_only) = setup
            .launch(serde_json::json!({ "name": "directory-only" }))
            .await;
        assert_eq!(status, StatusCode::CONFLICT, "{directory_only}");

        assert_eq!(setup.on_disk(), before);
    }

    #[tokio::test]
    async fn a_git_failure_creating_a_session_worktree_answers_500_and_leaves_no_directory() {
        let setup = session_worktree_setup().await;
        // A branch `encordia/session` makes every `encordia/session/<slug>`
        // impossible to create, though none exists.
        git_in(&setup.repo, &["branch", "encordia/session", "HEAD"]);
        let before = setup.on_disk();

        let (status, text) = setup.launch(serde_json::json!({ "name": "doomed" })).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{text}");

        assert!(
            !setup
                .session_root
                .join(setup.project_id.to_string())
                .exists()
        );
        assert_eq!(setup.on_disk(), before);
    }

    /// The paths git registers as worktrees of `repo`.
    fn registered_worktrees(repo: &Path) -> String {
        git_in(repo, &["worktree", "list", "--porcelain"])
    }

    #[tokio::test]
    async fn a_terminal_that_fails_to_start_leaves_no_session_worktree_and_answers_its_own_error() {
        let setup = session_worktree_setup_running(
            crate::git::Git::new(std::env::var_os("PATH")),
            "/nonexistent/omp",
        )
        .await;
        let before = setup.on_disk();
        let registered = registered_worktrees(&setup.repo);

        let (status, text) = setup.launch(serde_json::json!({ "name": "doomed" })).await;

        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{text}");
        assert!(text.contains("/nonexistent/omp"), "{text}");
        assert!(!setup.worktree_dir("doomed").exists());
        assert_eq!(registered_worktrees(&setup.repo), registered);
        assert_eq!(setup.on_disk(), before);
        assert!(!git_in(&setup.repo, &["branch", "--list"]).contains("doomed"));
        // The name is free again.
        let (status, _) = setup.launch(serde_json::json!({ "name": "doomed" })).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    }

    #[tokio::test]
    async fn a_taken_name_is_never_cleaned_up_when_the_terminal_would_not_start_either() {
        let setup = session_worktree_setup_running(
            crate::git::Git::new(std::env::var_os("PATH")),
            "/nonexistent/omp",
        )
        .await;
        let dir = setup.worktree_dir("mine");
        std::fs::create_dir_all(dir.parent().unwrap()).unwrap();
        git_in(
            &setup.repo,
            &[
                "worktree",
                "add",
                "-b",
                "encordia/session/mine",
                dir.to_str().unwrap(),
                "HEAD",
            ],
        );
        std::fs::write(dir.join("work.txt"), "unsaved\n").unwrap();
        let before = setup.on_disk();
        let registered = registered_worktrees(&setup.repo);

        let (status, text) = setup.launch(serde_json::json!({ "name": "mine" })).await;

        assert_eq!(status, StatusCode::CONFLICT, "{text}");
        assert_eq!(setup.on_disk(), before);
        assert_eq!(registered_worktrees(&setup.repo), registered);
        assert_eq!(
            std::fs::read_to_string(dir.join("work.txt")).unwrap(),
            "unsaved\n"
        );
    }

    #[tokio::test]
    async fn a_terminal_that_started_leaves_its_session_worktree_and_branch_in_place() {
        let setup = session_worktree_setup().await;

        let (status, text) = setup.launch(serde_json::json!({ "name": "kept" })).await;

        assert_eq!(status, StatusCode::CREATED, "{text}");
        assert!(setup.worktree_dir("kept").is_dir());
        assert!(registered_worktrees(&setup.repo).contains("session-worktrees"));
        assert!(git_in(&setup.repo, &["branch", "--list"]).contains("encordia/session/kept"));
    }

    #[tokio::test]
    async fn a_session_worktree_name_that_is_not_a_slug_answers_400_and_a_malformed_target_422() {
        let setup = session_worktree_setup().await;
        let before = setup.on_disk();

        for name in [
            "a/b",
            "..",
            "../escape",
            "a..b",
            ".hidden",
            "x y",
            "trailing.",
            "n.lock",
        ] {
            let (status, text) = setup.launch(serde_json::json!({ "name": name })).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{name}: {text}");
        }
        let long = "n".repeat(61);
        let (status, _) = setup.launch(serde_json::json!({ "name": long })).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let both = serde_json::json!({
            "project_id": setup.project_id,
            "source": "omp",
            "cwd": setup.repo.to_str().unwrap(),
            "new_worktree": {},
        });
        let neither = serde_json::json!({ "project_id": setup.project_id, "source": "omp" });
        for body in [both, neither] {
            let (status, text) = setup.launch_body(body).await;
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{text}");
        }

        assert_eq!(setup.on_disk(), before);
        let (_, all) = request(&setup.router, "/api/terminals").await;
        assert_eq!(all, serde_json::json!([]));
    }

    #[tokio::test]
    async fn launching_with_a_bad_model_name_or_source_answers_400() {
        let setup = launch_setup().await;

        for extra in [
            serde_json::json!({ "model": "--dangerous" }),
            serde_json::json!({ "model": "two words" }),
            serde_json::json!({ "model": "$(id)" }),
            serde_json::json!({ "model": "a".repeat(201) }),
            serde_json::json!({ "name": "two\nlines" }),
            serde_json::json!({ "name": "n".repeat(101) }),
            serde_json::json!({ "source": "vim" }),
        ] {
            let (status, text) = setup.launch(extra.clone()).await;

            assert_eq!(status, StatusCode::BAD_REQUEST, "{extra}: {text}");
            assert!(!text.is_empty(), "{extra}: the reason is given");
        }
    }

    #[tokio::test]
    async fn launching_outside_the_project_answers_400() {
        let setup = launch_setup().await;
        let outside = setup.repo.parent().unwrap().to_path_buf();
        let inside = setup.repo.join("src");
        std::fs::create_dir_all(&inside).unwrap();

        for cwd in [
            outside.to_str().unwrap().to_string(),
            inside.to_str().unwrap().to_string(),
            format!("{}/..", setup.repo.display()),
            "relative".to_string(),
            String::new(),
        ] {
            let (status, text) = setup.launch(serde_json::json!({ "cwd": cwd })).await;

            assert_eq!(status, StatusCode::BAD_REQUEST, "{cwd:?}: {text}");
        }
    }

    #[tokio::test]
    async fn launching_in_an_unknown_project_answers_404() {
        let setup = launch_setup().await;

        let (status, _) = setup
            .launch(serde_json::json!({ "project_id": setup.project_id + 100 }))
            .await;

        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn launching_a_program_that_is_not_on_the_path_answers_422_naming_it() {
        let setup = launch_setup().await;
        let router = terminal_router(&setup.path, "encordia-no-such-claude", "/bin/cat");

        let (status, text) = json_request(
            &router,
            "POST",
            "/api/terminals",
            setup.body(serde_json::json!({ "source": "claude-code" })),
        )
        .await;

        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{text}");
        assert!(text.contains("encordia-no-such-claude"), "{text}");
        assert!(text.contains("PATH"), "{text}");
        let (status, _) = json_request(
            &router,
            "POST",
            "/api/terminals",
            setup.body(serde_json::json!({ "source": "omp" })),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::CREATED,
            "the other Source's program is found"
        );
    }

    #[tokio::test]
    async fn launching_a_copilot_cli_session_answers_201_and_starts_a_terminal_on_a_uuid() {
        let setup = launch_setup().await;

        let (status, text) = setup
            .launch(serde_json::json!({
                "source": "copilot",
                "model": "auto",
                "name": "my session",
            }))
            .await;

        assert_eq!(status, StatusCode::CREATED, "{text}");
        let (_, all) = request(&setup.router, "/api/terminals").await;
        assert_eq!(all[0]["source"], "copilot");
        assert_eq!(all[0]["current_session"].as_str().unwrap().len(), 36);
    }

    #[tokio::test]
    async fn resuming_a_copilot_cli_session_answers_201_and_starts_a_terminal_on_its_id() {
        let setup = resume_setup().await;
        let conn = Connection::open(&setup.path).unwrap();
        conn.execute(
            "INSERT INTO sessions (source, session_id, cwd) VALUES ('copilot', 'copilot-sid', ?1)",
            rusqlite::params![setup.repo.to_str().unwrap()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO session_projects (source, session_id, project_id, worktree)
             VALUES ('copilot', 'copilot-sid', ?1, NULL)",
            rusqlite::params![setup.project_id],
        )
        .unwrap();
        drop(conn);

        let (status, text) = setup
            .resume("copilot", "copilot-sid", serde_json::json!({}))
            .await;

        assert_eq!(status, StatusCode::CREATED, "{text}");
        let id = json_body(&text)["terminal_id"]
            .as_str()
            .unwrap()
            .to_string();
        let (_, row) = request(&setup.router, &format!("/api/terminals/{id}")).await;
        assert_eq!(row["source"], "copilot", "{row}");
        assert_eq!(row["cwd"], setup.repo.to_str().unwrap());
        assert_eq!(row["current_session"], "copilot-sid");
    }

    // --- OpenCode: launched and resumed from encordia (milestone 9b).

    #[tokio::test]
    async fn launching_an_opencode_session_answers_201_and_starts_a_terminal_on_it() {
        let setup = launch_setup().await;

        let (status, text) = setup
            .launch(serde_json::json!({
                "source": "opencode",
                "model": "anthropic/claude-sonnet-5-5",
                "name": "my session",
            }))
            .await;

        assert_eq!(status, StatusCode::CREATED, "{text}");
        let (_, all) = request(&setup.router, "/api/terminals").await;
        assert_eq!(all[0]["source"], "opencode");
        assert!(
            all[0]["current_session"]
                .as_str()
                .unwrap()
                .starts_with("ses_")
        );
    }

    #[tokio::test]
    async fn an_opencode_launch_with_a_bad_model_or_name_or_cwd_answers_400() {
        let setup = launch_setup().await;

        for extra in [
            serde_json::json!({ "model": "--dangerous" }),
            serde_json::json!({ "model": "anthropic/claude#high" }),
            serde_json::json!({ "name": "two\nlines" }),
            serde_json::json!({ "cwd": setup.repo.parent().unwrap().to_str().unwrap() }),
        ] {
            let mut with_source = extra.clone();
            with_source["source"] = serde_json::json!("opencode");
            let (status, text) = setup.launch(with_source).await;

            assert_eq!(status, StatusCode::BAD_REQUEST, "{extra}: {text}");
        }
        let (_, all) = request(&setup.router, "/api/terminals").await;
        assert_eq!(all, serde_json::json!([]));
    }

    #[tokio::test]
    async fn an_opencode_launch_without_the_program_answers_422_naming_it() {
        let setup = launch_setup().await;
        let router = terminal_router_with(
            &setup.path,
            TerminalConfig {
                opencode_program: "encordia-no-such-opencode".to_string(),
                ..terminal_config()
            },
        );

        let (status, text) = json_request(
            &router,
            "POST",
            "/api/terminals",
            setup.body(serde_json::json!({ "source": "opencode" })),
        )
        .await;

        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{text}");
        assert!(text.contains("encordia-no-such-opencode"), "{text}");
        assert!(text.contains("PATH"), "{text}");
    }

    #[tokio::test]
    async fn resuming_an_opencode_session_answers_201_and_starts_a_terminal_on_its_id() {
        let setup = resume_setup().await;
        let store = crate::opencode_store::OpenCodeStore::fixture();
        let mut conn = Connection::open(&setup.path).unwrap();
        index_source(
            &mut conn,
            &encordia_core::opencode::OpenCodeAdapter,
            store.root(),
        )
        .unwrap();
        // The fixture's recorded directory is not a real one: move the
        // session into the project, working directory and all.
        conn.execute(
            "UPDATE sessions SET cwd = ?1 WHERE source = 'opencode' AND session_id = 'ses_root_priced'",
            rusqlite::params![setup.repo.to_str().unwrap()],
        )
        .unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO session_projects (source, session_id, project_id, worktree)
             VALUES ('opencode', 'ses_root_priced', ?1, NULL)",
            rusqlite::params![setup.project_id],
        )
        .unwrap();
        drop(conn);

        let (status, text) = setup
            .resume(
                "opencode",
                "ses_root_priced",
                serde_json::json!({ "model": "anthropic/claude-sonnet-5-5", "name": "again" }),
            )
            .await;

        assert_eq!(status, StatusCode::CREATED, "{text}");
        let id = json_body(&text)["terminal_id"]
            .as_str()
            .unwrap()
            .to_string();
        let (_, row) = request(&setup.router, &format!("/api/terminals/{id}")).await;
        assert_eq!(row["source"], "opencode", "{row}");
        assert_eq!(row["project_id"], setup.project_id);
        assert_eq!(row["cwd"], setup.repo.to_str().unwrap());
        assert_eq!(row["current_session"], "ses_root_priced");
        assert_eq!(row["previous_sessions"], serde_json::json!([]));
        assert_eq!(
            setup.launched_name("opencode", "ses_root_priced").await,
            "again"
        );

        // The Terminal runs it: resuming opens that Terminal, nothing starts.
        let (status, again) = setup
            .resume("opencode", "ses_root_priced", serde_json::json!({}))
            .await;
        assert_eq!(status, StatusCode::OK, "{again}");
        assert_eq!(json_body(&again)["terminal_id"], id.as_str());
        let (_, all) = request(&setup.router, "/api/terminals").await;
        assert_eq!(ids(&all), [id.as_str()]);
    }

    #[tokio::test]
    async fn resuming_a_session_of_a_source_encordia_does_not_know_still_answers_404() {
        let setup = launch_setup().await;

        let (status, _) = json_request(
            &setup.router,
            "POST",
            "/api/terminals",
            serde_json::json!({ "resume": { "source": "not-a-source", "session_id": "x" } }),
        )
        .await;

        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn launching_a_source_encordia_does_not_know_answers_400_naming_the_four_sources() {
        let setup = launch_setup().await;

        let (status, text) = setup
            .launch(serde_json::json!({ "source": "not-a-source" }))
            .await;

        assert_eq!(status, StatusCode::BAD_REQUEST, "{text}");
        for name in ["claude-code", "omp", "opencode", "copilot"] {
            assert!(text.contains(name), "{name} missing from: {text}");
        }
        let (_, all) = request(&setup.router, "/api/terminals").await;
        assert_eq!(all, serde_json::json!([]));
    }

    #[tokio::test]
    async fn an_opencode_session_is_served_by_the_read_routes() {
        let (_temp, path) = temp_archive();
        let store = crate::opencode_store::OpenCodeStore::fixture();
        let mut conn = Connection::open(&path).unwrap();
        index_source(
            &mut conn,
            &encordia_core::opencode::OpenCodeAdapter,
            store.root(),
        )
        .unwrap();
        let router = router(state_at(&path, None));

        let (status, detail) = request(&router, "/api/sessions/opencode/ses_root_priced").await;

        assert_eq!(status, StatusCode::OK, "{detail}");
        assert_eq!(detail["session"]["source"], "opencode");
        assert_eq!(detail["session"]["id"], "ses_root_priced");
        let (status, list) = request(&router, "/api/sessions").await;
        assert_eq!(status, StatusCode::OK, "{list}");
        let mut ids: Vec<&str> = list
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row["source"] == "opencode")
            .map(|row| row["session_id"].as_str().unwrap())
            .collect();
        ids.sort();
        assert_eq!(
            ids,
            [
                "ses_fork",
                "ses_orphan",
                "ses_root_agents",
                "ses_root_priced",
                "ses_root_tools",
                "ses_root_unpriced"
            ]
        );
    }

    #[tokio::test]
    async fn launching_in_a_directory_that_no_longer_exists_answers_422() {
        let setup = launch_setup().await;
        std::fs::remove_dir_all(&setup.repo).unwrap();

        let (status, text) = setup.launch(serde_json::json!({})).await;

        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{text}");
        assert!(text.contains("does not exist"), "{text}");
    }

    #[tokio::test]
    async fn launching_needs_a_json_body_with_its_required_fields() {
        let setup = launch_setup().await;

        let (status, _) = json_request(
            &setup.router,
            "POST",
            "/api/terminals",
            serde_json::json!({ "project_id": setup.project_id }),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

        let response = setup
            .router
            .clone()
            .oneshot(
                authed()
                    .method("POST")
                    .uri("/api/terminals")
                    .header("content-type", "text/plain")
                    .body(Body::from(setup.body(serde_json::json!({})).to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
    }

    impl LaunchSetup {
        /// Declares a second project on a fresh repository and returns its
        /// id and root.
        async fn another_project(&self) -> (i64, PathBuf) {
            let repo = self.repo.parent().unwrap().join("other");
            std::fs::create_dir_all(repo.join(".git")).unwrap();
            let (status, text) = json_request(
                &self.router,
                "POST",
                "/api/projects",
                serde_json::json!({ "path": repo.to_str().unwrap() }),
            )
            .await;
            assert_eq!(status, StatusCode::CREATED, "{text}");
            (json_body(&text)["id"].as_i64().unwrap(), repo)
        }

        /// Launches on `source` in `cwd`, a directory of project `project_id`.
        async fn launch_in(&self, project_id: i64, cwd: &Path, source: &str) -> String {
            let (status, text) = json_request(
                &self.router,
                "POST",
                "/api/terminals",
                serde_json::json!({
                    "project_id": project_id,
                    "cwd": cwd.to_str().unwrap(),
                    "source": source,
                }),
            )
            .await;
            assert_eq!(status, StatusCode::CREATED, "{text}");
            json_body(&text)["terminal_id"]
                .as_str()
                .unwrap()
                .to_string()
        }
    }

    fn ids(rows: &Value) -> Vec<&str> {
        rows.as_array()
            .unwrap()
            .iter()
            .map(|row| row["id"].as_str().unwrap())
            .collect()
    }

    #[tokio::test]
    async fn listing_terminals_gives_the_most_recently_started_first_and_filters_by_project() {
        let setup = launch_setup().await;
        let (other_id, other_repo) = setup.another_project().await;
        let first = setup.launch_in(setup.project_id, &setup.repo, "omp").await;
        let second = setup.launch_in(other_id, &other_repo, "omp").await;
        let third = setup
            .launch_in(setup.project_id, &setup.repo, "claude-code")
            .await;

        let (status, all) = request(&setup.router, "/api/terminals").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(ids(&all), [third.as_str(), second.as_str(), first.as_str()]);

        let (_, mine) = request(
            &setup.router,
            &format!("/api/terminals?project_id={}", setup.project_id),
        )
        .await;
        assert_eq!(ids(&mine), [third.as_str(), first.as_str()]);
        let (_, others) = request(
            &setup.router,
            &format!("/api/terminals?project_id={other_id}"),
        )
        .await;
        assert_eq!(ids(&others), [second.as_str()]);
        let (status, none) = request(&setup.router, "/api/terminals?project_id=999999").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(none, serde_json::json!([]));
        let (status, _) = request(&setup.router, "/api/terminals?project_id=abc").await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn a_terminal_row_describes_where_and_how_it_runs() {
        let setup = launch_setup().await;
        let omp = setup.launch_in(setup.project_id, &setup.repo, "omp").await;
        let claude = setup
            .launch_in(setup.project_id, &setup.repo, "claude-code")
            .await;

        let (status, row) = request(&setup.router, &format!("/api/terminals/{omp}")).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(row["id"], omp);
        assert_eq!(row["project_id"], setup.project_id);
        assert_eq!(row["source"], "omp");
        assert_eq!(row["cwd"], setup.repo.to_str().unwrap());
        assert!(
            DateTime::parse_from_rfc3339(row["started_at"].as_str().unwrap()).is_ok(),
            "{row}"
        );
        assert_eq!(row["state"], "running");
        assert_eq!(row["exit_code"], Value::Null);
        // oh-my-pi has no session until session following lands.
        assert_eq!(row["current_session"], Value::Null);
        assert_eq!(row["previous_sessions"], serde_json::json!([]));

        // A Claude Code launch has its generated session id from the start,
        // the one recorded as a Launched session.
        let (_, row) = request(&setup.router, &format!("/api/terminals/{claude}")).await;
        assert_eq!(row["source"], "claude-code");
        let session_id = row["current_session"].as_str().unwrap();
        let conn = Connection::open(&setup.path).unwrap();
        let recorded: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM launched_sessions WHERE source = 'claude-code' AND session_id = ?1",
                [session_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(recorded, 1);
    }

    #[tokio::test]
    async fn an_unknown_terminal_is_404_to_get_and_to_close() {
        let setup = launch_setup().await;
        let unknown = "0123456789abcdef0123456789abcdef";

        let (status, _) = request(&setup.router, &format!("/api/terminals/{unknown}")).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (status, _) = json_request(
            &setup.router,
            "DELETE",
            &format!("/api/terminals/{unknown}"),
            Value::Null,
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn closing_a_terminal_answers_204_removes_it_and_never_reuses_its_id() {
        let setup = launch_setup().await;
        let id = setup.launch_in(setup.project_id, &setup.repo, "omp").await;
        let other = setup.launch_in(setup.project_id, &setup.repo, "omp").await;

        let (status, text) = json_request(
            &setup.router,
            "DELETE",
            &format!("/api/terminals/{id}"),
            Value::Null,
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{text}");
        assert!(text.is_empty());

        let (status, _) = request(&setup.router, &format!("/api/terminals/{id}")).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (_, all) = request(&setup.router, "/api/terminals").await;
        assert_eq!(ids(&all), [other.as_str()]);
        let (status, _) = json_request(
            &setup.router,
            "DELETE",
            &format!("/api/terminals/{id}"),
            Value::Null,
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let again = setup.launch_in(setup.project_id, &setup.repo, "omp").await;
        assert_ne!(again, id);
    }

    const CLAUDE_SESSION: &str = "0f6c2a4e-1111-4c2b-9d3e-5a6b7c8d9e0f";

    impl LaunchSetup {
        /// Indexes the fixtures, then moves the Claude Code fixture session
        /// and one oh-my-pi fixture session (its id is returned) into this
        /// project, working directory and all: sessions that can be resumed.
        fn adopt_fixture_sessions(&self) -> String {
            index_fixtures_at(&self.path);
            let conn = Connection::open(&self.path).unwrap();
            let omp_session: String = conn
                .query_row(
                    "SELECT session_id FROM sessions WHERE source = 'omp' LIMIT 1",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            for (source, session_id) in [("claude-code", CLAUDE_SESSION), ("omp", &omp_session)] {
                conn.execute(
                    "UPDATE sessions SET cwd = ?1 WHERE source = ?2 AND session_id = ?3",
                    rusqlite::params![self.repo.to_str().unwrap(), source, session_id],
                )
                .unwrap();
                conn.execute(
                    "INSERT OR REPLACE INTO session_projects (source, session_id, project_id, worktree)
                     VALUES (?1, ?2, ?3, NULL)",
                    rusqlite::params![source, session_id, self.project_id],
                )
                .unwrap();
            }
            omp_session
        }

        /// `POST /api/terminals` in resume mode, `extra` (model, name) merged in.
        async fn resume(
            &self,
            source: &str,
            session_id: &str,
            extra: Value,
        ) -> (StatusCode, String) {
            let mut body = serde_json::json!({
                "resume": { "source": source, "session_id": session_id },
            });
            for (key, value) in extra.as_object().unwrap() {
                body[key] = value.clone();
            }
            json_request(&self.router, "POST", "/api/terminals", body).await
        }

        async fn close_terminal(&self, terminal_id: &str) {
            let (status, text) = json_request(
                &self.router,
                "DELETE",
                &format!("/api/terminals/{terminal_id}"),
                Value::Null,
            )
            .await;
            assert_eq!(status, StatusCode::NO_CONTENT, "{text}");
        }

        /// The session's `name` on its detail (`launched` must be true).
        async fn launched_name(&self, source: &str, session_id: &str) -> Value {
            let (_, detail) = request(
                &self.router,
                &format!("/api/sessions/{source}/{session_id}"),
            )
            .await;
            assert_eq!(detail["launched"], true, "{detail}");
            detail["name"].clone()
        }
    }

    #[tokio::test]
    async fn resuming_a_session_answers_201_with_a_terminal_of_its_project_running_it() {
        let setup = resume_setup().await;
        let omp_session = setup.adopt_fixture_sessions();

        for (source, session_id) in [
            ("claude-code", CLAUDE_SESSION),
            ("omp", omp_session.as_str()),
        ] {
            let (status, text) = setup
                .resume(source, session_id, serde_json::json!({}))
                .await;

            assert_eq!(status, StatusCode::CREATED, "{source}: {text}");
            let id = json_body(&text)["terminal_id"]
                .as_str()
                .unwrap()
                .to_string();
            let (_, row) = request(&setup.router, &format!("/api/terminals/{id}")).await;
            assert_eq!(row["project_id"], setup.project_id, "{row}");
            assert_eq!(row["source"], source);
            assert_eq!(row["cwd"], setup.repo.to_str().unwrap());
            assert_eq!(row["current_session"], session_id);
            assert_eq!(row["state"], "running", "{row}");
        }
    }

    #[tokio::test]
    async fn a_resumed_session_shows_launched_with_the_name_and_an_empty_name_keeps_it() {
        let setup = resume_setup().await;
        setup.adopt_fixture_sessions();
        let (_, before) = request(
            &setup.router,
            &format!("/api/sessions/claude-code/{CLAUDE_SESSION}"),
        )
        .await;
        assert_eq!(before["launched"], false);

        let (status, text) = setup
            .resume(
                "claude-code",
                CLAUDE_SESSION,
                serde_json::json!({ "model": "opus", "name": " first name " }),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{text}");
        let (_, list) = request(&setup.router, "/api/sessions").await;
        let row = list
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["session_id"] == CLAUDE_SESSION)
            .unwrap();
        assert_eq!(row["launched"], true);
        assert_eq!(row["name"], "first name");
        assert_eq!(
            setup.launched_name("claude-code", CLAUDE_SESSION).await,
            "first name"
        );

        // Resuming again (once the Terminal is closed: it would only be
        // opened otherwise), with no name and with an empty one: kept.
        let id = json_body(&text)["terminal_id"]
            .as_str()
            .unwrap()
            .to_string();
        setup.close_terminal(&id).await;
        for extra in [
            serde_json::json!({}),
            serde_json::json!({ "name": "" }),
            serde_json::json!({ "name": "  " }),
        ] {
            let (status, again) = setup.resume("claude-code", CLAUDE_SESSION, extra).await;
            assert_eq!(status, StatusCode::CREATED, "{again}");
            assert_eq!(
                setup.launched_name("claude-code", CLAUDE_SESSION).await,
                "first name"
            );
            let id = json_body(&again)["terminal_id"]
                .as_str()
                .unwrap()
                .to_string();
            setup.close_terminal(&id).await;
        }

        // A non-empty name replaces it.
        let (status, again) = setup
            .resume(
                "claude-code",
                CLAUDE_SESSION,
                serde_json::json!({ "name": "second name" }),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{again}");
        assert_eq!(
            setup.launched_name("claude-code", CLAUDE_SESSION).await,
            "second name"
        );
    }

    #[tokio::test]
    async fn resuming_a_session_that_runs_in_a_terminal_opens_that_terminal_instead() {
        let setup = resume_setup().await;
        setup.adopt_fixture_sessions();
        let (status, text) = setup
            .resume(
                "claude-code",
                CLAUDE_SESSION,
                serde_json::json!({ "name": "kept" }),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{text}");
        let id = json_body(&text)["terminal_id"]
            .as_str()
            .unwrap()
            .to_string();

        let (status, again) = setup
            .resume(
                "claude-code",
                CLAUDE_SESSION,
                serde_json::json!({ "name": "ignored", "model": "sonnet" }),
            )
            .await;

        // Nothing is started and the name is not applied.
        assert_eq!(status, StatusCode::OK, "{again}");
        assert_eq!(json_body(&again)["terminal_id"], id.as_str());
        let (_, all) = request(&setup.router, "/api/terminals").await;
        assert_eq!(ids(&all), [id.as_str()]);
        assert_eq!(
            setup.launched_name("claude-code", CLAUDE_SESSION).await,
            "kept"
        );

        // Once that Terminal is closed, the session can be resumed again.
        setup.close_terminal(&id).await;
        let (status, fresh) = setup
            .resume("claude-code", CLAUDE_SESSION, serde_json::json!({}))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{fresh}");
        assert_ne!(json_body(&fresh)["terminal_id"], id.as_str());
    }

    #[tokio::test]
    async fn a_session_of_the_same_id_under_another_source_is_not_the_running_one() {
        let setup = resume_setup().await;
        setup.adopt_fixture_sessions();
        let conn = Connection::open(&setup.path).unwrap();
        // The same id under the other Source, in the same project.
        conn.execute(
            "INSERT INTO sessions (source, session_id, cwd) VALUES ('omp', ?1, ?2)",
            rusqlite::params![CLAUDE_SESSION, setup.repo.to_str().unwrap()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO session_projects (source, session_id, project_id, worktree)
             VALUES ('omp', ?1, ?2, NULL)",
            rusqlite::params![CLAUDE_SESSION, setup.project_id],
        )
        .unwrap();
        drop(conn);
        let (status, first) = setup
            .resume("claude-code", CLAUDE_SESSION, serde_json::json!({}))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{first}");

        let (status, second) = setup
            .resume("omp", CLAUDE_SESSION, serde_json::json!({}))
            .await;

        assert_eq!(status, StatusCode::CREATED, "{second}");
    }

    #[tokio::test]
    async fn resuming_with_an_invalid_model_or_name_answers_400() {
        let setup = resume_setup().await;
        setup.adopt_fixture_sessions();

        for extra in [
            serde_json::json!({ "model": "--dangerous" }),
            serde_json::json!({ "model": "a b" }),
            serde_json::json!({ "name": "line\nbreak" }),
            serde_json::json!({ "name": "x".repeat(101) }),
        ] {
            let (status, text) = setup
                .resume("claude-code", CLAUDE_SESSION, extra.clone())
                .await;

            assert_eq!(status, StatusCode::BAD_REQUEST, "{extra}: {text}");
            assert!(!text.is_empty(), "{extra}: the reason is given");
        }
        let (_, all) = request(&setup.router, "/api/terminals").await;
        assert!(all.as_array().unwrap().is_empty(), "nothing was started");
    }

    #[tokio::test]
    async fn resuming_an_unknown_session_or_source_answers_404() {
        let setup = resume_setup().await;
        setup.adopt_fixture_sessions();

        for (source, session_id) in [
            ("claude-code", "no-such-session"),
            // Known under the other Source only.
            ("omp", CLAUDE_SESSION),
            ("no-such-source", CLAUDE_SESSION),
        ] {
            let (status, text) = setup
                .resume(source, session_id, serde_json::json!({}))
                .await;

            assert_eq!(
                status,
                StatusCode::NOT_FOUND,
                "{source} {session_id}: {text}"
            );
        }
    }

    #[tokio::test]
    async fn resuming_a_session_that_cannot_run_anywhere_answers_422() {
        let setup = resume_setup().await;
        setup.adopt_fixture_sessions();
        let conn = Connection::open(&setup.path).unwrap();
        let elsewhere = setup.repo.parent().unwrap().join("not-a-project");
        std::fs::create_dir_all(&elsewhere).unwrap();
        for (session_id, cwd, project) in [
            ("no-cwd", None, true),
            ("empty-cwd", Some(String::new()), true),
            (
                "no-project",
                Some(elsewhere.to_string_lossy().into_owned()),
                false,
            ),
            (
                "gone",
                Some(setup.repo.join("gone").to_string_lossy().into_owned()),
                true,
            ),
        ] {
            conn.execute(
                "INSERT INTO sessions (source, session_id, cwd) VALUES ('claude-code', ?1, ?2)",
                rusqlite::params![session_id, cwd],
            )
            .unwrap();
            if project {
                conn.execute(
                    "INSERT INTO session_projects (source, session_id, project_id, worktree)
                     VALUES ('claude-code', ?1, ?2, NULL)",
                    rusqlite::params![session_id, setup.project_id],
                )
                .unwrap();
            }
        }
        drop(conn);

        for session_id in ["no-cwd", "empty-cwd", "no-project", "gone"] {
            let (status, text) = setup
                .resume("claude-code", session_id, serde_json::json!({}))
                .await;

            assert_eq!(
                status,
                StatusCode::UNPROCESSABLE_ENTITY,
                "{session_id}: {text}"
            );
            assert!(!text.is_empty(), "{session_id}: the reason is given");
        }
        let (_, all) = request(&setup.router, "/api/terminals").await;
        assert!(all.as_array().unwrap().is_empty(), "nothing was started");
    }

    #[tokio::test]
    async fn resuming_with_a_program_that_is_not_on_the_path_answers_422_naming_it() {
        let setup = resume_setup().await;
        let omp_session = setup.adopt_fixture_sessions();
        let program = fixture_root("terminal/args-and-cat.sh");
        let router = terminal_router(
            &setup.path,
            "encordia-no-such-claude",
            program.to_str().unwrap(),
        );
        let resume = |source: &str, session_id: &str| {
            json_request(
                &router,
                "POST",
                "/api/terminals",
                serde_json::json!({ "resume": { "source": source, "session_id": session_id } }),
            )
        };

        let (status, text) = resume("claude-code", CLAUDE_SESSION).await;

        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{text}");
        assert!(text.contains("encordia-no-such-claude"), "{text}");
        assert!(text.contains("PATH"), "{text}");
        let (status, text) = resume("omp", &omp_session).await;
        assert_eq!(status, StatusCode::CREATED, "{text}");
    }

    #[tokio::test]
    async fn a_body_that_is_neither_a_launch_nor_a_resume_answers_422() {
        let setup = launch_setup().await;

        for body in [
            serde_json::json!({ "resume": { "source": "omp" } }),
            serde_json::json!({ "resume": "abc" }),
            serde_json::json!({ "model": "opus" }),
        ] {
            let (status, _) =
                json_request(&setup.router, "POST", "/api/terminals", body.clone()).await;

            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        }
    }

    #[tokio::test]
    async fn declaring_a_new_directory_answers_201_with_its_project_and_declaring_it_again_200() {
        let (temp, path) = temp_archive();
        // Physical, as declaring resolves symlinks (macOS's temp dir has one).
        let repo = std::fs::canonicalize(temp.path()).unwrap().join("app");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        let router = router(state_with_writer_at(&path, None));
        let typed = serde_json::json!({ "path": repo.to_str().unwrap() });

        let (status, text) = json_request(&router, "POST", "/api/projects", typed.clone()).await;
        assert_eq!(status, StatusCode::CREATED, "{text}");
        let created = json_body(&text);
        assert_eq!(created["root"], repo.to_str().unwrap());
        assert_eq!(created["declared"], true);
        assert_eq!(created["hidden"], false);
        assert_eq!(created["session_count"], 0);
        assert_eq!(created["cost"]["kind"], "unknown");
        assert!(created["id"].is_i64());

        let (status, text) = json_request(&router, "POST", "/api/projects", typed).await;
        assert_eq!(status, StatusCode::OK, "{text}");
        assert_eq!(json_body(&text), created);

        let (_, listed) = request(&router, "/api/projects").await;
        assert_eq!(listed, serde_json::json!([created]));
    }

    #[tokio::test]
    async fn declaring_a_subdirectory_or_a_worktree_gives_the_repository_project_without_a_new_row()
    {
        let (temp, path) = temp_archive();
        // Physical, like the `gitdir` paths git writes and the declared
        // path once its symlinks are resolved (macOS's temp dir has one).
        let base = std::fs::canonicalize(temp.path()).unwrap();
        let repo = base.join("app");
        std::fs::create_dir_all(repo.join(".git/worktrees/feat")).unwrap();
        std::fs::write(repo.join(".git/worktrees/feat/commondir"), "../..\n").unwrap();
        std::fs::create_dir_all(repo.join("web/src")).unwrap();
        let worktree = base.join("app-feat");
        std::fs::create_dir_all(&worktree).unwrap();
        std::fs::write(
            worktree.join(".git"),
            format!("gitdir: {}\n", repo.join(".git/worktrees/feat").display()),
        )
        .unwrap();
        let router = router(state_with_writer_at(&path, None));
        let declare = |typed: &Path| {
            json_request(
                &router,
                "POST",
                "/api/projects",
                serde_json::json!({ "path": typed.to_str().unwrap() }),
            )
        };

        let (status, text) = declare(&repo).await;
        assert_eq!(status, StatusCode::CREATED, "{text}");
        let created = json_body(&text);

        for typed in [repo.join("web/src"), worktree] {
            let (status, text) = declare(&typed).await;
            assert_eq!(status, StatusCode::OK, "{}: {text}", typed.display());
            assert_eq!(json_body(&text)["id"], created["id"], "{}", typed.display());
        }
        let (_, listed) = request(&router, "/api/projects").await;
        assert_eq!(listed.as_array().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn declaring_a_relative_a_missing_or_a_file_path_answers_400_with_a_message() {
        let (temp, path) = temp_archive();
        let file = temp.path().join("notes.txt");
        std::fs::write(&file, "not a directory").unwrap();
        let router = router(state_with_writer_at(&path, None));

        for (typed, message) in [
            ("relative/dir".to_string(), "path must be absolute"),
            (
                temp.path().join("missing").to_str().unwrap().to_string(),
                "path does not exist",
            ),
            (
                file.to_str().unwrap().to_string(),
                "path is not a directory",
            ),
        ] {
            let (status, text) = json_request(
                &router,
                "POST",
                "/api/projects",
                serde_json::json!({ "path": typed }),
            )
            .await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{typed}");
            assert_eq!(text, message, "{typed}");
        }
        let (_, listed) = request(&router, "/api/projects").await;
        assert_eq!(listed, serde_json::json!([]));
    }

    #[tokio::test]
    async fn declaring_a_project_requires_a_json_content_type() {
        let (temp, path) = temp_archive();
        let router = router(state_with_writer_at(&path, None));
        let body = serde_json::json!({ "path": temp.path().to_str().unwrap() }).to_string();

        for content_type in [Some("text/plain"), None] {
            let mut builder = authed().method("POST").uri("/api/projects");
            if let Some(content_type) = content_type {
                builder = builder.header("content-type", content_type);
            }
            let response = router
                .clone()
                .oneshot(builder.body(Body::from(body.clone())).unwrap())
                .await
                .unwrap();

            assert_eq!(
                response.status(),
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "{content_type:?}"
            );
        }
        let (_, listed) = request(&router, "/api/projects").await;
        assert_eq!(listed, serde_json::json!([]));
    }

    #[tokio::test]
    async fn hiding_and_unhiding_a_project_answers_200_with_the_updated_row_keeping_its_sessions() {
        let (_temp, path) = temp_archive();
        index_fixtures_at(&path);
        let router = router(state_with_writer_at(&path, None));
        let id = project_id_of(&router, "/Users/demo/code/omp-app").await;
        let uri = format!("/api/projects/{id}");

        let (status, text) = json_request(
            &router,
            "PATCH",
            &uri,
            serde_json::json!({ "hidden": true }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{text}");
        let hidden = json_body(&text);
        assert_eq!(hidden["id"], id);
        assert_eq!(hidden["hidden"], true);
        assert_eq!(hidden["declared"], false);
        assert_eq!(hidden["session_count"], 1);
        let (_, detail) = request(&router, &uri).await;
        assert_eq!(detail["project"], hidden);

        let (status, text) = json_request(
            &router,
            "PATCH",
            &uri,
            serde_json::json!({ "hidden": false }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{text}");
        assert_eq!(json_body(&text)["hidden"], false);
    }

    #[tokio::test]
    async fn hiding_an_unknown_project_is_404_and_none_is_400() {
        let (_temp, path) = temp_archive();
        index_fixtures_at(&path);
        let router = router(state_with_writer_at(&path, None));
        let hide = serde_json::json!({ "hidden": true });

        for segment in ["9999", "abc"] {
            let (status, _) = json_request(
                &router,
                "PATCH",
                &format!("/api/projects/{segment}"),
                hide.clone(),
            )
            .await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{segment}");
        }
        let (status, _) = json_request(&router, "PATCH", "/api/projects/none", hide).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn hiding_a_project_requires_a_json_content_type_and_a_boolean() {
        let (_temp, path) = temp_archive();
        index_fixtures_at(&path);
        let router = router(state_with_writer_at(&path, None));
        let id = project_id_of(&router, "/Users/demo/code/omp-app").await;
        let uri = format!("/api/projects/{id}");

        let response = router
            .clone()
            .oneshot(
                authed()
                    .method("PATCH")
                    .uri(&uri)
                    .header("content-type", "text/plain")
                    .body(Body::from(r#"{"hidden":true}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);

        let (status, _) = json_request(
            &router,
            "PATCH",
            &uri,
            serde_json::json!({ "hidden": "yes" }),
        )
        .await;
        assert!(status.is_client_error(), "{status}");
        let (_, detail) = request(&router, &uri).await;
        assert_eq!(detail["project"]["hidden"], false);
    }

    // --- Subscriptions (milestone 4c, spec #353, ticket #356): which Sources
    // are tracked. No measurement is read yet.

    /// What a Source that is not tracked gives.
    fn untracked_row(source: &str, channel: &str) -> Value {
        serde_json::json!({
            "source": source,
            "tracked": false,
            "channel": channel,
            "account": null,
            "measured_at": null,
            "limits": [],
            "unavailable": null,
        })
    }

    fn tracked_row(source: &str, channel: &str) -> Value {
        let mut row = untracked_row(source, channel);
        row["tracked"] = Value::Bool(true);
        row
    }

    /// `state_with_writer_at` whose `serve` indexes `sources` only.
    fn subscription_state_at(path: &Path, sources: Vec<crate::Source>) -> AppState {
        AppState {
            sources: Arc::new(sources),
            ..state_with_writer_at(path, None)
        }
    }

    async fn put_tracked(router: &Router, source: &str, tracked: bool) -> (StatusCode, String) {
        json_request(
            router,
            "PUT",
            &format!("/api/subscriptions/{source}"),
            serde_json::json!({ "tracked": tracked }),
        )
        .await
    }

    #[tokio::test]
    async fn the_subscriptions_list_has_a_row_per_trackable_source_none_of_them_tracked() {
        let (_temp, path) = temp_archive();
        let router = router(state_with_writer_at(&path, None));

        let (status, body) = request(&router, "/api/subscriptions").await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            body,
            serde_json::json!([
                untracked_row("claude-code", "cache"),
                untracked_row("opencode", "token"),
            ])
        );
    }

    #[tokio::test]
    async fn the_subscriptions_list_only_has_the_sources_this_serve_indexes() {
        let (_temp, path) = temp_archive();
        for (sources, expected) in [
            (
                vec![crate::Source::OpenCode],
                serde_json::json!([untracked_row("opencode", "token")]),
            ),
            (
                vec![crate::Source::ClaudeCode],
                serde_json::json!([untracked_row("claude-code", "cache")]),
            ),
            (vec![crate::Source::Omp], serde_json::json!([])),
        ] {
            let router = router(subscription_state_at(&path, sources.clone()));

            let (status, body) = request(&router, "/api/subscriptions").await;

            assert_eq!(status, StatusCode::OK, "{sources:?}");
            assert_eq!(body, expected, "{sources:?}");
        }
    }

    #[tokio::test]
    async fn tracking_a_source_answers_200_with_its_row_and_untracking_it_turns_it_off() {
        let (_temp, path) = temp_archive();
        let router = router(state_with_writer_at(&path, None));

        let (status, text) = put_tracked(&router, "opencode", true).await;

        assert_eq!(status, StatusCode::OK, "{text}");
        // What is measured of it is not what this test is about.
        assert_eq!(json_body(&text)["tracked"], true);
        let (_, listed) = request(&router, "/api/subscriptions").await;
        assert_eq!(listed[0], untracked_row("claude-code", "cache"));
        assert_eq!(listed[1]["tracked"], true);
        assert_eq!(listed[1]["channel"], "token");

        let (status, text) = put_tracked(&router, "opencode", false).await;

        assert_eq!(status, StatusCode::OK, "{text}");
        assert_eq!(json_body(&text), untracked_row("opencode", "token"));
        let (_, listed) = request(&router, "/api/subscriptions").await;
        assert_eq!(
            listed,
            serde_json::json!([
                untracked_row("claude-code", "cache"),
                untracked_row("opencode", "token"),
            ])
        );
    }

    #[tokio::test]
    async fn tracking_a_source_twice_gives_the_same_row_and_the_choice_survives_reopening_the_archive()
     {
        let (_temp, path) = temp_archive();
        {
            let router = router(state_with_writer_at(&path, None));
            for _ in 0..2 {
                let (status, text) = put_tracked(&router, "claude-code", true).await;
                assert_eq!(status, StatusCode::OK, "{text}");
                // What is measured of it is not what this test is about.
                assert_eq!(json_body(&text)["tracked"], true);
            }
        }

        let reopened = router(state_with_writer_at(&path, None));

        let (_, listed) = request(&reopened, "/api/subscriptions").await;
        assert_eq!(
            listed,
            serde_json::json!([
                tracked_row("claude-code", "cache"),
                untracked_row("opencode", "token"),
            ])
        );
    }

    #[tokio::test]
    async fn tracking_an_unknown_a_not_indexed_or_an_oh_my_pi_source_is_404() {
        let (_temp, path) = temp_archive();
        let router = router(subscription_state_at(
            &path,
            vec![crate::Source::Omp, crate::Source::ClaudeCode],
        ));

        for source in ["nothing", "omp", "opencode", "Claude-Code", ""] {
            let (status, _) = put_tracked(&router, source, true).await;

            assert_eq!(status, StatusCode::NOT_FOUND, "{source:?}");
        }
        let (_, listed) = request(&router, "/api/subscriptions").await;
        assert_eq!(
            listed,
            serde_json::json!([untracked_row("claude-code", "cache")])
        );
    }

    #[tokio::test]
    async fn tracking_with_an_unreadable_body_or_no_boolean_is_400_and_changes_nothing() {
        let (_temp, path) = temp_archive();
        let router = router(state_with_writer_at(&path, None));
        let uri = "/api/subscriptions/claude-code";

        for body in [
            "",
            "not json",
            "[]",
            "{}",
            r#"{"tracked":"yes"}"#,
            r#"{"tracked":1}"#,
            r#"{"tracked":null}"#,
            r#"{"other":true}"#,
        ] {
            let response = router
                .clone()
                .oneshot(
                    authed()
                        .method("PUT")
                        .uri(uri)
                        .header("content-type", "application/json")
                        .body(Body::from(body))
                        .unwrap(),
                )
                .await
                .unwrap();

            assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{body:?}");
        }
        let (_, listed) = request(&router, "/api/subscriptions").await;
        assert_eq!(listed[0], untracked_row("claude-code", "cache"));
    }

    // --- Subscriptions (ticket #357): Claude Code's cache, `~/.claude.json`.

    /// The `~/.claude.json` fixtures were written on this date: a test shifts
    /// their dates to its own clock.
    const FIXTURE_FETCHED_AT_MS: &str = "1793620800000";
    const FIXTURE_FIVE_HOUR_RESET: &str = "2026-11-02T14:00:00.000000+00:00";
    const FIXTURE_WEEKLY_RESET: &str = "2026-11-06T09:00:00.000000+00:00";

    /// Writes `fixture` (of `fixtures/subscription/`) as the `.claude.json`
    /// of `home`, measured at `fetched_at` with its 5-hour window renewing at
    /// `five_hour_reset`.
    fn write_claude_json(
        home: &Path,
        fixture: &str,
        fetched_at: chrono::DateTime<chrono::Utc>,
        five_hour_reset: chrono::DateTime<chrono::Utc>,
    ) {
        let text = std::fs::read_to_string(fixture_root("subscription").join(fixture)).unwrap();
        let text = text
            .replace(
                FIXTURE_FETCHED_AT_MS,
                &fetched_at.timestamp_millis().to_string(),
            )
            .replace(FIXTURE_FIVE_HOUR_RESET, &five_hour_reset.to_rfc3339())
            .replace(
                FIXTURE_WEEKLY_RESET,
                &(fetched_at + chrono::TimeDelta::days(4)).to_rfc3339(),
            );
        std::fs::write(home.join(".claude.json"), text).unwrap();
    }

    /// `write_claude_json` for a measurement five minutes old whose window
    /// renews in three hours.
    fn write_fresh_claude_json(home: &Path, fixture: &str) {
        let now = chrono::Utc::now();
        write_claude_json(
            home,
            fixture,
            now - chrono::TimeDelta::minutes(5),
            now + chrono::TimeDelta::hours(3),
        );
    }

    /// A state whose poller reads the `.claude.json` of `home`, every 50 ms.
    fn claude_code_state_at(path: &Path, home: &Path) -> AppState {
        let subscription_changes = broadcast::channel(16).0;
        let config = crate::subscription::SubscriptionConfig {
            claude_json: home.join(".claude.json"),
            cache_interval: std::time::Duration::from_millis(50),
            ..crate::subscription::SubscriptionConfig::unavailable()
        };
        let sources = vec![crate::Source::ClaudeCode, crate::Source::OpenCode];
        AppState {
            sources: Arc::new(sources.clone()),
            subscriptions: crate::subscription::Subscriptions::start(
                config,
                path,
                &sources,
                subscription_changes.clone(),
            ),
            subscription_changes,
            ..state_with_writer_at(path, None)
        }
    }

    /// The row of `source` in `GET /api/subscriptions`, read again until
    /// `ready` accepts it: the poller measures on its own thread.
    async fn row_when(router: &Router, source: &str, ready: impl Fn(&Value) -> bool) -> Value {
        let mut last = Value::Null;
        for _ in 0..200 {
            let (_, listed) = request(router, "/api/subscriptions").await;
            last = listed
                .as_array()
                .and_then(|rows| rows.iter().find(|row| row["source"] == source))
                .cloned()
                .unwrap_or(Value::Null);
            if ready(&last) {
                return last;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        panic!("no row of {source} was ready within 5 seconds, the last was {last}");
    }

    fn instant_ms(value: &Value) -> i64 {
        chrono::DateTime::parse_from_rfc3339(value.as_str().unwrap())
            .unwrap()
            .timestamp_millis()
    }

    #[tokio::test]
    async fn a_tracked_claude_code_shows_the_account_and_the_limits_of_its_cache() {
        let (_temp, path) = temp_archive();
        let home = tempfile::tempdir().unwrap();
        let fetched_at = chrono::Utc::now() - chrono::TimeDelta::minutes(5);
        write_claude_json(
            home.path(),
            "claude-code-pro.json",
            fetched_at,
            chrono::Utc::now() + chrono::TimeDelta::hours(3),
        );
        let router = router(claude_code_state_at(&path, home.path()));

        put_tracked(&router, "claude-code", true).await;
        let row = row_when(&router, "claude-code", |row| !row["measured_at"].is_null()).await;

        assert_eq!(row["tracked"], true);
        assert_eq!(row["channel"], "cache");
        assert_eq!(row["unavailable"], Value::Null);
        assert_eq!(
            row["account"],
            serde_json::json!({
                "email": "pro.user@example.com",
                "organization_name": "Demo Personal",
                "organization_type": "claude_pro",
            })
        );
        // As of when Claude Code measured, not when the file was read.
        assert_eq!(
            instant_ms(&row["measured_at"]),
            fetched_at.timestamp_millis()
        );
        let limits = row["limits"].as_array().unwrap();
        assert_eq!(
            limits
                .iter()
                .map(|l| l["label"].clone())
                .collect::<Vec<_>>(),
            vec!["5-hour window", "Weekly"]
        );
        assert_eq!(limits[0]["used_fraction"], 0.37);
        assert_eq!(limits[0]["state"], "current");
        assert_eq!(limits[1]["used_fraction"], 0.125);
        // OpenCode, tracked or not, is not read by this ticket.
        let (_, listed) = request(&router, "/api/subscriptions").await;
        assert_eq!(listed[1], untracked_row("opencode", "token"));
    }

    #[tokio::test]
    async fn a_cache_that_is_absent_unreadable_or_without_a_measurement_says_why() {
        let (_temp, path) = temp_archive();
        let home = tempfile::tempdir().unwrap();
        let router = router(claude_code_state_at(&path, home.path()));
        put_tracked(&router, "claude-code", true).await;

        let row = row_when(&router, "claude-code", |row| !row["unavailable"].is_null()).await;
        assert_eq!(
            row["unavailable"],
            serde_json::json!({ "kind": "no_cache" })
        );
        assert_eq!(row["limits"], serde_json::json!([]));
        assert_eq!(row["measured_at"], Value::Null);

        std::fs::copy(
            fixture_root("subscription/claude-code-no-cache.json"),
            home.path().join(".claude.json"),
        )
        .unwrap();
        let row = row_when(&router, "claude-code", |row| {
            row["unavailable"]["kind"] == "no_cache" && row["unavailable"].as_object().is_some()
        })
        .await;
        assert_eq!(
            row["unavailable"],
            serde_json::json!({ "kind": "no_cache" })
        );

        std::fs::copy(
            fixture_root("subscription/claude-code-unreadable.json"),
            home.path().join(".claude.json"),
        )
        .unwrap();
        let row = row_when(&router, "claude-code", |row| {
            row["unavailable"]["kind"] == "unreadable"
        })
        .await;
        assert_eq!(row["account"], Value::Null);
        assert_eq!(row["limits"], serde_json::json!([]));
    }

    #[tokio::test]
    async fn a_measurement_older_than_24_hours_is_not_the_current_state() {
        let (_temp, path) = temp_archive();
        let home = tempfile::tempdir().unwrap();
        let now = chrono::Utc::now();
        let fetched_at = now - chrono::TimeDelta::hours(25);
        write_claude_json(
            home.path(),
            "claude-code-pro.json",
            fetched_at,
            now + chrono::TimeDelta::hours(3),
        );
        let router = router(claude_code_state_at(&path, home.path()));

        put_tracked(&router, "claude-code", true).await;
        let row = row_when(&router, "claude-code", |row| !row["unavailable"].is_null()).await;

        assert_eq!(row["unavailable"]["kind"], "stale");
        assert_eq!(
            instant_ms(&row["unavailable"]["fetched_at"]),
            fetched_at.timestamp_millis()
        );
        assert_eq!(row["limits"], serde_json::json!([]));
        assert_eq!(row["measured_at"], Value::Null);
    }

    #[tokio::test]
    async fn a_window_that_renewed_since_the_measurement_has_no_figure_and_the_others_keep_theirs()
    {
        let (_temp, path) = temp_archive();
        let home = tempfile::tempdir().unwrap();
        let now = chrono::Utc::now();
        write_claude_json(
            home.path(),
            "claude-code-pro.json",
            now - chrono::TimeDelta::hours(5),
            now - chrono::TimeDelta::hours(1),
        );
        let router = router(claude_code_state_at(&path, home.path()));

        put_tracked(&router, "claude-code", true).await;
        let row = row_when(&router, "claude-code", |row| !row["measured_at"].is_null()).await;

        let five_hour = &row["limits"][0];
        assert_eq!(five_hour["label"], "5-hour window");
        assert_eq!(five_hour["state"], "reset_since");
        assert_eq!(five_hour["used_fraction"], Value::Null);
        assert_eq!(row["limits"][1]["state"], "current");
        assert_eq!(row["limits"][1]["used_fraction"], 0.125);
    }

    #[tokio::test]
    async fn an_enterprise_account_shows_its_monthly_spend_in_its_currency() {
        let (_temp, path) = temp_archive();
        let home = tempfile::tempdir().unwrap();
        write_fresh_claude_json(home.path(), "claude-code-enterprise.json");
        let router = router(claude_code_state_at(&path, home.path()));

        put_tracked(&router, "claude-code", true).await;
        let row = row_when(&router, "claude-code", |row| !row["measured_at"].is_null()).await;

        assert_eq!(row["account"]["organization_type"], "claude_enterprise");
        let limits = row["limits"].as_array().unwrap();
        assert_eq!(limits.len(), 1);
        assert_eq!(limits[0]["kind"], "spend");
        assert_eq!(limits[0]["used_amount"], 352.63);
        assert_eq!(limits[0]["limit_amount"], 400.0);
        assert_eq!(limits[0]["currency"], "USD");
        assert_eq!(limits[0]["resets_at"], Value::Null);
    }

    #[tokio::test]
    async fn an_untracked_source_is_not_read_and_turning_it_off_clears_its_measurement() {
        let (_temp, path) = temp_archive();
        let home = tempfile::tempdir().unwrap();
        write_fresh_claude_json(home.path(), "claude-code-pro.json");
        let router = router(claude_code_state_at(&path, home.path()));
        // Longer than several reads of the cache.
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        let (_, listed) = request(&router, "/api/subscriptions").await;
        assert_eq!(listed[0], untracked_row("claude-code", "cache"));

        put_tracked(&router, "claude-code", true).await;
        row_when(&router, "claude-code", |row| !row["measured_at"].is_null()).await;
        let (status, text) = put_tracked(&router, "claude-code", false).await;

        assert_eq!(status, StatusCode::OK, "{text}");
        assert_eq!(json_body(&text), untracked_row("claude-code", "cache"));
        write_fresh_claude_json(home.path(), "claude-code-enterprise.json");
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        let (_, listed) = request(&router, "/api/subscriptions").await;
        assert_eq!(listed[0], untracked_row("claude-code", "cache"));

        put_tracked(&router, "claude-code", true).await;
        let row = row_when(&router, "claude-code", |row| !row["measured_at"].is_null()).await;
        assert_eq!(row["account"]["email"], "enterprise.user@example.com");
    }

    #[tokio::test]
    async fn a_source_tracked_before_serve_started_is_measured_at_startup() {
        let (_temp, path) = temp_archive();
        let home = tempfile::tempdir().unwrap();
        write_fresh_claude_json(home.path(), "claude-code-pro.json");
        {
            let first = router(state_with_writer_at(&path, None));
            put_tracked(&first, "claude-code", true).await;
        }

        let reopened = router(claude_code_state_at(&path, home.path()));

        let row = row_when(&reopened, "claude-code", |row| {
            !row["measured_at"].is_null()
        })
        .await;
        assert_eq!(row["tracked"], true);
        assert_eq!(row["account"]["email"], "pro.user@example.com");
    }

    /// Whether no `subscription-change` event arrives on `events` within
    /// `window`.
    async fn no_subscription_change_within(events: &mut Body, window: std::time::Duration) -> bool {
        tokio::time::timeout(window, next_subscription_change(events))
            .await
            .is_err()
    }

    #[tokio::test]
    async fn a_new_measurement_or_a_switch_of_account_sends_a_subscription_change_and_a_steady_cache_sends_none()
     {
        let (_temp, path) = temp_archive();
        let home = tempfile::tempdir().unwrap();
        write_fresh_claude_json(home.path(), "claude-code-pro.json");
        // Kept alive: a dropped sender ends the event stream at once.
        let (_shutdown_tx, shutdown_rx) = watch::channel(false);
        let router = router(AppState {
            shutdown: shutdown_rx,
            ..claude_code_state_at(&path, home.path())
        });
        let response = router
            .clone()
            .oneshot(authed().uri("/api/events").body(Body::empty()).unwrap())
            .await
            .unwrap();
        let mut events = response.into_body();
        let source = serde_json::json!({ "source": "claude-code" });

        put_tracked(&router, "claude-code", true).await;
        // The toggle, then the first measurement.
        assert_eq!(next_subscription_change(&mut events).await, source);
        assert_eq!(next_subscription_change(&mut events).await, source);
        // The cache is read every 50 ms: nothing changed, nothing is sent.
        assert!(
            no_subscription_change_within(&mut events, std::time::Duration::from_millis(500)).await
        );

        write_fresh_claude_json(home.path(), "claude-code-enterprise.json");

        assert_eq!(next_subscription_change(&mut events).await, source);
        let row = row_when(&router, "claude-code", |row| {
            row["account"]["email"] == "enterprise.user@example.com"
        })
        .await;
        assert_eq!(row["limits"][0]["label"], "Monthly spend");
    }

    /// The next `subscription-change` event's data on `events`.
    async fn next_subscription_change(events: &mut Body) -> Value {
        loop {
            let frame = tokio::time::timeout(std::time::Duration::from_secs(10), events.frame())
                .await
                .expect("an event arrives within 10 seconds")
                .expect("the event stream is still open")
                .expect("the event stream read succeeds");
            let Ok(data) = frame.into_data() else {
                continue;
            };
            let text = String::from_utf8(data.to_vec()).unwrap();
            if text.contains("event: subscription-change") {
                let data = text
                    .lines()
                    .find_map(|line| line.strip_prefix("data: "))
                    .expect("the event has data");
                return json_body(data);
            }
        }
    }

    #[tokio::test]
    async fn a_toggle_of_the_tracking_sends_a_subscription_change_event_and_a_repeat_sends_none() {
        let (_temp, path) = temp_archive();
        let home = tempfile::tempdir().unwrap();
        write_fresh_claude_json(home.path(), "claude-code-pro.json");
        // Kept alive: a dropped sender ends the event stream at once.
        let (_shutdown_tx, shutdown_rx) = watch::channel(false);
        let router = router(AppState {
            shutdown: shutdown_rx,
            ..claude_code_state_at(&path, home.path())
        });
        let response = router
            .clone()
            .oneshot(authed().uri("/api/events").body(Body::empty()).unwrap())
            .await
            .unwrap();
        let mut events = response.into_body();
        let claude_code = serde_json::json!({ "source": "claude-code" });

        put_tracked(&router, "claude-code", true).await;
        // The toggle, then the first measurement of the cache.
        assert_eq!(next_subscription_change(&mut events).await, claude_code);
        assert_eq!(next_subscription_change(&mut events).await, claude_code);
        // The same value again is no toggle: the next event is the one of
        // the request after it.
        put_tracked(&router, "claude-code", true).await;
        put_tracked(&router, "opencode", true).await;
        // The toggle, then the first measurement (here, no database).
        for _ in 0..2 {
            assert_eq!(
                next_subscription_change(&mut events).await,
                serde_json::json!({ "source": "opencode" })
            );
        }
        put_tracked(&router, "claude-code", false).await;
        assert_eq!(next_subscription_change(&mut events).await, claude_code);
    }

    // --- Subscriptions (ticket #360): OpenCode's token channel, with a fake
    // Anthropic on a local socket and a fake `opencode.db`.

    const FAKE_ACCESS_TOKEN: &str = "sk-ant-oat01-FAKE-ACCESS-NOT-A-REAL-TOKEN";
    const FAKE_REFRESH_TOKEN: &str = "sk-ant-ort01-FAKE-REFRESH-NOT-A-REAL-TOKEN";

    /// What the fake Anthropic received: the path asked and its headers
    /// (names in lower case).
    #[derive(Debug, Clone)]
    struct SeenRequest {
        path: String,
        headers: std::collections::BTreeMap<String, String>,
    }

    /// What the fake Anthropic answers on a path.
    #[derive(Clone)]
    struct FakeReply {
        status: u16,
        body: String,
        retry_after: Option<String>,
        /// How long the answer takes.
        delay: std::time::Duration,
    }

    type FakeReplies = std::sync::Mutex<std::collections::BTreeMap<String, FakeReply>>;

    /// A fake Anthropic on a local socket: it records each request and
    /// answers the status and body set for its path (`404` for any other).
    struct FakeAnthropic {
        base_url: String,
        seen: Arc<std::sync::Mutex<Vec<SeenRequest>>>,
        replies: Arc<FakeReplies>,
    }

    impl FakeAnthropic {
        /// Answers `200` with the usage of `usage-response-pro.json` and the
        /// profile of `profile.json`.
        fn start() -> FakeAnthropic {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let fake = FakeAnthropic {
                base_url: format!("http://{}", listener.local_addr().unwrap()),
                seen: Arc::new(std::sync::Mutex::new(Vec::new())),
                replies: Arc::new(std::sync::Mutex::new(std::collections::BTreeMap::new())),
            };
            fake.answer("/api/oauth/usage", 200, "usage-response-pro.json");
            fake.answer("/api/oauth/profile", 200, "profile.json");
            let seen = fake.seen.clone();
            let replies = fake.replies.clone();
            std::thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    serve_fake_anthropic(stream, &seen, &replies);
                }
            });
            fake
        }

        /// From now on `path` answers `status` with the text of `fixture`
        /// (of `fixtures/subscription/`), its 5-hour window renewing in three
        /// hours and its weekly one in four days.
        fn answer(&self, path: &str, status: u16, fixture: &str) {
            let now = chrono::Utc::now();
            let body = std::fs::read_to_string(fixture_root("subscription").join(fixture))
                .unwrap()
                .replace(
                    FIXTURE_FIVE_HOUR_RESET,
                    &(now + chrono::TimeDelta::hours(3)).to_rfc3339(),
                )
                .replace(
                    FIXTURE_WEEKLY_RESET,
                    &(now + chrono::TimeDelta::days(4)).to_rfc3339(),
                );
            self.answer_text(path, status, body);
        }

        fn answer_text(&self, path: &str, status: u16, body: String) {
            self.reply(path, status, body, None);
        }

        /// From now on `path` answers `429` with a `Retry-After` header.
        fn answer_rate_limited(&self, path: &str, retry_after: &str) {
            self.reply(path, 429, "{}".to_string(), Some(retry_after.to_string()));
        }

        /// From now on `path` takes `delay` to answer what it answers.
        fn answer_after(&self, path: &str, delay: std::time::Duration) {
            if let Some(reply) = self.replies.lock().unwrap().get_mut(path) {
                reply.delay = delay;
            }
        }

        fn reply(&self, path: &str, status: u16, body: String, retry_after: Option<String>) {
            self.replies.lock().unwrap().insert(
                path.to_string(),
                FakeReply {
                    status,
                    body,
                    retry_after,
                    delay: std::time::Duration::ZERO,
                },
            );
        }

        fn requests_to(&self, path: &str) -> Vec<SeenRequest> {
            self.seen
                .lock()
                .unwrap()
                .iter()
                .filter(|seen| seen.path == path)
                .cloned()
                .collect()
        }

        fn request_count(&self) -> usize {
            self.seen.lock().unwrap().len()
        }
    }

    fn serve_fake_anthropic(
        stream: std::net::TcpStream,
        seen: &std::sync::Mutex<Vec<SeenRequest>>,
        replies: &FakeReplies,
    ) {
        use std::io::{BufRead, Write};
        stream
            .set_read_timeout(Some(std::time::Duration::from_secs(5)))
            .unwrap();
        let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
        let mut request_line = String::new();
        if reader.read_line(&mut request_line).unwrap_or(0) == 0 {
            return;
        }
        let path = request_line
            .split_whitespace()
            .nth(1)
            .unwrap_or_default()
            .to_string();
        let mut headers = std::collections::BTreeMap::new();
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap_or(0) == 0 || line.trim().is_empty() {
                break;
            }
            if let Some((name, value)) = line.split_once(':') {
                headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_string());
            }
        }
        seen.lock().unwrap().push(SeenRequest {
            path: path.clone(),
            headers,
        });
        let reply = replies
            .lock()
            .unwrap()
            .get(&path)
            .cloned()
            .unwrap_or(FakeReply {
                status: 404,
                body: "{}".to_string(),
                retry_after: None,
                delay: std::time::Duration::ZERO,
            });
        std::thread::sleep(reply.delay);
        let retry_after = reply
            .retry_after
            .map(|value| format!("retry-after: {value}\r\n"))
            .unwrap_or_default();
        let mut stream = stream;
        let _ = write!(
            stream,
            "HTTP/1.1 {} Fake\r\ncontent-type: application/json\r\n{retry_after}content-length: {}\r\nconnection: close\r\n\r\n{}",
            reply.status,
            reply.body.len(),
            reply.body
        );
    }

    /// A temporary OpenCode data directory whose `opencode.db` holds the
    /// fake `Claude OAuth` credential, expiring at `expires_at`.
    fn opencode_root_with_credential(
        expires_at: chrono::DateTime<chrono::Utc>,
    ) -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        let conn = Connection::open(root.path().join("opencode.db")).unwrap();
        let sql =
            std::fs::read_to_string(fixture_root("subscription").join("opencode-credential.sql"))
                .unwrap();
        conn.execute_batch(&sql).unwrap();
        drop(conn);
        set_credential_expiry(root.path(), expires_at);
        root
    }

    /// The fake credential now expires at `expires_at` (OpenCode renewed
    /// its token, or let it lapse).
    fn set_credential_expiry(root: &Path, expires_at: chrono::DateTime<chrono::Utc>) {
        let conn = Connection::open(root.join("opencode.db")).unwrap();
        conn.execute(
            "UPDATE credential SET value = json_set(value, '$.expires', ?1) WHERE id = 'cred_demo_claude'",
            [expires_at.timestamp_millis()],
        )
        .unwrap();
    }

    /// A state whose poller reads the `opencode.db` under `root` and calls
    /// `anthropic`, every `interval`.
    fn opencode_state_at(
        path: &Path,
        root: &Path,
        anthropic: &FakeAnthropic,
        interval: std::time::Duration,
    ) -> AppState {
        opencode_state_refreshing_after(path, root, anthropic, interval, SLOW)
    }

    /// `opencode_state_at` whose `?refresh=1` measures again a measurement older
    /// than `refresh_after`.
    fn opencode_state_refreshing_after(
        path: &Path,
        root: &Path,
        anthropic: &FakeAnthropic,
        interval: std::time::Duration,
        refresh_after: std::time::Duration,
    ) -> AppState {
        let subscription_changes = broadcast::channel(16).0;
        let config = crate::subscription::SubscriptionConfig {
            base_url: anthropic.base_url.clone(),
            opencode_root: root.to_path_buf(),
            token_interval: interval,
            refresh_after,
            ..crate::subscription::SubscriptionConfig::unavailable()
        };
        let sources = vec![crate::Source::ClaudeCode, crate::Source::OpenCode];
        AppState {
            sources: Arc::new(sources.clone()),
            subscriptions: crate::subscription::Subscriptions::start(
                config,
                path,
                &sources,
                subscription_changes.clone(),
            ),
            subscription_changes,
            ..state_with_writer_at(path, None)
        }
    }

    /// Longer than several checks of a poller that checks every 50 ms.
    const SEVERAL_CHECKS: std::time::Duration = std::time::Duration::from_millis(400);
    const SLOW: std::time::Duration = std::time::Duration::from_secs(60);
    const FAST: std::time::Duration = std::time::Duration::from_millis(50);

    #[tokio::test]
    async fn a_tracked_opencode_sends_its_token_to_anthropic_and_shows_the_limits_without_the_token()
     {
        let (_temp, path) = temp_archive();
        let anthropic = FakeAnthropic::start();
        let root = opencode_root_with_credential(chrono::Utc::now() + chrono::TimeDelta::hours(1));
        let router = router(opencode_state_at(&path, root.path(), &anthropic, SLOW));
        let database_before = std::fs::read(root.path().join("opencode.db")).unwrap();

        let (status, put) = put_tracked(&router, "opencode", true).await;
        let row = row_when(&router, "opencode", |row| !row["measured_at"].is_null()).await;
        let (_, listed) = request(&router, "/api/subscriptions").await;

        assert_eq!(status, StatusCode::OK, "{put}");
        assert_eq!(row["channel"], "token");
        assert_eq!(row["unavailable"], Value::Null);
        let labels: Vec<_> = row["limits"]
            .as_array()
            .unwrap()
            .iter()
            .map(|limit| limit["label"].clone())
            .collect();
        assert_eq!(labels, ["5-hour window", "Weekly"]);
        assert_eq!(row["limits"][0]["used_fraction"], 0.37);
        // As of the answer of Anthropic.
        let age = chrono::Utc::now().timestamp_millis() - instant_ms(&row["measured_at"]);
        assert!((0..60_000).contains(&age), "{age} ms");
        let usage = anthropic.requests_to("/api/oauth/usage");
        assert_eq!(usage.len(), 1);
        assert_eq!(
            usage[0].headers["authorization"],
            format!("Bearer {FAKE_ACCESS_TOKEN}")
        );
        assert_eq!(usage[0].headers["anthropic-beta"], "oauth-2025-04-20");
        assert_eq!(
            usage[0].headers["user-agent"],
            format!("encordia/{}", env!("CARGO_PKG_VERSION"))
        );
        for text in [put, listed.to_string()] {
            assert!(!text.contains(FAKE_ACCESS_TOKEN), "{text}");
            assert!(!text.contains(FAKE_REFRESH_TOKEN), "{text}");
        }
        // Nothing is written to OpenCode's database.
        let database_after = std::fs::read(root.path().join("opencode.db")).unwrap();
        assert!(database_before == database_after);
    }

    /// The fake token appears in no response of the API.
    async fn assert_no_token_in_the_api(router: &Router) {
        let (_, listed) = request(router, "/api/subscriptions").await;
        let (_, put) = put_tracked(router, "opencode", true).await;
        for text in [listed.to_string(), put] {
            assert!(!text.contains(FAKE_ACCESS_TOKEN), "{text}");
            assert!(!text.contains(FAKE_REFRESH_TOKEN), "{text}");
        }
    }

    #[tokio::test]
    async fn an_expired_token_makes_no_call_and_says_when_it_expired() {
        let (_temp, path) = temp_archive();
        let anthropic = FakeAnthropic::start();
        let expired_at = chrono::Utc::now() - chrono::TimeDelta::minutes(30);
        let root = opencode_root_with_credential(expired_at);
        let router = router(opencode_state_at(&path, root.path(), &anthropic, FAST));

        put_tracked(&router, "opencode", true).await;
        let row = row_when(&router, "opencode", |row| !row["unavailable"].is_null()).await;
        tokio::time::sleep(SEVERAL_CHECKS).await;

        assert_eq!(row["unavailable"]["kind"], "token_expired");
        assert_eq!(
            instant_ms(&row["unavailable"]["expired_at"]),
            expired_at.timestamp_millis()
        );
        assert_eq!(row["limits"], serde_json::json!([]));
        assert_eq!(row["measured_at"], Value::Null);
        assert_eq!(anthropic.request_count(), 0);
    }

    #[tokio::test]
    async fn the_account_is_read_once_per_token_and_changes_with_a_new_token() {
        let (_temp, path) = temp_archive();
        let anthropic = FakeAnthropic::start();
        let root = opencode_root_with_credential(chrono::Utc::now() + chrono::TimeDelta::hours(1));
        let router = router(opencode_state_at(&path, root.path(), &anthropic, FAST));

        put_tracked(&router, "opencode", true).await;
        let row = row_when(&router, "opencode", |row| !row["account"].is_null()).await;
        let usage_calls = || anthropic.requests_to("/api/oauth/usage").len();
        // Several more checks with the same token.
        while usage_calls() < 4 {
            tokio::time::sleep(FAST).await;
        }

        assert_eq!(
            row["account"],
            serde_json::json!({
                "email": "opencode.user@example.com",
                "organization_name": "Demo Personal",
                "organization_type": "claude_pro",
            })
        );
        assert_eq!(anthropic.requests_to("/api/oauth/profile").len(), 1);
        assert_eq!(
            anthropic.requests_to("/api/oauth/profile")[0].headers["authorization"],
            format!("Bearer {FAKE_ACCESS_TOKEN}")
        );

        // OpenCode renewed its token: the account behind it is read again.
        let profile = std::fs::read_to_string(fixture_root("subscription/profile.json")).unwrap();
        anthropic.answer_text(
            "/api/oauth/profile",
            200,
            profile.replace("opencode.user@example.com", "switched.user@example.com"),
        );
        set_credential_expiry(
            root.path(),
            chrono::Utc::now() + chrono::TimeDelta::hours(2),
        );
        let row = row_when(&router, "opencode", |row| {
            row["account"]["email"] == "switched.user@example.com"
        })
        .await;

        assert_eq!(row["unavailable"], Value::Null);
        assert_eq!(anthropic.requests_to("/api/oauth/profile").len(), 2);
    }

    #[tokio::test]
    async fn a_profile_that_cannot_be_read_still_shows_the_limits_without_an_account() {
        let (_temp, path) = temp_archive();
        let anthropic = FakeAnthropic::start();
        anthropic.answer_text("/api/oauth/profile", 500, "{}".to_string());
        let root = opencode_root_with_credential(chrono::Utc::now() + chrono::TimeDelta::hours(1));
        let router = router(opencode_state_at(&path, root.path(), &anthropic, SLOW));

        put_tracked(&router, "opencode", true).await;
        let row = row_when(&router, "opencode", |row| !row["measured_at"].is_null()).await;

        assert_eq!(row["account"], Value::Null);
        assert_eq!(row["unavailable"], Value::Null);
        assert_eq!(row["limits"].as_array().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn opencode_without_a_credential_or_a_readable_database_says_why() {
        let (_temp, path) = temp_archive();
        let anthropic = FakeAnthropic::start();
        let root = opencode_root_with_credential(chrono::Utc::now() + chrono::TimeDelta::hours(1));
        let router = router(opencode_state_at(&path, root.path(), &anthropic, FAST));
        put_tracked(&router, "opencode", true).await;
        row_when(&router, "opencode", |row| !row["measured_at"].is_null()).await;
        let database = root.path().join("opencode.db");

        // No Claude OAuth credential among the rows.
        Connection::open(&database)
            .unwrap()
            .execute("DELETE FROM credential WHERE id = 'cred_demo_claude'", [])
            .unwrap();
        let row = row_when(&router, "opencode", |row| !row["unavailable"].is_null()).await;
        assert_eq!(
            row["unavailable"],
            serde_json::json!({ "kind": "no_credential" })
        );
        assert_eq!(row["limits"], serde_json::json!([]));
        assert_eq!(row["account"], Value::Null);

        // A credential whose JSON cannot be read.
        Connection::open(&database)
            .unwrap()
            .execute(
                "INSERT INTO credential (id, label, value, time_created, time_updated)
                 VALUES ('cred_broken', 'Claude OAuth • broken', 'not json', 1, 1)",
                [],
            )
            .unwrap();
        let row = row_when(&router, "opencode", |row| {
            row["unavailable"]["kind"] == "unreadable"
        })
        .await;
        assert_eq!(row["limits"], serde_json::json!([]));

        // No database.
        std::fs::remove_file(&database).unwrap();
        let row = row_when(&router, "opencode", |row| {
            row["unavailable"]["detail"] == "opencode.db not found"
        })
        .await;
        assert_eq!(row["unavailable"]["kind"], "unreadable");
    }

    #[tokio::test]
    async fn an_anthropic_that_does_not_answer_or_answers_an_error_makes_the_source_unreadable_without_the_token()
     {
        let root = opencode_root_with_credential(chrono::Utc::now() + chrono::TimeDelta::hours(1));
        let (_temp, path) = temp_archive();
        let anthropic = FakeAnthropic::start();
        anthropic.answer("/api/oauth/usage", 500, "usage-response-pro.json");
        let failing = router(opencode_state_at(&path, root.path(), &anthropic, SLOW));

        put_tracked(&failing, "opencode", true).await;
        let row = row_when(&failing, "opencode", |row| !row["unavailable"].is_null()).await;

        assert_eq!(
            row["unavailable"],
            serde_json::json!({ "kind": "unreadable", "detail": "Anthropic answered 500" })
        );
        assert_no_token_in_the_api(&failing).await;

        let (_temp, path) = temp_archive();
        let unreachable = FakeAnthropic {
            base_url: "http://127.0.0.1:1".to_string(),
            ..FakeAnthropic::start()
        };
        let down = router(opencode_state_at(&path, root.path(), &unreachable, SLOW));

        put_tracked(&down, "opencode", true).await;
        let row = row_when(&down, "opencode", |row| !row["unavailable"].is_null()).await;

        assert_eq!(row["unavailable"]["kind"], "unreadable");
        assert_eq!(unreachable.request_count(), 0);
        assert_no_token_in_the_api(&down).await;
    }

    #[tokio::test]
    async fn an_untracked_opencode_is_never_read_and_untracking_it_stops_the_calls() {
        let (_temp, path) = temp_archive();
        let anthropic = FakeAnthropic::start();
        let root = opencode_root_with_credential(chrono::Utc::now() + chrono::TimeDelta::hours(1));
        let router = router(opencode_state_at(&path, root.path(), &anthropic, FAST));
        tokio::time::sleep(SEVERAL_CHECKS).await;
        assert_eq!(anthropic.request_count(), 0);

        put_tracked(&router, "opencode", true).await;
        row_when(&router, "opencode", |row| !row["measured_at"].is_null()).await;
        let (status, text) = put_tracked(&router, "opencode", false).await;

        assert_eq!(status, StatusCode::OK, "{text}");
        assert_eq!(json_body(&text), untracked_row("opencode", "token"));
        // A call already in flight when the source is untracked may still land.
        tokio::time::sleep(SEVERAL_CHECKS).await;
        let calls = anthropic.request_count();
        tokio::time::sleep(SEVERAL_CHECKS).await;
        assert_eq!(anthropic.request_count(), calls);
        let (_, listed) = request(&router, "/api/subscriptions").await;
        assert_eq!(listed[1], untracked_row("opencode", "token"));
    }

    #[tokio::test]
    async fn the_routes_answer_at_once_while_anthropic_is_slow_to_answer() {
        let (_temp, path) = temp_archive();
        let anthropic = FakeAnthropic::start();
        anthropic.answer_after("/api/oauth/usage", std::time::Duration::from_secs(2));
        let root = opencode_root_with_credential(chrono::Utc::now() + chrono::TimeDelta::hours(1));
        let router = router(opencode_state_at(&path, root.path(), &anthropic, SLOW));

        put_tracked(&router, "opencode", true).await;
        while usage_calls(&anthropic) == 0 {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        let started = std::time::Instant::now();
        let (status, listed) = request(&router, "/api/subscriptions").await;
        let (put_status, put) = put_tracked(&router, "claude-code", true).await;
        let waited = started.elapsed();

        assert_eq!(status, StatusCode::OK);
        assert_eq!(put_status, StatusCode::OK, "{put}");
        assert!(waited < std::time::Duration::from_secs(1), "{waited:?}");
        assert_eq!(listed[1]["measured_at"], Value::Null);
        let row = row_when(&router, "opencode", |row| !row["measured_at"].is_null()).await;
        assert_eq!(row["limits"].as_array().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn a_token_measurement_is_never_stale_whatever_its_age() {
        let (_temp, path) = temp_archive();
        let anthropic = FakeAnthropic::start();
        let root = opencode_root_with_credential(chrono::Utc::now() + chrono::TimeDelta::hours(1));
        let state = opencode_state_at(&path, root.path(), &anthropic, SLOW);
        let config = crate::subscription::SubscriptionConfig {
            base_url: anthropic.base_url.clone(),
            opencode_root: root.path().to_path_buf(),
            token_interval: SLOW,
            cache_max_age: chrono::TimeDelta::zero(),
            ..crate::subscription::SubscriptionConfig::unavailable()
        };
        let router = router(AppState {
            subscriptions: crate::subscription::Subscriptions::start(
                config,
                &path,
                &state.sources,
                state.subscription_changes.clone(),
            ),
            ..state
        });

        put_tracked(&router, "opencode", true).await;
        let row = row_when(&router, "opencode", |row| !row["measured_at"].is_null()).await;
        tokio::time::sleep(SEVERAL_CHECKS).await;
        let (_, listed) = request(&router, "/api/subscriptions").await;

        assert_eq!(row["unavailable"], Value::Null);
        assert_eq!(listed[1]["unavailable"], Value::Null);
        assert_eq!(listed[1]["measured_at"], row["measured_at"]);
    }

    #[tokio::test]
    async fn tracking_a_tracked_opencode_again_makes_no_call_and_sends_no_subscription_change() {
        let (_temp, path) = temp_archive();
        let anthropic = FakeAnthropic::start();
        let root = opencode_root_with_credential(chrono::Utc::now() + chrono::TimeDelta::hours(1));
        // Kept alive: a dropped sender ends the event stream at once.
        let (_shutdown_tx, shutdown_rx) = watch::channel(false);
        let router = router(AppState {
            shutdown: shutdown_rx,
            ..opencode_state_at(&path, root.path(), &anthropic, SLOW)
        });
        put_tracked(&router, "opencode", true).await;
        let first = row_when(&router, "opencode", |row| !row["measured_at"].is_null()).await;
        let response = router
            .clone()
            .oneshot(authed().uri("/api/events").body(Body::empty()).unwrap())
            .await
            .unwrap();
        let mut events = response.into_body();

        let (status, text) = put_tracked(&router, "opencode", true).await;

        assert_eq!(status, StatusCode::OK, "{text}");
        assert_eq!(json_body(&text)["measured_at"], first["measured_at"]);
        assert!(no_subscription_change_within(&mut events, SEVERAL_CHECKS).await);
        assert_eq!(anthropic.requests_to("/api/oauth/usage").len(), 1);
    }

    #[tokio::test]
    async fn an_opencode_tracked_before_serve_started_is_measured_at_startup() {
        let (_temp, path) = temp_archive();
        let anthropic = FakeAnthropic::start();
        let root = opencode_root_with_credential(chrono::Utc::now() + chrono::TimeDelta::hours(1));
        {
            let first = router(state_with_writer_at(&path, None));
            put_tracked(&first, "opencode", true).await;
        }

        let reopened = router(opencode_state_at(&path, root.path(), &anthropic, SLOW));

        let row = row_when(&reopened, "opencode", |row| !row["measured_at"].is_null()).await;
        assert_eq!(row["tracked"], true);
        assert_eq!(row["account"]["email"], "opencode.user@example.com");
    }

    #[tokio::test]
    async fn a_new_token_measurement_a_failure_and_a_toggle_send_a_subscription_change() {
        let (_temp, path) = temp_archive();
        let anthropic = FakeAnthropic::start();
        let root = opencode_root_with_credential(chrono::Utc::now() + chrono::TimeDelta::hours(1));
        // Kept alive: a dropped sender ends the event stream at once.
        let (_shutdown_tx, shutdown_rx) = watch::channel(false);
        let router = router(AppState {
            shutdown: shutdown_rx,
            ..opencode_state_refreshing_after(
                &path,
                root.path(),
                &anthropic,
                SLOW,
                std::time::Duration::ZERO,
            )
        });
        let response = router
            .clone()
            .oneshot(authed().uri("/api/events").body(Body::empty()).unwrap())
            .await
            .unwrap();
        let mut events = response.into_body();
        let source = serde_json::json!({ "source": "opencode" });

        put_tracked(&router, "opencode", true).await;
        // The toggle, then the measurement.
        assert_eq!(next_subscription_change(&mut events).await, source);
        assert_eq!(next_subscription_change(&mut events).await, source);

        // The token lapsed: the next check fails, and says so once.
        set_credential_expiry(
            root.path(),
            chrono::Utc::now() - chrono::TimeDelta::minutes(1),
        );
        request(&router, "/api/subscriptions?refresh=1").await;
        assert_eq!(next_subscription_change(&mut events).await, source);
        let row = row_when(&router, "opencode", |row| !row["unavailable"].is_null()).await;
        assert_eq!(row["unavailable"]["kind"], "token_expired");
        request(&router, "/api/subscriptions?refresh=1").await;
        assert!(no_subscription_change_within(&mut events, SEVERAL_CHECKS).await);
    }

    // --- Subscriptions (ticket #361): Anthropic's `429` and refusals, and
    // `?refresh=1`.

    /// The usage calls the fake Anthropic has received.
    fn usage_calls(anthropic: &FakeAnthropic) -> usize {
        anthropic.requests_to("/api/oauth/usage").len()
    }

    #[tokio::test]
    async fn a_429_with_retry_after_keeps_the_last_measurement_and_no_call_is_made_before_the_delay()
     {
        let (_temp, path) = temp_archive();
        let anthropic = FakeAnthropic::start();
        let root = opencode_root_with_credential(chrono::Utc::now() + chrono::TimeDelta::hours(1));
        let router = router(opencode_state_at(&path, root.path(), &anthropic, FAST));
        put_tracked(&router, "opencode", true).await;
        row_when(&router, "opencode", |row| !row["measured_at"].is_null()).await;

        anthropic.answer_rate_limited("/api/oauth/usage", "2");
        let calls_before = usage_calls(&anthropic);
        while usage_calls(&anthropic) == calls_before {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        let calls = usage_calls(&anthropic);
        // One check runs at a time: every earlier `200` is recorded before
        // the call just seen starts, so this is the last measurement.
        let measured = row_when(&router, "opencode", |row| !row["measured_at"].is_null()).await;
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        let during = row_when(&router, "opencode", |_| true).await;

        assert_eq!(calls, calls_before + 1);
        assert_eq!(usage_calls(&anthropic), calls, "a call before Retry-After");
        assert_eq!(during["unavailable"], Value::Null);
        assert_eq!(during["measured_at"], measured["measured_at"]);
        assert_eq!(during["limits"], measured["limits"]);

        // Once the delay is over, the checks go on.
        anthropic.answer("/api/oauth/usage", 200, "usage-response-pro.json");
        row_when(&router, "opencode", |row| {
            row["measured_at"] != measured["measured_at"]
        })
        .await;
        assert!(usage_calls(&anthropic) > calls);
    }

    #[tokio::test]
    async fn a_429_with_no_measurement_kept_says_when_to_retry_and_no_call_is_made_before() {
        let (_temp, path) = temp_archive();
        let anthropic = FakeAnthropic::start();
        // An HTTP date, an hour from now.
        let retry_at = chrono::Utc::now() + chrono::TimeDelta::hours(1);
        anthropic.answer_rate_limited(
            "/api/oauth/usage",
            &retry_at.format("%a, %d %b %Y %H:%M:%S GMT").to_string(),
        );
        let root = opencode_root_with_credential(chrono::Utc::now() + chrono::TimeDelta::hours(2));
        let router = router(opencode_state_at(&path, root.path(), &anthropic, FAST));

        put_tracked(&router, "opencode", true).await;
        let row = row_when(&router, "opencode", |row| !row["unavailable"].is_null()).await;
        tokio::time::sleep(SEVERAL_CHECKS).await;

        assert_eq!(row["unavailable"]["kind"], "rate_limited");
        assert_eq!(
            instant_ms(&row["unavailable"]["retry_at"]),
            retry_at.timestamp() * 1000
        );
        assert_eq!(row["limits"], serde_json::json!([]));
        assert_eq!(row["measured_at"], Value::Null);
        assert_eq!(usage_calls(&anthropic), 1);
        assert_eq!(anthropic.requests_to("/api/oauth/profile").len(), 0);
    }

    #[tokio::test]
    async fn a_pause_asked_by_anthropic_outlasts_untracking_and_tracking_again() {
        let (_temp, path) = temp_archive();
        let anthropic = FakeAnthropic::start();
        anthropic.answer_rate_limited("/api/oauth/usage", "3600");
        let root = opencode_root_with_credential(chrono::Utc::now() + chrono::TimeDelta::hours(2));
        let router = router(opencode_state_at(&path, root.path(), &anthropic, SLOW));
        put_tracked(&router, "opencode", true).await;
        row_when(&router, "opencode", |row| !row["unavailable"].is_null()).await;

        put_tracked(&router, "opencode", false).await;
        put_tracked(&router, "opencode", true).await;
        tokio::time::sleep(SEVERAL_CHECKS).await;

        assert_eq!(usage_calls(&anthropic), 1);
    }

    #[tokio::test]
    async fn a_refusal_401_or_403_says_so_with_its_status_and_is_not_tried_again_before_the_next_check()
     {
        for status in [401, 403] {
            let (_temp, path) = temp_archive();
            let anthropic = FakeAnthropic::start();
            anthropic.answer("/api/oauth/usage", status, "usage-response-pro.json");
            let root =
                opencode_root_with_credential(chrono::Utc::now() + chrono::TimeDelta::hours(1));
            let router = router(opencode_state_refreshing_after(
                &path,
                root.path(),
                &anthropic,
                SLOW,
                std::time::Duration::ZERO,
            ));

            put_tracked(&router, "opencode", true).await;
            let row = row_when(&router, "opencode", |row| !row["unavailable"].is_null()).await;
            // Not even a request to see the state of the Source tries again.
            request(&router, "/api/subscriptions?refresh=1").await;
            tokio::time::sleep(SEVERAL_CHECKS).await;

            assert_eq!(
                row["unavailable"],
                serde_json::json!({ "kind": "refused", "status": status })
            );
            assert_eq!(row["limits"], serde_json::json!([]));
            assert_no_token_in_the_api(&router).await;
            // One call, as encordia says it is, and nothing else tried.
            let seen = anthropic.seen.lock().unwrap().clone();
            assert_eq!(seen.len(), 1, "{status}: {seen:?}");
            assert_eq!(seen[0].path, "/api/oauth/usage");
            assert_eq!(
                seen[0].headers["user-agent"],
                format!("encordia/{}", env!("CARGO_PKG_VERSION"))
            );
        }
    }

    #[tokio::test]
    async fn the_next_check_after_a_refusal_asks_again() {
        let (_temp, path) = temp_archive();
        let anthropic = FakeAnthropic::start();
        anthropic.answer("/api/oauth/usage", 403, "usage-response-pro.json");
        let root = opencode_root_with_credential(chrono::Utc::now() + chrono::TimeDelta::hours(1));
        let router = router(opencode_state_at(&path, root.path(), &anthropic, FAST));
        put_tracked(&router, "opencode", true).await;
        row_when(&router, "opencode", |row| !row["unavailable"].is_null()).await;

        anthropic.answer("/api/oauth/usage", 200, "usage-response-pro.json");
        let row = row_when(&router, "opencode", |row| !row["measured_at"].is_null()).await;

        assert_eq!(row["unavailable"], Value::Null);
    }

    #[tokio::test]
    async fn a_refusal_and_a_rate_limit_send_one_subscription_change_each_not_one_per_check() {
        let (_temp, path) = temp_archive();
        let anthropic = FakeAnthropic::start();
        anthropic.answer("/api/oauth/usage", 401, "usage-response-pro.json");
        let root = opencode_root_with_credential(chrono::Utc::now() + chrono::TimeDelta::hours(1));
        let (_shutdown_tx, shutdown_rx) = watch::channel(false);
        let router = router(AppState {
            shutdown: shutdown_rx,
            ..opencode_state_at(&path, root.path(), &anthropic, FAST)
        });
        let response = router
            .clone()
            .oneshot(authed().uri("/api/events").body(Body::empty()).unwrap())
            .await
            .unwrap();
        let mut events = response.into_body();
        let source = serde_json::json!({ "source": "opencode" });

        put_tracked(&router, "opencode", true).await;
        // The toggle, then the refusal, said once however many checks follow.
        assert_eq!(next_subscription_change(&mut events).await, source);
        assert_eq!(next_subscription_change(&mut events).await, source);
        assert!(no_subscription_change_within(&mut events, SEVERAL_CHECKS).await);

        // The refusal becomes a request to wait.
        anthropic.answer_rate_limited("/api/oauth/usage", "1");
        assert_eq!(next_subscription_change(&mut events).await, source);
        let row = row_when(&router, "opencode", |row| {
            row["unavailable"]["kind"] == "rate_limited"
        })
        .await;
        assert_eq!(row["limits"], serde_json::json!([]));
    }

    #[tokio::test]
    async fn an_endpoint_that_changes_shape_makes_the_source_unknown_never_an_error() {
        for body in ["not json", "[1, 2]", "42", "", r#"{"five_hour": "soon"}"#] {
            let (_temp, path) = temp_archive();
            let anthropic = FakeAnthropic::start();
            anthropic.answer_text("/api/oauth/usage", 200, body.to_string());
            let root =
                opencode_root_with_credential(chrono::Utc::now() + chrono::TimeDelta::hours(1));
            let router = router(opencode_state_at(&path, root.path(), &anthropic, SLOW));

            let (status, _) = put_tracked(&router, "opencode", true).await;
            let row = row_when(&router, "opencode", |row| {
                !row["unavailable"].is_null() || !row["measured_at"].is_null()
            })
            .await;
            let (listed_status, _) = request(&router, "/api/subscriptions").await;

            assert_eq!(status, StatusCode::OK, "{body:?}");
            assert_eq!(listed_status, StatusCode::OK, "{body:?}");
            assert_eq!(row["limits"], serde_json::json!([]), "{body:?}");
        }
    }

    #[tokio::test]
    async fn refresh_measures_a_token_source_whose_last_measurement_is_older_than_the_threshold_but_not_a_newer_one()
     {
        let (_temp, path) = temp_archive();
        let anthropic = FakeAnthropic::start();
        let root = opencode_root_with_credential(chrono::Utc::now() + chrono::TimeDelta::hours(1));
        let router = router(opencode_state_refreshing_after(
            &path,
            root.path(),
            &anthropic,
            SLOW,
            std::time::Duration::from_millis(1500),
        ));
        put_tracked(&router, "opencode", true).await;
        let first = row_when(&router, "opencode", |row| !row["measured_at"].is_null()).await;

        // A recent measurement is left alone.
        request(&router, "/api/subscriptions?refresh=1").await;
        tokio::time::sleep(SEVERAL_CHECKS).await;
        assert_eq!(usage_calls(&anthropic), 1);

        // An old one is measured again; the request does not wait for it and
        // the new measurement is what the next request reads.
        tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
        let (status, listed) = request(&router, "/api/subscriptions?refresh=1").await;
        let answered = listed[1].clone();
        let second = row_when(&router, "opencode", |row| {
            row["measured_at"] != first["measured_at"]
        })
        .await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(answered["measured_at"], first["measured_at"]);
        assert_eq!(usage_calls(&anthropic), 2);
        assert!(instant_ms(&second["measured_at"]) > instant_ms(&first["measured_at"]));
    }

    #[tokio::test]
    async fn refresh_goes_by_the_age_of_the_last_measurement_not_of_the_last_attempt() {
        let (_temp, path) = temp_archive();
        let anthropic = FakeAnthropic::start();
        let root = opencode_root_with_credential(chrono::Utc::now() + chrono::TimeDelta::hours(1));
        let router = router(opencode_state_refreshing_after(
            &path,
            root.path(),
            &anthropic,
            SLOW,
            std::time::Duration::from_millis(1500),
        ));
        put_tracked(&router, "opencode", true).await;
        let first = row_when(&router, "opencode", |row| !row["measured_at"].is_null()).await;

        // An attempt answered by a 429 measures nothing: the measurement
        // shown keeps its age.
        tokio::time::sleep(std::time::Duration::from_millis(1600)).await;
        anthropic.answer_rate_limited("/api/oauth/usage", "1");
        request(&router, "/api/subscriptions?refresh=1").await;
        while usage_calls(&anthropic) < 2 {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        anthropic.answer("/api/oauth/usage", 200, "usage-response-pro.json");
        // The pause is over, the attempt is recent, the measurement is not.
        tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
        request(&router, "/api/subscriptions?refresh=1").await;
        let second = row_when(&router, "opencode", |row| {
            row["measured_at"] != first["measured_at"]
        })
        .await;

        assert_eq!(usage_calls(&anthropic), 3);
        assert!(instant_ms(&second["measured_at"]) > instant_ms(&first["measured_at"]));
    }

    #[tokio::test]
    async fn refresh_respects_retry_after() {
        let (_temp, path) = temp_archive();
        let anthropic = FakeAnthropic::start();
        let root = opencode_root_with_credential(chrono::Utc::now() + chrono::TimeDelta::hours(1));
        let router = router(opencode_state_refreshing_after(
            &path,
            root.path(),
            &anthropic,
            SLOW,
            std::time::Duration::ZERO,
        ));
        put_tracked(&router, "opencode", true).await;
        row_when(&router, "opencode", |row| !row["measured_at"].is_null()).await;

        // Anthropic asked to wait: the kept measurement stays, no call.
        anthropic.answer_rate_limited("/api/oauth/usage", "3600");
        request(&router, "/api/subscriptions?refresh=1").await;
        while usage_calls(&anthropic) < 2 {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        request(&router, "/api/subscriptions?refresh=1").await;
        tokio::time::sleep(SEVERAL_CHECKS).await;
        assert_eq!(usage_calls(&anthropic), 2);
    }

    #[tokio::test]
    async fn refresh_respects_the_expiry_of_the_token() {
        let (_temp, path) = temp_archive();
        let anthropic = FakeAnthropic::start();
        let root = opencode_root_with_credential(chrono::Utc::now() + chrono::TimeDelta::hours(1));
        let router = router(opencode_state_refreshing_after(
            &path,
            root.path(),
            &anthropic,
            SLOW,
            std::time::Duration::ZERO,
        ));
        put_tracked(&router, "opencode", true).await;
        row_when(&router, "opencode", |row| !row["measured_at"].is_null()).await;
        set_credential_expiry(
            root.path(),
            chrono::Utc::now() - chrono::TimeDelta::minutes(1),
        );
        request(&router, "/api/subscriptions?refresh=1").await;
        let row = row_when(&router, "opencode", |row| !row["unavailable"].is_null()).await;
        tokio::time::sleep(SEVERAL_CHECKS).await;

        assert_eq!(row["unavailable"]["kind"], "token_expired");
        assert_eq!(usage_calls(&anthropic), 1);
    }

    #[tokio::test]
    async fn refresh_does_nothing_for_an_untracked_source_or_for_the_cache_channel() {
        let (_temp, path) = temp_archive();
        let anthropic = FakeAnthropic::start();
        let root = opencode_root_with_credential(chrono::Utc::now() + chrono::TimeDelta::hours(1));
        let home = tempfile::tempdir().unwrap();
        write_fresh_claude_json(home.path(), "claude-code-pro.json");
        let subscription_changes = broadcast::channel(16).0;
        let config = crate::subscription::SubscriptionConfig {
            base_url: anthropic.base_url.clone(),
            opencode_root: root.path().to_path_buf(),
            claude_json: home.path().join(".claude.json"),
            token_interval: SLOW,
            cache_interval: SLOW,
            refresh_after: std::time::Duration::ZERO,
            ..crate::subscription::SubscriptionConfig::unavailable()
        };
        let sources = vec![crate::Source::ClaudeCode, crate::Source::OpenCode];
        let router = router(AppState {
            sources: Arc::new(sources.clone()),
            subscriptions: crate::subscription::Subscriptions::start(
                config,
                &path,
                &sources,
                subscription_changes.clone(),
            ),
            subscription_changes,
            ..state_with_writer_at(&path, None)
        });

        // Nothing is tracked: no call, no read.
        let (_, listed) = request(&router, "/api/subscriptions?refresh=1").await;
        tokio::time::sleep(SEVERAL_CHECKS).await;
        assert_eq!(
            listed,
            serde_json::json!([
                untracked_row("claude-code", "cache"),
                untracked_row("opencode", "token"),
            ])
        );
        assert_eq!(anthropic.request_count(), 0);

        // Claude Code's cache is read at its own cadence, not on request.
        put_tracked(&router, "claude-code", true).await;
        let first = row_when(&router, "claude-code", |row| !row["measured_at"].is_null()).await;
        write_claude_json(
            home.path(),
            "claude-code-pro.json",
            chrono::Utc::now() - chrono::TimeDelta::minutes(1),
            chrono::Utc::now() + chrono::TimeDelta::hours(3),
        );
        request(&router, "/api/subscriptions?refresh=1").await;
        tokio::time::sleep(SEVERAL_CHECKS).await;
        let (_, listed) = request(&router, "/api/subscriptions").await;

        assert_eq!(listed[0]["measured_at"], first["measured_at"]);
        assert_eq!(anthropic.request_count(), 0);
    }

    /// One request to `uri` with exactly `headers` (no implicit `Host` or
    /// token): what the security layer sees. Writes carry a JSON body so
    /// a request that passes the layer is never refused for its content
    /// type instead.
    async fn raw_response(
        router: &Router,
        method: &str,
        uri: &str,
        headers: &[(&str, String)],
    ) -> Response {
        let mut builder = Request::builder()
            .method(method)
            .uri(uri)
            .header("content-type", "application/json");
        for (name, value) in headers {
            builder = builder.header(*name, value);
        }
        // A request that passes the layer must not start anything: an
        // unknown session answers 404 before any Terminal is created.
        let body = match (method, uri) {
            ("POST", "/api/terminals") => {
                r#"{"resume":{"source":"omp","session_id":"some-session"}}"#
            }
            ("POST", _) => r#"{"path":"/"}"#,
            ("PATCH", _) => r#"{"hidden":true}"#,
            ("PUT", _) => r#"{"tracked":true}"#,
            _ => "",
        };
        router
            .clone()
            .oneshot(builder.body(Body::from(body)).unwrap())
            .await
            .unwrap()
    }

    /// Every `/api` route the router serves, events stream included: a
    /// route added to `router` without a row here escapes the security
    /// tests below, so add it here too.
    const API_ROUTES: [(&str, &str); 49] = [
        ("GET", "/api/subscriptions"),
        // An unknown Source: the request ends at the `404`, it writes nothing.
        ("PUT", "/api/subscriptions/some-source"),
        ("GET", "/api/sessions"),
        ("GET", "/api/stats"),
        ("GET", "/api/sessions/omp/some-session"),
        ("GET", "/api/sessions/omp/some-session/agents/some-agent"),
        ("GET", "/api/sessions/omp/some-session/blobs/0123456"),
        ("GET", "/api/workflows/1/blobs/0123456"),
        ("GET", "/api/events"),
        ("GET", "/api/projects"),
        ("POST", "/api/projects"),
        ("POST", "/api/terminals"),
        ("GET", "/api/terminals"),
        ("GET", "/api/terminals/some-terminal"),
        ("DELETE", "/api/terminals/some-terminal"),
        ("GET", "/api/terminals/some-terminal/ws"),
        ("GET", "/api/projects/1"),
        ("GET", "/api/projects/none"),
        ("GET", "/api/projects/1/repository"),
        ("GET", "/api/projects/1/context"),
        // An empty body: the request ends at the `422`, it removes nothing.
        ("POST", "/api/projects/1/worktrees/remove"),
        ("PATCH", "/api/projects/1"),
        ("GET", "/api/projects/1/includes"),
        // An unknown project: the request ends at the `404`, it fetches nothing.
        ("POST", "/api/projects/1/includes/fetch"),
        ("GET", "/api/projects/1/templates"),
        ("GET", "/api/projects/1/templates/some-template"),
        ("GET", "/api/projects/1/templates/some-template/workflows"),
        ("POST", "/api/projects/1/workflows"),
        ("GET", "/api/projects/1/workflows"),
        ("GET", "/api/workflows"),
        ("GET", "/api/workflows/1"),
        ("GET", "/api/workflows/1/steps/some-step/diff"),
        (
            "GET",
            "/api/workflows/1/steps/some-step/items/some-item/diff",
        ),
        ("POST", "/api/workflows/1/steps/some-step/approve"),
        ("POST", "/api/workflows/1/steps/some-step/refuse"),
        ("POST", "/api/workflows/1/steps/some-step/done"),
        ("POST", "/api/workflows/1/steps/some-step/reopen"),
        ("POST", "/api/workflows/1/steps/some-step/takeover"),
        ("POST", "/api/workflows/1/steps/some-step/retry"),
        ("POST", "/api/workflows/1/stop"),
        ("POST", "/api/workflows/1/resume"),
        ("GET", "/api/projects/1/triggers"),
        ("GET", "/api/projects/1/triggers/some-trigger"),
        (
            "GET",
            "/api/projects/1/triggers/some-trigger/text?path=some-file",
        ),
        // An unknown project: the request ends at the `404` (or the `422` of
        // the body), it arms nothing.
        ("POST", "/api/projects/1/triggers/some-trigger/arm"),
        ("POST", "/api/projects/1/triggers/some-trigger/disarm"),
        ("POST", "/api/projects/1/triggers/some-trigger/check"),
        ("GET", "/api/trigger-pause"),
        // An empty body: the request ends at the `4xx`, it changes nothing.
        ("PUT", "/api/trigger-pause"),
    ];

    fn host() -> (&'static str, String) {
        ("host", format!("127.0.0.1:{TEST_PORT}"))
    }

    fn bearer(token: &str) -> (&'static str, String) {
        ("authorization", format!("Bearer {token}"))
    }

    fn cookie(value: &str) -> (&'static str, String) {
        ("cookie", value.to_string())
    }

    /// The layer let the request through to its handler (whatever the
    /// handler then answers).
    fn passed_the_layer(response: &Response) -> bool {
        response.status() != StatusCode::UNAUTHORIZED && response.status() != StatusCode::FORBIDDEN
    }

    #[tokio::test]
    async fn every_api_route_answers_401_with_a_plain_text_body_without_a_token() {
        let (_temp, path) = temp_archive();
        let router = router(state_at(&path, None));

        for (method, uri) in API_ROUTES {
            let response = raw_response(&router, method, uri, &[host()]).await;

            assert_eq!(
                response.status(),
                StatusCode::UNAUTHORIZED,
                "{method} {uri}"
            );
            let content_type = response.headers().get("content-type").unwrap();
            assert!(
                content_type.to_str().unwrap().starts_with("text/plain"),
                "{method} {uri}"
            );
            let body = response.into_body().collect().await.unwrap().to_bytes();
            assert!(!body.is_empty(), "{method} {uri}");
        }
    }

    #[tokio::test]
    async fn every_api_route_accepts_the_token_as_the_cookie_or_as_a_bearer_header() {
        let (_temp, path) = temp_archive();
        let router = router(state_at(&path, None));

        for (method, uri) in API_ROUTES {
            for credential in [
                cookie(&format!("encordia_token={TEST_TOKEN}")),
                cookie(&format!("a=b; encordia_token={TEST_TOKEN}; c=d")),
                bearer(TEST_TOKEN),
            ] {
                let response =
                    raw_response(&router, method, uri, &[host(), credential.clone()]).await;

                assert!(
                    passed_the_layer(&response),
                    "{method} {uri} {credential:?}: {}",
                    response.status()
                );
            }
        }
    }

    #[tokio::test]
    async fn every_api_route_answers_401_for_a_wrong_token() {
        let (_temp, path) = temp_archive();
        let router = router(state_at(&path, None));
        let wrong = "f".repeat(64);

        for (method, uri) in API_ROUTES {
            for credential in [
                cookie(&format!("encordia_token={wrong}")),
                cookie(&format!("other={TEST_TOKEN}")),
                cookie(&format!("encordia_token={}", &TEST_TOKEN[..63])),
                bearer(&wrong),
                bearer(""),
                ("authorization", format!("Basic {TEST_TOKEN}")),
                ("authorization", TEST_TOKEN.to_string()),
            ] {
                let response =
                    raw_response(&router, method, uri, &[host(), credential.clone()]).await;

                assert_eq!(
                    response.status(),
                    StatusCode::UNAUTHORIZED,
                    "{method} {uri} {credential:?}"
                );
            }
        }
    }

    #[tokio::test]
    async fn every_api_route_answers_403_for_an_unexpected_host_even_with_the_token() {
        let (_temp, path) = temp_archive();
        let router = router(state_at(&path, None));

        for (method, uri) in API_ROUTES {
            for hosts in [
                vec![("host", "evil.example".to_string())],
                vec![("host", format!("evil.example:{TEST_PORT}"))],
                vec![("host", format!("127.0.0.1:{}", TEST_PORT + 1))],
                vec![("host", "127.0.0.1".to_string())],
                vec![("host", format!("127.0.0.1.evil.example:{TEST_PORT}"))],
                Vec::new(),
            ] {
                let mut headers = hosts.clone();
                headers.push(bearer(TEST_TOKEN));
                let response = raw_response(&router, method, uri, &headers).await;

                assert_eq!(
                    response.status(),
                    StatusCode::FORBIDDEN,
                    "{method} {uri} {hosts:?}"
                );
            }
        }
    }

    #[tokio::test]
    async fn every_api_route_accepts_localhost_as_the_host() {
        let (_temp, path) = temp_archive();
        let router = router(state_at(&path, None));

        for (method, uri) in API_ROUTES {
            let headers = [
                ("host", format!("localhost:{TEST_PORT}")),
                bearer(TEST_TOKEN),
            ];
            let response = raw_response(&router, method, uri, &headers).await;

            assert!(passed_the_layer(&response), "{method} {uri}");
        }
    }

    #[tokio::test]
    async fn every_api_route_answers_403_for_a_foreign_origin_even_with_the_token() {
        let (_temp, path) = temp_archive();
        let router = router(state_at(&path, None));

        for (method, uri) in API_ROUTES {
            for origin in [
                "http://evil.example".to_string(),
                format!("http://evil.example:{TEST_PORT}"),
                format!("http://127.0.0.1:{}", TEST_PORT + 1),
                "http://127.0.0.1".to_string(),
                format!("https://127.0.0.1:{TEST_PORT}"),
                format!("http://127.0.0.1.evil.example:{TEST_PORT}"),
                "null".to_string(),
            ] {
                let headers = [host(), bearer(TEST_TOKEN), ("origin", origin.clone())];
                let response = raw_response(&router, method, uri, &headers).await;

                assert_eq!(
                    response.status(),
                    StatusCode::FORBIDDEN,
                    "{method} {uri} {origin}"
                );
            }
        }
    }

    #[tokio::test]
    async fn every_api_route_accepts_its_own_origin_or_none() {
        let (_temp, path) = temp_archive();
        let router = router(state_at(&path, None));

        for (method, uri) in API_ROUTES {
            for origin in [
                Some(format!("http://127.0.0.1:{TEST_PORT}")),
                Some(format!("http://localhost:{TEST_PORT}")),
                None,
            ] {
                let mut headers = vec![host(), bearer(TEST_TOKEN)];
                if let Some(origin) = &origin {
                    headers.push(("origin", origin.clone()));
                }
                let response = raw_response(&router, method, uri, &headers).await;

                assert!(passed_the_layer(&response), "{method} {uri} {origin:?}");
            }
        }
    }

    #[tokio::test]
    async fn every_response_carries_the_security_headers_and_the_api_is_not_cached() {
        let (_temp, path) = temp_archive();
        let router = router(state_at(&path, None));

        for (uri, headers) in [
            ("/api/sessions", vec![host()]),
            ("/api/sessions", vec![host(), bearer(TEST_TOKEN)]),
            ("/", vec![host()]),
            ("/no/such/page", vec![host()]),
        ] {
            let response = raw_response(&router, "GET", uri, &headers).await;
            let get = |name: &str| {
                response
                    .headers()
                    .get(name)
                    .unwrap_or_else(|| panic!("{uri}: no {name}"))
                    .to_str()
                    .unwrap()
                    .to_string()
            };

            let csp = get("content-security-policy");
            assert!(csp.contains("script-src 'self';"), "{uri}: {csp}");
            assert!(!csp.contains("script-src 'self' 'unsafe"), "{uri}: {csp}");
            assert!(csp.contains("frame-ancestors 'none'"), "{uri}: {csp}");
            assert_eq!(get("x-content-type-options"), "nosniff", "{uri}");
            assert_eq!(get("x-frame-options"), "DENY", "{uri}");
            assert_eq!(get("referrer-policy"), "no-referrer", "{uri}");
            if uri.starts_with("/api/") {
                assert_eq!(get("cache-control"), "no-store", "{uri}");
            }
        }
    }

    #[tokio::test]
    async fn the_host_and_origin_checks_come_before_the_token_check() {
        let (_temp, path) = temp_archive();
        let router = router(state_at(&path, None));

        let bad_host = raw_response(
            &router,
            "GET",
            "/api/sessions",
            &[("host", "evil.example".to_string())],
        )
        .await;
        let bad_origin = raw_response(
            &router,
            "GET",
            "/api/sessions",
            &[host(), ("origin", "http://evil.example".to_string())],
        )
        .await;

        assert_eq!(bad_host.status(), StatusCode::FORBIDDEN);
        assert_eq!(bad_origin.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn an_unknown_api_route_stays_404_whatever_the_credentials() {
        let (_temp, path) = temp_archive();
        let router = router(state_at(&path, None));

        let response = raw_response(&router, "GET", "/api/unknown?token=x", &[host()]).await;

        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }

    /// A page request to `uri` with no credentials at all: what a browser
    /// sends when the user opens the link `serve` printed.
    async fn page_response(router: &Router, uri: &str) -> Response {
        router
            .clone()
            .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
            .await
            .unwrap()
    }

    fn location(response: &Response) -> &str {
        response
            .headers()
            .get("location")
            .unwrap()
            .to_str()
            .unwrap()
    }

    #[tokio::test]
    async fn a_page_opened_with_the_valid_token_redirects_without_it_and_sets_the_cookie() {
        let (_temp, path) = temp_archive();
        let router = router(state_at(&path, None));

        for (uri, expected) in [
            (format!("/?token={TEST_TOKEN}&x=1"), "/?x=1"),
            (format!("/?x=1&token={TEST_TOKEN}"), "/?x=1"),
            (format!("/?token={TEST_TOKEN}"), "/"),
            (
                format!("/sessions/omp/abc?agent=z&token={TEST_TOKEN}"),
                "/sessions/omp/abc?agent=z",
            ),
        ] {
            let response = page_response(&router, &uri).await;

            assert_eq!(response.status(), StatusCode::SEE_OTHER, "{uri}");
            assert_eq!(location(&response), expected, "{uri}");
            assert_eq!(
                response.headers().get("set-cookie").unwrap(),
                &format!(
                    "encordia_token={TEST_TOKEN}; HttpOnly; SameSite=Strict; Path=/; Max-Age=34560000"
                ),
                "{uri}"
            );
        }
    }

    #[tokio::test]
    async fn a_page_opened_with_an_invalid_token_redirects_without_setting_a_cookie() {
        let (_temp, path) = temp_archive();
        let router = router(state_at(&path, None));

        for uri in [
            "/?token=wrong&x=1".to_string(),
            "/?token=".to_string(),
            format!("/?token={}", &TEST_TOKEN[..63]),
        ] {
            let response = page_response(&router, &uri).await;

            assert_eq!(response.status(), StatusCode::SEE_OTHER, "{uri}");
            assert!(!location(&response).contains("token"), "{uri}");
            assert!(response.headers().get("set-cookie").is_none(), "{uri}");
        }
    }

    #[tokio::test]
    async fn the_token_redirect_never_leaves_the_server_through_a_double_slash_path() {
        let (_temp, path) = temp_archive();
        let router = router(state_at(&path, None));

        let response = page_response(&router, "//evil.example/page?token=wrong").await;

        assert_eq!(response.status(), StatusCode::SEE_OTHER);
        assert!(
            !location(&response).starts_with("//"),
            "{}",
            location(&response)
        );
    }

    #[tokio::test]
    async fn the_front_is_served_without_any_token() {
        let (_temp, path) = temp_archive();
        let router = router(state_at(&path, None));

        for uri in ["/", "/projects/1", "/index.html"] {
            let response = page_response(&router, uri).await;

            assert_eq!(response.status(), StatusCode::OK, "{uri}");
        }
    }

    /// Rounds every float of `value` to 9 decimals (in place): far more
    /// precision than a USD figure needs, but it drops the last-bit noise
    /// a sum carries, as [`round_every_cost_usd`] does for the list.
    fn round_floats(value: &mut Value) {
        match value {
            Value::Number(number) if number.is_f64() => {
                let rounded = (number.as_f64().unwrap() * 1e9).round() / 1e9;
                *value = serde_json::json!(rounded);
            }
            Value::Array(items) => items.iter_mut().for_each(round_floats),
            Value::Object(map) => map.values_mut().for_each(round_floats),
            _ => {}
        }
    }

    const CALLS_MAIN: &str = "01a0d9c1-0000-7000-8000-000000000001";
    const CALLS_RETRY: &str = "01a0d9c2-0000-7000-8000-000000000002";
    const CALLS_ITEM: &str = "01a0d9c3-0000-7000-8000-000000000003";

    /// A Workflow over the synthetic oh-my-pi sessions of `fixtures/calls`:
    /// `plan` failed on the first session, was retried on the second and is
    /// done; `build` repeats over it, its item `t1` runs the third session
    /// (a subagent included) and `t2` has not started. Returns the router
    /// and the Workflow's id.
    fn calls_workflow() -> (tempfile::TempDir, Router, i64) {
        calls_workflow_priced(PriceHistory::single(test_prices()))
    }

    /// [`calls_workflow`] served with the Price history `prices`.
    fn calls_workflow_priced(prices: PriceHistory) -> (tempfile::TempDir, Router, i64) {
        calls_workflow_built(prices, false, false)
    }

    /// [`calls_workflow`] launched after schema v12: its changes record the
    /// Status history, and `plan` waits for its gate from 10:10 to its
    /// approval at 10:30.
    fn calls_workflow_with_history() -> (tempfile::TempDir, Router, i64) {
        calls_workflow_built(PriceHistory::single(test_prices()), true, false)
    }

    /// [`calls_workflow_with_history`] where `plan`'s gate was refused once
    /// (waiting from 10:02, running again at 10:04 in the same session) and
    /// the item `t1` was taken over at 12:00.
    fn calls_workflow_with_rework() -> (tempfile::TempDir, Router, i64) {
        calls_workflow_built(PriceHistory::single(test_prices()), true, true)
    }

    /// The Workflow of [`calls_workflow`], its changes writing the Status
    /// history when `history` is set, and the refusal and the Takeover of
    /// [`calls_workflow_with_rework`] when `rework` is.
    fn calls_workflow_built(
        prices: PriceHistory,
        history: bool,
        rework: bool,
    ) -> (tempfile::TempDir, Router, i64) {
        use encordia_core::execution::UnitState;
        let running = history.then_some(UnitState::Running);
        let (temp, path) = temp_archive();
        let id = {
            let mut conn = Connection::open(&path).unwrap();
            index_source(&mut conn, &OmpAdapter, &fixture_root("calls/omp/sessions")).unwrap();
            let project_id: i64 = conn
                .query_row("SELECT id FROM projects LIMIT 1", [], |row| row.get(0))
                .unwrap();
            let id = archive::create_workflow(
                &mut conn,
                &archive::NewWorkflow {
                    includes: Default::default(),
                    project_id,
                    template_name: "flow".to_string(),
                    template_text: "version: 1\ndescription: Calls\nsteps:\n  - id: plan\n    source: omp\n    model: m\n    effort: low\n    interactive: false\n    gate: true\n    prompt: Plan.\n  - id: build\n    needs: [plan]\n    for_each: plan\n    source: omp\n    model: m\n    effort: low\n    interactive: false\n    prompt: Build.\n".to_string(),
                    name: "Calls".to_string(),
                    cwd: "/tmp".to_string(),
                    workflow_inputs: Default::default(),
                    start: None,
                    steps: ["plan", "build"]
                        .map(|step_id| archive::NewWorkflowStep {
                            step_id: step_id.to_string(),
                            source: "omp".to_string(),
                            input: None,
                        })
                        .to_vec(),
                },
                "2026-10-01T08:00:00Z".parse().unwrap(),
            )
            .unwrap();
            let update =
                |step_id: &str, status: StepStatus, session: Option<&str>| archive::StepUpdate {
                    workflow_id: id,
                    step_id: step_id.to_string(),
                    status,
                    session_id: session.map(str::to_string),
                    deliverable: None,
                    failure: None,
                    workflow_ends: false,
                    taken_over: false,
                    retried: false,
                    item: None,
                    diff: archive::DiffUpdate::default(),
                    freeze: Vec::new(),
                    state: None,
                    clears_warning: false,
                };
            let at = |text: &str| -> DateTime<Utc> { text.parse().unwrap() };
            let mut start = update("plan", StepStatus::Running, Some(CALLS_MAIN));
            start.state = running;
            archive::update_workflow_step(&mut conn, &start, at("2026-10-01T09:00:00Z")).unwrap();
            let mut failed = update("plan", StepStatus::Failed, None);
            failed.failure = Some("boom".to_string());
            archive::update_workflow_step(&mut conn, &failed, at("2026-10-01T09:30:00Z")).unwrap();
            let mut retry = update("plan", StepStatus::Running, Some(CALLS_RETRY));
            retry.retried = true;
            retry.state = running;
            archive::update_workflow_step(&mut conn, &retry, at("2026-10-01T10:00:00Z")).unwrap();
            if rework {
                // The gate is refused: the same session runs again.
                let mut gate = update("plan", StepStatus::Waiting, None);
                gate.state = Some(UnitState::Gate);
                archive::update_workflow_step(&mut conn, &gate, at("2026-10-01T10:02:00Z"))
                    .unwrap();
                let mut refused = update("plan", StepStatus::Running, None);
                refused.state = running;
                archive::update_workflow_step(&mut conn, &refused, at("2026-10-01T10:04:00Z"))
                    .unwrap();
            }
            if history {
                let mut gate = update("plan", StepStatus::Waiting, None);
                gate.state = Some(UnitState::Gate);
                archive::update_workflow_step(&mut conn, &gate, at("2026-10-01T10:10:00Z"))
                    .unwrap();
            }
            let mut done = update("plan", StepStatus::Done, None);
            done.freeze = vec![archive::ItemsToFreeze {
                step_id: "build".to_string(),
                items: ["t1", "t2"]
                    .map(|item| Item {
                        id: item.to_string(),
                        needs: Vec::new(),
                        prompt: "Do it.".to_string(),
                    })
                    .to_vec(),
            }];
            archive::update_workflow_step(&mut conn, &done, at("2026-10-01T10:30:00Z")).unwrap();
            let mut build = update("build", StepStatus::Running, None);
            build.item = Some(archive::ItemUpdate {
                item_id: "t1".to_string(),
                status: StepStatus::Running,
                session_id: Some(CALLS_ITEM.to_string()),
                deliverable: None,
                failure: None,
                taken_over: false,
                retried: false,
                worktree: None,
                merge: None,
                conflict: None,
                diff: archive::DiffUpdate::default(),
            });
            build.state = running;
            archive::update_workflow_step(&mut conn, &build, at("2026-10-01T11:00:00Z")).unwrap();
            if rework {
                let mut takeover = update("build", StepStatus::Waiting, None);
                takeover.item = Some(archive::ItemUpdate {
                    item_id: "t1".to_string(),
                    status: StepStatus::Waiting,
                    session_id: None,
                    deliverable: None,
                    failure: None,
                    taken_over: true,
                    retried: false,
                    worktree: None,
                    merge: None,
                    conflict: None,
                    diff: archive::DiffUpdate::default(),
                });
                takeover.state = Some(UnitState::User);
                archive::update_workflow_step(&mut conn, &takeover, at("2026-10-01T12:00:00Z"))
                    .unwrap();
            }
            id
        };
        let router = router(AppState {
            prices: Arc::new(prices),
            ..state_at(&path, None)
        });
        (temp, router, id)
    }

    #[tokio::test]
    async fn session_detail_carries_each_agents_breakdowns_and_cache_hit_rate() {
        let (_temp, router, _) = calls_workflow();

        let (status, mut body) = request(&router, &format!("/api/sessions/omp/{CALLS_ITEM}")).await;

        assert_eq!(status, StatusCode::OK);
        let mut stats = body["agent_stats"].take();
        round_floats(&mut stats);
        insta::assert_yaml_snapshot!(stats);
    }

    #[tokio::test]
    async fn session_detail_gives_a_woken_up_agents_active_time_below_its_span() {
        let (_temp, router, _) = calls_workflow();

        let (status, body) = request(&router, &format!("/api/sessions/omp/{CALLS_ITEM}")).await;

        assert_eq!(status, StatusCode::OK);
        let times: serde_json::Map<String, serde_json::Value> = body["agent_stats"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(agent, stats)| {
                (
                    agent.clone(),
                    serde_json::json!({
                        "active_ms": stats["active_ms"],
                        "span_ms": stats["span_ms"],
                    }),
                )
            })
            .collect();
        insta::assert_yaml_snapshot!(times);
    }

    #[tokio::test]
    async fn session_detail_carries_each_agents_context_curve_peak_and_compactions() {
        // The model's window grows between the second call and the third.
        let version = |valid_from: &str, window: u64| {
            (
                "anthropic/claude-sonnet-5".to_string(),
                valid_from.parse().unwrap(),
                ModelPrice {
                    max_input_tokens: Some(window),
                    ..ModelPrice::default()
                },
            )
        };
        let (_temp, router, _) = calls_workflow_priced(PriceHistory::from_versions([
            version("2026-09-01T00:00:00Z", 200_000),
            version("2026-10-01T10:03:00Z", 1_000_000),
        ]));

        // The retried session fills its context twice over, then compacts.
        let (status, mut body) =
            request(&router, &format!("/api/sessions/omp/{CALLS_RETRY}")).await;

        assert_eq!(status, StatusCode::OK);
        let main_id = body["session"]["agents"][0]["id"]
            .as_str()
            .unwrap()
            .to_string();
        let main = &body["agent_stats"][&main_id];
        assert_eq!(main["peak_context"], 152_008);
        assert_eq!(main["compactions"], 1);
        assert_eq!(
            main["compaction_times"],
            serde_json::json!(["2026-10-01T10:05:00Z"])
        );
        assert_eq!(main["context_points"].as_array().unwrap().len(), 3);
        let mut stats = body["agent_stats"].take();
        round_floats(&mut stats);
        insta::assert_yaml_snapshot!(stats);
    }

    #[tokio::test]
    async fn a_units_peak_context_is_the_largest_of_its_sessions_main_agents() {
        let (_temp, router, id) = calls_workflow();

        let (status, detail) = request(&router, &format!("/api/workflows/{id}")).await;

        assert_eq!(status, StatusCode::OK);
        let mut peaks = Vec::new();
        for session in [CALLS_MAIN, CALLS_RETRY, CALLS_ITEM] {
            let (_, body) = request(&router, &format!("/api/sessions/omp/{session}")).await;
            let main_id = body["session"]["agents"][0]["id"].as_str().unwrap();
            peaks.push(
                body["agent_stats"][main_id]["peak_context"]
                    .as_u64()
                    .unwrap(),
            );
        }
        // `plan` ran the first session, then the second after a Retry;
        // `build` repeats over its items, only `t1` having started.
        let plan = &detail["steps"][0];
        let build = &detail["steps"][1];
        assert_eq!(plan["stats"]["peak_context"], peaks[0].max(peaks[1]));
        assert_eq!(build["items"][0]["stats"]["peak_context"], peaks[2]);
        assert_eq!(build["stats"]["peak_context"], peaks[2]);
        assert_eq!(build["items"][1]["stats"], Value::Null);
    }

    #[tokio::test]
    async fn a_workflows_units_carry_their_step_cost_over_every_session_and_item() {
        let (_temp, router, id) = calls_workflow();

        let (status, detail) = request(&router, &format!("/api/workflows/{id}")).await;

        assert_eq!(status, StatusCode::OK);
        // The Step cost of `plan` is its two sessions' costs, the one the
        // Retry replaced included; `build`'s is its only started item's,
        // a subagent included.
        let mut session_usd = Vec::new();
        for session in [CALLS_MAIN, CALLS_RETRY, CALLS_ITEM] {
            let (_, body) = request(&router, &format!("/api/sessions/omp/{session}")).await;
            session_usd.push(body["total_cost"]["usd"].as_f64().unwrap());
        }
        let usd = |unit: &Value| unit["stats"]["cost"]["usd"].as_f64().unwrap();
        let plan = &detail["steps"][0];
        let build = &detail["steps"][1];
        assert!((usd(plan) - (session_usd[0] + session_usd[1])).abs() < 1e-9);
        assert!((usd(&build["items"][0]) - session_usd[2]).abs() < 1e-9);
        assert!((usd(build) - session_usd[2]).abs() < 1e-9);
        assert_eq!(build["items"][1]["stats"], Value::Null);

        let mut units: Vec<Value> = detail["steps"]
            .as_array()
            .unwrap()
            .iter()
            .map(|step| {
                serde_json::json!({
                    "step": step["step"]["id"],
                    "stats": step["stats"],
                    "items": step["items"].as_array().map(|items| {
                        items
                            .iter()
                            .map(|item| serde_json::json!({"id": item["id"], "stats": item["stats"]}))
                            .collect::<Vec<_>>()
                    }),
                })
            })
            .collect();
        // The time figures have their own tests: a live unit's Elapsed time
        // goes up to now.
        fn without_time(value: &mut Value) {
            match value {
                Value::Array(items) => items.iter_mut().for_each(without_time),
                Value::Object(map) => {
                    for key in ["elapsed_ms", "active_ms", "waiting"] {
                        map.remove(key);
                    }
                    map.values_mut().for_each(without_time);
                }
                _ => {}
            }
        }
        units.iter_mut().for_each(without_time);
        units.iter_mut().for_each(round_floats);
        insta::assert_yaml_snapshot!(units);
    }

    // --- The project's Stats tab (spec #214, tickets #232 and #233)

    /// [`finished_calls_workflow`] (a Workflow of the template `flow`,
    /// ended, so its time points do not go up to now) plus the Claude Code
    /// sessions of `fixtures/calls`, which no Workflow ran, in the same
    /// project.
    fn project_with_sessions_in_and_out_of_workflows() -> (tempfile::TempDir, Router, i64) {
        let (temp, router, _) = finished_calls_workflow();
        let mut conn = Connection::open(temp.path().join("archive.db")).unwrap();
        index_source(
            &mut conn,
            &ClaudeCodeAdapter,
            &fixture_root("calls/claude-code/projects"),
        )
        .unwrap();
        let project_id: i64 = conn
            .query_row("SELECT id FROM projects LIMIT 1", [], |row| row.get(0))
            .unwrap();
        (temp, router, project_id)
    }

    #[tokio::test]
    async fn the_project_stats_sum_its_calls_per_bucket_in_and_out_of_workflows() {
        let (_temp, router, id) = project_with_sessions_in_and_out_of_workflows();

        let (status, mut body) = request(&router, &format!("/api/projects/{id}/stats")).await;

        assert_eq!(status, StatusCode::OK);
        round_floats(&mut body);
        insta::assert_yaml_snapshot!(body);
    }

    #[tokio::test]
    async fn the_stats_of_no_project_and_of_an_unknown_one_are_404() {
        let (_temp, router, _) = project_with_sessions_in_and_out_of_workflows();

        for segment in ["none", "999999"] {
            let (status, _) = request(&router, &format!("/api/projects/{segment}/stats")).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{segment}");
        }
    }

    // --- `GET /api/stats` (Home, milestone 4a, spec #344)

    const EVERYTHING: &str = "from=2000-01-01T00:00:00Z&to=2100-01-01T00:00:00Z";

    #[tokio::test]
    async fn the_activity_of_a_period_covering_every_fixture_matches_a_snapshot() {
        let (_temp, path) = temp_archive();
        index_fixtures_at(&path);
        {
            let conn = Connection::open(&path).unwrap();
            archive::insert_launched_session(
                &conn,
                "claude-code",
                "0f6c2a4e-1111-4c2b-9d3e-5a6b7c8d9e0f",
                None,
                None,
            );
        }
        let router = router(state_at(&path, Some(test_prices())));

        let (status, mut body) = request(&router, &format!("/api/stats?{EVERYTHING}")).await;

        assert_eq!(status, StatusCode::OK);
        round_floats(&mut body);
        insta::assert_yaml_snapshot!(body);
    }

    /// The `usd` and the `unknown_calls` of every project's `cost` in
    /// `GET /api/projects`, summed.
    async fn projects_cost(router: &Router) -> (f64, u64) {
        let (_, projects) = request(router, "/api/projects").await;
        let costs = projects.as_array().unwrap().iter().map(|row| &row["cost"]);
        let usd = costs.clone().filter_map(|cost| cost["usd"].as_f64()).sum();
        let unknown = costs
            .filter_map(|cost| cost["unknown_calls"].as_u64())
            .sum();
        (usd, unknown)
    }

    fn activity_cost(body: &Value) -> (f64, u64) {
        let total = &body["cost"]["total"];
        (
            total["usd"].as_f64().unwrap_or(0.0),
            total["unknown_calls"].as_u64().unwrap(),
        )
    }

    #[tokio::test]
    async fn over_a_period_covering_everything_the_total_cost_is_the_sum_of_the_projects_costs() {
        let (_temp, path) = temp_archive();
        index_fixtures_at(&path);
        let router = router(state_with_writer_at(&path, Some(test_prices())));
        let (projects_usd, projects_unknown) = projects_cost(&router).await;
        assert!(projects_usd > 0.0 && projects_unknown > 0, "a mixed cost");

        let (status, body) = request(&router, &format!("/api/stats?{EVERYTHING}")).await;

        assert_eq!(status, StatusCode::OK);
        let (usd, unknown) = activity_cost(&body);
        assert!((usd - projects_usd).abs() < 1e-9, "{usd} != {projects_usd}");
        assert_eq!(unknown, projects_unknown);

        // Hiding a project is a choice of display: the total stays (its
        // row leaves the top, which the tests of the top cover).
        let id = project_id_of(&router, "/Users/demo/code/omp-app").await;
        let (status, _) = json_request(
            &router,
            "PATCH",
            &format!("/api/projects/{id}"),
            serde_json::json!({ "hidden": true }),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (_, hidden_body) = request(&router, &format!("/api/stats?{EVERYTHING}")).await;
        assert_eq!(hidden_body["cost"], body["cost"]);
        assert_eq!(hidden_body["sessions"], body["sessions"]);
    }

    #[tokio::test]
    async fn the_activity_tells_workflow_sessions_from_observed_ones_and_dates_them_by_their_calls()
    {
        let (_temp, router, _) = project_with_sessions_in_and_out_of_workflows();

        let (status, body) = request(
            &router,
            "/api/stats?from=2026-10-01T00:00:00Z&to=2026-10-02T00:00:00Z",
        )
        .await;
        let (_, before) = request(
            &router,
            "/api/stats?from=2026-09-01T00:00:00Z&to=2026-10-01T00:00:00Z",
        )
        .await;

        assert_eq!(status, StatusCode::OK);
        let sessions = &body["sessions"];
        assert_eq!(sessions["total"], 6, "{sessions}");
        assert_eq!(sessions["in_workflow"], 3);
        assert_eq!(sessions["launched"], 0);
        assert_eq!(sessions["observed"], 3);
        assert_eq!(
            sessions["by_source"],
            serde_json::json!([
                { "source": "claude-code", "sessions": 3 },
                { "source": "omp", "sessions": 3 },
            ])
        );
        let cost = |part: &str| body["cost"][part]["usd"].as_f64().unwrap();
        assert!(cost("in_workflow") > 0.0);
        assert!((cost("total") - cost("in_workflow") - cost("outside")).abs() < 1e-9);
        assert_eq!(before["sessions"]["total"], 0);
        assert_eq!(before["cost"]["total"]["kind"], "unknown");
    }

    /// The `project` id of each row of a `top_projects` (`null` for "No
    /// project").
    fn top_ids(body: &Value) -> Vec<Value> {
        body["top_projects"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["project"]["id"].clone())
            .collect()
    }

    #[tokio::test]
    async fn the_top_projects_rank_the_projects_by_cost_with_the_cost_and_share_of_each() {
        let (_temp, path) = temp_archive();
        index_fixtures_at(&path);
        let router = router(state_at(&path, Some(test_prices())));
        let (_, projects) = request(&router, "/api/projects").await;

        let (status, body) = request(&router, &format!("/api/stats?{EVERYTHING}")).await;

        assert_eq!(status, StatusCode::OK);
        let top = body["top_projects"].as_array().unwrap();
        assert!(!top.is_empty() && top.len() <= 5, "{top:?}");
        let total = body["cost"]["total"]["usd"].as_f64().unwrap();
        let mut previous = f64::INFINITY;
        for row in top {
            // The Archive's own project list is the other source of truth:
            // over a Period that covers everything, a project costs what
            // `GET /api/projects` says.
            let project = projects
                .as_array()
                .unwrap()
                .iter()
                .find(|project| project["id"] == row["project"]["id"])
                .unwrap_or_else(|| panic!("no such project in {row}"));
            let usd = row["cost"]["usd"].as_f64().unwrap_or(0.0);
            assert!((usd - project["cost"]["usd"].as_f64().unwrap_or(0.0)).abs() < 1e-9);
            assert!((row["share"].as_f64().unwrap() - usd / total).abs() < 1e-9);
            assert!(usd <= previous, "ranked by cost: {top:?}");
            previous = usd;
            assert!(row["sessions"].as_u64().unwrap() > 0);
            assert!(row["last_activity"].is_string());
        }
        let first = &top[0]["project"];
        let root = projects
            .as_array()
            .unwrap()
            .iter()
            .find(|project| project["id"] == first["id"])
            .unwrap()["root"]
            .as_str()
            .unwrap();
        assert_eq!(first["name"], root.rsplit('/').next().unwrap());
    }

    #[tokio::test]
    async fn hiding_a_project_takes_it_out_of_the_top_without_changing_the_total_or_the_others_shares()
     {
        let (_temp, path) = temp_archive();
        index_fixtures_at(&path);
        let router = router(state_with_writer_at(&path, Some(test_prices())));
        let (_, before) = request(&router, &format!("/api/stats?{EVERYTHING}")).await;
        let hidden = before["top_projects"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["project"].is_object())
            .expect("a project in the top")
            .clone();
        let id = hidden["project"]["id"].as_i64().unwrap();

        let (status, _) = json_request(
            &router,
            "PATCH",
            &format!("/api/projects/{id}"),
            serde_json::json!({ "hidden": true }),
        )
        .await;
        let (_, after) = request(&router, &format!("/api/stats?{EVERYTHING}")).await;

        assert_eq!(status, StatusCode::OK);
        assert!(!top_ids(&after).contains(&serde_json::json!(id)));
        assert_eq!(after["cost"], before["cost"]);
        for row in after["top_projects"].as_array().unwrap() {
            if let Some(same) = before["top_projects"]
                .as_array()
                .unwrap()
                .iter()
                .find(|other| other["project"] == row["project"])
            {
                assert_eq!(row, same);
            }
        }
    }

    async fn stats_response(router: &Router, query: &str) -> (StatusCode, String) {
        let response = router
            .clone()
            .oneshot(
                authed()
                    .uri(format!("/api/stats{query}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (status, String::from_utf8_lossy(&bytes).into_owned())
    }

    #[tokio::test]
    async fn the_stats_refuse_a_missing_malformed_or_empty_period_with_a_400_and_the_reason() {
        let (_temp, path) = temp_archive();
        let router = router(state_at(&path, None));
        let cases = [
            ("", "from"),
            ("?to=2026-10-02T00:00:00Z", "from"),
            ("?from=2026-10-01T00:00:00Z", "to"),
            ("?from=&to=2026-10-02T00:00:00Z", "from"),
            ("?from=yesterday&to=2026-10-02T00:00:00Z", "from"),
            ("?from=2026-10-01T00:00:00Z&to=tomorrow", "to"),
            // No offset: not an instant.
            ("?from=2026-10-01T00:00:00&to=2026-10-02T00:00:00Z", "from"),
            ("?from=2026-10-01&to=2026-10-02T00:00:00Z", "from"),
            // Not before `to`.
            (
                "?from=2026-10-02T00:00:00Z&to=2026-10-02T00:00:00Z",
                "before",
            ),
            (
                "?from=2026-10-03T00:00:00Z&to=2026-10-02T00:00:00Z",
                "before",
            ),
            // The same instant in two offsets.
            (
                "?from=2026-10-02T02:00:00%2B02:00&to=2026-10-02T00:00:00Z",
                "before",
            ),
        ];

        for (query, reason) in cases {
            let (status, text) = stats_response(&router, query).await;

            assert_eq!(status, StatusCode::BAD_REQUEST, "{query}: {text}");
            assert!(text.contains(reason), "{query}: {text}");
        }
    }

    const LAUNCH_DAY: &str = "from=2026-10-01T00:00:00Z&to=2026-10-02T00:00:00Z";

    #[tokio::test]
    async fn the_workflows_and_rework_of_a_period_are_those_launched_in_it_and_match_the_workflow_page()
     {
        let (_temp, router, id) = calls_workflow_with_rework();

        let (_, body) = request(&router, &format!("/api/stats?{LAUNCH_DAY}")).await;
        let (_, detail) = request(&router, &format!("/api/workflows/{id}")).await;

        let workflows = &body["workflows"];
        assert_eq!(workflows["launched"], 1, "{workflows}");
        assert_eq!(workflows["in_progress"], 1);
        for status in ["done", "failed", "cancelled"] {
            assert_eq!(workflows[status], 0, "{status}");
        }
        let stats = &detail["stats"];
        assert_eq!(workflows["active_ms"], stats["active_ms"]);
        assert_eq!(workflows["active_ms"], 30_200 + 92_000);
        // Still running: its Waiting time is measured up to now, so the page
        // read after the Activity cannot show less.
        for (cause, page) in stats["waiting"].as_object().unwrap() {
            let (listed, page) = (workflows["waiting"][cause].as_i64(), page.as_i64());
            assert!(listed.is_some() && listed <= page, "{cause}");
        }
        let rework = &body["rework"];
        let usd = |cost: &Value| cost["usd"].as_f64().unwrap();
        assert!(usd(&rework["cost"]) > 0.05, "{rework}");
        assert!((usd(&rework["cost"]) - usd(&stats["rework_cost"])).abs() < 1e-9);
        assert!((usd(&rework["step_cost"]) - usd(&stats["cost"])).abs() < 1e-9);
        let share = rework["share"].as_f64().unwrap();
        assert!((share - usd(&rework["cost"]) / usd(&rework["step_cost"])).abs() < 1e-9);
    }

    #[tokio::test]
    async fn a_workflow_launched_before_the_period_costs_in_it_but_is_in_no_workflow_figure() {
        let (_temp, router, _) = calls_workflow_with_rework();

        let (status, body) = request(
            &router,
            "/api/stats?from=2026-10-01T08:00:01Z&to=2026-10-02T00:00:00Z",
        )
        .await;

        assert_eq!(status, StatusCode::OK);
        assert!(body["cost"]["in_workflow"]["usd"].as_f64().unwrap() > 0.0);
        let workflows = &body["workflows"];
        for counter in ["launched", "done", "failed", "cancelled", "in_progress"] {
            assert_eq!(workflows[counter], 0, "{counter}");
        }
        assert_eq!(workflows["active_ms"], 0);
        assert!(
            workflows["waiting"]
                .as_object()
                .unwrap()
                .values()
                .all(|ms| ms == 0),
            "{workflows}"
        );
        assert_eq!(body["rework"]["cost"]["usd"], 0.0);
        assert_eq!(body["rework"]["step_cost"]["usd"], 0.0);
        assert_eq!(body["rework"]["share"], Value::Null);
    }

    #[tokio::test]
    async fn a_finished_workflow_counts_as_done() {
        let (_temp, router, _) = finished_calls_workflow();

        let (_, body) = request(&router, &format!("/api/stats?{LAUNCH_DAY}")).await;

        let workflows = &body["workflows"];
        assert_eq!(workflows["launched"], 1, "{workflows}");
        assert_eq!(workflows["done"], 1);
        assert_eq!(workflows["in_progress"], 0);
    }

    #[tokio::test]
    async fn the_rework_cost_of_a_period_is_not_recorded_when_a_launched_workflow_has_none() {
        let (_temp, router, _) = calls_workflow();

        let (_, body) = request(&router, &format!("/api/stats?{LAUNCH_DAY}")).await;

        let rework = &body["rework"];
        assert_eq!(rework["cost"], Value::Null, "{rework}");
        assert_eq!(rework["share"], Value::Null);
        assert!(rework["step_cost"]["usd"].as_f64().unwrap() > 0.0);
    }

    #[tokio::test]
    async fn the_stats_accept_instants_with_any_offset_and_read_nothing_on_an_empty_archive() {
        let (_temp, path) = temp_archive();
        let router = router(state_at(&path, None));

        let (status, body) = request(
            &router,
            "/api/stats?from=2026-10-01T00:00:00%2B02:00&to=2026-10-08T00:00:00-05:00",
        )
        .await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["sessions"]["total"], 0);
        assert_eq!(body["sessions"]["by_source"], serde_json::json!([]));
        assert_eq!(body["cost"]["total"]["kind"], "unknown");
    }

    #[tokio::test]
    async fn the_project_time_points_add_up_to_the_figures_of_its_workflow() {
        let (temp, router, workflow_id) = finished_calls_workflow();
        let conn = Connection::open(temp.path().join("archive.db")).unwrap();
        let project_id: i64 = conn
            .query_row("SELECT id FROM projects LIMIT 1", [], |row| row.get(0))
            .unwrap();

        let (status, stats) = request(&router, &format!("/api/projects/{project_id}/stats")).await;
        let (_, detail) = request(&router, &format!("/api/workflows/{workflow_id}")).await;

        assert_eq!(status, StatusCode::OK);
        // The Workflow ran 08:00 to 15:30 (UTC): its 15-minute buckets are
        // all in the answer, and they add up to the page's own figures.
        let points = stats["time_points"].as_array().unwrap();
        assert!(points.len() > 1);
        assert_eq!(points[0]["at"], "2026-10-01T08:00:00Z");
        let sum = |field: &dyn Fn(&Value) -> &Value| -> i64 {
            points
                .iter()
                .map(|point| field(point).as_i64().unwrap())
                .sum()
        };
        let figures = &detail["stats"];
        assert_eq!(sum(&|point| &point["active_ms"]), figures["active_ms"]);
        for cause in [
            "gate_ms",
            "user_ms",
            "queue_ms",
            "stopped_ms",
            "other_ms",
            "not_recorded_ms",
        ] {
            assert_eq!(
                sum(&|point| &point["waiting"][cause]),
                figures["waiting"][cause],
                "{cause}"
            );
        }
    }

    #[tokio::test]
    async fn the_project_stats_list_the_templates_that_have_workflows_by_name() {
        let (temp, router, id) = template_series();
        // `flow` is a file of the repository; `other` is only in the Archive.
        let root = temp.path().join("repo");
        let workflows = root.join(".encordia/workflows");
        std::fs::create_dir_all(&workflows).unwrap();
        std::fs::write(workflows.join("flow.yaml"), PLAN_ONLY).unwrap();
        std::fs::write(workflows.join("fresh.yaml"), PLAN_ONLY).unwrap();
        let conn = Connection::open(temp.path().join("archive.db")).unwrap();
        conn.execute(
            "UPDATE projects SET root = ?1 WHERE id = ?2",
            rusqlite::params![root.to_str().unwrap(), id],
        )
        .unwrap();

        let (status, body) = request(&router, &format!("/api/projects/{id}/stats")).await;

        assert_eq!(status, StatusCode::OK);
        // Sorted by name; `fresh` has a file but no Workflow, so it is not
        // listed. The last Workflow of `flow` is the third, which failed
        // before any session: its cost is unknown, where the first one's is
        // known.
        let templates = body["templates"].as_array().unwrap();
        let listed: Vec<(&str, u64, bool)> = templates
            .iter()
            .map(|row| {
                (
                    row["name"].as_str().unwrap(),
                    row["workflow_count"].as_u64().unwrap(),
                    row["in_repository"].as_bool().unwrap(),
                )
            })
            .collect();
        assert_eq!(listed, [("flow", 3, true), ("other", 1, false)]);
        assert_eq!(templates[0]["last_cost"]["kind"], "unknown");
        assert_eq!(templates[1]["last_cost"]["kind"], "unknown");
    }

    #[tokio::test]
    async fn the_project_stats_count_an_included_template_as_in_the_repository_without_fetching() {
        let (temp, path) = temp_archive();
        let shared = shared_repository(&[(".encordia/workflows/shared-flow.yaml", PLAN_ONLY)]);
        let text = format!(
            "version: 1\nincludes:\n  - name: shared\n    repository: {}\n    ref: main\n    templates: [shared-flow]\n",
            shared.url()
        );
        let (router, id) =
            includes_project(&temp, &path, &temp.path().join("cache"), Some(&text)).await;
        let mut conn = Connection::open(&path).unwrap();
        for name in ["shared-flow", "other"] {
            archive::create_workflow(
                &mut conn,
                &archive::NewWorkflow {
                    includes: Default::default(),
                    project_id: id,
                    template_name: name.to_string(),
                    template_text: PLAN_ONLY.to_string(),
                    name: "Series".to_string(),
                    cwd: "/work".to_string(),
                    workflow_inputs: Default::default(),
                    start: None,
                    steps: vec![archive::NewWorkflowStep {
                        step_id: "plan".to_string(),
                        source: "omp".to_string(),
                        input: None,
                    }],
                },
                Utc::now(),
            )
            .unwrap();
        }
        let in_repository = |body: &Value| -> Vec<(String, bool)> {
            body["templates"]
                .as_array()
                .unwrap()
                .iter()
                .map(|row| {
                    (
                        row["name"].as_str().unwrap().to_string(),
                        row["in_repository"].as_bool().unwrap(),
                    )
                })
                .collect()
        };

        // Like the template list, the stats read the cache only: a name an
        // Include selects is listed even when it is not fetched, and nothing
        // is fetched.
        let (status, body) = request(&router, &format!("/api/projects/{id}/stats")).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            in_repository(&body),
            [
                ("other".to_string(), false),
                ("shared-flow".to_string(), true)
            ]
        );
        assert!(!temp.path().join("cache").exists());

        let (status, _) = json_request(
            &router,
            "POST",
            &format!("/api/projects/{id}/includes/fetch"),
            Value::Null,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (_, body) = request(&router, &format!("/api/projects/{id}/stats")).await;
        assert_eq!(
            in_repository(&body),
            [
                ("other".to_string(), false),
                ("shared-flow".to_string(), true)
            ]
        );
    }

    /// The `elapsed_ms`, `active_ms` and `waiting` of a unit's `stats`.
    fn time_figures(unit: &Value) -> Value {
        let stats = &unit["stats"];
        serde_json::json!({
            "elapsed_ms": stats["elapsed_ms"],
            "active_ms": stats["active_ms"],
            "waiting": stats["waiting"],
        })
    }

    #[tokio::test]
    async fn a_workflow_from_before_7b_waits_entirely_not_recorded() {
        let (_temp, router, id) = calls_workflow();

        let before = Utc::now();
        let (status, detail) = request(&router, &format!("/api/workflows/{id}")).await;
        let after = Utc::now();

        assert_eq!(status, StatusCode::OK);
        // `plan` ran 09:00 to 10:30; its two sessions, inside that window,
        // were active as long as the session pages say (they re-parse the
        // files, the Workflow reads the Archive's rows).
        let mut sessions_active = 0;
        for session in [CALLS_MAIN, CALLS_RETRY] {
            let (_, body) = request(&router, &format!("/api/sessions/omp/{session}")).await;
            let main_id = body["session"]["agents"][0]["id"].as_str().unwrap();
            sessions_active += body["agent_stats"][main_id]["active_ms"].as_i64().unwrap();
        }
        let plan = &detail["steps"][0];
        assert_eq!(plan["stats"]["elapsed_ms"], 5_400_000);
        assert_eq!(plan["stats"]["active_ms"], sessions_active);
        assert_eq!(sessions_active, 30_200);
        assert_eq!(
            plan["stats"]["waiting"],
            serde_json::json!({
                "gate_ms": 0,
                "user_ms": 0,
                "queue_ms": 0,
                "stopped_ms": 0,
                "other_ms": 0,
                "not_recorded_ms": 5_400_000 - 30_200,
            })
        );
        // `t1` started at 11:00 and has not ended: its Elapsed time goes up
        // to now. Its main agent and its subagent worked 92 s together.
        let started: DateTime<Utc> = "2026-10-01T11:00:00Z".parse().unwrap();
        let build = &detail["steps"][1];
        for unit in [&build["items"][0], build] {
            let elapsed = unit["stats"]["elapsed_ms"].as_i64().unwrap();
            assert!(elapsed >= (before - started).num_milliseconds());
            assert!(elapsed <= (after - started).num_milliseconds());
            assert_eq!(unit["stats"]["active_ms"], 92_000);
            assert_eq!(
                unit["stats"]["waiting"]["not_recorded_ms"]
                    .as_i64()
                    .unwrap(),
                elapsed - 92_000
            );
        }
        assert_eq!(build["items"][1]["stats"], Value::Null);
    }

    #[tokio::test]
    async fn a_units_waiting_time_is_told_apart_by_the_causes_its_status_history_records() {
        let (_temp, router, id) = calls_workflow_with_history();

        let (status, detail) = request(&router, &format!("/api/workflows/{id}")).await;

        assert_eq!(status, StatusCode::OK);
        // `plan`: running 09:00 to 09:30, failed, running again 10:00 to
        // 10:10, waiting for its gate 10:10 to 10:30. The failed stretch has
        // no interval: `other`. Nothing is `not_recorded`.
        insta::assert_yaml_snapshot!(time_figures(&detail["steps"][0]));
        let build = &detail["steps"][1];
        let item = &build["items"][0]["stats"];
        assert_eq!(item["waiting"]["gate_ms"], 0);
        assert_eq!(item["waiting"]["not_recorded_ms"], 0);
        assert_eq!(
            item["waiting"]["other_ms"].as_i64().unwrap() + 92_000,
            item["elapsed_ms"].as_i64().unwrap()
        );
        assert_eq!(build["stats"]["waiting"], item["waiting"]);
    }

    #[tokio::test]
    async fn the_user_cause_of_the_waiting_time_counts_only_the_stretches_its_agent_waited_for_the_user()
     {
        use encordia_core::execution::UnitState;
        let (temp, router, id) = calls_workflow_with_history();
        let mut conn = Connection::open(temp.path().join("archive.db")).unwrap();
        let at = |text: &str| -> DateTime<Utc> { text.parse().unwrap() };
        // The item `t1` runs from 11:00 in its Step terminal: its agent
        // works until 11:10, waits for the user until 11:40, works until
        // 11:50, waits until 12:20 and works until the user ends it at 12:30.
        for (status, state, when) in [
            (StepStatus::Waiting, Some(UnitState::User), "11:10"),
            (StepStatus::Running, Some(UnitState::Running), "11:40"),
            (StepStatus::Waiting, Some(UnitState::User), "11:50"),
            (StepStatus::Running, Some(UnitState::Running), "12:20"),
            (StepStatus::Done, None, "12:30"),
        ] {
            let update = archive::StepUpdate {
                workflow_id: id,
                step_id: "build".to_string(),
                status: StepStatus::Running,
                session_id: None,
                deliverable: None,
                failure: None,
                workflow_ends: false,
                taken_over: false,
                retried: false,
                item: Some(archive::ItemUpdate {
                    item_id: "t1".to_string(),
                    status,
                    session_id: None,
                    deliverable: None,
                    failure: None,
                    taken_over: false,
                    retried: false,
                    worktree: None,
                    merge: None,
                    conflict: None,
                    diff: archive::DiffUpdate::default(),
                }),
                diff: archive::DiffUpdate::default(),
                freeze: Vec::new(),
                state,
                clears_warning: false,
            };
            archive::update_workflow_step(
                &mut conn,
                &update,
                at(&format!("2026-10-01T{when}:00Z")),
            )
            .unwrap();
        }

        let (status, detail) = request(&router, &format!("/api/workflows/{id}")).await;

        assert_eq!(status, StatusCode::OK);
        let stats = &detail["steps"][1]["items"][0]["stats"];
        // 11:00 to 12:30 in all; the user held the hand 30 + 30 minutes.
        assert_eq!(stats["elapsed_ms"], 5_400_000);
        assert_eq!(stats["waiting"]["user_ms"], 3_600_000);
        assert_eq!(stats["waiting"]["gate_ms"], 0);
        assert_eq!(stats["waiting"]["not_recorded_ms"], 0);
    }

    /// The rework figures of a unit's `stats`.
    fn rework_figures(unit: &Value) -> Value {
        let stats = &unit["stats"];
        serde_json::json!({
            "rework_cost": stats["rework_cost"],
            "failures": stats["failures"],
            "retries": stats["retries"],
            "takeovers": stats["takeovers"],
            "gate_refusals": stats["gate_refusals"],
        })
    }

    #[tokio::test]
    async fn a_units_rework_cost_and_counters_come_from_its_sessions_refusals_and_takeover() {
        let (_temp, router, id) = calls_workflow_with_rework();

        let (status, detail) = request(&router, &format!("/api/workflows/{id}")).await;

        assert_eq!(status, StatusCode::OK);
        let plan = &detail["steps"][0];
        let build = &detail["steps"][1];
        let item = &build["items"][0];
        // `plan`: the first session (0.019785, replaced by a Retry after a
        // failure) in full, plus the retried session's calls after its gate
        // was refused at 10:04: its last one (0.034518).
        let usd = |unit: &Value| unit["stats"]["rework_cost"]["usd"].as_f64().unwrap();
        assert!((usd(plan) - (0.019785 + 0.034518)).abs() < 1e-9);
        // `t1`, taken over at 12:00: the calls of the 14:00 wake-up, the
        // subagent's two included.
        assert!((usd(item) - (0.000984 + 0.000708 + 0.00069 + 0.00062)).abs() < 1e-9);
        // A repeated step's is its items'; `t2` has not started.
        assert!((usd(build) - usd(item)).abs() < 1e-9);
        let mut figures = serde_json::json!({
            "plan": rework_figures(plan),
            "build": rework_figures(build),
            "t1": rework_figures(item),
            "t2": rework_figures(&build["items"][1]),
        });
        round_floats(&mut figures);
        insta::assert_yaml_snapshot!(figures);
    }

    /// [`calls_workflow_with_history`] where the item `t1` resolved two
    /// conflicts: `resolving` from 13:00 to 13:30 and from 13:50 on, its
    /// status `running` throughout.
    fn calls_workflow_with_conflicts() -> (tempfile::TempDir, Router, i64) {
        use encordia_core::execution::UnitState;
        let (temp, router, id) = calls_workflow_with_history();
        let mut conn = Connection::open(temp.path().join("archive.db")).unwrap();
        let at = |text: &str| -> DateTime<Utc> { text.parse().unwrap() };
        for (state, when) in [
            (UnitState::Resolving, "13:00"),
            (UnitState::Running, "13:30"),
            (UnitState::Resolving, "13:50"),
        ] {
            let update = archive::StepUpdate {
                workflow_id: id,
                step_id: "build".to_string(),
                status: StepStatus::Running,
                session_id: None,
                deliverable: None,
                failure: None,
                workflow_ends: false,
                taken_over: false,
                retried: false,
                item: Some(archive::ItemUpdate {
                    item_id: "t1".to_string(),
                    status: StepStatus::Running,
                    session_id: None,
                    deliverable: None,
                    failure: None,
                    taken_over: false,
                    retried: false,
                    worktree: None,
                    merge: None,
                    conflict: None,
                    diff: archive::DiffUpdate::default(),
                }),
                diff: archive::DiffUpdate::default(),
                freeze: Vec::new(),
                state: Some(state),
                clears_warning: false,
            };
            archive::update_workflow_step(
                &mut conn,
                &update,
                at(&format!("2026-10-01T{when}:00Z")),
            )
            .unwrap();
        }
        (temp, router, id)
    }

    #[tokio::test]
    async fn a_unit_counts_its_conflict_resolutions_and_their_calls_are_rework() {
        let (_temp, router, id) = calls_workflow_with_conflicts();

        let (status, detail) = request(&router, &format!("/api/workflows/{id}")).await;

        assert_eq!(status, StatusCode::OK);
        let plan = &detail["steps"][0];
        let build = &detail["steps"][1];
        let item = &build["items"][0];
        assert_eq!(item["stats"]["conflict_resolutions"], 2);
        assert_eq!(build["stats"]["conflict_resolutions"], 2);
        assert_eq!(plan["stats"]["conflict_resolutions"], 0);
        // `t1`'s calls after the first resolution began (13:00): the 14:00
        // wake-up, the subagent's two included, as after a Takeover.
        let usd = |unit: &Value| unit["stats"]["rework_cost"]["usd"].as_f64().unwrap();
        assert!((usd(item) - (0.000984 + 0.000708 + 0.00069 + 0.00062)).abs() < 1e-9);
        assert!((usd(build) - usd(item)).abs() < 1e-9);
        // The resolution is no gate refusal.
        assert_eq!(item["stats"]["gate_refusals"], 0);
    }

    #[tokio::test]
    async fn a_workflow_without_a_conflict_resolution_counts_zero_never_null() {
        for (_temp, router, id) in [calls_workflow(), calls_workflow_with_history()] {
            let (status, detail) = request(&router, &format!("/api/workflows/{id}")).await;

            assert_eq!(status, StatusCode::OK);
            let build = &detail["steps"][1];
            for unit in [&detail["steps"][0], build, &build["items"][0]] {
                assert_eq!(unit["stats"]["conflict_resolutions"], 0);
            }
            assert_eq!(build["items"][1]["stats"], Value::Null);
        }
    }

    #[tokio::test]
    async fn a_workflow_from_before_7b_has_no_refusal_count_and_a_gated_steps_rework_is_not_recorded()
     {
        let (_temp, router, id) = calls_workflow();

        let (status, detail) = request(&router, &format!("/api/workflows/{id}")).await;

        assert_eq!(status, StatusCode::OK);
        let plan = &detail["steps"][0];
        let item = &detail["steps"][1]["items"][0];
        // `plan` has a gate, which may have been refused with nothing
        // recording it: its rework is unknown. Its failure and Retry are
        // known.
        assert_eq!(plan["stats"]["rework_cost"], Value::Null);
        assert_eq!(plan["stats"]["gate_refusals"], Value::Null);
        assert_eq!(plan["stats"]["failures"], 1);
        assert_eq!(plan["stats"]["retries"], 1);
        // `t1` has no gate, so nothing could be refused: its rework is a
        // known 0.
        assert_eq!(item["stats"]["rework_cost"]["usd"], 0.0);
        assert_eq!(item["stats"]["gate_refusals"], Value::Null);
    }

    // --- The template's Workflows (spec #214, ticket #228)

    /// The frozen text of a template whose only step is `plan`.
    const PLAN_ONLY: &str = "version: 1\ndescription: Calls\nsteps:\n  - id: plan\n    source: omp\n    model: m\n    effort: low\n    interactive: false\n    prompt: Plan again.\n";

    /// Three Workflows of the template `flow` (launched 10-01, 10-02 and
    /// 10-03; the first is [`calls_workflow`], still in progress): the
    /// second froze another template with only `plan` and is done on the
    /// retried session, in another directory; the third froze the same text
    /// as the second and failed. A Workflow of the template `other` and
    /// one of another project stand beside them. Returns the project's id.
    fn template_series() -> (tempfile::TempDir, Router, i64) {
        let (temp, router, _) = calls_workflow();
        let mut conn = Connection::open(temp.path().join("archive.db")).unwrap();
        let project_id: i64 = conn
            .query_row("SELECT id FROM projects LIMIT 1", [], |row| row.get(0))
            .unwrap();
        let at = |text: &str| -> DateTime<Utc> { text.parse().unwrap() };
        let launch = |conn: &mut Connection, template: &str, text: &str, cwd: &str, day: &str| {
            archive::create_workflow(
                conn,
                &archive::NewWorkflow {
                    includes: Default::default(),
                    project_id,
                    template_name: template.to_string(),
                    template_text: text.to_string(),
                    name: "Series".to_string(),
                    cwd: cwd.to_string(),
                    workflow_inputs: Default::default(),
                    start: None,
                    steps: vec![archive::NewWorkflowStep {
                        step_id: "plan".to_string(),
                        source: "omp".to_string(),
                        input: None,
                    }],
                },
                at(&format!("2026-10-{day}T08:00:00Z")),
            )
            .unwrap()
        };
        let update = |id: i64, status: StepStatus, session: Option<&str>, failure: Option<&str>| {
            archive::StepUpdate {
                workflow_id: id,
                step_id: "plan".to_string(),
                status,
                session_id: session.map(str::to_string),
                deliverable: None,
                failure: failure.map(str::to_string),
                workflow_ends: status != StepStatus::Running,
                taken_over: false,
                retried: false,
                item: None,
                diff: archive::DiffUpdate::default(),
                freeze: Vec::new(),
                state: None,
                clears_warning: false,
            }
        };
        let second = launch(&mut conn, "flow", PLAN_ONLY, "/tmp/elsewhere", "02");
        let start = update(second, StepStatus::Running, Some(CALLS_RETRY), None);
        archive::update_workflow_step(&mut conn, &start, at("2026-10-02T09:00:00Z")).unwrap();
        let done = update(second, StepStatus::Done, None, None);
        archive::update_workflow_step(&mut conn, &done, at("2026-10-02T09:30:00Z")).unwrap();
        let third = launch(&mut conn, "flow", PLAN_ONLY, "/tmp", "03");
        let start = update(third, StepStatus::Running, None, None);
        archive::update_workflow_step(&mut conn, &start, at("2026-10-03T09:00:00Z")).unwrap();
        let failed = update(third, StepStatus::Failed, None, Some("boom"));
        archive::update_workflow_step(&mut conn, &failed, at("2026-10-03T09:10:00Z")).unwrap();
        launch(&mut conn, "other", PLAN_ONLY, "/tmp", "04");
        (temp, router, project_id)
    }

    /// Drops the figures that go up to now in a live Workflow's units.
    fn without_live_time(value: &mut Value) {
        match value {
            Value::Array(items) => items.iter_mut().for_each(without_live_time),
            Value::Object(map) => {
                for key in ["elapsed_ms", "waiting"] {
                    map.remove(key);
                }
                map.values_mut().for_each(without_live_time);
            }
            _ => {}
        }
    }

    #[tokio::test]
    async fn a_templates_workflows_are_its_series_in_launch_order_with_their_figures() {
        let (_temp, router, id) = template_series();

        let (status, mut body) = request(
            &router,
            &format!("/api/projects/{id}/templates/flow/workflows"),
        )
        .await;

        assert_eq!(status, StatusCode::OK);
        // Launch order, whatever the directory; `other` is another series.
        let rows = body.as_array().unwrap();
        let statuses: Vec<&str> = rows
            .iter()
            .map(|row| row["status"].as_str().unwrap())
            .collect();
        assert_eq!(statuses, ["running", "done", "failed"]);
        // The second froze another template, the third the same as it.
        let changed: Vec<bool> = rows
            .iter()
            .map(|row| row["template_changed"].as_bool().unwrap())
            .collect();
        assert_eq!(changed, [false, true, false]);
        // Steps are matched by id: the second and third have no `build`.
        let steps: Vec<Vec<&str>> = rows
            .iter()
            .map(|row| {
                row["steps"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|step| step["id"].as_str().unwrap())
                    .collect()
            })
            .collect();
        assert_eq!(steps, [vec!["plan", "build"], vec!["plan"], vec!["plan"]]);

        // A Workflow's figures are its steps' added up.
        let first = &rows[0];
        let step_usd = |step: &Value| step["stats"]["cost"]["usd"].as_f64().unwrap();
        let sum = step_usd(&first["steps"][0]) + step_usd(&first["steps"][1]);
        assert!((first["cost"]["usd"].as_f64().unwrap() - sum).abs() < 1e-9);
        // The failed one never started a session: nothing costs, nothing
        // is known.
        assert_eq!(rows[2]["cost"]["kind"], "unknown");

        without_live_time(&mut body);
        round_floats(&mut body);
        insta::assert_yaml_snapshot!(body);
    }

    #[tokio::test]
    async fn a_templates_workflows_answer_404_for_no_such_name_and_an_empty_series_for_a_file() {
        let (temp, router, id) = template_series();

        for uri in [
            format!("/api/projects/{id}/templates/nowhere/workflows"),
            "/api/projects/999999/templates/flow/workflows".to_string(),
            "/api/projects/none/templates/flow/workflows".to_string(),
        ] {
            let (status, _) = request(&router, &uri).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
        }

        // A template file with no Workflow is a known name with no series.
        let root = temp.path().join("repo");
        let workflows = root.join(".encordia/workflows");
        std::fs::create_dir_all(&workflows).unwrap();
        std::fs::write(workflows.join("fresh.yaml"), PLAN_ONLY).unwrap();
        let conn = Connection::open(temp.path().join("archive.db")).unwrap();
        conn.execute(
            "UPDATE projects SET root = ?1 WHERE id = ?2",
            rusqlite::params![root.to_str().unwrap(), id],
        )
        .unwrap();
        let (status, body) = request(
            &router,
            &format!("/api/projects/{id}/templates/fresh/workflows"),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, serde_json::json!([]));
    }

    #[tokio::test]
    async fn a_workflow_started_in_a_workflow_worktree_shows_its_start_on_its_page_and_in_the_list()
    {
        let (temp, router, project_id) = template_series();
        let mut conn = Connection::open(temp.path().join("archive.db")).unwrap();
        let started = archive::create_workflow(
            &mut conn,
            &archive::NewWorkflow {
                includes: Default::default(),
                project_id,
                template_name: "flow".to_string(),
                template_text: PLAN_ONLY.to_string(),
                name: "Apart".to_string(),
                cwd: "/tmp/apart".to_string(),
                workflow_inputs: Default::default(),
                start: Some(archive::WorkflowStart {
                    reference: "origin/main".to_string(),
                    commit: "1a2b3c4d5e6f1a2b3c4d5e6f1a2b3c4d5e6f1a2b".to_string(),
                }),
                steps: vec![archive::NewWorkflowStep {
                    step_id: "plan".to_string(),
                    source: "omp".to_string(),
                    input: None,
                }],
            },
            "2026-10-05T08:00:00Z".parse().unwrap(),
        )
        .unwrap();

        let (status, detail) = request(&router, &format!("/api/workflows/{started}")).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            detail["start"],
            serde_json::json!({
                "ref": "origin/main",
                "commit": "1a2b3c4d5e6f1a2b3c4d5e6f1a2b3c4d5e6f1a2b",
            })
        );
        // A Workflow launched before has no start.
        let (_, earlier) = request(&router, "/api/workflows/1").await;
        assert_eq!(earlier["start"], Value::Null);

        let (_, rows) = request(&router, &format!("/api/projects/{project_id}/workflows")).await;
        for row in rows.as_array().unwrap() {
            let expected = if row["id"] == started {
                serde_json::json!({
                    "ref": "origin/main",
                    "commit": "1a2b3c4d5e6f1a2b3c4d5e6f1a2b3c4d5e6f1a2b",
                })
            } else {
                Value::Null
            };
            assert_eq!(row["start"], expected, "{row}");
        }
    }

    // --- The Workflow page header (spec #214, ticket #231)

    /// [`calls_workflow_with_history`] taken to its end: `t1` is done at
    /// 15:00, `t2` runs until 15:30 with no session and the Workflow ends.
    fn finished_calls_workflow() -> (tempfile::TempDir, Router, i64) {
        use encordia_core::execution::UnitState;
        let (temp, router, id) = calls_workflow_with_history();
        let mut conn = Connection::open(temp.path().join("archive.db")).unwrap();
        let at = |text: &str| -> DateTime<Utc> { text.parse().unwrap() };
        let item_update =
            |item_id: &str, status: StepStatus, workflow_ends: bool| archive::StepUpdate {
                workflow_id: id,
                step_id: "build".to_string(),
                status: if workflow_ends {
                    StepStatus::Done
                } else {
                    StepStatus::Running
                },
                session_id: None,
                deliverable: None,
                failure: None,
                workflow_ends,
                taken_over: false,
                retried: false,
                item: Some(archive::ItemUpdate {
                    item_id: item_id.to_string(),
                    status,
                    session_id: None,
                    deliverable: None,
                    failure: None,
                    taken_over: false,
                    retried: false,
                    worktree: None,
                    merge: None,
                    conflict: None,
                    diff: archive::DiffUpdate::default(),
                }),
                diff: archive::DiffUpdate::default(),
                freeze: Vec::new(),
                state: (status == StepStatus::Running).then_some(UnitState::Running),
                clears_warning: false,
            };
        let updates = [
            (
                item_update("t1", StepStatus::Done, false),
                "2026-10-01T15:00:00Z",
            ),
            (
                item_update("t2", StepStatus::Running, false),
                "2026-10-01T15:00:00Z",
            ),
            (
                item_update("t2", StepStatus::Done, true),
                "2026-10-01T15:30:00Z",
            ),
        ];
        for (update, when) in updates {
            archive::update_workflow_step(&mut conn, &update, at(when)).unwrap();
        }
        (temp, router, id)
    }

    #[tokio::test]
    async fn a_finished_workflows_stats_sum_its_steps_and_wait_over_all_its_units() {
        let (_temp, router, id) = finished_calls_workflow();

        let (status, detail) = request(&router, &format!("/api/workflows/{id}")).await;

        assert_eq!(status, StatusCode::OK);
        let mut stats = detail["stats"].clone();
        // 08:00 to 15:30; the sessions of `plan` and of `t1` worked 30.2 s
        // and 92 s, and nothing is recorded before `plan` starts at 09:00.
        assert_eq!(stats["elapsed_ms"], 27_000_000);
        assert_eq!(stats["active_ms"], 30_200 + 92_000);
        assert_eq!(stats["waiting"]["gate_ms"], 1_200_000);
        assert_eq!(stats["waiting"]["not_recorded_ms"], 3_600_000);
        let waited: i64 = stats["waiting"]
            .as_object()
            .unwrap()
            .values()
            .map(|ms| ms.as_i64().unwrap())
            .sum();
        assert_eq!(waited, 27_000_000 - 30_200 - 92_000);
        // The Step cost of the Workflow is its steps': `build` repeats, its
        // cost is its items'.
        let usd = |unit: &Value| unit["stats"]["cost"]["usd"].as_f64().unwrap();
        let steps = &detail["steps"];
        let total = usd(&steps[0]) + usd(&steps[1]);
        assert!((stats["cost"]["usd"].as_f64().unwrap() - total).abs() < 1e-9);
        round_floats(&mut stats);
        insta::assert_yaml_snapshot!(stats);
    }

    #[tokio::test]
    async fn a_running_workflows_elapsed_time_goes_up_to_now() {
        let (_temp, router, id) = calls_workflow_with_rework();

        let before = Utc::now();
        let (status, detail) = request(&router, &format!("/api/workflows/{id}")).await;
        let after = Utc::now();

        assert_eq!(status, StatusCode::OK);
        let started: DateTime<Utc> = "2026-10-01T08:00:00Z".parse().unwrap();
        let stats = &detail["stats"];
        let elapsed = stats["elapsed_ms"].as_i64().unwrap();
        assert!(elapsed >= (before - started).num_milliseconds());
        assert!(elapsed <= (after - started).num_milliseconds());
        assert_eq!(stats["active_ms"], 30_200 + 92_000);
        // The Rework cost is its steps': `plan`'s and the taken over `t1`'s.
        let rework = |unit: &Value| unit["stats"]["rework_cost"]["usd"].as_f64().unwrap();
        let total = rework(&detail["steps"][0]) + rework(&detail["steps"][1]);
        assert!((stats["rework_cost"]["usd"].as_f64().unwrap() - total).abs() < 1e-9);
        assert!(stats["rework_cost"]["usd"].as_f64().unwrap() > 0.05);
    }

    #[tokio::test]
    async fn a_workflow_from_before_7b_waits_not_recorded_and_its_rework_is_not_recorded() {
        let (_temp, router, id) = calls_workflow();

        let (status, detail) = request(&router, &format!("/api/workflows/{id}")).await;

        assert_eq!(status, StatusCode::OK);
        let stats = &detail["stats"];
        let elapsed = stats["elapsed_ms"].as_i64().unwrap();
        assert_eq!(stats["active_ms"], 30_200 + 92_000);
        assert_eq!(
            stats["waiting"]["not_recorded_ms"].as_i64().unwrap(),
            elapsed - 30_200 - 92_000
        );
        for cause in ["gate_ms", "user_ms", "queue_ms", "stopped_ms", "other_ms"] {
            assert_eq!(stats["waiting"][cause], 0, "{cause}");
        }
        // `plan` has a gate and no Status history: a refusal left no trace.
        assert_eq!(stats["rework_cost"], Value::Null);
        assert!(stats["cost"]["usd"].as_f64().unwrap() > 0.0);
    }

    // --- The Step warning (spec #270, ticket #272)

    #[tokio::test]
    async fn a_step_and_an_item_carry_their_warning_and_a_repeated_step_has_none() {
        let (temp, router, id) = calls_workflow();
        let mut conn = Connection::open(temp.path().join("archive.db")).unwrap();
        archive::set_unit_warning(&mut conn, id, "plan", None, Some("plan warning")).unwrap();
        archive::set_unit_warning(&mut conn, id, "build", Some("t1"), Some("t1 warning")).unwrap();

        let (status, detail) = request(&router, &format!("/api/workflows/{id}")).await;

        assert_eq!(status, StatusCode::OK);
        let steps = &detail["steps"];
        assert_eq!(steps[0]["warning"], "plan warning");
        assert_eq!(steps[1]["warning"], Value::Null);
        assert_eq!(steps[1]["items"][0]["warning"], "t1 warning");
        assert_eq!(steps[1]["items"][1]["warning"], Value::Null);
    }

    // --- The Conflict resolution of an item (spec #285, ticket #287)

    #[tokio::test]
    async fn an_item_with_a_recorded_conflict_shows_its_resolution_by_its_status_and_others_show_none()
     {
        let (temp, router, id) = calls_workflow();
        let mut conn = Connection::open(temp.path().join("archive.db")).unwrap();
        let at = |text: &str| -> DateTime<Utc> { text.parse().unwrap() };
        let write = |conn: &mut Connection,
                     status: StepStatus,
                     taken_over: bool,
                     conflict: Option<archive::ItemConflict>,
                     when: &str| {
            let update = archive::StepUpdate {
                workflow_id: id,
                step_id: "build".to_string(),
                status: StepStatus::Running,
                session_id: None,
                deliverable: None,
                failure: None,
                workflow_ends: false,
                taken_over: false,
                retried: false,
                item: Some(archive::ItemUpdate {
                    item_id: "t1".to_string(),
                    status,
                    session_id: None,
                    deliverable: None,
                    failure: None,
                    taken_over,
                    retried: false,
                    worktree: None,
                    merge: None,
                    conflict,
                    diff: archive::DiffUpdate::default(),
                }),
                diff: archive::DiffUpdate::default(),
                freeze: Vec::new(),
                state: None,
                clears_warning: false,
            };
            archive::update_workflow_step(conn, &update, at(when)).unwrap();
        };
        let resolution = |detail: &Value, item: usize| {
            detail["steps"][1]["items"][item]["conflict_resolution"].clone()
        };

        // No recorded conflict: `null`, for the running item and the pending one.
        let (_, detail) = request(&router, &format!("/api/workflows/{id}")).await;
        assert_eq!(resolution(&detail, 0), Value::Null);
        assert_eq!(resolution(&detail, 1), Value::Null);

        // Recorded with the item running: `running`, the other item untouched.
        let conflict = archive::ItemConflict {
            commit: "0123456789abcdef0123456789abcdef01234567".to_string(),
            files: vec!["src/lib.rs".to_string(), "README.md".to_string()],
        };
        write(
            &mut conn,
            StepStatus::Running,
            false,
            Some(conflict),
            "2026-10-01T13:00:00Z",
        );
        let (_, detail) = request(&router, &format!("/api/workflows/{id}")).await;
        assert_eq!(
            resolution(&detail, 0),
            serde_json::json!({
                "state": "running",
                "commit": "0123456789abcdef0123456789abcdef01234567",
                "files": ["src/lib.rs", "README.md"],
            })
        );
        assert_eq!(resolution(&detail, 1), Value::Null);

        // Then by the item's status, the conflict kept.
        for (status, taken_over, state) in [
            (StepStatus::Stopped, false, "stopped"),
            (StepStatus::Failed, false, "failed"),
            (StepStatus::Done, false, "resolved"),
            // A Takeover stays: the item is taken over from then on.
            (StepStatus::Waiting, true, "failed"),
        ] {
            write(&mut conn, status, taken_over, None, "2026-10-01T13:30:00Z");
            let (_, detail) = request(&router, &format!("/api/workflows/{id}")).await;
            let shown = resolution(&detail, 0);
            assert_eq!(
                shown["state"], state,
                "{status:?}, taken over: {taken_over}"
            );
            assert_eq!(
                shown["files"],
                serde_json::json!(["src/lib.rs", "README.md"])
            );
        }
    }

    // --- Cache rewrites of a unit (7d, spec #504)

    /// A Workflow of one step, `step`, that ran the archived session
    /// `session_id` of `source` and is done; `interactive` is the step's
    /// flag. Returns the Workflow's id.
    fn rewrites_workflow(path: &Path, source: &str, session_id: &str, interactive: bool) -> i64 {
        let mut conn = Connection::open(path).unwrap();
        let project_id: i64 = conn
            .query_row("SELECT id FROM projects LIMIT 1", [], |row| row.get(0))
            .unwrap();
        let model = if source == "opencode" { "a/m" } else { "m" };
        let template = format!(
            "version: 1\ndescription: Rewrites\nsteps:\n  - id: step\n    source: {source}\n    model: {model}\n    effort: low\n    interactive: {interactive}\n    prompt: Go.\n"
        );
        let id = archive::create_workflow(
            &mut conn,
            &archive::NewWorkflow {
                includes: Default::default(),
                project_id,
                template_name: "rewrites".to_string(),
                template_text: template,
                name: "Rewrites".to_string(),
                cwd: "/tmp".to_string(),
                workflow_inputs: Default::default(),
                start: None,
                steps: vec![archive::NewWorkflowStep {
                    step_id: "step".to_string(),
                    source: source.to_string(),
                    input: None,
                }],
            },
            "2026-10-01T08:00:00Z".parse().unwrap(),
        )
        .unwrap();
        let update = |status: StepStatus, session: Option<&str>| archive::StepUpdate {
            workflow_id: id,
            step_id: "step".to_string(),
            status,
            session_id: session.map(str::to_string),
            deliverable: None,
            failure: None,
            workflow_ends: status == StepStatus::Done,
            taken_over: false,
            retried: false,
            item: None,
            diff: archive::DiffUpdate::default(),
            freeze: Vec::new(),
            state: None,
            clears_warning: false,
        };
        archive::update_workflow_step(
            &mut conn,
            &update(StepStatus::Running, Some(session_id)),
            "2026-10-01T09:00:00Z".parse().unwrap(),
        )
        .unwrap();
        archive::update_workflow_step(
            &mut conn,
            &update(StepStatus::Done, None),
            "2026-10-01T12:00:00Z".parse().unwrap(),
        )
        .unwrap();
        id
    }

    /// Prices with a cache write dearer than a cache read, for the models
    /// of the rewrite fixtures.
    fn rewrite_prices() -> PriceTable {
        PriceTable::from_litellm_json(
            r#"{"claude-haiku-5-5": {"input_cost_per_token": 0.000001,
                                     "cache_read_input_token_cost": 0.0000001,
                                     "cache_creation_input_token_cost": 0.00000125},
                "claude-sonnet-4-5-20250929": {"input_cost_per_token": 0.000003,
                                               "cache_read_input_token_cost": 0.0000003,
                                               "cache_creation_input_token_cost": 0.00000375}}"#,
        )
        .unwrap()
    }

    /// The `stats` of the only step of a Workflow that ran `session_id` of
    /// `source`, archived by `index`.
    async fn step_unit_stats<Indexed>(
        source: &str,
        session_id: &str,
        index: impl FnOnce(&mut Connection) -> Indexed,
    ) -> Value {
        let (_temp, path) = temp_archive();
        let _ = index(&mut Connection::open(&path).unwrap());
        let id = rewrites_workflow(&path, source, session_id, false);
        let router = router(state_at(&path, Some(rewrite_prices())));

        let (status, detail) = request(&router, &format!("/api/workflows/{id}")).await;

        assert_eq!(status, StatusCode::OK);
        detail["steps"][0]["stats"].clone()
    }

    /// The `cache_rewrites` of that step.
    async fn step_cache_rewrites<Indexed>(
        source: &str,
        session_id: &str,
        index: impl FnOnce(&mut Connection) -> Indexed,
    ) -> Value {
        step_unit_stats(source, session_id, index).await["cache_rewrites"].clone()
    }

    fn cause_counts(rewrites: &Value) -> Vec<(String, u64)> {
        rewrites["by_cause"]
            .as_array()
            .unwrap()
            .iter()
            .map(|cause| {
                (
                    cause["cause"].as_str().unwrap().to_string(),
                    cause["count"].as_u64().unwrap(),
                )
            })
            .collect()
    }

    fn counts(user: u64, tool: u64, expired: u64, unknown: u64) -> Vec<(String, u64)> {
        [
            ("user", user),
            ("tool", tool),
            ("expired", expired),
            ("unknown", unknown),
        ]
        .map(|(cause, count)| (cause.to_string(), count))
        .to_vec()
    }

    #[tokio::test]
    async fn an_opencode_step_reports_its_rewrite_after_a_long_tool() {
        let store = crate::opencode_store::OpenCodeStore::rewrite_fixture();

        let rewrites = step_cache_rewrites(
            "opencode",
            crate::opencode_store::REAL_FIXTURE_SESSION_ID,
            |conn| {
                index_source(
                    conn,
                    &encordia_core::opencode::OpenCodeAdapter,
                    store.root(),
                )
                .unwrap()
            },
        )
        .await;

        assert_eq!(rewrites["count"], 1);
        // The previous call of the main agent held 4 + 56111 tokens, the
        // rewrite reads none: 56115 tokens written again at 1.25e-6 - 1e-7.
        assert_eq!(rewrites["tokens"], 56115);
        assert_eq!(rewrites["cost"]["kind"], "estimated");
        let usd = rewrites["cost"]["usd"].as_f64().unwrap();
        assert!((usd - 0.06453225).abs() < 1e-9, "{usd}");
        assert_eq!(cause_counts(&rewrites), counts(0, 1, 0, 0));
        assert_eq!(rewrites["by_tool"][0]["tool"], "subagent");
        assert_eq!(rewrites["by_tool"][0]["count"], 1);
    }

    #[tokio::test]
    async fn the_real_opencode_session_has_no_cache_rewrite() {
        let store = crate::opencode_store::OpenCodeStore::real_fixture();

        let rewrites = step_cache_rewrites(
            "opencode",
            crate::opencode_store::REAL_FIXTURE_SESSION_ID,
            |conn| {
                index_source(
                    conn,
                    &encordia_core::opencode::OpenCodeAdapter,
                    store.root(),
                )
                .unwrap()
            },
        )
        .await;

        assert_eq!(rewrites["count"], 0);
        assert_eq!(rewrites["tokens"], 0);
        assert_eq!(cause_counts(&rewrites), counts(0, 0, 0, 0));
        assert_eq!(rewrites["by_tool"], serde_json::json!([]));
    }

    #[tokio::test]
    async fn a_claude_code_step_expires_its_cache_only_after_an_hour() {
        let rewrites = step_cache_rewrites(
            "claude-code",
            "ce000001-0000-4000-8000-000000000001",
            |conn| {
                index_source(
                    conn,
                    &ClaudeCodeAdapter,
                    &fixture_root("rewrites/claude-code/projects"),
                )
                .unwrap()
            },
        )
        .await;

        // The session has a 90-minute gap; the call after it, with a context
        // of 2022 tokens before, reads nothing.
        assert_eq!(rewrites["count"], 1);
        assert_eq!(rewrites["tokens"], 2022);
        let usd = rewrites["cost"]["usd"].as_f64().unwrap();
        assert!((usd - 0.0069759).abs() < 1e-9, "{usd}");
        assert_eq!(cause_counts(&rewrites), counts(0, 0, 1, 0));
    }

    #[tokio::test]
    async fn an_opencode_step_reports_its_cost_by_agent_kind() {
        let store = crate::opencode_store::OpenCodeStore::rewrite_fixture();

        let stats = step_unit_stats(
            "opencode",
            crate::opencode_store::REAL_FIXTURE_SESSION_ID,
            |conn| {
                index_source(
                    conn,
                    &encordia_core::opencode::OpenCodeAdapter,
                    store.root(),
                )
                .unwrap()
            },
        )
        .await;

        let rows = stats["by_agent_kind"].as_array().unwrap();
        let row = |index: usize| {
            let row = &rows[index];
            (
                row["kind"].as_str().unwrap().to_string(),
                row["model"].as_str().unwrap().to_string(),
                row["agents"].as_u64().unwrap(),
                row["llm_calls"].as_u64().unwrap(),
                row["avg_context"].as_u64().unwrap(),
                row["cache_rewrites"].as_u64().unwrap(),
            )
        };
        let text = |kind: &str, model: &str, calls, avg, rewrites| {
            (kind.to_string(), model.to_string(), 1, calls, avg, rewrites)
        };
        assert_eq!(rows.len(), 3);
        // The Main agent first, one row per model; then the Subagent type.
        assert_eq!(row(0), text("Main agent", "claude-haiku-5-5", 2, 56649, 1));
        assert_eq!(row(1), text("Main agent", "claude-sonnet-5-5", 1, 12647, 0));
        assert_eq!(row(2), text("general", "claude-haiku-5-5", 6, 42915, 0));
        // The rows' costs, worked out by hand, add up to the Step cost.
        let costs: Vec<f64> = rows
            .iter()
            .map(|row| row["cost"]["usd"].as_f64().unwrap())
            .collect();
        assert!((costs[0] - 0.0146766).abs() < 1e-9, "{costs:?}");
        assert!((costs[1] - 0.0324555).abs() < 1e-9, "{costs:?}");
        assert!((costs[2] - 0.01039461).abs() < 1e-9, "{costs:?}");
        let step_cost = stats["cost"]["usd"].as_f64().unwrap();
        assert!((step_cost - 0.05752671).abs() < 1e-9);
        let share = rows[1]["share"].as_f64().unwrap();
        assert!((share - 0.0324555 / 0.05752671).abs() < 1e-9, "{share}");
    }

    #[tokio::test]
    async fn a_step_with_no_archived_session_still_reports_the_main_agent() {
        let store = crate::opencode_store::OpenCodeStore::real_fixture();

        let stats = step_unit_stats("opencode", "ses_not_archived", |conn| {
            index_source(
                conn,
                &encordia_core::opencode::OpenCodeAdapter,
                store.root(),
            )
            .unwrap()
        })
        .await;

        let rows = stats["by_agent_kind"].as_array().unwrap();
        assert_eq!(rows.len(), 1, "{stats}");
        let row = &rows[0];
        assert_eq!(row["kind"], "Main agent");
        assert_eq!(row["model"], Value::Null);
        assert_eq!(row["agents"], 0);
        assert_eq!(row["llm_calls"], 0);
        assert_eq!(row["avg_context"], Value::Null);
        assert_eq!(row["cost"]["usd"], 0.0);
        assert_eq!(row["share"], Value::Null);
        assert_eq!(row["cache_rewrites"], 0);
    }

    #[tokio::test]
    async fn the_real_opencode_step_reports_its_cost_by_agent_kind() {
        let store = crate::opencode_store::OpenCodeStore::real_fixture();

        let stats = step_unit_stats(
            "opencode",
            crate::opencode_store::REAL_FIXTURE_SESSION_ID,
            |conn| {
                index_source(
                    conn,
                    &encordia_core::opencode::OpenCodeAdapter,
                    store.root(),
                )
                .unwrap()
            },
        )
        .await;

        let rows = stats["by_agent_kind"].as_array().unwrap();
        let row = |index: usize| {
            let row = &rows[index];
            (
                row["kind"].as_str().unwrap().to_string(),
                row["model"].as_str().unwrap().to_string(),
                row["agents"].as_u64().unwrap(),
                row["llm_calls"].as_u64().unwrap(),
                row["avg_context"].as_u64().unwrap(),
                row["cache_rewrites"].as_u64().unwrap(),
            )
        };
        let expected = |kind: &str, model: &str, calls, avg| {
            (kind.to_string(), model.to_string(), 1, calls, avg, 0)
        };
        assert_eq!(rows.len(), 3);
        // The Main agent first, one row per model; then the Subagent type.
        // The average Context sizes are those of the real calls: 56115 and
        // 57183 on haiku, 12647 on sonnet, six calls from 11400 to 61554.
        assert_eq!(row(0), expected("Main agent", "claude-haiku-5-5", 2, 56649));
        assert_eq!(
            row(1),
            expected("Main agent", "claude-sonnet-5-5", 1, 12647)
        );
        assert_eq!(row(2), expected("general", "claude-haiku-5-5", 6, 42915));
        // The rows' recorded costs, worked out by hand from the real
        // calls, add up to the Step cost and their shares to 1.
        let costs: Vec<f64> = rows
            .iter()
            .map(|row| row["cost"]["usd"].as_f64().unwrap())
            .collect();
        assert!((costs[0] - 0.008223835).abs() < 1e-9, "{costs:?}");
        assert!((costs[1] - 0.0324555).abs() < 1e-9, "{costs:?}");
        assert!((costs[2] - 0.01039461).abs() < 1e-9, "{costs:?}");
        let step_cost = stats["cost"]["usd"].as_f64().unwrap();
        assert!((step_cost - 0.051073945).abs() < 1e-9);
        assert!((costs.iter().sum::<f64>() - step_cost).abs() < 1e-9);
        let shares: Vec<f64> = rows
            .iter()
            .map(|row| row["share"].as_f64().unwrap())
            .collect();
        assert!(
            (shares[1] - 0.0324555 / 0.051073945).abs() < 1e-9,
            "{shares:?}"
        );
        assert!(
            (shares.iter().sum::<f64>() - 1.0).abs() < 1e-9,
            "{shares:?}"
        );
        assert_eq!(stats["cache_rewrites"]["count"], 0);
    }

    /// A project whose root holds this `includes.yaml` (when given), with
    /// the Include cache under `cache`; returns the router and the id.
    async fn includes_project(
        temp: &tempfile::TempDir,
        path: &Path,
        cache: &Path,
        includes: Option<&str>,
    ) -> (Router, i64) {
        let repo = std::fs::canonicalize(temp.path()).unwrap().join("repo");
        std::fs::create_dir_all(repo.join(".encordia")).unwrap();
        if let Some(text) = includes {
            std::fs::write(repo.join(".encordia/includes.yaml"), text).unwrap();
        }
        Connection::open(path)
            .unwrap()
            .execute(
                "INSERT INTO projects (root) VALUES (?1)",
                [repo.to_str().unwrap()],
            )
            .unwrap();
        let router = router(AppState {
            include_cache_root: Arc::new(cache.to_path_buf()),
            ..state_with_git_at(path)
        });
        let id = project_id_of(&router, repo.to_str().unwrap()).await;
        (router, id)
    }

    fn shared_repository(files: &[(&str, &str)]) -> crate::include_cache::tests::SharedRepo {
        let shared = crate::include_cache::tests::SharedRepo::new();
        for (path, text) in files {
            shared.commit(path, text);
        }
        shared
    }

    fn includes_text(shared: &[(&str, &crate::include_cache::tests::SharedRepo)]) -> String {
        let mut text = String::from("version: 1\nincludes:\n");
        for (name, repo) in shared {
            text.push_str(&format!(
                "  - name: {name}\n    repository: {}\n    ref: main\n",
                repo.url()
            ));
        }
        text
    }

    #[tokio::test]
    async fn an_include_never_fetched_is_listed_as_not_fetched_without_touching_the_network() {
        let (temp, path) = temp_archive();
        let shared = shared_repository(&[("a.txt", "one")]);
        let text = includes_text(&[("shared", &shared)]);
        let (router, id) =
            includes_project(&temp, &path, &temp.path().join("cache"), Some(&text)).await;

        let (status, body) = request(&router, &format!("/api/projects/{id}/includes")).await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            body,
            serde_json::json!({
                "includes": [{
                    "name": "shared", "repository": shared.url(), "ref": "main",
                    "state": "not_fetched", "commit": null, "error": null,
                }],
                "errors": [],
            })
        );
        assert!(!temp.path().join("cache").exists());
    }

    #[tokio::test]
    async fn fetching_includes_caches_each_one_and_a_failing_one_does_not_hide_the_others() {
        let (temp, path) = temp_archive();
        let shared = shared_repository(&[("a.txt", "one")]);
        let commit = shared.git(&["rev-parse", "HEAD"]);
        let missing = format!("file://{}/missing", temp.path().display());
        let text = format!(
            "version: 1\nincludes:\n  - name: broken\n    repository: {missing}\n    ref: main\n  - name: shared\n    repository: {}\n    ref: main\n",
            shared.url()
        );
        let (router, id) =
            includes_project(&temp, &path, &temp.path().join("cache"), Some(&text)).await;

        let (status, body) = json_request(
            &router,
            "POST",
            &format!("/api/projects/{id}/includes/fetch"),
            Value::Null,
        )
        .await;

        assert_eq!(status, StatusCode::OK);
        let body: Value = serde_json::from_str(&body).unwrap();
        let rows = body["includes"].as_array().unwrap();
        assert_eq!(rows[0]["name"], "broken");
        assert_eq!(rows[0]["state"], "not_fetched");
        assert!(!rows[0]["error"].as_str().unwrap().is_empty());
        assert_eq!(rows[1]["name"], "shared");
        assert_eq!(rows[1]["state"], "fetched");
        assert_eq!(rows[1]["commit"], commit);
        assert_eq!(rows[1]["error"], Value::Null);

        let (_, listed) = request(&router, &format!("/api/projects/{id}/includes")).await;
        assert_eq!(listed["includes"][1]["state"], "fetched");
        assert_eq!(listed["includes"][1]["commit"], commit);
        assert_eq!(listed["includes"][0]["state"], "not_fetched");
    }

    #[tokio::test]
    async fn a_project_without_includes_yaml_lists_none_and_an_invalid_one_gives_its_errors() {
        let (temp, path) = temp_archive();
        let cache = temp.path().join("cache");
        let (router, id) = includes_project(&temp, &path, &cache, None).await;
        let uri = format!("/api/projects/{id}/includes");

        let (status, body) = request(&router, &uri).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, serde_json::json!({"includes": [], "errors": []}));

        std::fs::write(
            temp.path().join("repo/.encordia/includes.yaml"),
            "version: 2\nincludes: []\n",
        )
        .unwrap();
        let (status, body) = request(&router, &uri).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["includes"], serde_json::json!([]));
        assert_eq!(body["errors"].as_array().unwrap().len(), 1);

        let (status, _) = request(&router, "/api/projects/none/includes").await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }
}
