//! The cron rule of a Trigger (milestone 10, spec #387, "Cron rule"): the
//! expression's grammar, and the next due time as a pure function of the
//! expression, an instant and a time zone.

use std::fmt;

use chrono::offset::LocalResult;
use chrono::{DateTime, FixedOffset, NaiveDate, NaiveDateTime, NaiveTime, Offset, TimeZone, Utc};
use vibetrace_core::cron::{Cron, due_key, parse, scheduled_at};

fn cron(text: &str) -> Cron {
    parse(text).unwrap_or_else(|message| panic!("{text:?}: {message}"))
}

fn utc(year: i32, month: u32, day: u32, hour: u32, minute: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(year, month, day, hour, minute, 0)
        .unwrap()
}

/// The due times of `text` after `from`, as RFC 3339 texts, `count` of them.
fn dues<Tz: TimeZone>(text: &str, from: DateTime<Tz>, count: usize) -> Vec<String>
where
    Tz::Offset: fmt::Display,
{
    let rule = cron(text);
    let mut out = Vec::new();
    let mut at = from;
    for _ in 0..count {
        let Some(due) = rule.next_after(&at) else {
            break;
        };
        out.push(due.to_rfc3339());
        at = due;
    }
    out
}

#[test]
fn a_step_over_every_minute_is_due_on_the_next_multiple_never_on_the_instant_itself() {
    assert_eq!(
        dues("*/15 * * * *", utc(2026, 11, 6, 12, 7), 3),
        [
            "2026-11-06T12:15:00+00:00",
            "2026-11-06T12:30:00+00:00",
            "2026-11-06T12:45:00+00:00"
        ]
    );
    // Seconds do not move the next due time to an earlier minute.
    let rule = cron("*/15 * * * *");
    let late = Utc.with_ymd_and_hms(2026, 11, 6, 12, 15, 30).unwrap();
    assert_eq!(
        rule.next_after(&late).unwrap().to_rfc3339(),
        "2026-11-06T12:30:00+00:00"
    );
}

#[test]
fn ranges_lists_and_stepped_ranges_combine() {
    // Friday 2026-11-06.
    assert_eq!(
        dues("0 9-17/4 * * 1-5", utc(2026, 11, 6, 10, 0), 4),
        [
            "2026-11-06T13:00:00+00:00",
            "2026-11-06T17:00:00+00:00",
            "2026-11-09T09:00:00+00:00",
            "2026-11-09T13:00:00+00:00",
        ]
    );
    assert_eq!(
        dues("5,35 6 * * *", utc(2026, 11, 6, 6, 5), 3),
        [
            "2026-11-06T06:35:00+00:00",
            "2026-11-07T06:05:00+00:00",
            "2026-11-07T06:35:00+00:00",
        ]
    );
    assert_eq!(
        dues("0 0 1,15 1-3 *", utc(2026, 11, 6, 0, 0), 3),
        [
            "2027-01-01T00:00:00+00:00",
            "2027-01-15T00:00:00+00:00",
            "2027-02-01T00:00:00+00:00",
        ]
    );
}

#[test]
fn day_of_week_zero_and_seven_both_mean_sunday() {
    for expression in ["0 0 * * 0", "0 0 * * 7"] {
        assert_eq!(
            dues(expression, utc(2026, 11, 6, 12, 0), 2),
            ["2026-11-08T00:00:00+00:00", "2026-11-15T00:00:00+00:00"],
            "{expression}"
        );
    }
    // 5-7/2 is Friday and Sunday.
    assert_eq!(
        dues("0 0 * * 5-7/2", utc(2026, 11, 6, 12, 0), 2),
        ["2026-11-08T00:00:00+00:00", "2026-11-13T00:00:00+00:00"]
    );
}

#[test]
fn a_day_of_the_month_that_exists_only_some_years_waits_for_one() {
    assert_eq!(
        dues("30 4 29 2 *", utc(2026, 11, 6, 0, 0), 2),
        ["2028-02-29T04:30:00+00:00", "2032-02-29T04:30:00+00:00"]
    );
}

#[test]
fn when_both_day_fields_are_restricted_a_day_matches_if_either_does() {
    // The 10th or a Friday. 2026-11-06 is a Friday.
    assert_eq!(
        dues("0 0 10 * 5", utc(2026, 11, 6, 0, 0), 3),
        [
            "2026-11-10T00:00:00+00:00",
            "2026-11-13T00:00:00+00:00",
            "2026-11-20T00:00:00+00:00",
        ]
    );
}

#[test]
fn when_one_day_field_is_a_star_only_the_other_one_decides() {
    // Only the 10th, whatever the weekday.
    assert_eq!(
        dues("0 0 10 * *", utc(2026, 11, 6, 0, 0), 2),
        ["2026-11-10T00:00:00+00:00", "2026-12-10T00:00:00+00:00"]
    );
    // Only Mondays, whatever the day of the month.
    assert_eq!(
        dues("0 0 * * 1", utc(2026, 11, 6, 0, 0), 2),
        ["2026-11-09T00:00:00+00:00", "2026-11-16T00:00:00+00:00"]
    );
    // Vixie: a field that starts with a star is a star, even stepped, so the
    // 10th counts only when it is also an even weekday (0, 2, 4 or 6).
    // 2027-02-10 and 2027-03-10 are Wednesdays.
    assert_eq!(
        dues("0 0 10 * */2", utc(2027, 1, 10, 0, 0), 1),
        ["2027-04-10T00:00:00+00:00"]
    );
}

#[test]
fn a_day_of_the_month_no_month_has_is_refused() {
    for expression in ["0 0 31 2 *", "0 0 30 2 *", "0 0 31 4,6,9,11 *"] {
        let message = parse(expression).unwrap_err();
        assert!(message.contains("never due"), "{expression}: {message}");
    }
    // Restricted day of week: the day rule is an OR, so it can be due.
    assert!(parse("0 0 31 2 1").is_ok());
}

#[test]
fn the_expressions_this_rule_accepts() {
    for expression in [
        "* * * * *",
        "0 3 * * 1-5",
        "*/5 * * * *",
        "0,30 8-18 1,15 * *",
        "59 23 31 12 7",
        " 0\t3  *   * * ",
        "05 03 * * 07",
        "0-59/10 0-23/6 1-31/2 1-12/3 0-7/7",
    ] {
        assert!(parse(expression).is_ok(), "{expression}");
    }
}

#[test]
fn every_other_syntax_is_refused() {
    let cases = [
        ("", "5 fields"),
        ("* * * *", "5 fields"),
        ("* * * * * *", "5 fields"),
        ("@daily", "macro"),
        ("@reboot", "macro"),
        ("0 0 * * MON", "names"),
        ("0 0 * JAN *", "names"),
        ("0 0 L * *", "\"L\""),
        ("0 0 15W * *", "\"W\""),
        ("0 0 * * 5#2", "\"#\""),
        ("0 0 ? * *", "\"?\""),
        ("60 * * * *", "minute"),
        ("* 24 * * *", "hour"),
        ("* * 0 * *", "day of the month"),
        ("* * 32 * *", "day of the month"),
        ("* * * 0 *", "month"),
        ("* * * 13 *", "month"),
        ("* * * * 8", "day of the week"),
        ("5-1 * * * *", "backwards"),
        ("*/0 * * * *", "step"),
        ("5/15 * * * *", "step"),
        ("1-5-7 * * * *", "range"),
        ("*/2/3 * * * *", "step"),
        ("*/ * * * *", "step"),
        ("*/x * * * *", "step"),
        (",1 * * * *", "empty"),
        ("1, * * * *", "empty"),
        ("-1 * * * *", "range"),
        ("+1 * * * *", "number"),
        ("1.5 * * * *", "number"),
        ("** * * * *", "star"),
        ("١ * * * *", "number"),
    ];
    for (expression, expected) in cases {
        let message = parse(expression).unwrap_err();
        assert!(
            message.contains(expected),
            "{expression:?}: {message:?} should mention {expected:?}"
        );
    }
}

/// A hand-written time zone with one DST change a year, like Europe/Paris in
/// 2026 (the only year it knows): UTC+1, and UTC+2 from 2026-03-29 01:00 UTC
/// to 2026-10-25 01:00 UTC. On the wall clock, 02:00 to 03:00 does not exist
/// on 2026-03-29, and 02:00 to 03:00 happens twice on 2026-10-25.
#[derive(Clone, Copy, Debug)]
struct TestZone;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TestOffset {
    summer: bool,
}

impl TestOffset {
    fn seconds(&self) -> i32 {
        if self.summer { 7200 } else { 3600 }
    }
}

impl Offset for TestOffset {
    fn fix(&self) -> FixedOffset {
        FixedOffset::east_opt(self.seconds()).unwrap()
    }
}

impl fmt::Display for TestOffset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.fix().fmt(f)
    }
}

fn wall(month: u32, day: u32, hour: u32) -> NaiveDateTime {
    NaiveDate::from_ymd_opt(2026, month, day)
        .unwrap()
        .and_time(NaiveTime::from_hms_opt(hour, 0, 0).unwrap())
}

impl TimeZone for TestZone {
    type Offset = TestOffset;

    fn from_offset(_: &TestOffset) -> TestZone {
        TestZone
    }

    fn offset_from_local_date(&self, local: &NaiveDate) -> LocalResult<TestOffset> {
        self.offset_from_local_datetime(&local.and_time(NaiveTime::MIN))
    }

    fn offset_from_local_datetime(&self, local: &NaiveDateTime) -> LocalResult<TestOffset> {
        let winter = TestOffset { summer: false };
        let summer = TestOffset { summer: true };
        if *local < wall(3, 29, 2) {
            LocalResult::Single(winter)
        } else if *local < wall(3, 29, 3) {
            LocalResult::None
        } else if *local < wall(10, 25, 2) {
            LocalResult::Single(summer)
        } else if *local < wall(10, 25, 3) {
            LocalResult::Ambiguous(summer, winter)
        } else {
            LocalResult::Single(winter)
        }
    }

    fn offset_from_utc_date(&self, utc: &NaiveDate) -> TestOffset {
        self.offset_from_utc_datetime(&utc.and_time(NaiveTime::MIN))
    }

    fn offset_from_utc_datetime(&self, utc: &NaiveDateTime) -> TestOffset {
        let start = NaiveDate::from_ymd_opt(2026, 3, 29)
            .unwrap()
            .and_hms_opt(1, 0, 0)
            .unwrap();
        let end = NaiveDate::from_ymd_opt(2026, 10, 25)
            .unwrap()
            .and_hms_opt(1, 0, 0)
            .unwrap();
        TestOffset {
            summer: *utc >= start && *utc < end,
        }
    }
}

fn local(month: u32, day: u32, hour: u32, minute: u32) -> DateTime<TestZone> {
    TestZone
        .from_local_datetime(
            &NaiveDate::from_ymd_opt(2026, month, day)
                .unwrap()
                .and_hms_opt(hour, minute, 0)
                .unwrap(),
        )
        .earliest()
        .unwrap()
}

#[test]
fn the_test_zone_has_its_gap_and_its_repeated_hour() {
    let gap = TestZone.from_local_datetime(&wall(3, 29, 2));
    assert_eq!(gap, LocalResult::None);
    let twice = TestZone.from_local_datetime(&wall(10, 25, 2));
    assert!(matches!(twice, LocalResult::Ambiguous(..)));
    assert_eq!(
        local(10, 25, 2, 30).to_rfc3339(),
        "2026-10-25T02:30:00+02:00"
    );
}

#[test]
fn a_due_time_that_does_not_exist_at_a_dst_change_is_skipped() {
    // 02:30 on 2026-03-29 is in the gap: no run that day, not one at 03:00.
    assert_eq!(
        dues("30 2 * * *", local(3, 28, 12, 0), 2),
        ["2026-03-30T02:30:00+02:00", "2026-03-31T02:30:00+02:00"]
    );
    // Due times outside the gap are untouched, 03:00 included.
    assert_eq!(
        dues("*/30 * * * *", local(3, 29, 1, 15), 3),
        [
            "2026-03-29T01:30:00+01:00",
            "2026-03-29T03:00:00+02:00",
            "2026-03-29T03:30:00+02:00",
        ]
    );
}

#[test]
fn a_repeated_hour_fires_once_at_its_first_pass() {
    // 02:30 happens twice on 2026-10-25: only the first one (+02:00) fires.
    assert_eq!(
        dues("30 2 * * *", local(10, 24, 12, 0), 3),
        [
            "2026-10-25T02:30:00+02:00",
            "2026-10-26T02:30:00+01:00",
            "2026-10-27T02:30:00+01:00",
        ]
    );
    // Every 30 minutes: the second pass of the hour is not fired again.
    assert_eq!(
        dues("*/30 * * * *", local(10, 25, 1, 45), 4),
        [
            "2026-10-25T02:00:00+02:00",
            "2026-10-25T02:30:00+02:00",
            "2026-10-25T03:00:00+01:00",
            "2026-10-25T03:30:00+01:00",
        ]
    );
}

#[test]
fn an_instant_in_the_second_pass_never_brings_the_next_due_time_back_in_time() {
    let second_pass = TestZone
        .with_ymd_and_hms(2026, 10, 25, 2, 15, 0)
        .latest()
        .unwrap();
    assert_eq!(second_pass.to_rfc3339(), "2026-10-25T02:15:00+01:00");

    let rule = cron("*/5 * * * *");
    let due = rule.next_after(&second_pass).unwrap();

    assert_eq!(due.to_rfc3339(), "2026-10-25T03:00:00+01:00");
}

#[test]
fn the_next_due_time_is_the_same_instant_whatever_the_zone_it_is_asked_in() {
    let rule = cron("0 3 * * *");
    let from = utc(2026, 11, 6, 12, 0);

    let in_utc = rule.next_after(&from).unwrap();
    let in_test_zone = rule.next_after(&from.with_timezone(&TestZone)).unwrap();

    assert_eq!(in_utc.to_rfc3339(), "2026-11-07T03:00:00+00:00");
    assert_eq!(in_test_zone.to_rfc3339(), "2026-11-07T03:00:00+01:00");
    assert_ne!(in_utc.timestamp(), in_test_zone.timestamp());
}

#[test]
fn a_due_time_is_keyed_by_its_rfc_3339_text_with_its_offset_and_named_by_its_wall_clock() {
    let first_pass = local(10, 25, 2, 30);
    let second_pass = TestZone
        .with_ymd_and_hms(2026, 10, 25, 2, 30, 0)
        .latest()
        .unwrap();

    assert_eq!(due_key(&first_pass), "2026-10-25T02:30:00+02:00");
    assert_eq!(due_key(&second_pass), "2026-10-25T02:30:00+01:00");
    assert_eq!(scheduled_at(&first_pass), "2026-10-25 02:30");
}

#[test]
fn the_latest_due_time_in_a_window_is_the_last_one_after_its_start_and_not_after_its_end() {
    let rule = cron("*/10 * * * *");
    let from = utc(2026, 11, 6, 12, 0);

    let latest = |end: DateTime<Utc>| rule.latest_due_between(&from, &end);

    // Not the start itself, not past the end.
    assert_eq!(latest(utc(2026, 11, 6, 12, 9)), None);
    assert_eq!(
        latest(utc(2026, 11, 6, 12, 10)).map(|due| due.to_rfc3339()),
        Some("2026-11-06T12:10:00+00:00".to_string())
    );
    // Several due times in one window: the last one.
    assert_eq!(
        latest(utc(2026, 11, 6, 13, 25)).map(|due| due.to_rfc3339()),
        Some("2026-11-06T13:20:00+00:00".to_string())
    );
    // An empty or backwards window.
    assert_eq!(rule.latest_due_between(&from, &from), None);
}

#[test]
fn the_latest_due_time_of_a_window_over_a_repeated_hour_is_its_first_pass() {
    let rule = cron("30 2 * * *");
    let from = local(10, 24, 12, 0);
    let end = TestZone
        .with_ymd_and_hms(2026, 10, 25, 2, 40, 0)
        .latest()
        .unwrap();

    let due = rule.latest_due_between(&from, &end).unwrap();

    assert_eq!(due.to_rfc3339(), "2026-10-25T02:30:00+02:00");
}
