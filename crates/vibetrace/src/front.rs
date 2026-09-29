//! Embeds the built front (`web/dist`, spec #46) and serves it as the
//! SPA behind every path the API router doesn't match:
//! [`fallback`] is added to [`crate::api::router`], so it is exercised by
//! the same in-process tests as the API. In a release build the files are
//! compiled into the binary; in a debug build `rust-embed` reads them
//! from disk at request time, so a fresh `npm run build` shows up without
//! recompiling Rust. `build.rs` writes a placeholder `web/dist` when none
//! was built (debug only; a release build fails instead), so this module
//! never has to handle a missing folder itself.
//!
//! The front is public (it holds no session data), except for one thing:
//! the link `serve` prints carries `?token=<token>` (ADR 0004), and
//! opening it trades the token for a cookie (see [`redirect_without_token`]).

use axum::extract::State;
use axum::http::{HeaderValue, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use rust_embed::RustEmbed;

use crate::api::AppState;
use crate::security::{COOKIE_NAME, token_matches};

#[derive(RustEmbed)]
#[folder = "../../web/dist"]
pub(crate) struct Assets;

/// The cookie's lifetime: 400 days, browsers' own cap.
const COOKIE_MAX_AGE_SECONDS: u32 = 34_560_000;

/// Fallback for every path `crate::api::router`'s own routes don't match
/// (spec #46): a path under `/api/` stays a plain `404` (the SPA fallback
/// below never shadows an unknown API route), a page request carrying a
/// `token` query parameter is redirected without it, a path naming an
/// embedded file is served with its guessed content type, and everything
/// else (including `/`) serves `index.html`, so a client-side route or a
/// page reload works.
pub(crate) async fn fallback(State(state): State<AppState>, uri: Uri) -> Response {
    let path = uri.path();
    if path.starts_with("/api/") {
        return StatusCode::NOT_FOUND.into_response();
    }
    if let Some(redirect) = redirect_without_token(&state.token, &uri) {
        return redirect;
    }
    match Assets::get(path.trim_start_matches('/')).or_else(|| Assets::get("index.html")) {
        Some(file) => {
            let content_type = file.metadata.mimetype().to_owned();
            (
                StatusCode::OK,
                [(header::CONTENT_TYPE, content_type)],
                file.data,
            )
                .into_response()
        }
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

/// A page request whose query holds a `token` parameter gets a `303` to
/// the same path and query without it, so the token never stays in the
/// address bar or the history. When the token is `expected`, that
/// response also sets it as the `HttpOnly; SameSite=Strict` cookie the API
/// layer reads; an invalid one gets the redirect only. `None` when the
/// request has no `token` parameter.
fn redirect_without_token(expected: &str, uri: &Uri) -> Option<Response> {
    let mut token = None;
    let mut kept = Vec::new();
    for pair in uri.query()?.split('&').filter(|pair| !pair.is_empty()) {
        let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
        if name == "token" {
            token.get_or_insert(value);
        } else {
            kept.push(pair);
        }
    }
    let token = token?;

    // A single leading slash whatever the request path starts with: `//host`
    // in a `Location` would be a redirect to another site.
    let mut location = format!("/{}", uri.path().trim_start_matches('/'));
    if !kept.is_empty() {
        location.push('?');
        location.push_str(&kept.join("&"));
    }
    let mut response = (
        StatusCode::SEE_OTHER,
        [(header::LOCATION, HeaderValue::from_str(&location).ok()?)],
    )
        .into_response();
    if token_matches(expected, token) {
        let cookie = format!(
            "{COOKIE_NAME}={token}; HttpOnly; SameSite=Strict; Path=/; Max-Age={COOKIE_MAX_AGE_SECONDS}"
        );
        response
            .headers_mut()
            .insert(header::SET_COOKIE, HeaderValue::from_str(&cookie).ok()?);
    }
    Some(response)
}
