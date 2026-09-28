//! Embeds the built front (`web/dist`, spec #46) and serves it as the
//! SPA behind every path the API router doesn't match:
//! [`fallback`] is added to [`crate::api::router`], so it is exercised by
//! the same in-process tests as the API. In a release build the files are
//! compiled into the binary; in a debug build `rust-embed` reads them
//! from disk at request time, so a fresh `npm run build` shows up without
//! recompiling Rust. `build.rs` writes a placeholder `web/dist` when none
//! was built (debug only; a release build fails instead), so this module
//! never has to handle a missing folder itself.

use axum::http::{StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use rust_embed::RustEmbed;

#[derive(RustEmbed)]
#[folder = "../../web/dist"]
pub(crate) struct Assets;

/// Fallback for every path `crate::api::router`'s own routes don't match
/// (spec #46): a path under `/api/` stays a plain `404` (the SPA fallback
/// below never shadows an unknown API route), a path naming an embedded
/// file is served with its guessed content type, and everything else
/// (including `/`) serves `index.html`, so a client-side route or a page
/// reload works.
pub(crate) async fn fallback(uri: Uri) -> Response {
    let path = uri.path();
    if path.starts_with("/api/") {
        return StatusCode::NOT_FOUND.into_response();
    }
    match Assets::get(path.trim_start_matches('/')).or_else(|| Assets::get("index.html")) {
        Some(file) => {
            let content_type = file.metadata.mimetype().to_owned();
            (
                StatusCode::OK,
                [(header::CONTENT_TYPE, content_type)],
                file.data.into_owned(),
            )
                .into_response()
        }
        None => StatusCode::NOT_FOUND.into_response(),
    }
}
