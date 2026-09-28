//! The read-only HTTP API (spec #39): an axum [`Router`] over the
//! Archive. Ticket #43 builds [`router`] and its two read endpoints
//! (`GET /api/sessions`, `GET /api/sessions/{source}/{session_id}`);
//! ticket #44 adds the SSE endpoint, extends [`AppState`] with a
//! broadcast sender and a shutdown signal, and calls [`router`] from
//! `Command::Serve`. Until then nothing outside this module (and its own
//! tests) reaches these items; `main.rs` marks `mod api;`
//! `#[allow(dead_code)]` for the same reason ticket #42 marked
//! `archive::reads`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use serde::Serialize;
use vibetrace_core::claude_code::ClaudeCodeAdapter;
use vibetrace_core::omp::OmpAdapter;
use vibetrace_core::pricing::{CostResolution, PriceTable, resolve_cost, session_total_cost};
use vibetrace_core::source::SourceAdapter;
use vibetrace_core::{Session, Usage};

use crate::archive::{self, SessionReadOutcome, SessionSummary};

/// What every handler needs to answer a request: the Archive path (each
/// request opens its own read-only connection, see
/// [`archive::open_read_only`], inside `spawn_blocking`) and the optional
/// shared price table used to estimate a cost absent a recorded one.
/// `Clone` is cheap (two `Arc` clones): axum clones the state into every
/// handler.
#[derive(Clone)]
pub struct AppState {
    pub db_path: Arc<PathBuf>,
    pub prices: Option<Arc<PriceTable>>,
}

/// The two Sources the API resolves a `{source}` URL segment against, by
/// [`SourceAdapter::name`]. Always both, whatever `--source` restricted
/// indexing and watching to (spec #39): the API serves the whole Archive.
fn known_adapters() -> [&'static (dyn SourceAdapter + Sync); 2] {
    [&OmpAdapter, &ClaudeCodeAdapter]
}

fn find_adapter(name: &str) -> Option<&'static (dyn SourceAdapter + Sync)> {
    known_adapters().into_iter().find(|a| a.name() == name)
}

/// Builds the API router from `state`. `GET /api/sessions` and
/// `GET /api/sessions/{source}/{session_id}` are the only routes so far
/// (ticket #43); `GET /api/events` (SSE) is ticket #44's. Every other
/// route falls through to axum's default `404`.
pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/api/sessions", get(list_sessions))
        .route("/api/sessions/{source}/{session_id}", get(session_detail))
        .with_state(state)
}

/// [`CostResolution`] as the API serializes it (spec #39): `{"kind":
/// "recorded" | "estimated" | "unknown", "usd": <number> | null}`, `usd`
/// `null` only for `unknown`. Kept local to the API: the JSON shape is a
/// presentation choice, not part of the core cost model.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
struct CostJson {
    kind: &'static str,
    usd: Option<f64>,
}

impl From<CostResolution> for CostJson {
    fn from(resolution: CostResolution) -> Self {
        match resolution {
            CostResolution::Recorded(usd) => CostJson {
                kind: "recorded",
                usd: Some(usd),
            },
            CostResolution::Estimated(usd) => CostJson {
                kind: "estimated",
                usd: Some(usd),
            },
            CostResolution::Unknown => CostJson {
                kind: "unknown",
                usd: None,
            },
        }
    }
}

/// One row of `GET /api/sessions`: [`SessionSummary`] renamed and shaped
/// for JSON (`total_cost` -> `cost`, resolved cost as [`CostJson`]).
#[derive(Debug, Serialize)]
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

/// Body of `GET /api/sessions/{source}/{session_id}`: `session` is
/// exactly the `inspect --json` shape (spec #39), plus each agent's
/// resolved cost and the session's total, so a UI never re-implements
/// ADR 0002.
#[derive(Debug, Serialize)]
struct SessionDetail {
    session: Session,
    agent_costs: HashMap<String, CostJson>,
    total_cost: CostJson,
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

/// `GET /api/sessions/{source}/{session_id}`: `{source}` resolved to its
/// adapter by [`SourceAdapter::name`]; an unknown Source name or a
/// session not archived under it both give `404`.
async fn session_detail(
    State(state): State<AppState>,
    Path((source, session_id)): Path<(String, String)>,
) -> Response {
    let Some(adapter) = find_adapter(&source) else {
        return (StatusCode::NOT_FOUND, "unknown source").into_response();
    };
    let db_path = Arc::clone(&state.db_path);
    let result = tokio::task::spawn_blocking(move || -> anyhow::Result<SessionReadOutcome> {
        let conn = archive::open_read_only(&db_path)?;
        archive::read_session(&conn, adapter, &session_id)
    })
    .await;

    let session = match result {
        Ok(Ok(SessionReadOutcome::Found(session))) => session,
        Ok(Ok(SessionReadOutcome::NotArchived)) => {
            return (StatusCode::NOT_FOUND, "session not archived").into_response();
        }
        Ok(Err(err)) => return internal_error(err),
        Err(join_err) => return internal_error(anyhow::anyhow!(join_err)),
    };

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

    fn state_at(path: &Path, prices: Option<PriceTable>) -> AppState {
        AppState {
            db_path: Arc::new(path.to_path_buf()),
            prices: prices.map(Arc::new),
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
            let expected_json: Value =
                serde_json::from_str(&serde_json::to_string(&expected).unwrap()).unwrap();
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
            assert_eq!(
                detail["session"]["agents"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|a| a["usage"]["input"].as_u64().unwrap()
                        + a["usage"]["output"].as_u64().unwrap()
                        + a["usage"]["cache_read"].as_u64().unwrap()
                        + a["usage"]["cache_write"].as_u64().unwrap())
                    .sum::<u64>(),
                row["usage"]["input"].as_u64().unwrap()
                    + row["usage"]["output"].as_u64().unwrap()
                    + row["usage"]["cache_read"].as_u64().unwrap()
                    + row["usage"]["cache_write"].as_u64().unwrap(),
                "{uri}"
            );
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
}
