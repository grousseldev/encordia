//! The read-only HTTP API and Server-Sent Events stream (spec #39): an
//! axum [`Router`] over the Archive. `GET /api/sessions` and
//! `GET /api/sessions/{source}/{session_id}` read through a fresh
//! read-only connection per request (see [`archive::open_read_only`],
//! inside `spawn_blocking`); `GET /api/events` streams every
//! [`archive::SessionChange`] the writer thread publishes, as
//! Server-Sent Events, ending on the shared shutdown signal or when the
//! broadcast channel closes. `Command::Serve` (`main.rs`) builds
//! [`AppState`] and calls [`router`]; tests call the same function with
//! a hand-built state, no TCP.

use std::collections::HashMap;
use std::convert::Infallible;
use std::path::PathBuf;
use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use clap::ValueEnum;
use serde::Serialize;
use tokio::sync::{broadcast, mpsc, watch};
use tokio_stream::wrappers::ReceiverStream;
use vibetrace_core::pricing::{CostResolution, PriceTable, resolve_cost, session_total_cost};
use vibetrace_core::source::SourceAdapter;
use vibetrace_core::{Session, TimelineEntry, Usage};

use crate::archive::{self, SessionReadOutcome, SessionSummary};

/// What every handler needs to answer a request: the Archive path (each
/// request opens its own read-only connection, see
/// [`archive::open_read_only`], inside `spawn_blocking`), the optional
/// shared price table used to estimate a cost absent a recorded one, the
/// broadcast sender every `GET /api/events` request subscribes to (the
/// forwarding thread in `Command::Serve` is its only publisher), and the
/// shutdown signal an open SSE stream awaits alongside the broadcast, so
/// graceful shutdown never waits forever on a connected browser tab.
/// `Clone` is cheap (two `Arc` clones, a `Sender` clone and a `Receiver`
/// clone): axum clones the state into every handler.
#[derive(Clone)]
pub struct AppState {
    pub db_path: Arc<PathBuf>,
    pub prices: Option<Arc<PriceTable>>,
    pub changes: broadcast::Sender<archive::SessionChange>,
    pub shutdown: watch::Receiver<bool>,
}

/// Resolves a `{source}` URL segment to its adapter, by
/// [`SourceAdapter::name`], among every Source the CLI knows
/// ([`crate::Source`]). Always all of them, whatever `--source`
/// restricted indexing and watching to (spec #39): the API serves the
/// whole Archive.
fn find_adapter(name: &str) -> Option<&'static (dyn SourceAdapter + Sync)> {
    crate::Source::value_variants()
        .iter()
        .map(|source| source.adapter())
        .find(|adapter| adapter.name() == name)
}

/// Builds the API router from `state`, plus the embedded front's fallback
/// (spec #46, [`crate::front`]) for every path the routes above don't
/// match: the same router-building function `Command::Serve` uses, so
/// the front is served, and tested, through this one function.
pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/api/sessions", get(list_sessions))
        .route("/api/sessions/{source}/{session_id}", get(session_detail))
        .route(
            "/api/sessions/{source}/{session_id}/agents/{agent_id}",
            get(agent_timeline),
        )
        .route("/api/events", get(events))
        .with_state(state)
        .fallback(crate::front::fallback)
}

/// [`CostResolution`]'s tag as the API serializes it and TypeScript sees
/// it (spec #46): inlined into [`CostJson`]'s binding rather than
/// exported on its own (the committed bindings list `Cost`, not
/// `CostKind`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
enum CostKind {
    Recorded,
    Estimated,
    Unknown,
}

/// [`CostResolution`] as the API serializes it (spec #39): `{"kind":
/// "recorded" | "estimated" | "unknown", "usd": <number> | null}`, `usd`
/// `null` only for `unknown`. Kept local to the API: the JSON shape is a
/// presentation choice, not part of the core cost model. Exported to
/// TypeScript as `Cost` (spec #46).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, ts_rs::TS)]
#[ts(export, rename = "Cost")]
struct CostJson {
    #[ts(inline)]
    kind: CostKind,
    usd: Option<f64>,
}

impl From<CostResolution> for CostJson {
    fn from(resolution: CostResolution) -> Self {
        match resolution {
            CostResolution::Recorded(usd) => CostJson {
                kind: CostKind::Recorded,
                usd: Some(usd),
            },
            CostResolution::Estimated(usd) => CostJson {
                kind: CostKind::Estimated,
                usd: Some(usd),
            },
            CostResolution::Unknown => CostJson {
                kind: CostKind::Unknown,
                usd: None,
            },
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
    agent_count: u32,
    llm_calls: u32,
    usage: Usage,
    cost: CostJson,
    parse_issue_count: u32,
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
            agent_count: summary.agent_count,
            llm_calls: summary.llm_calls,
            usage: summary.usage,
            cost: summary.total_cost.into(),
            parse_issue_count: summary.parse_issue_count,
        }
    }
}

/// Body of `GET /api/sessions/{source}/{session_id}`: `session` is the
/// `inspect --json` shape (spec #39) except that every agent's `timeline`
/// is sent empty (`[]`, spec #54): a client must not read it here, but
/// fetch an agent's Timeline from
/// `GET /api/sessions/{source}/{session_id}/agents/{agent_id}`
/// ([`AgentTimeline`]). Plus each agent's resolved cost and the session's
/// total, so a UI never re-implements ADR 0002.
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
struct SessionDetail {
    session: Session,
    /// Typed with optional values in TypeScript (spec #46): a front must
    /// treat an agent missing from this map as an unknown cost.
    #[ts(type = "{ [key in string]?: Cost }")]
    agent_costs: HashMap<String, CostJson>,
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

/// `GET /api/sessions`: every archived session, most recently started
/// first ([`archive::list_sessions`]'s own order); `[]` on an empty
/// Archive.
async fn list_sessions(State(state): State<AppState>) -> Response {
    let db_path = Arc::clone(&state.db_path);
    let prices = state.prices.clone();
    let result = tokio::task::spawn_blocking(move || -> anyhow::Result<Vec<SessionSummary>> {
        let conn = archive::open_read_only(&db_path)?;
        archive::list_sessions(&conn, prices.as_deref())
    })
    .await;

    match result {
        Ok(Ok(summaries)) => {
            let rows: Vec<SessionRow> = summaries.into_iter().map(SessionRow::from).collect();
            Json(rows).into_response()
        }
        Ok(Err(err)) => internal_error(err),
        Err(join_err) => internal_error(anyhow::anyhow!(join_err)),
    }
}

/// Reads one archived session for a request, as every per-session
/// endpoint does: `{source}` resolved to its adapter by
/// [`SourceAdapter::name`], a fresh read-only connection, `spawn_blocking`,
/// one re-parse of the session. `Err` is the response to send (boxed, as
/// clippy asks for such a large `Err`): `404` for an unknown Source name
/// or a session not archived under it, `500` on a read failure.
async fn read_archived_session(
    state: &AppState,
    source: &str,
    session_id: String,
) -> Result<Session, Box<Response>> {
    let Some(adapter) = find_adapter(source) else {
        return Err(Box::new(
            (StatusCode::NOT_FOUND, "unknown source").into_response(),
        ));
    };
    let db_path = Arc::clone(&state.db_path);
    let result = tokio::task::spawn_blocking(move || -> anyhow::Result<SessionReadOutcome> {
        let conn = archive::open_read_only(&db_path)?;
        archive::read_session(&conn, adapter, &session_id)
    })
    .await;

    match result {
        Ok(Ok(SessionReadOutcome::Found(session))) => Ok(session),
        Ok(Ok(SessionReadOutcome::NotArchived)) => Err(Box::new(
            (StatusCode::NOT_FOUND, "session not archived").into_response(),
        )),
        Ok(Err(err)) => Err(Box::new(internal_error(err))),
        Err(join_err) => Err(Box::new(internal_error(anyhow::anyhow!(join_err)))),
    }
}

/// `GET /api/sessions/{source}/{session_id}`: `404` for an unknown Source
/// name or a session not archived under it
/// ([`read_archived_session`]).
async fn session_detail(
    State(state): State<AppState>,
    Path((source, session_id)): Path<(String, String)>,
) -> Response {
    let mut session = match read_archived_session(&state, &source, session_id).await {
        Ok(session) => session,
        Err(response) => return *response,
    };
    // The session detail is refetched on every change of the open
    // session and stays small on purpose: a client fetches an agent's
    // full Timeline from the new per-agent endpoint instead (spec #54).
    for agent in &mut session.agents {
        agent.timeline.clear();
    }

    let prices = state.prices.as_deref();
    let resolutions: Vec<CostResolution> = session
        .agents
        .iter()
        .map(|agent| {
            resolve_cost(
                agent.recorded_cost,
                agent.model.as_deref(),
                agent.provider.as_deref(),
                &agent.usage,
                prices,
            )
        })
        .collect();
    let agent_costs: HashMap<String, CostJson> = session
        .agents
        .iter()
        .zip(&resolutions)
        .map(|(agent, resolution)| (agent.id.clone(), CostJson::from(*resolution)))
        .collect();
    let total_cost = CostJson::from(session_total_cost(&resolutions));

    Json(SessionDetail {
        session,
        agent_costs,
        total_cost,
    })
    .into_response()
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
    let session = match read_archived_session(&state, &source, session_id).await {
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

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use axum::body::Body;
    use axum::http::Request;
    use http_body_util::BodyExt;
    use rusqlite::Connection;
    use serde_json::Value;
    use tower::ServiceExt;
    use vibetrace_core::claude_code::ClaudeCodeAdapter;
    use vibetrace_core::omp::OmpAdapter;
    use vibetrace_core::pricing::PriceTable;

    use super::*;
    use crate::archive::index_source;

    fn fixture_root(sub: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("../../fixtures/{sub}"))
    }

    /// Made-up prices covering only two of the fixtures' models, the same
    /// table the Archive's own `list_sessions` test uses: enough to
    /// exercise all three cost kinds (recorded from omp, estimated for one
    /// claude-code model, unknown for every other model).
    fn test_prices() -> PriceTable {
        PriceTable::from_litellm_json(
            r#"{"anthropic/claude-sonnet-4-5-20250929": {"input_cost_per_token": 0.000003},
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

    /// `AppState` with a fresh, unshared broadcast channel and a
    /// never-fired shutdown signal: every test but the SSE ones below
    /// only cares about `db_path` and `prices`.
    fn state_at(path: &Path, prices: Option<PriceTable>) -> AppState {
        AppState {
            db_path: Arc::new(path.to_path_buf()),
            prices: prices.map(Arc::new),
            changes: broadcast::channel(256).0,
            shutdown: watch::channel(false).1,
        }
    }

    async fn request(router: &Router, uri: &str) -> (StatusCode, Value) {
        let response = router
            .clone()
            .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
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

    /// `(adapter, main file path)` for each of the 4 fixture sessions,
    /// the same list the Archive's own `list_sessions` test uses.
    fn fixture_cases() -> [(&'static (dyn SourceAdapter + Sync), PathBuf); 4] {
        [
            (
                &OmpAdapter,
                fixture_root("omp/sessions").join(
                    "-Users-demo-code-omp-app/2026-09-20T10-00-00-000Z_01a0d900-1a2b-7000-8000-0a0b0c0d0e0f.jsonl",
                ),
            ),
            (
                &OmpAdapter,
                fixture_root("omp/sessions").join(
                    "-Users-demo-code-real-omp-session/2026-09-25T15-31-38-695Z_01a0d931-8e47-76b9-bc48-30070a3bd400.jsonl",
                ),
            ),
            (
                &ClaudeCodeAdapter,
                fixture_root("claude-code/projects")
                    .join("-Users-demo-code-demo-app/0f6c2a4e-1111-4c2b-9d3e-5a6b7c8d9e0f.jsonl"),
            ),
            (
                &ClaudeCodeAdapter,
                fixture_root("claude-code/projects")
                    .join("-Users-demo-code-real-session/91dd56c7-56fb-47d4-a6d2-90c6871099f8.jsonl"),
            ),
        ]
    }

    #[tokio::test]
    async fn session_detail_matches_inspect_json_and_has_one_agent_cost_per_agent() {
        let (_temp, path) = temp_archive();
        index_fixtures_at(&path);
        let router = router(state_at(&path, Some(test_prices())));

        for (adapter, file_path) in fixture_cases() {
            let expected = adapter.load_session(&file_path).unwrap();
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
    async fn agent_timeline_matches_load_session_for_every_agent() {
        let (_temp, path) = temp_archive();
        index_fixtures_at(&path);
        let router = router(state_at(&path, Some(test_prices())));

        for (adapter, file_path) in fixture_cases() {
            let expected = adapter.load_session(&file_path).unwrap();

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
        AppState {
            db_path: Arc::new(path.to_path_buf()),
            prices: None,
            changes,
            shutdown,
        }
    }

    fn a_change(session_id: &str) -> archive::SessionChange {
        archive::SessionChange {
            source: "omp".to_string(),
            session_id: session_id.to_string(),
            kind: archive::SessionChangeKind::New,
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

        let response = router
            .oneshot(
                Request::builder()
                    .uri("/api/events")
                    .body(Body::empty())
                    .unwrap(),
            )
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
            .oneshot(
                Request::builder()
                    .uri("/api/events")
                    .body(Body::empty())
                    .unwrap(),
            )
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
            .oneshot(
                Request::builder()
                    .uri("/api/events")
                    .body(Body::empty())
                    .unwrap(),
            )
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
            .oneshot(
                Request::builder()
                    .uri("/api/events")
                    .body(Body::empty())
                    .unwrap(),
            )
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
}
