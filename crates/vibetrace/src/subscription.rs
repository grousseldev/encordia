//! The Subscription's poller (milestone 4c, spec #353, ADRs 0036 to 0038).
//!
//! One thread reads the Subscription of each Tracked Source and keeps the
//! last measurement, or the last reason there is none, per Source in memory.
//! Nothing is archived (ADR 0037). Claude Code is read from its cache,
//! `~/.claude.json`, and from nothing else: no Keychain, no
//! `~/.claude/.credentials.json`, no network (ADR 0036). OpenCode is read
//! with its own access token, on each check: read-only from `opencode.db`,
//! sent to Anthropic, never kept, renewed, logged or written. The API asks
//! the thread over a channel, as it asks the writer thread; the thread
//! itself never waits for Anthropic, a token check runs on its own thread.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use chrono::{DateTime, TimeDelta, Utc};
use clap::ValueEnum;
use rusqlite::{Connection, OpenFlags};
use tokio::sync::broadcast;
use vibetrace_core::model::SourceKind;
use vibetrace_core::source::{SourceAdapter, UserDirs};
use vibetrace_core::subscription::{
    CACHE_MAX_AGE, MeasurementChannel, SubscriptionAccount, SubscriptionChange,
    SubscriptionMeasurement, SubscriptionRow, SubscriptionUnavailable, parse_claude_code_cache,
    parse_profile, parse_usage_response,
};

use crate::archive;

/// What the poller reads and how often, injectable so tests use a fake
/// server, temporary paths and short delays (as
/// [`crate::workflows::WorkflowConfig`]).
#[derive(Debug, Clone)]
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

/// What a Source gave at its last check: a measurement or the reason there
/// is none. As the Source reported it: the freshness rules apply when it is
/// shown ([`Subscriptions::row`]).
pub type Measured = Result<SubscriptionMeasurement, SubscriptionUnavailable>;

/// The last measurement of each Tracked Source, by Source name; `None` for
/// one not measured yet.
pub type Measurements = BTreeMap<String, Option<Measured>>;

/// What the user sees of a measurement, to tell a new one from the previous,
/// or why there is none.
type Shown = Result<ShownMeasurement, SubscriptionUnavailable>;

/// When a measurement was made and for which account.
#[derive(PartialEq)]
struct ShownMeasurement {
    measured_at: DateTime<Utc>,
    account: Option<SubscriptionAccount>,
}

enum Request {
    SetTracked {
        source: crate::Source,
        tracked: bool,
        reply: Sender<Option<Measured>>,
    },
    Measurements {
        reply: Sender<Measurements>,
    },
    Refresh,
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
                BTreeSet::new()
            }
        };
        let entries = sources
            .iter()
            .filter(|source| channel_of(**source).is_some())
            .filter(|source| tracked.contains(source.adapter().name()))
            .map(|source| (source.adapter().name().to_string(), Entry::default()))
            .collect();
        let (requests, inbox) = mpsc::channel();
        let cache_max_age = config.cache_max_age;
        let poller = Poller {
            config,
            entries,
            changes,
            paused_until: None,
            token_check: None,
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

    /// The last measurement of each Tracked Source.
    pub fn measurements(&self) -> Result<Measurements> {
        self.ask(|reply| Request::Measurements { reply })
    }

    /// Asks for a new check of the token channel's Tracked Source whose last
    /// measurement is older than the refresh threshold, and does not wait for it:
    /// the new measurement arrives as a `subscription-change`. Nothing for
    /// the cache channel or a Source that is not tracked.
    pub fn refresh(&self) {
        let _ = self.requests.send(Request::Refresh);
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
            match freshen(measured, channel, now, self.cache_max_age) {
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

/// The Sources that have a Measurement channel, in the order of the API:
/// Claude Code then OpenCode.
pub fn measured_sources() -> Vec<crate::Source> {
    crate::Source::value_variants()
        .iter()
        .copied()
        .filter(|source| channel_of(*source).is_some())
        .collect()
}

/// The Sources measured through `channel`.
fn sources_of(channel: MeasurementChannel) -> Vec<crate::Source> {
    measured_sources()
        .into_iter()
        .filter(|source| channel_of(*source).is_some_and(|(_, of)| of == channel))
        .collect()
}

/// The freshness rules at `now`. Only a cache measurement can be stale: a
/// token measurement is as of Anthropic's answer, and is kept through a
/// pause on purpose.
fn freshen(
    measured: &Measured,
    channel: MeasurementChannel,
    now: DateTime<Utc>,
    max_age: TimeDelta,
) -> Result<SubscriptionMeasurement, SubscriptionUnavailable> {
    measured.clone().and_then(|measurement| match channel {
        MeasurementChannel::Cache => {
            vibetrace_core::subscription::apply_freshness(measurement, now, max_age)
        }
        MeasurementChannel::Token => Ok(SubscriptionMeasurement {
            limits: vibetrace_core::subscription::reset_limits(measurement.limits, now),
            ..measurement
        }),
    })
}

#[derive(Default)]
struct Entry {
    measured: Option<Measured>,
    /// When the token channel last tried this Source.
    read_at: Option<Instant>,
    shown: Option<Shown>,
    /// The account read for the token whose `expires` this is, until the
    /// next token (OpenCode's token channel).
    token_account: Option<KeptAccount>,
}

/// An account and the token it was read with.
struct KeptAccount {
    /// The token's `expires`, which names it without being it.
    token_expires: i64,
    account: Option<SubscriptionAccount>,
}

struct Poller {
    config: SubscriptionConfig,
    /// The Tracked Sources, by name.
    entries: BTreeMap<String, Entry>,
    changes: broadcast::Sender<SubscriptionChange>,
    /// Until when Anthropic asked the token channel to wait (`Retry-After`
    /// of a `429`). Not an `Entry`'s: untracking and tracking again does not
    /// lift it.
    paused_until: Option<DateTime<Utc>>,
    /// The token check under way and its Source, on its own thread: the
    /// poller never waits for Anthropic, so the API never waits for it
    /// either.
    token_check: Option<(crate::Source, Receiver<TokenCheck>)>,
}

/// How often the poller looks whether the token check under way is done.
const TOKEN_CHECK_TICK: Duration = Duration::from_millis(10);

impl Poller {
    fn run(mut self, inbox: Receiver<Request>) {
        let mut next_cache_poll = Instant::now();
        let mut next_token_poll = Instant::now();
        loop {
            let mut wait = next_cache_poll
                .min(next_token_poll)
                .saturating_duration_since(Instant::now());
            if self.token_check.is_some() {
                wait = wait.min(TOKEN_CHECK_TICK);
            }
            match inbox.recv_timeout(wait) {
                Ok(Request::SetTracked {
                    source,
                    tracked,
                    reply,
                }) => {
                    let name = source.adapter().name().to_string();
                    if tracked {
                        // A Source already tracked keeps its cadence: the
                        // same value again measures nothing.
                        let new = !self.entries.contains_key(&name);
                        let known = self.entries.entry(name).or_default().measured.clone();
                        let _ = reply.send(known);
                        if new {
                            self.poll(source);
                        }
                    } else {
                        self.entries.remove(&name);
                        let _ = reply.send(None);
                    }
                }
                Ok(Request::Measurements { reply }) => {
                    let _ = reply.send(
                        self.entries
                            .iter()
                            .map(|(name, entry)| (name.clone(), entry.measured.clone()))
                            .collect(),
                    );
                }
                Ok(Request::Refresh) => self.refresh(),
                Err(RecvTimeoutError::Timeout) => {
                    if next_cache_poll <= Instant::now() {
                        self.poll_channel(MeasurementChannel::Cache);
                        next_cache_poll = Instant::now() + self.config.cache_interval;
                    }
                    if next_token_poll <= Instant::now() {
                        self.poll_channel(MeasurementChannel::Token);
                        next_token_poll = Instant::now() + self.config.token_interval;
                    }
                }
                Err(RecvTimeoutError::Disconnected) => return,
            }
            self.collect_token_check();
        }
    }

    fn poll_channel(&mut self, channel: MeasurementChannel) {
        for source in sources_of(channel) {
            self.poll(source);
        }
    }

    /// Checks the token channel's Sources again if they are tracked and their
    /// last measurement is older than the refresh threshold. A refusal is not
    /// asked again before the next scheduled check; `Retry-After` and the
    /// token's expiry are respected as in any check.
    fn refresh(&mut self) {
        for source in sources_of(MeasurementChannel::Token) {
            if self.refresh_due(source) {
                self.poll(source);
            }
        }
    }

    fn refresh_due(&self, source: crate::Source) -> bool {
        let Some(entry) = self.entries.get(source.adapter().name()) else {
            return false;
        };
        let refused = matches!(
            entry.measured,
            Some(Err(SubscriptionUnavailable::Refused { .. }))
        );
        // The age of the measurement shown, which a 429 keeps; with none,
        // of the last attempt.
        let old = match &entry.measured {
            Some(Ok(measurement)) => (Utc::now() - measurement.measured_at)
                .to_std()
                .is_ok_and(|age| age > self.config.refresh_after),
            _ => entry
                .read_at
                .is_none_or(|read_at| read_at.elapsed() > self.config.refresh_after),
        };
        old && !refused
    }

    /// Reads `source` if it is tracked: the cache at once, the token channel
    /// on its own thread, whose result [`Poller::collect_token_check`] takes.
    fn poll(&mut self, source: crate::Source) {
        let name = source.adapter().name();
        let Some(entry) = self.entries.get_mut(name) else {
            return;
        };
        let Some((_, channel)) = channel_of(source) else {
            return;
        };
        let measured = match (self.paused_until, channel) {
            // The cache channel is Claude Code's.
            (_, MeasurementChannel::Cache) => read_claude_code_cache(&self.config.claude_json),
            // Nothing is asked of Anthropic: what is kept stays, and a Source
            // with nothing kept says when it will be asked again.
            (Some(retry_at), MeasurementChannel::Token) if retry_at > Utc::now() => {
                if entry.measured.is_some() {
                    return;
                }
                Err(SubscriptionUnavailable::RateLimited { retry_at })
            }
            (_, MeasurementChannel::Token) => {
                if self.token_check.is_some() {
                    return;
                }
                entry.read_at = Some(Instant::now());
                let config = self.config.clone();
                let kept = entry.token_account.take();
                let (done, check) = mpsc::channel();
                thread::spawn(move || {
                    let _ = done.send(measure_with_token(&config, kept));
                });
                self.token_check = Some((source, check));
                return;
            }
        };
        self.record(source, measured);
    }

    /// Takes the result of the token check under way, once it is done. A
    /// Source untracked meanwhile drops it; a pause applies anyway.
    fn collect_token_check(&mut self) {
        let Some((source, check)) = &self.token_check else {
            return;
        };
        let source = *source;
        let result = match check.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.token_check = None;
                return;
            }
        };
        self.token_check = None;
        if result.pause_until.is_some() {
            self.paused_until = result.pause_until;
        }
        let Some(entry) = self.entries.get_mut(source.adapter().name()) else {
            return;
        };
        entry.token_account = result.account;
        match (result.measured, &entry.measured) {
            // The last measurement stays shown.
            (Err(SubscriptionUnavailable::RateLimited { .. }), Some(Ok(_))) => {}
            (measured, _) => self.record(source, measured),
        }
    }

    /// Keeps what `source` gave and sends a `subscription-change` when what
    /// the user sees of it changed.
    fn record(&mut self, source: crate::Source, measured: Measured) {
        let Some((kind, channel)) = channel_of(source) else {
            return;
        };
        let shown =
            freshen(&measured, channel, Utc::now(), self.config.cache_max_age).map(|measurement| {
                ShownMeasurement {
                    measured_at: measurement.measured_at,
                    account: measurement.account,
                }
            });
        let Some(entry) = self.entries.get_mut(source.adapter().name()) else {
            return;
        };
        let new = entry.shown.as_ref() != Some(&shown);
        entry.measured = Some(measured);
        entry.shown = Some(shown);
        if new {
            let _ = self.changes.send(SubscriptionChange { source: kind });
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
        Err(err) => Err(SubscriptionUnavailable::unreadable(&format!(
            "cannot read ~/.claude.json ({:?})",
            err.kind()
        ))),
    }
}

/// How `opencode.db` is named in OpenCode's data directory.
const OPENCODE_DB_FILE: &str = "opencode.db";

/// How long the database may stay locked by OpenCode before the check
/// gives up.
const BUSY_TIMEOUT: Duration = Duration::from_secs(1);

/// Bounds a call to Anthropic, which the token check's thread waits for.
const CALL_TIMEOUT: Duration = Duration::from_secs(10);

/// Far above the answers of Anthropic, which are a few KB.
const BODY_LIMIT: u64 = 1024 * 1024;

/// vibetrace says what it is and never passes for Claude Code.
const USER_AGENT: &str = concat!("vibetrace/", env!("CARGO_PKG_VERSION"));

/// OpenCode's access token and when it expires, for the time of one check.
/// No `Debug`, no `Clone`: it is read, used and dropped.
struct Credential {
    access: String,
    expires: i64,
}

/// What one check of the token channel gave.
struct TokenCheck {
    measured: Measured,
    /// The account to keep for the token, see [`KeptAccount`].
    account: Option<KeptAccount>,
    /// Set when Anthropic asked for a pause.
    pause_until: Option<DateTime<Utc>>,
}

/// One check of OpenCode's Subscription: reads its token, and unless it has
/// expired asks Anthropic for the usage with it (and, for a token not seen
/// before, for the profile). `kept` is the account of the previous token,
/// which the answer replaces when the token is new.
fn measure_with_token(config: &SubscriptionConfig, kept: Option<KeptAccount>) -> TokenCheck {
    let failed = |unavailable, kept| TokenCheck {
        pause_until: match &unavailable {
            SubscriptionUnavailable::RateLimited { retry_at } => Some(*retry_at),
            _ => None,
        },
        measured: Err(unavailable),
        account: kept,
    };
    let credential = match read_opencode_credential(&config.opencode_root) {
        Ok(credential) => credential,
        Err(unavailable) => return failed(unavailable, kept),
    };
    let Some(expired_at) = DateTime::from_timestamp_millis(credential.expires) else {
        return failed(
            SubscriptionUnavailable::unreadable("the credential's expires is not a date"),
            kept,
        );
    };
    if expired_at <= Utc::now() {
        return failed(SubscriptionUnavailable::TokenExpired { expired_at }, kept);
    }
    let limits = match call_anthropic(config, "/api/oauth/usage", &credential.access)
        .and_then(|body| parse_usage_response(&body))
    {
        Ok(limits) => limits,
        Err(unavailable) => return failed(unavailable, kept),
    };
    let measured_at = Utc::now();
    let mut pause_until = None;
    let account = match kept {
        Some(kept) if kept.token_expires == credential.expires => Some(kept),
        _ => match call_anthropic(config, "/api/oauth/profile", &credential.access)
            .and_then(|body| parse_profile(&body))
        {
            Ok(account) => Some(KeptAccount {
                token_expires: credential.expires,
                account: Some(account),
            }),
            // Asked again after the pause.
            Err(SubscriptionUnavailable::RateLimited { retry_at }) => {
                pause_until = Some(retry_at);
                None
            }
            Err(_) => Some(KeptAccount {
                token_expires: credential.expires,
                account: None,
            }),
        },
    };
    TokenCheck {
        measured: Ok(SubscriptionMeasurement {
            account: account.as_ref().and_then(|kept| kept.account.clone()),
            measured_at,
            limits,
        }),
        account,
        pause_until,
    }
}

/// OpenCode's Claude OAuth credential, read only: the database is opened
/// read only and only the `access` and `expires` of the credential's JSON
/// leave SQLite. No message holds what was read.
fn read_opencode_credential(root: &Path) -> Result<Credential, SubscriptionUnavailable> {
    let path = root.join(OPENCODE_DB_FILE);
    if !path.exists() {
        return Err(SubscriptionUnavailable::unreadable("opencode.db not found"));
    }
    let conn = Connection::open_with_flags(
        &path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|_| SubscriptionUnavailable::unreadable("cannot open opencode.db"))?;
    conn.busy_timeout(BUSY_TIMEOUT)
        .and_then(|()| conn.pragma_update(None, "query_only", true))
        .map_err(|_| SubscriptionUnavailable::unreadable("cannot open opencode.db"))?;
    let row = conn.query_row(
        "SELECT json_extract(value, '$.access'),
                CAST(json_extract(value, '$.expires') AS INTEGER)
         FROM credential
         WHERE substr(label, 1, 12) = 'Claude OAuth'
         ORDER BY time_updated DESC
         LIMIT 1",
        [],
        |row| {
            Ok((
                row.get::<_, Option<String>>(0)?,
                row.get::<_, Option<i64>>(1)?,
            ))
        },
    );
    match row {
        Ok((Some(access), Some(expires))) => Ok(Credential { access, expires }),
        Ok(_) => Err(SubscriptionUnavailable::unreadable(
            "the Claude OAuth credential has no access or expires",
        )),
        Err(rusqlite::Error::QueryReturnedNoRows) => Err(SubscriptionUnavailable::NoCredential),
        Err(_) => Err(SubscriptionUnavailable::unreadable(
            "cannot read the credential in opencode.db",
        )),
    }
}

/// `GET <base>/<path>` with the token and the headers Anthropic's OAuth
/// endpoints ask for; the body of a `2xx` answer. The reasons it gives name
/// neither the token nor the transport's own message.
fn call_anthropic(
    config: &SubscriptionConfig,
    path: &str,
    access: &str,
) -> Result<String, SubscriptionUnavailable> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(CALL_TIMEOUT))
        .http_status_as_error(false)
        .build()
        .into();
    let mut response = agent
        .get(format!("{}{path}", config.base_url))
        .header("Authorization", format!("Bearer {access}"))
        .header("anthropic-beta", "oauth-2025-04-20")
        .header("User-Agent", USER_AGENT)
        .call()
        .map_err(|_| SubscriptionUnavailable::unreadable("cannot reach Anthropic"))?;
    let status = response.status();
    if status.as_u16() == 429 {
        return Err(SubscriptionUnavailable::RateLimited {
            retry_at: retry_at(response.headers().get("retry-after"), Utc::now()),
        });
    }
    // A refusal is accepted: no other `User-Agent`, no renewed token.
    if matches!(status.as_u16(), 401 | 403) {
        return Err(SubscriptionUnavailable::Refused {
            status: status.as_u16(),
        });
    }
    if !status.is_success() {
        return Err(SubscriptionUnavailable::unreadable(&format!(
            "Anthropic answered {}",
            status.as_u16()
        )));
    }
    response
        .body_mut()
        .with_config()
        .limit(BODY_LIMIT)
        .read_to_string()
        .map_err(|_| SubscriptionUnavailable::unreadable("cannot read Anthropic's answer"))
}

/// How long to wait when a `429` gives no usable `Retry-After`.
const DEFAULT_RETRY_AFTER: TimeDelta = TimeDelta::seconds(60);

/// The instant a `Retry-After` header names: a number of seconds, or an HTTP
/// date. Without a usable header, [`DEFAULT_RETRY_AFTER`] from `now`.
fn retry_at(header: Option<&ureq::http::HeaderValue>, now: DateTime<Utc>) -> DateTime<Utc> {
    let value = header.and_then(|value| value.to_str().ok()).map(str::trim);
    let named = value.and_then(|value| match value.parse::<i64>() {
        Ok(seconds) => {
            TimeDelta::try_seconds(seconds.max(0)).and_then(|delay| now.checked_add_signed(delay))
        }
        Err(_) => DateTime::parse_from_rfc2822(value)
            .ok()
            .map(|date| date.with_timezone(&Utc)),
    });
    named.map_or(now + DEFAULT_RETRY_AFTER, |at| at.max(now))
}
