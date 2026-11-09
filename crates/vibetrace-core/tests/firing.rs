//! The pure Firing decision (milestone 10, spec #387, ADR 0042), on values.

use std::collections::BTreeMap;

use vibetrace_core::firing::{FiringDecision, Occurrence, decide, unconsumed};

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

    let decisions = decide(&found);

    assert_eq!(
        decisions,
        [
            FiringDecision::Launch {
                occurrence: found[0].clone(),
                consumed_keys: vec!["7".to_string()],
            },
            FiringDecision::Launch {
                occurrence: found[1].clone(),
                consumed_keys: vec!["8".to_string()],
            },
        ]
    );
}

#[test]
fn no_occurrence_is_no_decision() {
    assert_eq!(decide(&[]), []);
}
