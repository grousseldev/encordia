//! The security layer of every `/api` route (ADR 0004, spec #63): `Host`
//! and `Origin` checks against DNS rebinding and cross-site requests,
//! then the access token, as the `encordia_token` cookie or an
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
pub(crate) const COOKIE_NAME: &str = "encordia_token";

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
            "missing or invalid access token: open the link `encordia serve` printed",
        )
            .into_response();
    }
    next.run(request).await
}

/// What the browser may load and where it may connect. The page holds a
/// shell (Terminals), so nothing from elsewhere runs in it (`script-src
/// 'self'`: no inline script), it cannot be framed (`frame-ancestors`) and it
/// talks only to its own origin, WebSocket included. `style-src` allows
/// inline styles: React sets `style` attributes.
const CONTENT_SECURITY_POLICY: &str = "default-src 'none'; \
     script-src 'self'; \
     style-src 'self' 'unsafe-inline'; \
     img-src 'self' data:; \
     font-src 'self'; \
     connect-src 'self' ws://127.0.0.1:* ws://localhost:*; \
     base-uri 'none'; \
     form-action 'none'; \
     frame-ancestors 'none'";

/// Middleware over the whole router (API and front): the security headers
/// every response carries, and `Cache-Control: no-store` on `/api` so
/// session data is not kept by the browser's cache. A header a handler set
/// itself is kept.
pub(crate) async fn security_headers(request: Request, next: Next) -> Response {
    let is_api = request.uri().path().starts_with("/api/");
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    let mut set = |name: header::HeaderName, value: &'static str| {
        headers
            .entry(name)
            .or_insert(header::HeaderValue::from_static(value));
    };
    set(header::CONTENT_SECURITY_POLICY, CONTENT_SECURITY_POLICY);
    set(header::X_CONTENT_TYPE_OPTIONS, "nosniff");
    set(header::X_FRAME_OPTIONS, "DENY");
    set(header::REFERRER_POLICY, "no-referrer");
    if is_api {
        set(header::CACHE_CONTROL, "no-store");
    }
    response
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
