//! The pure Firing decision of a Trigger (milestone 10, spec #387, ADR 0042):
//! what vibetrace does with the Occurrences a Trigger check found, once the
//! keys it already consumed are dropped.
//!
//! Pure: no I/O. For now every remaining Occurrence is launched; deferral by
//! Subject, refusals and lapsing come with later tickets.

use std::collections::BTreeMap;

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

/// What to do with one Occurrence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FiringDecision {
    /// Launch a Workflow for it, which consumes `consumed_keys` in the same
    /// write.
    Launch {
        occurrence: Occurrence,
        consumed_keys: Vec<String>,
    },
}

/// The decision for each of `remaining`, in order.
pub fn decide(remaining: &[Occurrence]) -> Vec<FiringDecision> {
    remaining
        .iter()
        .map(|occurrence| FiringDecision::Launch {
            occurrence: occurrence.clone(),
            consumed_keys: vec![occurrence.key.clone()],
        })
        .collect()
}
