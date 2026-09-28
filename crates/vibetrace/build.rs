//! Ensures `web/dist` (embedded by [`crate::front`], spec #46) is in a
//! shape `rust-embed` can compile against, before it does: a debug build
//! gets a placeholder page when the front was never built, so Rust work
//! never needs Node; a release build refuses to ship without a real one.

use std::fs;
use std::path::Path;

/// Marker file written inside `web/dist` alongside the placeholder
/// `index.html`, naming it as such: `npm run build` empties `web/dist`
/// (Vite's default), so a real build removes the marker along with the
/// placeholder; a release build checks for it to refuse a placeholder left
/// over from an earlier debug run.
const PLACEHOLDER_MARKER: &str = ".vibetrace-placeholder";

const PLACEHOLDER_HTML: &str = "<!doctype html>\n\
<html lang=\"en\">\n\
  <head>\n    <meta charset=\"UTF-8\" />\n    <title>vibetrace</title>\n  </head>\n\
  <body>\n\
    <h1>vibetrace's front is not built</h1>\n\
    <p>Run <code>npm ci &amp;&amp; npm run build</code> in <code>web/</code>, then reload.</p>\n\
  </body>\n\
</html>\n";

fn main() {
    let dist = Path::new("../../web/dist");
    println!("cargo:rerun-if-changed={}", dist.display());

    let index_html = dist.join("index.html");
    let marker = dist.join(PLACEHOLDER_MARKER);
    let release = std::env::var("PROFILE").as_deref() == Ok("release");

    if release {
        if !index_html.exists() || marker.exists() {
            panic!(
                "web/dist has no built front: run `npm ci && npm run build` in web/ before a release build"
            );
        }
        return;
    }

    if index_html.exists() {
        // A real build (or an earlier placeholder) is already there;
        // never overwrite it.
        return;
    }

    fs::create_dir_all(dist).expect("cannot create web/dist");
    fs::write(&index_html, PLACEHOLDER_HTML).expect("cannot write the placeholder index.html");
    fs::write(&marker, "").expect("cannot write the placeholder marker");
}
