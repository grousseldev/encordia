//! Local cache of the LiteLLM **Price table**
//! (`model_prices_and_context_window.json`).
//!
//! This module owns everything about the price table on disk. Downloading
//! it with `ureq` and wiring the result into `inspect` land in a later
//! ticket; until then, [`refresh_decision`], [`cache_mtime`],
//! [`read_cache`] and [`write_cache`] are only exercised by this module's
//! own tests.
#![allow(dead_code)]

use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result, bail};
use vibetrace_core::pricing::PriceTable;

/// How long a cached price table stays fresh before a refresh is due.
/// Configuration, not a price: changing it is a one-line change.
const REFRESH_PERIOD: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// What to do with the cached price table, decided from its age alone.
///
/// `Missing` and `Stale` both mean "download a fresh copy"; they are kept
/// apart only so the caller can word the stderr notice differently.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefreshDecision {
    /// The cached file is recent enough: use it as is.
    Fresh,
    /// There is no cached file yet.
    Missing,
    /// The cached file is older than [`REFRESH_PERIOD`].
    Stale,
}

/// Pure decision: given the current time and the cached file's last
/// modification time (`None` when there is no cached file), what should
/// happen to the cache?
///
/// The cache's age is `now - mtime`. `SystemTime::duration_since` returns
/// an `Err` when `mtime` is after `now` (a clock change, or a copied file
/// with a future timestamp): that case counts as `Fresh` (age 0), never as
/// an error.
pub fn refresh_decision(now: SystemTime, mtime: Option<SystemTime>) -> RefreshDecision {
    let Some(mtime) = mtime else {
        return RefreshDecision::Missing;
    };
    match now.duration_since(mtime) {
        Ok(age) if age > REFRESH_PERIOD => RefreshDecision::Stale,
        Ok(_) => RefreshDecision::Fresh,
        Err(_) => RefreshDecision::Fresh,
    }
}

/// Reads the cache file's last modification time, without opening it.
/// A missing file, or one whose metadata or mtime cannot be read, maps to
/// `None`: the caller feeds that straight into [`refresh_decision`], which
/// treats it as `Missing`.
pub fn cache_mtime(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).and_then(|meta| meta.modified()).ok()
}

/// Reads and parses the cache file. A cache file that cannot be read or
/// parsed (missing, damaged by hand, not a LiteLLM table) is treated the
/// same as a missing file: `None`, no error.
pub fn read_cache(path: &Path) -> Option<PriceTable> {
    let json = fs::read_to_string(path).ok()?;
    PriceTable::from_litellm_json(&json).ok()
}

/// Validates a downloaded body and, on success, replaces the cache file
/// with it atomically.
///
/// Validation: the body must parse with [`PriceTable::from_litellm_json`]
/// **and** hold at least one model price (a JSON object with no price,
/// e.g. an error payload, parses to an empty table and is rejected the
/// same way as invalid JSON). Nothing is written to disk before
/// validation passes.
///
/// The body is written verbatim to a temporary file in the cache file's own
/// directory (its name includes the process id, so two concurrent
/// vibetrace processes never write the same temporary file), then
/// `fs::rename`d over the cache file: on both Unix and Windows this
/// replaces an existing destination in one step, so a reader always sees
/// either the old complete file or the new one, never a half-written file.
/// The cache directory is created if it does not exist yet.
///
/// On success, returns the already-parsed table, so a fresh download is
/// never parsed twice. On any failure the temporary file is removed and
/// the previous cache file, if any, is left byte-identical.
pub fn write_cache(path: &Path, body: &str) -> Result<PriceTable> {
    let table = PriceTable::from_litellm_json(body).context("downloaded body is not valid JSON")?;
    if table.is_empty() {
        bail!("downloaded body holds no model price");
    }

    let dir = path
        .parent()
        .with_context(|| format!("{} has no parent directory", path.display()))?;
    fs::create_dir_all(dir)
        .with_context(|| format!("cannot create cache directory {}", dir.display()))?;

    let tmp_name = format!(
        ".{}.tmp{}",
        path.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("price-table"),
        std::process::id()
    );
    let tmp_path = dir.join(tmp_name);

    let result = fs::write(&tmp_path, body)
        .with_context(|| format!("cannot write {}", tmp_path.display()))
        .and_then(|()| {
            fs::rename(&tmp_path, path).with_context(|| {
                format!(
                    "cannot replace {} with {}",
                    path.display(),
                    tmp_path.display()
                )
            })
        });
    if let Err(err) = result {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    Ok(table)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: Duration = Duration::from_secs(24 * 60 * 60);

    // Made-up LiteLLM-shaped bodies, only to test the cache, same style as
    // vibetrace_core::pricing's own test table.
    const VALID_BODY: &str = r#"{
        "sample_spec": { "max_tokens": "doc entry" },
        "fake-model": {
            "input_cost_per_token": 0.000001,
            "output_cost_per_token": 0.00001
        }
    }"#;
    const NO_PRICE_BODY: &str = r#"{
        "sample_spec": { "max_tokens": "doc entry" }
    }"#;
    const NOT_JSON_BODY: &str = "<html>502 Bad Gateway</html>";

    // --- refresh_decision: pure, no clock, no files ---

    #[test]
    fn no_cached_file_is_missing() {
        let now = SystemTime::UNIX_EPOCH + DAY;
        assert_eq!(refresh_decision(now, None), RefreshDecision::Missing);
    }

    #[test]
    fn one_hour_old_is_fresh() {
        let mtime = SystemTime::UNIX_EPOCH + DAY;
        let now = mtime + Duration::from_secs(60 * 60);
        assert_eq!(refresh_decision(now, Some(mtime)), RefreshDecision::Fresh);
    }

    #[test]
    fn exactly_seven_days_old_is_still_fresh() {
        let mtime = SystemTime::UNIX_EPOCH;
        let now = mtime + 7 * DAY;
        assert_eq!(refresh_decision(now, Some(mtime)), RefreshDecision::Fresh);
    }

    #[test]
    fn seven_days_and_one_second_old_is_stale() {
        let mtime = SystemTime::UNIX_EPOCH;
        let now = mtime + 7 * DAY + Duration::from_secs(1);
        assert_eq!(refresh_decision(now, Some(mtime)), RefreshDecision::Stale);
    }

    #[test]
    fn mtime_after_now_is_fresh() {
        let now = SystemTime::UNIX_EPOCH + DAY;
        let mtime = now + DAY;
        assert_eq!(refresh_decision(now, Some(mtime)), RefreshDecision::Fresh);
    }

    // --- cache write/read: real files in a unique temp subdirectory ---

    /// A fresh, empty subdirectory of `std::env::temp_dir()` for one test,
    /// removed first in case a previous run was interrupted.
    fn test_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("vibetrace-prices-{name}"));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    /// Every entry directly inside `dir`, for asserting no temp file leaked.
    fn entry_names(dir: &Path) -> Vec<String> {
        fs::read_dir(dir)
            .map(|entries| {
                entries
                    .filter_map(|entry| entry.ok())
                    .map(|entry| entry.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default()
    }

    #[test]
    fn valid_write_creates_the_cache_file_with_no_temp_file_left() {
        let dir = test_dir("valid-write");
        fs::create_dir_all(&dir).unwrap();
        let cache = dir.join("model_prices_and_context_window.json");

        let table = write_cache(&cache, VALID_BODY).unwrap();
        assert_eq!(table.len(), 1);
        assert_eq!(fs::read_to_string(&cache).unwrap(), VALID_BODY);
        assert_eq!(
            entry_names(&dir),
            vec!["model_prices_and_context_window.json"]
        );

        let read_back = read_cache(&cache).unwrap();
        assert_eq!(read_back.len(), 1);

        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn write_creates_the_cache_directory_when_missing() {
        let dir = test_dir("create-dir");
        let cache = dir.join("model_prices_and_context_window.json");
        assert!(!dir.exists());

        write_cache(&cache, VALID_BODY).unwrap();
        assert!(cache.exists());

        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn invalid_body_is_rejected_and_a_good_cache_is_untouched() {
        let dir = test_dir("invalid-body");
        fs::create_dir_all(&dir).unwrap();
        let cache = dir.join("model_prices_and_context_window.json");
        write_cache(&cache, VALID_BODY).unwrap();

        let err = write_cache(&cache, NOT_JSON_BODY).unwrap_err();
        assert!(err.to_string().contains("not valid JSON"));
        assert_eq!(fs::read_to_string(&cache).unwrap(), VALID_BODY);
        assert_eq!(
            entry_names(&dir),
            vec!["model_prices_and_context_window.json"]
        );

        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn no_price_body_is_rejected_and_a_good_cache_is_untouched() {
        let dir = test_dir("no-price-body");
        fs::create_dir_all(&dir).unwrap();
        let cache = dir.join("model_prices_and_context_window.json");
        write_cache(&cache, VALID_BODY).unwrap();

        let err = write_cache(&cache, NO_PRICE_BODY).unwrap_err();
        assert!(err.to_string().contains("no model price"));
        assert_eq!(fs::read_to_string(&cache).unwrap(), VALID_BODY);
        assert_eq!(
            entry_names(&dir),
            vec!["model_prices_and_context_window.json"]
        );

        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn reading_a_missing_cache_file_reports_no_table() {
        let dir = test_dir("read-missing");
        let cache = dir.join("model_prices_and_context_window.json");
        assert!(read_cache(&cache).is_none());
    }

    #[test]
    fn reading_a_damaged_cache_file_reports_no_table() {
        let dir = test_dir("read-damaged");
        fs::create_dir_all(&dir).unwrap();
        let cache = dir.join("model_prices_and_context_window.json");
        fs::write(&cache, NOT_JSON_BODY).unwrap();

        assert!(read_cache(&cache).is_none());

        fs::remove_dir_all(&dir).unwrap();
    }
}
