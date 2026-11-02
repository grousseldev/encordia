//! The Subscription's poller (milestone 4c, spec #353, ADRs 0036 to 0038).
//!
//! One thread reads the Subscription of each Tracked Source and keeps the
//! last measurement, or the last reason there is none, per Source in memory.
//! Nothing is archived (ADR 0037). Claude Code is read from its cache,
//! `~/.claude.json`, and from nothing else: no Keychain, no
//! `~/.claude/.credentials.json`, no network (ADR 0036). The API asks the
//! thread over a channel, as it asks the writer thread.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use chrono::{DateTime, TimeDelta, Utc};
use tokio::sync::broadcast;
use vibetrace_core::model::SourceKind;
use vibetrace_core::source::{SourceAdapter, UserDirs};
use vibetrace_core::subscription::{
    CACHE_MAX_AGE, CacheMeasurement, MeasurementChannel, SubscriptionAccount, SubscriptionChange,
    SubscriptionRow, SubscriptionUnavailable, parse_claude_code_cache,
};

use crate::archive;

/// What the poller reads and how often, injectable so tests use a fake
/// server, temporary paths and short delays (as
/// [`crate::workflows::WorkflowConfig`]).
#[derive(Debug, Clone)]
#[expect(dead_code, reason = "read by the token channel, ticket #360")]
pub struct SubscriptionConfig {
    /// Anthropic's base URL, for the token channel.
    pub base_url: String,
    /// Claude Code's cache, `~/.claude.json`.
    pub claude_json: PathBuf,
    /// OpenCode's data directory, which holds `opencode.db`.
    pub opencode_root: PathBuf,
    /// How often the cache is read.
    pub cache_interval: Duration,
    /// How often the token channel measures.
    pub token_interval: Duration,
    /// How old a token measurement must be for the modal to ask a new one.
    pub refresh_after: Duration,
    /// How old a cache measurement may be and still be the current state.
    pub cache_max_age: TimeDelta,
}

impl SubscriptionConfig {
    /// Anthropic and the user's own files, read at the cadences of the spec.
    pub fn new(dirs: &UserDirs) -> SubscriptionConfig {
        SubscriptionConfig {
            base_url: "https://api.anthropic.com".to_string(),
            claude_json: dirs.home.join(".claude.json"),
            opencode_root: vibetrace_core::opencode::OpenCodeAdapter.default_root(dirs),
            cache_interval: Duration::from_secs(60),
            token_interval: Duration::from_secs(5 * 60),
            refresh_after: Duration::from_secs(2 * 60),
            cache_max_age: CACHE_MAX_AGE,
        }
    }
}

#[cfg(test)]
impl SubscriptionConfig {
    /// Files and a server that exist nowhere: a test that tracks no Source
    /// never reads the developer's real ones.
    pub fn unavailable() -> SubscriptionConfig {
        SubscriptionConfig {
            base_url: "http://127.0.0.1:1".to_string(),
            claude_json: PathBuf::from("/nonexistent/.claude.json"),
            opencode_root: PathBuf::from("/nonexistent/opencode"),
            cache_interval: Duration::from_secs(60),
            token_interval: Duration::from_secs(60),
            refresh_after: Duration::from_secs(60),
            cache_max_age: CACHE_MAX_AGE,
        }
    }
}

/// What a Source gave at its last reading: a measurement or the reason there
/// is none. As the Source reported it: the freshness rules apply when it is
/// shown ([`Subscriptions::row`]).
pub type Measured = Result<CacheMeasurement, SubscriptionUnavailable>;

/// The last reading of each Tracked Source, by Source name; `None` for one
/// not read yet.
pub type Snapshot = BTreeMap<String, Option<Measured>>;

/// What the user sees of a reading, to tell a new one from the previous:
/// when it was measured and for which account, or why there is none.
type Shown = Result<(DateTime<Utc>, Option<SubscriptionAccount>), SubscriptionUnavailable>;

enum Request {
    SetTracked {
        source: crate::Source,
        tracked: bool,
        reply: Sender<Option<Measured>>,
    },
    Snapshot {
        reply: Sender<Snapshot>,
    },
}

/// The handle on the poller thread, which ends once every clone is dropped.
#[derive(Clone)]
pub struct Subscriptions {
    requests: Sender<Request>,
    cache_max_age: TimeDelta,
}

impl Subscriptions {
    /// Reads the Tracked Sources in the Archive at `db_path` (those `sources`
    /// serve only) and starts the poller thread, which measures them at once
    /// and sends a `subscription-change` on `changes` for each new
    /// measurement or reason.
    pub fn start(
        config: SubscriptionConfig,
        db_path: &Path,
        sources: &[crate::Source],
        changes: broadcast::Sender<SubscriptionChange>,
    ) -> Subscriptions {
        let tracked = match archive::open_read_only(db_path)
            .and_then(|conn| archive::read_tracked_sources(&conn))
        {
            Ok(names) => names,
            Err(err) => {
                eprintln!("warning: cannot read the tracked Sources: {err:#}");
                Vec::new()
            }
        };
        let entries = sources
            .iter()
            .filter(|source| channel_of(**source).is_some())
            .filter(|source| tracked.iter().any(|name| name == source.adapter().name()))
            .map(|source| (source.adapter().name().to_string(), Entry::default()))
            .collect();
        let (requests, inbox) = mpsc::channel();
        let cache_max_age = config.cache_max_age;
        let poller = Poller {
            config,
            entries,
            changes,
        };
        thread::spawn(move || poller.run(inbox));
        Subscriptions {
            requests,
            cache_max_age,
        }
    }

    /// Records that `source` is tracked or not, from now on: a Source is
    /// measured as soon as it is tracked and forgotten as soon as it is not.
    /// Returns what is known of it right then.
    pub fn set_tracked(&self, source: crate::Source, tracked: bool) -> Result<Option<Measured>> {
        self.ask(|reply| Request::SetTracked {
            source,
            tracked,
            reply,
        })
    }

    /// The last reading of each Tracked Source.
    pub fn snapshot(&self) -> Result<Snapshot> {
        self.ask(|reply| Request::Snapshot { reply })
    }

    fn ask<T>(&self, make_request: impl FnOnce(Sender<T>) -> Request) -> Result<T> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.requests
            .send(make_request(reply_tx))
            .map_err(|_| anyhow!("the subscription thread is gone"))?;
        reply_rx
            .recv()
            .map_err(|_| anyhow!("the subscription thread dropped the request"))
    }

    /// The line of `source` in `GET /api/subscriptions` at `now`, `None` for
    /// a Source with no Measurement channel (oh-my-pi). The freshness rules
    /// apply here, at the time of the request.
    pub fn row(
        &self,
        source: crate::Source,
        tracked: bool,
        measured: Option<&Measured>,
        now: DateTime<Utc>,
    ) -> Option<SubscriptionRow> {
        let (kind, channel) = channel_of(source)?;
        let mut row = SubscriptionRow {
            source: kind,
            tracked,
            channel,
            account: None,
            measured_at: None,
            limits: Vec::new(),
            unavailable: None,
        };
        if let (true, Some(measured)) = (tracked, measured) {
            match freshen(measured, now, self.cache_max_age) {
                Ok(measurement) => {
                    row.account = measurement.account;
                    row.measured_at = Some(measurement.measured_at);
                    row.limits = measurement.limits;
                }
                Err(unavailable) => row.unavailable = Some(unavailable),
            }
        }
        Some(row)
    }
}

/// How `source` is measured, `None` for one with no way to be.
pub fn channel_of(source: crate::Source) -> Option<(SourceKind, MeasurementChannel)> {
    match source {
        crate::Source::ClaudeCode => Some((SourceKind::ClaudeCode, MeasurementChannel::Cache)),
        crate::Source::OpenCode => Some((SourceKind::OpenCode, MeasurementChannel::Token)),
        crate::Source::Omp => None,
    }
}

fn freshen(
    measured: &Measured,
    now: DateTime<Utc>,
    max_age: TimeDelta,
) -> Result<CacheMeasurement, SubscriptionUnavailable> {
    measured.clone().and_then(|measurement| {
        vibetrace_core::subscription::apply_freshness(measurement, now, max_age)
    })
}

#[derive(Default)]
struct Entry {
    measured: Option<Measured>,
    shown: Option<Shown>,
}

struct Poller {
    config: SubscriptionConfig,
    /// The Tracked Sources, by name.
    entries: BTreeMap<String, Entry>,
    changes: broadcast::Sender<SubscriptionChange>,
}

impl Poller {
    fn run(mut self, inbox: Receiver<Request>) {
        let mut next_cache_poll = Instant::now();
        loop {
            let wait = next_cache_poll.saturating_duration_since(Instant::now());
            match inbox.recv_timeout(wait) {
                Ok(Request::SetTracked {
                    source,
                    tracked,
                    reply,
                }) => {
                    let name = source.adapter().name().to_string();
                    if tracked {
                        let known = self.entries.entry(name).or_default().measured.clone();
                        let _ = reply.send(known);
                        self.poll(source);
                    } else {
                        self.entries.remove(&name);
                        let _ = reply.send(None);
                    }
                }
                Ok(Request::Snapshot { reply }) => {
                    let _ = reply.send(
                        self.entries
                            .iter()
                            .map(|(name, entry)| (name.clone(), entry.measured.clone()))
                            .collect(),
                    );
                }
                Err(RecvTimeoutError::Timeout) => {
                    self.poll(crate::Source::ClaudeCode);
                    next_cache_poll = Instant::now() + self.config.cache_interval;
                }
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }

    /// Reads `source` if it is tracked.
    fn poll(&mut self, source: crate::Source) {
        let name = source.adapter().name();
        if !self.entries.contains_key(name) {
            return;
        }
        let Some(measured) = self.measure(source) else {
            return;
        };
        let shown = freshen(&measured, Utc::now(), self.config.cache_max_age)
            .map(|measurement| (measurement.measured_at, measurement.account));
        let Some(entry) = self.entries.get_mut(name) else {
            return;
        };
        let new = entry.shown.as_ref() != Some(&shown);
        entry.measured = Some(measured);
        entry.shown = Some(shown);
        if let (true, Some((kind, _))) = (new, channel_of(source)) {
            let _ = self.changes.send(SubscriptionChange { source: kind });
        }
    }

    /// What `source` gives now, `None` for a Source not measured by this
    /// build yet.
    fn measure(&self, source: crate::Source) -> Option<Measured> {
        match source {
            crate::Source::ClaudeCode => Some(read_claude_code_cache(&self.config.claude_json)),
            crate::Source::OpenCode | crate::Source::Omp => None,
        }
    }
}

/// Claude Code's cache: absent is "no measurement yet", anything else that
/// cannot be read is said so.
fn read_claude_code_cache(path: &Path) -> Measured {
    match std::fs::read_to_string(path) {
        Ok(text) => parse_claude_code_cache(&text),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            Err(SubscriptionUnavailable::NoCache)
        }
        Err(err) => Err(SubscriptionUnavailable::Unreadable {
            detail: format!("cannot read ~/.claude.json ({:?})", err.kind()),
        }),
    }
}
