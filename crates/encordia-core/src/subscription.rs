//! The Subscription's shapes and the pure reading of the state a Source keeps
//! of it (milestone 4c, spec #353, ADRs 0036 to 0038). No I/O and no clock:
//! text in, values out, `now` always a parameter, on the precedent of
//! [`crate::repository`].

use chrono::{DateTime, TimeDelta, Utc};
use serde::Serialize;
use serde_json::Value;

use crate::model::SourceKind;

/// How a Source gives its Subscription measurement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum MeasurementChannel {
    /// The copy the Source keeps on disk (Claude Code).
    Cache,
    /// A call to the provider with the Source's own access token (OpenCode).
    Token,
}

/// The account a Source is logged into. The provider's account id is not
/// part of it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct SubscriptionAccount {
    pub email: Option<String>,
    pub organization_name: Option<String>,
    pub organization_type: Option<String>,
}

/// Which kind of figure a [`SubscriptionLimit`] carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum SubscriptionLimitKind {
    /// A used fraction and a reset time.
    Window,
    /// An amount used over an amount allowed.
    Spend,
}

/// Whether a limit's figures still hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum SubscriptionLimitState {
    Current,
    /// The reset time has passed since the measurement: the figures are
    /// null, no client can show a number that no longer holds.
    ResetSince,
}

/// One limit of a Subscription.
#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct SubscriptionLimit {
    /// The provider's key for the limit, e.g. `five_hour`.
    pub id: String,
    pub label: String,
    pub kind: SubscriptionLimitKind,
    /// A window's used fraction, from 0 to 1.
    pub used_fraction: Option<f64>,
    /// When the limit renews; a spend has one only if the data gives it.
    pub resets_at: Option<DateTime<Utc>>,
    /// A spend's amount used, in the currency's unit.
    pub used_amount: Option<f64>,
    /// A spend's amount allowed, in the currency's unit.
    pub limit_amount: Option<f64>,
    pub currency: Option<String>,
    pub state: SubscriptionLimitState,
}

/// Why a Source has no Subscription measurement to show. Instants, never
/// text: the server does not know the browser's time zone (ADR 0034).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ts_rs::TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum SubscriptionUnavailable {
    /// The cache's measurement is too old to be the current state.
    Stale { fetched_at: DateTime<Utc> },
    /// The Source's access token expired; it is the Source's to renew.
    TokenExpired { expired_at: DateTime<Utc> },
    /// The provider refused the call.
    Refused { status: u16 },
    /// The provider asked for a pause and no measurement is kept yet.
    RateLimited { retry_at: DateTime<Utc> },
    /// The Source has not cached any measurement yet.
    NoCache,
    /// The Source holds no credential to call the provider with.
    NoCredential,
    /// A file, a database, a JSON text or a call that could not be read.
    /// Never holds a token.
    Unreadable { detail: String },
}

impl SubscriptionUnavailable {
    /// [`SubscriptionUnavailable::Unreadable`] with `detail`, which must
    /// never hold a token nor what was read.
    pub fn unreadable(detail: &str) -> SubscriptionUnavailable {
        SubscriptionUnavailable::Unreadable {
            detail: detail.to_string(),
        }
    }
}

/// A Subscription measurement, by either channel: the account, when it was
/// measured, and the limits reported.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SubscriptionMeasurement {
    pub account: Option<SubscriptionAccount>,
    pub measured_at: DateTime<Utc>,
    pub limits: Vec<SubscriptionLimit>,
}

/// One Source's line in the API.
#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct SubscriptionRow {
    pub source: SourceKind,
    pub tracked: bool,
    pub channel: MeasurementChannel,
    pub account: Option<SubscriptionAccount>,
    pub measured_at: Option<DateTime<Utc>>,
    pub limits: Vec<SubscriptionLimit>,
    pub unavailable: Option<SubscriptionUnavailable>,
}

/// The `subscription-change` event's data: the Source whose line in the API
/// changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct SubscriptionChange {
    pub source: SourceKind,
}

/// The windows of the closed list of limits, in the order of the list.
const WINDOWS: [(&str, &str); 4] = [
    ("five_hour", "5-hour window"),
    ("seven_day", "Weekly"),
    ("seven_day_opus", "Weekly (Opus)"),
    ("seven_day_sonnet", "Weekly (Sonnet)"),
];

/// Reads the content of Claude Code's `~/.claude.json`: the account
/// (`oauthAccount`) and the measurement Claude Code cached
/// (`cachedUsageUtilization`). Never panics: a text that is not JSON, or a
/// key the measurement needs that is missing, gives the reason.
pub fn parse_claude_code_cache(
    text: &str,
) -> Result<SubscriptionMeasurement, SubscriptionUnavailable> {
    let root = parse_object(text)?;
    let cache = &root["cachedUsageUtilization"];
    if cache.is_null() {
        return Err(SubscriptionUnavailable::NoCache);
    }
    let measured_at = cache["fetchedAtMs"]
        .as_i64()
        .and_then(DateTime::from_timestamp_millis)
        .ok_or_else(|| {
            SubscriptionUnavailable::unreadable("cachedUsageUtilization has no usable fetchedAtMs")
        })?;
    let utilization = &cache["utilization"];
    if !utilization.is_object() {
        return Err(SubscriptionUnavailable::unreadable(
            "cachedUsageUtilization has no utilization",
        ));
    }
    Ok(SubscriptionMeasurement {
        account: account(&root["oauthAccount"]),
        measured_at,
        limits: recognised_limits(utilization),
    })
}

/// Reads the answer of `GET /api/oauth/usage`: the limits it reports, the
/// same closed list as the cache's `utilization`, which has its shape. Never
/// panics: a text that is not a JSON object gives the reason, and an object
/// with no recognised limit gives an empty list.
pub fn parse_usage_response(text: &str) -> Result<Vec<SubscriptionLimit>, SubscriptionUnavailable> {
    let root = parse_object(text)?;
    Ok(recognised_limits(&root))
}

/// Reads the answer of `GET /api/oauth/profile`: the account's email and its
/// organization's name and type. The account's id is not read. Never panics.
pub fn parse_profile(text: &str) -> Result<SubscriptionAccount, SubscriptionUnavailable> {
    let root = parse_object(text)?;
    let text_of = |value: &Value| value.as_str().map(str::to_string);
    Ok(SubscriptionAccount {
        email: text_of(&root["account"]["email"]),
        organization_name: text_of(&root["organization"]["name"]),
        organization_type: text_of(&root["organization"]["organization_type"]),
    })
}

fn parse_object(text: &str) -> Result<Value, SubscriptionUnavailable> {
    let root: Value = serde_json::from_str(text).map_err(|error| {
        SubscriptionUnavailable::unreadable(&format!(
            "not valid JSON ({:?} at line {})",
            error.classify(),
            error.line()
        ))
    })?;
    if root.is_object() {
        Ok(root)
    } else {
        Err(SubscriptionUnavailable::unreadable("not a JSON object"))
    }
}

/// The limits of the closed list that `utilization` reports, in the order of
/// the list.
fn recognised_limits(utilization: &Value) -> Vec<SubscriptionLimit> {
    let mut limits: Vec<SubscriptionLimit> = WINDOWS
        .iter()
        .filter_map(|(id, label)| window(utilization, id, label))
        .collect();
    limits.extend(monthly_spend(&utilization["extra_usage"]));
    limits
}

/// How old a cache measurement may be and still be the current state.
pub const CACHE_MAX_AGE: TimeDelta = TimeDelta::hours(24);

/// Applies the freshness rules to a measurement of `channel` at `now`: a
/// cache measurement more than `max_age` old is not the current state, the
/// Source is unavailable as [`SubscriptionUnavailable::Stale`] with the date
/// of the measurement (a token measurement is as of the provider's answer and
/// is never stale); a window whose reset time is reached is [`reset_limits`].
pub fn apply_freshness(
    measurement: SubscriptionMeasurement,
    channel: MeasurementChannel,
    now: DateTime<Utc>,
    max_age: TimeDelta,
) -> Result<SubscriptionMeasurement, SubscriptionUnavailable> {
    if channel == MeasurementChannel::Cache && now - measurement.measured_at > max_age {
        return Err(SubscriptionUnavailable::Stale {
            fetched_at: measurement.measured_at,
        });
    }
    Ok(SubscriptionMeasurement {
        limits: reset_limits(measurement.limits, now),
        ..measurement
    })
}

/// The line of a Source in the API at `now`, from what it last gave
/// (`measured`, `None` when not measured yet), the freshness rules applied.
/// A Source that is not tracked shows nothing of it.
pub fn subscription_row(
    source: SourceKind,
    channel: MeasurementChannel,
    tracked: bool,
    measured: Option<&Result<SubscriptionMeasurement, SubscriptionUnavailable>>,
    now: DateTime<Utc>,
    max_age: TimeDelta,
) -> SubscriptionRow {
    let mut row = SubscriptionRow {
        source,
        tracked,
        channel,
        account: None,
        measured_at: None,
        limits: Vec::new(),
        unavailable: None,
    };
    if let (true, Some(measured)) = (tracked, measured) {
        match measured
            .clone()
            .and_then(|measurement| apply_freshness(measurement, channel, now, max_age))
        {
            Ok(measurement) => {
                row.account = measurement.account;
                row.measured_at = Some(measurement.measured_at);
                row.limits = measurement.limits;
            }
            Err(unavailable) => row.unavailable = Some(unavailable),
        }
    }
    row
}

/// A window whose reset time is `now` or past, and so passed since its
/// measurement, becomes [`SubscriptionLimitState::ResetSince`] with its
/// figures null; the others, a spend included, are unchanged.
pub fn reset_limits(limits: Vec<SubscriptionLimit>, now: DateTime<Utc>) -> Vec<SubscriptionLimit> {
    limits
        .into_iter()
        .map(|limit| match limit.resets_at {
            Some(resets_at) if limit.kind == SubscriptionLimitKind::Window && resets_at <= now => {
                SubscriptionLimit {
                    used_fraction: None,
                    used_amount: None,
                    limit_amount: None,
                    state: SubscriptionLimitState::ResetSince,
                    ..limit
                }
            }
            _ => limit,
        })
        .collect()
}

fn account(value: &Value) -> Option<SubscriptionAccount> {
    let text = |key: &str| value[key].as_str().map(str::to_string);
    value.is_object().then(|| SubscriptionAccount {
        email: text("emailAddress"),
        organization_name: text("organizationName"),
        organization_type: text("organizationType"),
    })
}

fn window(utilization: &Value, id: &str, label: &str) -> Option<SubscriptionLimit> {
    let window = &utilization[id];
    let percent = window["utilization"].as_f64()?;
    Some(SubscriptionLimit {
        id: id.to_string(),
        label: label.to_string(),
        kind: SubscriptionLimitKind::Window,
        used_fraction: Some(percent / 100.0),
        resets_at: instant(&window["resets_at"]),
        used_amount: None,
        limit_amount: None,
        currency: None,
        state: SubscriptionLimitState::Current,
    })
}

/// The `extra_usage` limit, only when it is enabled. Amounts are given in
/// the minor unit of the currency (`decimal_places` digits, 2 when absent);
/// the reset time is kept only if the data gives one.
fn monthly_spend(extra_usage: &Value) -> Option<SubscriptionLimit> {
    if extra_usage["is_enabled"].as_bool() != Some(true) {
        return None;
    }
    let used = extra_usage["used_credits"].as_f64()?;
    let limit = extra_usage["monthly_limit"].as_f64()?;
    let decimal_places = extra_usage["decimal_places"].as_i64().unwrap_or(2);
    let unit = 10f64.powi(decimal_places as i32);
    Some(SubscriptionLimit {
        id: "extra_usage".to_string(),
        label: "Monthly spend".to_string(),
        kind: SubscriptionLimitKind::Spend,
        used_fraction: None,
        resets_at: instant(&extra_usage["resets_at"]),
        used_amount: Some(used / unit),
        limit_amount: Some(limit / unit),
        currency: extra_usage["currency"].as_str().map(str::to_string),
        state: SubscriptionLimitState::Current,
    })
}

fn instant(value: &Value) -> Option<DateTime<Utc>> {
    value
        .as_str()
        .and_then(|text| DateTime::parse_from_rfc3339(text).ok())
        .map(|instant| instant.with_timezone(&Utc))
}
