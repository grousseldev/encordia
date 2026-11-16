//! The Next due time of a Trigger (milestone 10a, spec #407, ADR 0047): a
//! pure rule, tested on values.

mod common;

use std::time::Duration;

use chrono::{DateTime, TimeZone, Utc};
use common::TestZone;
use vibetrace_core::arming::TriggerState;

use vibetrace_core::cron;
use vibetrace_core::trigger::{CommandMode, EdgeOn, EndStatus, NextDue, When, next_due};
use vibetrace_core::workflow::{Effort, Permissions, StepSource};

fn utc(month: u32, day: u32, hour: u32, minute: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, month, day, hour, minute, 0)
        .unwrap()
}

fn cron_when(expression: &str) -> When {
    When::Cron {
        expression: expression.to_string(),
        rule: cron::parse(expression).unwrap(),
    }
}

/// The Next due time of a cron trigger that runs, on the wall clock of
/// `TestZone`.
fn cron_next(expression: &str, now: DateTime<Utc>) -> Option<NextDue> {
    next_due(
        &cron_when(expression),
        TriggerState::Armed,
        false,
        None,
        false,
        now,
        &TestZone,
    )
}

#[test]
fn a_cron_trigger_is_next_due_at_its_next_due_time_on_the_local_wall_clock() {
    // 14:00 in winter is UTC+1.
    assert_eq!(
        cron_next("0 14 * * *", utc(11, 10, 12, 7)),
        Some(NextDue::At(utc(11, 10, 13, 0)))
    );
    // Strictly after now: a due time reached is not the next one.
    assert_eq!(
        cron_next("0 14 * * *", utc(11, 10, 13, 0)),
        Some(NextDue::At(utc(11, 11, 13, 0)))
    );
}

#[test]
fn a_cron_due_time_in_the_dst_gap_is_skipped() {
    // 02:30 does not exist on 2026-03-29: the next one is on the 30th, UTC+2.
    assert_eq!(
        cron_next("30 2 * * *", utc(3, 28, 12, 0)),
        Some(NextDue::At(utc(3, 30, 0, 30)))
    );
}

#[test]
fn a_cron_due_time_in_the_repeated_hour_is_due_at_its_first_pass_only() {
    // 02:30 on 2026-10-25 is first UTC+2 (00:30 UTC), then UTC+1 (01:30 UTC).
    assert_eq!(
        cron_next("30 2 * * *", utc(10, 24, 12, 0)),
        Some(NextDue::At(utc(10, 25, 0, 30)))
    );
    // Once the first pass is reached, the second never is the next one.
    assert_eq!(
        cron_next("30 2 * * *", utc(10, 25, 0, 30)),
        Some(NextDue::At(utc(10, 26, 1, 30)))
    );
}

fn command_when() -> When {
    When::Command {
        run: vec!["true".to_string()],
        every: Some(Duration::from_secs(600)),
        timeout: Duration::from_secs(60),
        mode: CommandMode::Edge {
            on: EdgeOn::Failure,
        },
    }
}

fn agent_when() -> When {
    When::Agent {
        every: Some(Duration::from_secs(600)),
        source: StepSource::ClaudeCode,
        model: "sonnet".to_string(),
        effort: Effort::Low,
        permissions: Permissions::Default,
        skills: Vec::new(),
        values: Vec::new(),
        prompt: "Look for pull requests.".to_string(),
    }
}

/// The Next due time of a `command` or `agent` trigger that runs, whose
/// latest check started at `started` and checks every 10 minutes.
fn next_due_of_armed(
    when: &When,
    started: Option<DateTime<Utc>>,
    checking: bool,
    now: DateTime<Utc>,
) -> Option<NextDue> {
    next_due(
        when,
        TriggerState::Armed,
        false,
        started,
        checking,
        now,
        &TestZone,
    )
}

#[test]
fn a_command_or_agent_trigger_is_next_due_one_every_after_its_latest_check_started() {
    for when in [command_when(), agent_when()] {
        let started = Some(utc(11, 10, 12, 0));
        // Finished or not, the base is the start of the check.
        assert_eq!(
            next_due_of_armed(&when, started, false, utc(11, 10, 12, 4)),
            Some(NextDue::At(utc(11, 10, 12, 10)))
        );
        assert_eq!(
            next_due_of_armed(&when, started, true, utc(11, 10, 12, 4)),
            Some(NextDue::At(utc(11, 10, 12, 10)))
        );
    }
}

#[test]
fn a_manual_only_trigger_has_no_next_due_time() {
    for mut when in [command_when(), agent_when()] {
        match &mut when {
            When::Command { every, .. } | When::Agent { every, .. } => *every = None,
            _ => unreachable!(),
        }
        for started in [None, Some(utc(11, 10, 12, 0))] {
            assert_eq!(
                next_due_of_armed(&when, started, false, utc(11, 10, 12, 4)),
                None
            );
            assert_eq!(
                next_due_of_armed(&when, started, true, utc(11, 10, 13, 4)),
                None
            );
        }
    }
}

#[test]
fn a_command_or_agent_trigger_that_has_had_no_check_is_next_due_at_once() {
    for when in [command_when(), agent_when()] {
        assert_eq!(
            next_due_of_armed(&when, None, false, utc(11, 10, 12, 4)),
            Some(NextDue::AtOnce)
        );
    }
}

#[test]
fn a_due_time_that_has_passed_is_at_once_when_nothing_runs_and_after_the_current_check_when_one_does()
 {
    for when in [command_when(), agent_when()] {
        let started = Some(utc(11, 10, 12, 0));
        assert_eq!(
            next_due_of_armed(&when, started, false, utc(11, 10, 12, 25)),
            Some(NextDue::AtOnce)
        );
        assert_eq!(
            next_due_of_armed(&when, started, true, utc(11, 10, 12, 25)),
            Some(NextDue::AfterCurrentCheck)
        );
        // The due time itself has passed: it is never shown as a time.
        assert_eq!(
            next_due_of_armed(&when, started, false, utc(11, 10, 12, 10)),
            Some(NextDue::AtOnce)
        );
    }
}

#[test]
fn a_workflow_end_trigger_has_no_next_due_time() {
    let when = When::WorkflowEnd {
        template: "feature-spec".to_string(),
        statuses: vec![EndStatus::Done],
    };
    assert_eq!(
        next_due(
            &when,
            TriggerState::Armed,
            false,
            Some(utc(11, 10, 12, 0)),
            false,
            utc(11, 10, 12, 4),
            &TestZone
        ),
        None
    );
}

#[test]
fn a_trigger_that_does_not_run_has_no_next_due_time() {
    let whens = [cron_when("0 14 * * *"), command_when(), agent_when()];
    let standings = [
        (TriggerState::Armed, true),
        (TriggerState::NeedsReview, false),
        (TriggerState::Unarmed, false),
        (TriggerState::Invalid, false),
        (TriggerState::Removed, false),
        // Paused on top of another state is still none.
        (TriggerState::NeedsReview, true),
    ];
    for when in &whens {
        for (state, paused) in standings {
            assert_eq!(
                next_due(
                    when,
                    state,
                    paused,
                    Some(utc(11, 10, 12, 0)),
                    false,
                    utc(11, 10, 12, 4),
                    &TestZone
                ),
                None,
                "{state:?}, paused: {paused}"
            );
        }
    }
}
