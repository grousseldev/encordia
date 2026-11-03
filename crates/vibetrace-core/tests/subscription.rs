//! Tests of the pure Subscription module: snapshots of the parsers on the
//! fixtures of `fixtures/subscription/`, and tests on values for the
//! freshness rules.
//!
//! First run or intended change: `cargo insta review` to accept the new
//! snapshot.

use std::fs;
use std::path::PathBuf;

use chrono::{DateTime, TimeDelta, Utc};

use vibetrace_core::model::SourceKind;
use vibetrace_core::subscription::{
    MeasurementChannel, SubscriptionAccount, SubscriptionLimit, SubscriptionLimitState,
    SubscriptionMeasurement, SubscriptionUnavailable, apply_freshness, parse_claude_code_cache,
    parse_profile, parse_usage_response, subscription_row,
};

fn fixture(name: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/subscription")
        .join(name);
    fs::read_to_string(path).unwrap()
}

#[test]
fn a_pro_cache_gives_its_account_and_its_two_windows() {
    let measurement = parse_claude_code_cache(&fixture("claude-code-pro.json"));
    insta::assert_yaml_snapshot!(measurement);
}

#[test]
fn an_enterprise_cache_gives_its_monthly_spend_and_ignores_unknown_keys() {
    let measurement = parse_claude_code_cache(&fixture("claude-code-enterprise.json"));
    let limits = &measurement.as_ref().unwrap().limits;
    assert_eq!(limits.len(), 1, "only the monthly spend is reported");
    assert_eq!(limits[0].used_amount, Some(352.63));
    assert_eq!(limits[0].limit_amount, Some(400.0));
    insta::assert_yaml_snapshot!(measurement);
}

#[test]
fn a_file_without_a_cached_measurement_is_no_cache() {
    let measurement = parse_claude_code_cache(&fixture("claude-code-no-cache.json"));
    assert_eq!(measurement, Err(SubscriptionUnavailable::NoCache));
    assert_eq!(
        parse_claude_code_cache(r#"{"cachedUsageUtilization": null}"#),
        Err(SubscriptionUnavailable::NoCache)
    );
}

#[test]
fn an_unreadable_file_is_unreadable_and_never_a_panic() {
    let measurement = parse_claude_code_cache(&fixture("claude-code-unreadable.json"));
    assert!(matches!(
        measurement,
        Err(SubscriptionUnavailable::Unreadable { .. })
    ));
    insta::assert_yaml_snapshot!(measurement);
}

#[test]
fn a_cache_missing_an_expected_key_is_unreadable() {
    for text in [
        r#"{"cachedUsageUtilization": {"accountUuid": "x", "utilization": {}}}"#,
        r#"{"cachedUsageUtilization": {"fetchedAtMs": 1793620800000}}"#,
        r#"{"cachedUsageUtilization": {"fetchedAtMs": "yesterday", "utilization": {}}}"#,
        r#"[]"#,
        r#""#,
    ] {
        let measurement = parse_claude_code_cache(text);
        assert!(
            matches!(measurement, Err(SubscriptionUnavailable::Unreadable { .. })),
            "{text}: {measurement:?}"
        );
    }
}

fn cache_with(utilization: &str) -> String {
    format!(
        r#"{{"cachedUsageUtilization": {{"fetchedAtMs": 1793620800000, "utilization": {utilization}}}}}"#
    )
}

fn limit_ids(text: &str) -> Vec<String> {
    parse_claude_code_cache(text)
        .unwrap()
        .limits
        .into_iter()
        .map(|limit| limit.id)
        .collect()
}

#[test]
fn limits_follow_the_order_of_the_list_whatever_the_order_of_the_keys() {
    let utilization = r#"{
        "extra_usage": {"is_enabled": true, "monthly_limit": 1000, "used_credits": 10, "currency": "EUR", "decimal_places": 2},
        "seven_day_sonnet": {"utilization": 3.0, "resets_at": "2026-11-06T09:00:00Z"},
        "seven_day_opus": {"utilization": 2.0, "resets_at": "2026-11-06T09:00:00Z"},
        "seven_day": {"utilization": 1.0, "resets_at": "2026-11-06T09:00:00Z"},
        "five_hour": {"utilization": 0.0, "resets_at": "2026-11-02T14:00:00Z"}
    }"#;
    let measurement = parse_claude_code_cache(&cache_with(utilization)).unwrap();
    let labels: Vec<&str> = measurement
        .limits
        .iter()
        .map(|limit| limit.label.as_str())
        .collect();
    assert_eq!(
        labels,
        [
            "5-hour window",
            "Weekly",
            "Weekly (Opus)",
            "Weekly (Sonnet)",
            "Monthly spend"
        ]
    );
}

#[test]
fn a_null_window_and_a_disabled_extra_usage_are_left_out() {
    let utilization = r#"{
        "five_hour": null,
        "seven_day": {"utilization": 50.0, "resets_at": "2026-11-06T09:00:00Z"},
        "extra_usage": {"is_enabled": false, "monthly_limit": 1000, "used_credits": 10, "currency": "USD", "decimal_places": 2}
    }"#;
    assert_eq!(limit_ids(&cache_with(utilization)), ["seven_day"]);
}

#[test]
fn a_cache_with_no_recognised_limit_has_an_empty_list() {
    let utilization = r#"{"pace": {"state": "on_track"}, "limits": [{"id": "x"}], "spend": {"percent": 3}, "codename": {"utilization": 5.0}}"#;
    assert_eq!(limit_ids(&cache_with(utilization)), Vec::<String>::new());
}

#[test]
fn a_spend_keeps_a_reset_time_only_when_the_data_gives_one() {
    let with = r#"{"extra_usage": {"is_enabled": true, "monthly_limit": 1000, "used_credits": 10, "currency": "USD", "decimal_places": 2, "resets_at": "2026-12-01T00:00:00Z"}}"#;
    let without = r#"{"extra_usage": {"is_enabled": true, "monthly_limit": 1000, "used_credits": 10, "currency": "USD", "decimal_places": 2}}"#;
    let resets = |utilization: &str| {
        parse_claude_code_cache(&cache_with(utilization))
            .unwrap()
            .limits[0]
            .resets_at
    };
    assert_eq!(resets(with), Some(at("2026-12-01T00:00:00Z")));
    assert_eq!(resets(without), None);
}

fn at(text: &str) -> DateTime<Utc> {
    text.parse().unwrap()
}

// --- Freshness rules -----------------------------------------------------

const MAX_AGE: TimeDelta = TimeDelta::hours(24);

fn pro_measurement() -> SubscriptionMeasurement {
    parse_claude_code_cache(&fixture("claude-code-pro.json")).unwrap()
}

#[test]
fn a_measurement_exactly_24_hours_old_is_still_current() {
    let measured_at = at("2026-11-02T12:00:00Z");
    let now = at("2026-11-03T12:00:00Z");
    let fresh =
        apply_freshness(pro_measurement(), MeasurementChannel::Cache, now, MAX_AGE).unwrap();
    assert_eq!(fresh.measured_at, measured_at);
}

#[test]
fn a_measurement_just_over_24_hours_old_is_stale_with_its_date() {
    let now = at("2026-11-03T12:00:01Z");
    assert_eq!(
        apply_freshness(pro_measurement(), MeasurementChannel::Cache, now, MAX_AGE),
        Err(SubscriptionUnavailable::Stale {
            fetched_at: at("2026-11-02T12:00:00Z")
        })
    );
}

fn five_hour_at(now: &str) -> SubscriptionLimit {
    let fresh = apply_freshness(
        pro_measurement(),
        MeasurementChannel::Cache,
        at(now),
        MAX_AGE,
    )
    .unwrap();
    fresh.limits.into_iter().next().unwrap()
}

#[test]
fn a_window_whose_reset_time_is_reached_is_reset_since_with_no_figure() {
    // The 5-hour window of the fixture resets at 14:00:00.
    for now in ["2026-11-02T14:00:00Z", "2026-11-02T14:00:01Z"] {
        let limit = five_hour_at(now);
        assert_eq!(limit.state, SubscriptionLimitState::ResetSince, "{now}");
        assert_eq!(limit.used_fraction, None, "{now}");
        assert_eq!(limit.resets_at, Some(at("2026-11-02T14:00:00Z")), "{now}");
    }
}

#[test]
fn a_window_not_yet_at_its_reset_time_keeps_its_figure() {
    let limit = five_hour_at("2026-11-02T13:59:59Z");
    assert_eq!(limit.state, SubscriptionLimitState::Current);
    assert_eq!(limit.used_fraction, Some(0.37));
}

#[test]
fn a_reset_window_leaves_the_other_limits_alone() {
    let fresh = apply_freshness(
        pro_measurement(),
        MeasurementChannel::Cache,
        at("2026-11-02T15:00:00Z"),
        MAX_AGE,
    )
    .unwrap();
    let states: Vec<_> = fresh.limits.iter().map(|limit| limit.state).collect();
    assert_eq!(
        states,
        [
            SubscriptionLimitState::ResetSince,
            SubscriptionLimitState::Current
        ]
    );
    assert_eq!(fresh.limits[1].used_fraction, Some(0.125));
}

#[test]
fn a_token_measurement_is_never_stale_but_its_windows_still_reset() {
    let now = at("2026-11-05T12:00:00Z");
    let fresh =
        apply_freshness(pro_measurement(), MeasurementChannel::Token, now, MAX_AGE).unwrap();
    assert_eq!(fresh.measured_at, at("2026-11-02T12:00:00Z"));
    assert_eq!(fresh.limits[0].state, SubscriptionLimitState::ResetSince);
}

#[test]
fn an_untracked_source_shows_nothing_of_what_it_gave() {
    let measured = Ok(pro_measurement());
    let now = at("2026-11-02T13:00:00Z");
    let row = |tracked| {
        subscription_row(
            SourceKind::ClaudeCode,
            MeasurementChannel::Cache,
            tracked,
            Some(&measured),
            now,
            MAX_AGE,
        )
    };
    let untracked = row(false);
    assert_eq!(untracked.measured_at, None);
    assert_eq!(untracked.account, None);
    assert!(untracked.limits.is_empty());
    assert_eq!(untracked.unavailable, None);
    let tracked = row(true);
    assert_eq!(tracked.measured_at, Some(at("2026-11-02T12:00:00Z")));
    assert_eq!(tracked.limits.len(), 2);
}

#[test]
fn a_row_says_why_a_source_has_no_measurement_and_a_source_not_measured_yet_is_blank() {
    let now = at("2026-11-02T13:00:00Z");
    let row = |measured: Option<&Result<SubscriptionMeasurement, SubscriptionUnavailable>>| {
        subscription_row(
            SourceKind::OpenCode,
            MeasurementChannel::Token,
            true,
            measured,
            now,
            MAX_AGE,
        )
    };
    let failed = Err(SubscriptionUnavailable::NoCredential);
    assert_eq!(
        row(Some(&failed)).unavailable,
        Some(SubscriptionUnavailable::NoCredential)
    );
    let blank = row(None);
    assert_eq!((blank.measured_at, blank.unavailable), (None, None));
    assert!(blank.limits.is_empty());
}

#[test]
fn a_spend_whose_reset_time_is_reached_keeps_its_amounts() {
    let utilization = r#"{"extra_usage": {"is_enabled": true, "monthly_limit": 1000, "used_credits": 10, "currency": "USD", "decimal_places": 2, "resets_at": "2026-11-02T13:00:00Z"}}"#;
    let measurement = parse_claude_code_cache(&cache_with(utilization)).unwrap();
    let fresh = apply_freshness(
        measurement,
        MeasurementChannel::Cache,
        at("2026-11-02T14:00:00Z"),
        MAX_AGE,
    )
    .unwrap();
    assert_eq!(fresh.limits[0].state, SubscriptionLimitState::Current);
    assert_eq!(fresh.limits[0].used_amount, Some(0.1));
    assert_eq!(fresh.limits[0].limit_amount, Some(10.0));
}

// --- Anthropic's answers (the token channel) -------------------------------

#[test]
fn a_usage_response_gives_its_two_windows_and_ignores_the_rest() {
    let limits = parse_usage_response(&fixture("usage-response-pro.json"));
    insta::assert_yaml_snapshot!(limits);
}

#[test]
fn a_usage_response_gives_the_weekly_opus_and_sonnet_windows_in_the_order_of_the_list() {
    let limits = parse_usage_response(&fixture("usage-response-opus-sonnet.json"));
    let limits_ref = limits.as_ref().unwrap();
    let figures: Vec<(&str, Option<f64>)> = limits_ref
        .iter()
        .map(|limit| (limit.label.as_str(), limit.used_fraction))
        .collect();
    assert_eq!(
        figures,
        [
            ("5-hour window", Some(0.8)),
            ("Weekly", Some(0.45)),
            ("Weekly (Opus)", Some(0.625)),
            ("Weekly (Sonnet)", Some(0.2)),
        ]
    );
    insta::assert_yaml_snapshot!(limits);
}

#[test]
fn a_usage_response_with_extra_usage_disabled_leaves_the_monthly_spend_out() {
    let limits =
        parse_usage_response(&fixture("usage-response-extra-usage-disabled.json")).unwrap();
    let ids: Vec<&str> = limits.iter().map(|limit| limit.id.as_str()).collect();
    assert_eq!(ids, ["seven_day"]);
}

#[test]
fn a_usage_response_with_extra_usage_enabled_gives_the_monthly_spend_in_its_currency() {
    let limits = parse_usage_response(&fixture("usage-response-enterprise.json")).unwrap();
    assert_eq!(limits.len(), 1);
    assert_eq!(limits[0].label, "Monthly spend");
    assert_eq!(limits[0].used_amount, Some(352.63));
    assert_eq!(limits[0].limit_amount, Some(400.0));
    assert_eq!(limits[0].currency.as_deref(), Some("USD"));
    assert_eq!(limits[0].resets_at, None);
}

#[test]
fn a_usage_response_that_is_not_an_object_is_unreadable_and_an_empty_one_has_no_limit() {
    for text in ["", "not json", "[]", "null", "12"] {
        let limits = parse_usage_response(text);
        assert!(
            matches!(limits, Err(SubscriptionUnavailable::Unreadable { .. })),
            "{text}: {limits:?}"
        );
    }
    assert_eq!(parse_usage_response("{}"), Ok(Vec::new()));
}

#[test]
fn a_usage_response_and_the_cache_read_the_same_limits_the_same_way() {
    let from_cache = parse_claude_code_cache(&fixture("claude-code-pro.json"))
        .unwrap()
        .limits;
    let from_response = parse_usage_response(&fixture("usage-response-pro.json")).unwrap();
    assert_eq!(from_response, from_cache);
}

#[test]
fn a_profile_gives_the_email_the_organization_and_its_type_and_no_account_id() {
    assert_eq!(
        parse_profile(&fixture("profile.json")),
        Ok(SubscriptionAccount {
            email: Some("opencode.user@example.com".to_string()),
            organization_name: Some("Demo Personal".to_string()),
            organization_type: Some("claude_pro".to_string()),
        })
    );
}

#[test]
fn a_profile_that_is_not_an_object_is_unreadable_and_a_missing_key_is_left_out() {
    for text in ["", "not json", "[]", "null"] {
        let account = parse_profile(text);
        assert!(
            matches!(account, Err(SubscriptionUnavailable::Unreadable { .. })),
            "{text}: {account:?}"
        );
    }
    assert_eq!(
        parse_profile(r#"{"account": {"email": "a@example.com"}}"#),
        Ok(SubscriptionAccount {
            email: Some("a@example.com".to_string()),
            organization_name: None,
            organization_type: None,
        })
    );
}
