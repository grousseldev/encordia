//! The pure Firing decision (milestone 10, spec #387, ADR 0042), on values.

use std::collections::BTreeMap;

use vibetrace_core::execution::WorkflowStatus;
use vibetrace_core::firing::{
    FiringDecision, Occurrence, RefusalRecord, blocking_subjects, decide, deferral_record,
    refusal_record, unconsumed,
};
use vibetrace_core::trigger::TriggerKind;

fn occurrence(key: &str, subject: Option<&str>) -> Occurrence {
    Occurrence {
        key: key.to_string(),
        subject: subject.map(str::to_string),
        values: BTreeMap::new(),
    }
}

fn keys(occurrences: &[Occurrence]) -> Vec<&str> {
    occurrences
        .iter()
        .map(|occurrence| occurrence.key.as_str())
        .collect()
}

#[test]
fn a_consumed_key_is_dropped_and_the_others_keep_their_order() {
    let found = vec![
        occurrence("7", Some("7")),
        occurrence("8", Some("8")),
        occurrence("9", Some("9")),
    ];

    let left = unconsumed(found, &["8".to_string(), "1".to_string()]);

    assert_eq!(keys(&left), ["7", "9"]);
}

#[test]
fn a_key_found_twice_in_one_check_is_kept_once_with_its_first_values() {
    let mut first = occurrence("7", None);
    first.values.insert("a".to_string(), "first".to_string());
    let mut again = occurrence("7", None);
    again.values.insert("a".to_string(), "again".to_string());

    let left = unconsumed(vec![first.clone(), again], &[]);

    assert_eq!(left, [first]);
}

#[test]
fn every_remaining_occurrence_is_launched_and_consumes_its_own_key() {
    let found = vec![occurrence("7", Some("7")), occurrence("8", Some("8"))];

    let decisions = decide(&found, &[], &[]);

    assert_eq!(
        decisions,
        [
            FiringDecision::Launch {
                occurrence: found[0].clone(),
                consumed_keys: vec!["7".to_string()],
                pending_drop: vec![],
            },
            FiringDecision::Launch {
                occurrence: found[1].clone(),
                consumed_keys: vec!["8".to_string()],
                pending_drop: vec![],
            },
        ]
    );
}

#[test]
fn no_occurrence_is_no_decision() {
    assert_eq!(decide(&[], &[], &[]), []);
}

fn subject(name: &str) -> Option<String> {
    Some(name.to_string())
}

fn with_value(mut occurrence: Occurrence, name: &str, value: &str) -> Occurrence {
    occurrence
        .values
        .insert(name.to_string(), value.to_string());
    occurrence
}

#[test]
fn no_subject_is_a_group_of_its_own_that_a_workflow_without_subject_blocks() {
    let found = vec![occurrence("tick", None), occurrence("b", Some("pr-2"))];

    let blocked_none = decide(&found, &[], &[None]);
    let blocked_subject = decide(&found, &[], &[subject("pr-2")]);

    assert!(matches!(blocked_none[0], FiringDecision::Defer { .. }));
    assert!(matches!(blocked_none[1], FiringDecision::Launch { .. }));
    assert!(matches!(blocked_subject[0], FiringDecision::Launch { .. }));
    assert!(matches!(blocked_subject[1], FiringDecision::Defer { .. }));
}

#[test]
fn a_launch_consumes_every_pending_key_of_its_subject_with_the_values_of_the_most_recent() {
    let old = with_value(occurrence("c1", Some("pr-1")), "comment", "first");
    let newer = with_value(occurrence("c2", Some("pr-1")), "comment", "second");
    let other = occurrence("x", Some("pr-2"));
    let found = with_value(occurrence("c3", Some("pr-1")), "comment", "third");

    let decisions = decide(
        std::slice::from_ref(&found),
        &[old, other.clone(), newer],
        &[],
    );

    assert_eq!(
        decisions,
        [
            FiringDecision::Launch {
                occurrence: found,
                consumed_keys: vec!["c1".to_string(), "c2".to_string(), "c3".to_string()],
                pending_drop: vec!["c1".to_string(), "c2".to_string()],
            },
            FiringDecision::Launch {
                occurrence: other,
                consumed_keys: vec!["x".to_string()],
                pending_drop: vec!["x".to_string()],
            },
        ]
    );
}

#[test]
fn pending_occurrences_alone_are_retried_and_the_latest_one_gives_the_values() {
    let first = with_value(occurrence("c1", Some("pr-1")), "comment", "first");
    let last = with_value(occurrence("c2", Some("pr-1")), "comment", "second");

    let decisions = decide(&[], &[first, last.clone()], &[]);

    assert_eq!(
        decisions,
        [FiringDecision::Launch {
            occurrence: last,
            consumed_keys: vec!["c1".to_string(), "c2".to_string()],
            pending_drop: vec!["c1".to_string(), "c2".to_string()],
        }]
    );
}

#[test]
fn a_pending_occurrence_whose_subject_is_still_blocked_stays_pending_without_a_new_deferral() {
    let waiting = occurrence("c1", Some("pr-1"));
    let again = occurrence("c2", Some("pr-1"));

    let decisions = decide(
        std::slice::from_ref(&again),
        std::slice::from_ref(&waiting),
        &[subject("pr-1")],
    );

    assert_eq!(
        decisions,
        [
            FiringDecision::Defer {
                occurrence: waiting,
                newly_pending: false,
                refreshed: false,
            },
            FiringDecision::Defer {
                occurrence: again,
                newly_pending: true,
                refreshed: false,
            },
        ]
    );
}

#[test]
fn a_key_found_again_while_pending_is_not_a_new_deferral() {
    let pending = occurrence("c1", Some("pr-1"));

    let decisions = decide(
        std::slice::from_ref(&pending),
        std::slice::from_ref(&pending),
        &[subject("pr-1")],
    );

    assert_eq!(
        decisions,
        [FiringDecision::Defer {
            occurrence: pending,
            newly_pending: false,
            refreshed: false,
        }]
    );
}

#[test]
fn a_key_found_again_while_pending_with_new_values_is_kept_pending_with_them() {
    let pending = with_value(occurrence("c1", Some("pr-1")), "title", "old");
    let again = with_value(occurrence("c1", Some("pr-1")), "title", "new");

    let decisions = decide(
        std::slice::from_ref(&again),
        std::slice::from_ref(&pending),
        &[subject("pr-1")],
    );

    assert_eq!(
        decisions,
        [FiringDecision::Defer {
            occurrence: again,
            newly_pending: false,
            refreshed: true,
        }]
    );
}

#[test]
fn a_key_found_again_while_pending_launches_with_its_most_recent_values() {
    let pending = with_value(occurrence("c1", Some("pr-1")), "title", "old");
    let again = with_value(occurrence("c1", Some("pr-1")), "title", "new");

    let decisions = decide(
        std::slice::from_ref(&again),
        std::slice::from_ref(&pending),
        &[],
    );

    assert_eq!(
        decisions,
        [FiringDecision::Launch {
            occurrence: again,
            consumed_keys: vec!["c1".to_string()],
            pending_drop: vec!["c1".to_string()],
        }]
    );
}

#[test]
fn an_occurrence_whose_subject_has_a_workflow_running_or_waiting_is_deferred_and_the_others_launch()
{
    let found = vec![occurrence("a", Some("pr-1")), occurrence("b", Some("pr-2"))];

    let decisions = decide(&found, &[], &[subject("pr-1")]);

    assert_eq!(
        decisions,
        [
            FiringDecision::Defer {
                occurrence: found[0].clone(),
                newly_pending: true,
                refreshed: false,
            },
            FiringDecision::Launch {
                occurrence: found[1].clone(),
                consumed_keys: vec!["b".to_string()],
                pending_drop: vec![],
            },
        ]
    );
}

#[test]
fn only_a_running_or_waiting_workflow_blocks_its_subject() {
    let workflows = [
        (WorkflowStatus::Running, subject("a")),
        (WorkflowStatus::Waiting, subject("b")),
        (WorkflowStatus::Stopped, subject("c")),
        (WorkflowStatus::Failed, subject("d")),
        (WorkflowStatus::Done, subject("e")),
        (WorkflowStatus::Cancelled, subject("f")),
        (WorkflowStatus::Waiting, None),
    ];

    assert_eq!(
        blocking_subjects(&workflows),
        [subject("a"), subject("b"), None]
    );
}

#[test]
fn a_refusal_is_recorded_when_there_is_none_before_or_its_reason_differs() {
    let kind = TriggerKind::Command;

    assert_eq!(
        refusal_record(kind, None, "skill tdd not found"),
        Some(RefusalRecord { lost: false })
    );
    assert_eq!(
        refusal_record(kind, Some("directory gone"), "skill tdd not found"),
        Some(RefusalRecord { lost: false })
    );
}

#[test]
fn a_refusal_for_the_reason_already_recorded_is_not_recorded_again() {
    assert_eq!(
        refusal_record(
            TriggerKind::Command,
            Some("skill tdd not found"),
            "skill tdd not found"
        ),
        None
    );
}

#[test]
fn a_refused_cron_due_time_or_workflow_end_is_lost_and_a_command_or_agent_occurrence_is_not() {
    let lost = |kind| refusal_record(kind, None, "directory gone").map(|record| record.lost);

    assert_eq!(lost(TriggerKind::Cron), Some(true));
    assert_eq!(lost(TriggerKind::WorkflowEnd), Some(true));
    assert_eq!(lost(TriggerKind::Command), Some(false));
    assert_eq!(lost(TriggerKind::Agent), Some(false));
}

#[test]
fn a_deferred_cron_due_time_lapses_and_the_other_kinds_stay_pending() {
    let lapses = |kind| deferral_record(kind).lapsed;

    assert!(lapses(TriggerKind::Cron));
    assert!(!lapses(TriggerKind::WorkflowEnd));
    assert!(!lapses(TriggerKind::Command));
    assert!(!lapses(TriggerKind::Agent));
}
