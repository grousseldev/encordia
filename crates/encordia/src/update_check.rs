//! The Update check (ADR 0064): when `serve` or `index` starts, a background
//! thread looks up the latest published Encordia and prints one stderr line
//! when it is strictly newer than the running one. It never updates
//! anything, never delays startup and never fails a command: every error is
//! logged at `debug` and nothing is printed.

use std::cmp::Ordering;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use ureq::Agent;

const LATEST_RELEASE_URL: &str =
    "https://api.github.com/repos/grousseldev/encordia/releases/latest";
const RELEASES_PAGE: &str = "https://github.com/grousseldev/encordia/releases/latest";
const CACHE_FILE_NAME: &str = "update-check.json";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(3);
const CACHE_MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);
const BODY_LIMIT: u64 = 1024 * 1024;

/// What the last check left on disk: when it ran and the version it found
/// (`None` after a failed request).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cache {
    pub checked_at: u64,
    pub version: Option<String>,
}

/// `major.minor.patch` and the dot-separated pre-release identifiers.
fn parse_version(version: &str) -> Option<([u64; 3], Vec<String>)> {
    let version = version.trim().trim_start_matches('v');
    let version = version.split('+').next()?;
    let (core, pre) = match version.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (version, None),
    };
    let mut numbers = [0u64; 3];
    let mut parts = core.split('.');
    for number in &mut numbers {
        *number = parts.next()?.parse().ok()?;
    }
    if parts.next().is_some() {
        return None;
    }
    let pre = match pre {
        Some("") => return None,
        Some(pre) => pre.split('.').map(str::to_string).collect(),
        None => Vec::new(),
    };
    Some((numbers, pre))
}

fn compare_pre(a: &[String], b: &[String]) -> Ordering {
    match (a.is_empty(), b.is_empty()) {
        (true, true) => return Ordering::Equal,
        (true, false) => return Ordering::Greater,
        (false, true) => return Ordering::Less,
        (false, false) => {}
    }
    for (x, y) in a.iter().zip(b) {
        let order = match (x.parse::<u64>(), y.parse::<u64>()) {
            (Ok(x), Ok(y)) => x.cmp(&y),
            (Ok(_), Err(_)) => Ordering::Less,
            (Err(_), Ok(_)) => Ordering::Greater,
            (Err(_), Err(_)) => x.cmp(y),
        };
        if order != Ordering::Equal {
            return order;
        }
    }
    a.len().cmp(&b.len())
}

/// True when `published` is strictly newer than `current` (semver). An
/// unparsable version on either side gives `false`.
pub fn newer_release(current: &str, published: &str) -> bool {
    let (Some((cur, cur_pre)), Some((new, new_pre))) =
        (parse_version(current), parse_version(published))
    else {
        return false;
    };
    match new.cmp(&cur) {
        Ordering::Greater => true,
        Ordering::Less => false,
        Ordering::Equal => compare_pre(&new_pre, &cur_pre) == Ordering::Greater,
    }
}

/// The command that updates Encordia the way it was installed, from the
/// canonical path of the running binary.
pub fn upgrade_command(binary_path: &str) -> String {
    if binary_path.contains("/Cellar/encordia/") {
        "brew upgrade encordia".to_string()
    } else if binary_path == "/usr/bin/encordia" {
        "sudo apt update && sudo apt install --only-upgrade encordia".to_string()
    } else {
        RELEASES_PAGE.to_string()
    }
}

/// A cache is fresh when written at most 24 hours before `now`; a write
/// time after `now` counts as fresh.
pub fn is_fresh(cache: Option<&Cache>, now: SystemTime) -> bool {
    let Some(cache) = cache else {
        return false;
    };
    let written = UNIX_EPOCH + Duration::from_secs(cache.checked_at);
    match now.duration_since(written) {
        Ok(age) => age <= CACHE_MAX_AGE,
        Err(_) => true,
    }
}

/// `ENCORDIA_NO_UPDATE_CHECK`: any non-empty value other than `0` turns the
/// check off.
fn disabled_by_env(value: Option<&str>) -> bool {
    matches!(value, Some(v) if !v.is_empty() && v != "0")
}

fn read_cache(path: &Path) -> Option<Cache> {
    serde_json::from_str(&fs::read_to_string(path).ok()?).ok()
}

fn write_cache(path: &Path, cache: &Cache) -> Result<()> {
    let dir = path
        .parent()
        .context("cache file has no parent directory")?;
    fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    let tmp_path = dir.join(format!(".{CACHE_FILE_NAME}.tmp{}", std::process::id()));
    let result = fs::write(&tmp_path, serde_json::to_string(cache)?)
        .and_then(|()| fs::rename(&tmp_path, path))
        .with_context(|| format!("cannot write {}", path.display()));
    if result.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    result
}

fn fetch_latest(url: &str, current: &str) -> Result<String> {
    let agent: Agent = Agent::config_builder()
        .timeout_global(Some(REQUEST_TIMEOUT))
        .build()
        .into();
    let body = agent
        .get(url)
        .header("User-Agent", &format!("encordia/{current}"))
        .header("Accept", "application/vnd.github+json")
        .call()
        .context("cannot reach the releases API")?
        .body_mut()
        .with_config()
        .limit(BODY_LIMIT)
        .read_to_string()
        .context("cannot read the releases API answer")?;
    let value: serde_json::Value = serde_json::from_str(&body).context("answer is not JSON")?;
    let tag = value
        .get("tag_name")
        .and_then(|tag| tag.as_str())
        .context("answer has no tag_name")?;
    Ok(tag.trim_start_matches('v').to_string())
}

/// The whole check with its inputs injected: returns the stderr line to
/// print, if any. A fresh cache makes no request; any other state asks
/// `url` and rewrites the cache (with no version when the request failed).
fn check(
    url: &str,
    cache_path: &Path,
    now: SystemTime,
    current: &str,
    binary_path: &str,
) -> Option<String> {
    let cached = read_cache(cache_path);
    let published = if is_fresh(cached.as_ref(), now) {
        cached.and_then(|cache| cache.version)
    } else {
        let version = match fetch_latest(url, current) {
            Ok(version) => Some(version),
            Err(err) => {
                tracing::debug!("update check failed: {err:#}");
                None
            }
        };
        let checked_at = now.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let cache = Cache {
            checked_at,
            version: version.clone(),
        };
        if let Err(err) = write_cache(cache_path, &cache) {
            tracing::debug!("update check cache not written: {err:#}");
        }
        version
    }?;
    newer_release(current, &published).then(|| {
        format!(
            "encordia {published} is available (you have {current}): {}",
            upgrade_command(binary_path)
        )
    })
}

fn cache_path() -> Option<PathBuf> {
    Some(
        dirs::cache_dir()?
            .join(crate::APP_DIR_NAME)
            .join(CACHE_FILE_NAME),
    )
}

/// Starts the check in a background thread and returns at once. Does
/// nothing (`None`) when turned off by `--no-update-check` or the
/// environment. The handle lets a short command wait for the check at its
/// end (the request gives up after 3 s).
pub fn spawn(no_update_check: bool) -> Option<std::thread::JoinHandle<()>> {
    let env = std::env::var("ENCORDIA_NO_UPDATE_CHECK").ok();
    if no_update_check || disabled_by_env(env.as_deref()) {
        return None;
    }
    Some(std::thread::spawn(|| {
        let Some(path) = cache_path() else {
            return;
        };
        let binary = std::env::current_exe()
            .and_then(fs::canonicalize)
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_default();
        if let Some(line) = check(
            LATEST_RELEASE_URL,
            &path,
            SystemTime::now(),
            env!("CARGO_PKG_VERSION"),
            &binary,
        ) {
            eprintln!("{line}");
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    #[test]
    fn newer_release_follows_semver() {
        assert!(newer_release("1.3.0", "1.3.1"));
        assert!(newer_release("1.3.9", "1.4.0"));
        assert!(newer_release("1.9.9", "2.0.0"));
        assert!(newer_release("1.10.0", "1.11.0"));
        assert!(!newer_release("1.10.0", "1.9.0"));
        assert!(!newer_release("1.3.0", "1.3.0"));
        assert!(!newer_release("1.4.0", "1.3.0"));
        assert!(newer_release("1.4.0-rc.1", "1.4.0"));
        assert!(!newer_release("1.4.0", "1.4.0-rc.1"));
        assert!(newer_release("1.4.0-rc.1", "1.4.0-rc.2"));
        assert!(!newer_release("1.4.0-rc.2", "1.4.0-rc.1"));
        assert!(newer_release("1.4.0-rc.2", "1.4.0-rc.10"));
        assert!(!newer_release("garbage", "1.4.0"));
        assert!(!newer_release("1.3.0", "garbage"));
        assert!(!newer_release("1.3", "1.4.0"));
    }

    #[test]
    fn upgrade_command_follows_the_install_path() {
        let brew = "brew upgrade encordia";
        for path in [
            "/opt/homebrew/Cellar/encordia/1.3.0/bin/encordia",
            "/usr/local/Cellar/encordia/1.3.0/bin/encordia",
            "/home/linuxbrew/.linuxbrew/Cellar/encordia/1.3.0/bin/encordia",
        ] {
            assert_eq!(upgrade_command(path), brew);
        }
        assert_eq!(
            upgrade_command("/usr/bin/encordia"),
            "sudo apt update && sudo apt install --only-upgrade encordia"
        );
        for path in ["/home/me/.cargo/bin/encordia", "/opt/encordia/encordia"] {
            assert_eq!(
                upgrade_command(path),
                "https://github.com/grousseldev/encordia/releases/latest"
            );
        }
    }

    fn cache_written(secs: u64) -> Cache {
        Cache {
            checked_at: secs,
            version: Some("1.0.0".into()),
        }
    }

    #[test]
    fn is_fresh_allows_24_hours() {
        let now = UNIX_EPOCH + Duration::from_secs(1_000_000);
        let written = |ago: u64| cache_written(1_000_000 - ago);
        assert!(!is_fresh(None, now));
        assert!(is_fresh(Some(&written(3600)), now));
        assert!(is_fresh(Some(&written(86_400)), now));
        assert!(!is_fresh(Some(&written(86_401)), now));
        assert!(is_fresh(Some(&cache_written(1_000_500)), now));
    }

    #[test]
    fn the_environment_variable_turns_the_check_off() {
        assert!(!disabled_by_env(None));
        assert!(!disabled_by_env(Some("")));
        assert!(!disabled_by_env(Some("0")));
        assert!(disabled_by_env(Some("1")));
        assert!(disabled_by_env(Some("yes")));
    }

    /// Answers one connection with `body` (HTTP 200); the handle gives the number of requests served (1).
    fn serve_once(body: &'static str) -> (String, std::thread::JoinHandle<usize>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/latest", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 2048];
            let _ = stream.read(&mut buf);
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(response.as_bytes()).unwrap();
            1
        });
        (url, handle)
    }

    const NOW_SECS: u64 = 2_000_000;

    fn now() -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(NOW_SECS)
    }

    const DEAD_URL: &str = "http://127.0.0.1:1/latest";

    #[test]
    fn a_missing_cache_asks_the_api_writes_the_cache_and_prints_the_line() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub").join(CACHE_FILE_NAME);
        let (url, server) = serve_once(r#"{"tag_name":"v1.4.0"}"#);

        let line = check(&url, &path, now(), "1.3.0", "/usr/bin/encordia");

        assert_eq!(server.join().unwrap(), 1);
        assert_eq!(
            line.as_deref(),
            Some(
                "encordia 1.4.0 is available (you have 1.3.0): \
                 sudo apt update && sudo apt install --only-upgrade encordia"
            )
        );
        assert_eq!(
            read_cache(&path),
            Some(Cache {
                checked_at: NOW_SECS,
                version: Some("1.4.0".into())
            })
        );
    }

    #[test]
    fn a_fresh_cache_makes_no_request() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(CACHE_FILE_NAME);
        let cache = Cache {
            checked_at: NOW_SECS - 60,
            version: Some("1.4.0".into()),
        };
        write_cache(&path, &cache).unwrap();

        let line = check(DEAD_URL, &path, now(), "1.3.0", "/x/encordia");

        assert!(line.unwrap().starts_with("encordia 1.4.0 is available"));
        assert_eq!(read_cache(&path), Some(cache));
    }

    #[test]
    fn a_stale_cache_is_rewritten() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(CACHE_FILE_NAME);
        write_cache(&path, &cache_written(NOW_SECS - 90_000)).unwrap();
        let (url, server) = serve_once(r#"{"tag_name":"v1.3.0"}"#);

        let line = check(&url, &path, now(), "1.3.0", "/x/encordia");

        server.join().unwrap();
        assert_eq!(line, None);
        assert_eq!(
            read_cache(&path),
            Some(Cache {
                checked_at: NOW_SECS,
                version: Some("1.3.0".into())
            })
        );
    }

    #[test]
    fn a_damaged_cache_is_treated_as_missing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(CACHE_FILE_NAME);
        fs::write(&path, "{not json").unwrap();
        assert_eq!(read_cache(&path), None);
        let (url, server) = serve_once(r#"{"tag_name":"v2.0.0"}"#);

        let line = check(&url, &path, now(), "1.3.0", "/x/encordia");

        server.join().unwrap();
        assert!(line.is_some());
        assert_eq!(read_cache(&path).unwrap().version.as_deref(), Some("2.0.0"));
    }

    #[test]
    fn a_failed_request_prints_nothing_and_writes_a_cache_with_no_version() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(CACHE_FILE_NAME);

        let line = check(DEAD_URL, &path, now(), "1.3.0", "/x/encordia");

        assert_eq!(line, None);
        assert_eq!(
            read_cache(&path),
            Some(Cache {
                checked_at: NOW_SECS,
                version: None
            })
        );
    }
}
