//! The security layer of every `/api` route (ADR 0004, spec #63): `Host`
//! and `Origin` checks against DNS rebinding and cross-site requests,
//! then the access token, as the `vibetrace_token` cookie or an
//! `Authorization: Bearer` header. [`guard`] is a middleware added to the
//! API routes only by [`crate::api::router`]: the embedded front holds no
//! session data and stays public.

use axum::extract::{Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use crate::api::AppState;

/// The cookie the front's fallback sets from `?token=` and the layer
/// reads back.
pub(crate) const COOKIE_NAME: &str = "vibetrace_token";

/// `403` for an unexpected `Host` or a foreign `Origin` (an absent
/// `Origin` is fine: non-browser clients and same-origin GETs), then
/// `401` for a missing or wrong token; anything else reaches its handler.
pub(crate) async fn guard(State(state): State<AppState>, request: Request, next: Next) -> Response {
    if !host_is_expected(&request, state.port) {
        return (StatusCode::FORBIDDEN, "forbidden host").into_response();
    }
    if !origin_is_expected(request.headers(), state.port) {
        return (StatusCode::FORBIDDEN, "forbidden origin").into_response();
    }
    if !has_valid_token(request.headers(), &state.token) {
        return (
            StatusCode::UNAUTHORIZED,
            "missing or invalid access token: open the link `vibetrace serve` printed",
        )
            .into_response();
    }
    next.run(request).await
}

/// `Host` (or, for an HTTP/2 request, the URI's authority) is
/// `127.0.0.1:<port>` or `localhost:<port>`.
fn host_is_expected(request: &Request, port: u16) -> bool {
    let host = match request.headers().get(header::HOST) {
        Some(value) => value.to_str().ok(),
        None => request
            .uri()
            .authority()
            .map(|authority| authority.as_str()),
    };
    match host {
        Some(host) => {
            host.eq_ignore_ascii_case(&format!("127.0.0.1:{port}"))
                || host.eq_ignore_ascii_case(&format!("localhost:{port}"))
        }
        None => false,
    }
}

/// No `Origin`, or exactly `http://127.0.0.1:<port>` or
/// `http://localhost:<port>`.
fn origin_is_expected(headers: &HeaderMap, port: u16) -> bool {
    match headers.get(header::ORIGIN) {
        None => true,
        Some(origin) => {
            origin.as_bytes() == format!("http://127.0.0.1:{port}").as_bytes()
                || origin.as_bytes() == format!("http://localhost:{port}").as_bytes()
        }
    }
}

fn has_valid_token(headers: &HeaderMap, expected: &str) -> bool {
    let bearer = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "));
    if bearer.is_some_and(|token| token_matches(expected, token)) {
        return true;
    }
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|cookies| cookies.split(';'))
        .filter_map(|cookie| cookie.trim().split_once('='))
        .any(|(name, value)| name == COOKIE_NAME && token_matches(expected, value))
}

/// Constant-time comparison: it never stops at the first differing byte.
/// Only the length is visible to a timing attacker, and the token's is
/// public.
pub(crate) fn token_matches(expected: &str, candidate: &str) -> bool {
    let (expected, candidate) = (expected.as_bytes(), candidate.as_bytes());
    if expected.len() != candidate.len() {
        return false;
    }
    let difference = expected
        .iter()
        .zip(candidate)
        .fold(0u8, |acc, (a, b)| acc | (a ^ b));
    std::hint::black_box(difference) == 0
}
