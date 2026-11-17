//! The pure Firing decision of a Trigger (milestone 10, spec #387, ADR 0042
//! and 0043): what vibetrace does with the Occurrences a Trigger check found,
//! once the keys it already consumed are dropped: launch them, or defer them
//! while a Workflow of the same Subject runs or waits, and how a refusal of
//! the launch path is recorded.
//!
//! Pure: no I/O.

use std::collections::BTreeMap;

use crate::execution::WorkflowStatus;
use crate::trigger::TriggerKind;

/// One thing a Trigger check found: a key that identifies it for good, an
/// optional Subject and the values its markers insert.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Occurrence {
    pub key: String,
    pub subject: Option<String>,
    pub values: BTreeMap<String, String>,
}

/// `found` without the Occurrences whose key is in `consumed`, and without a
/// key found twice (the first one is kept), in the order found. vibetrace
/// drops consumed keys, never the model.
pub fn unconsumed(found: Vec<Occurrence>, consumed: &[String]) -> Vec<Occurrence> {
    let mut left: Vec<Occurrence> = Vec::new();
    for occurrence in found {
        let seen = consumed.contains(&occurrence.key)
            || left.iter().any(|kept| kept.key == occurrence.key);
        if !seen {
            left.push(occurrence);
        }
    }
    left
}

/// The Subject of each Workflow in `workflows` (a trigger's, with its
/// status now) that blocks its Subject's group: one that is `running` or
/// `waiting`. `stopped`, `failed`, `done` and `cancelled` do not block.
pub fn blocking_subjects(workflows: &[(WorkflowStatus, Option<String>)]) -> Vec<Option<String>> {
    workflows
        .iter()
        .filter(|(status, _)| matches!(status, WorkflowStatus::Running | WorkflowStatus::Waiting))
        .map(|(_, subject)| subject.clone())
        .collect()
}

/// How a refusal of the launch path is recorded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RefusalRecord {
    /// The Occurrence will not come back: its Firing says it is lost.
    pub lost: bool,
}

/// Whether a launch refused for `reason` is recorded as a Firing, given the
/// reason of the trigger's last recorded refusal: only when it differs (a
/// launch or a re-arming forgets the last reason). A refused cron due time
/// or Workflow end is lost, as its sensor does not give it again; a command
/// or agent Occurrence comes back at the next check.
pub fn refusal_record(
    kind: TriggerKind,
    last_reason: Option<&str>,
    reason: &str,
) -> Option<RefusalRecord> {
    if last_reason == Some(reason) {
        return None;
    }
    Some(RefusalRecord {
        lost: matches!(kind, TriggerKind::Cron | TriggerKind::WorkflowEnd),
    })
}

/// How a deferral is recorded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeferralRecord {
    /// The deferred Occurrence is not kept pending: its Firing says it
    /// lapsed.
    pub lapsed: bool,
}

/// What a deferral of an Occurrence of `kind` does: a cron due time lapses
/// (waiting for the blocking Workflow would pile up the nights of a weekend),
/// the Occurrence of any other kind stays pending.
pub fn deferral_record(kind: TriggerKind) -> DeferralRecord {
    DeferralRecord {
        lapsed: matches!(kind, TriggerKind::Cron),
    }
}

/// What to do with one Occurrence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FiringDecision {
    /// Launch a Workflow for it, which consumes `consumed_keys` in the same
    /// write.
    Launch {
        occurrence: Occurrence,
        consumed_keys: Vec<String>,
        pending_drop: Vec<String>,
    },
    /// A Workflow of the same trigger and Subject is running or waiting:
    /// the key is not consumed and the Occurrence stays pending.
    /// `refreshed`: a pending key found again with another Subject or other
    /// values, which its pending entry takes.
    Defer {
        occurrence: Occurrence,
        newly_pending: bool,
        refreshed: bool,
    },
}

/// The decisions for the Occurrences a check left (`remaining`, consumed
/// keys already dropped) together with those already `pending` in the
/// Archive, one group per Subject in the order each Subject first appears,
/// pending ones before new ones. No Subject is a group of its own. A
/// pending key found again keeps its place and takes the values it was found
/// with now.
///
/// `blocked` holds the Subject of each Workflow of the trigger that is
/// `running` or `waiting` (see [`blocking_subjects`]). A blocked group is
/// deferred, each of its Occurrences staying pending. Any other group
/// launches once: the most recent Occurrence of the group gives the values
/// and the launch consumes the keys of the whole group.
pub fn decide(
    remaining: &[Occurrence],
    pending: &[Occurrence],
    blocked: &[Option<String>],
) -> Vec<FiringDecision> {
    let mut all: Vec<(Occurrence, bool, bool)> = pending
        .iter()
        .map(
            |kept| match remaining.iter().find(|found| found.key == kept.key) {
                Some(found) => (found.clone(), true, found != kept),
                None => (kept.clone(), true, false),
            },
        )
        .collect();
    for occurrence in remaining {
        if !pending.iter().any(|kept| kept.key == occurrence.key) {
            all.push((occurrence.clone(), false, false));
        }
    }
    let mut subjects: Vec<Option<String>> = Vec::new();
    for (occurrence, _, _) in &all {
        if !subjects.contains(&occurrence.subject) {
            subjects.push(occurrence.subject.clone());
        }
    }
    let mut decisions = Vec::new();
    for subject in subjects {
        let group: Vec<&(Occurrence, bool, bool)> = all
            .iter()
            .filter(|(occurrence, _, _)| occurrence.subject == subject)
            .collect();
        if blocked.contains(&subject) {
            for (occurrence, was_pending, refreshed) in group {
                decisions.push(FiringDecision::Defer {
                    occurrence: occurrence.clone(),
                    newly_pending: !was_pending,
                    refreshed: *refreshed,
                });
            }
        } else {
            let latest = group.last().expect("a group holds an Occurrence").0.clone();
            decisions.push(FiringDecision::Launch {
                occurrence: latest,
                consumed_keys: group
                    .iter()
                    .map(|(occurrence, _, _)| occurrence.key.clone())
                    .collect(),
                pending_drop: group
                    .iter()
                    .filter(|(_, was_pending, _)| *was_pending)
                    .map(|(occurrence, _, _)| occurrence.key.clone())
                    .collect(),
            });
        }
    }
    decisions
}
