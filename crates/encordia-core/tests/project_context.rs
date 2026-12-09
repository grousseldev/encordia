//! `project_context` on the synthetic contexts of `fixtures/context/`
//! (milestone 13b, spec #570): the tolerance cases of the parsing and the
//! freshness rule.
//!
//! Snapshots fix the parsed values: first run or intended change,
//! `cargo insta review` to accept them.

use std::path::PathBuf;

use chrono::{DateTime, Utc};
use encordia_core::project_context::{
    ContextEntry, freshness, parse_entry, parse_generated, sort_entries, state_body,
};

fn fixture(dir: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/context")
        .join(dir)
}

fn entries(dir: &str) -> Vec<ContextEntry> {
    let mut found: Vec<ContextEntry> = std::fs::read_dir(fixture(dir).join("entries"))
        .unwrap()
        .map(|file| {
            let path = file.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            parse_entry(&name, &std::fs::read_to_string(&path).unwrap())
        })
        .collect();
    sort_entries(&mut found);
    found
}

fn generated(dir: &str) -> Option<DateTime<Utc>> {
    parse_generated(&std::fs::read_to_string(fixture(dir).join("state.md")).unwrap())
}

fn at(text: &str) -> DateTime<Utc> {
    text.parse().unwrap()
}

#[test]
fn a_valid_context_gives_entries_newest_first_with_their_front_matter() {
    insta::assert_yaml_snapshot!(entries("valid"));
}

#[test]
fn an_entry_with_no_front_matter_is_titled_by_its_file_name() {
    insta::assert_yaml_snapshot!(entries("no-front-matter"));
}

#[test]
fn an_unreadable_front_matter_gives_an_entry_flagged_without_front_matter() {
    insta::assert_yaml_snapshot!(entries("unreadable"));
}

#[test]
fn generated_is_read_as_rfc_3339() {
    assert_eq!(generated("valid"), Some(at("2026-03-10T08:30:00Z")));
}

#[test]
fn a_date_alone_is_read_as_midnight_utc() {
    assert_eq!(generated("date-only"), Some(at("2026-03-10T00:00:00Z")));
}

#[test]
fn a_state_without_generated_has_none() {
    assert_eq!(generated("no-front-matter"), None);
    assert_eq!(parse_generated("no front matter at all"), None);
}

#[test]
fn the_state_body_is_the_text_after_the_front_matter() {
    let state = "---\ngenerated: 2026-03-10T08:30:00Z\n---\n# Project state\n\nText.\n";
    assert_eq!(state_body(state), "# Project state\n\nText.\n");
}

#[test]
fn a_state_without_a_readable_front_matter_is_kept_whole() {
    for state in [
        "# Project state\n",
        "---\ngenerated: 2026\n# Project state\n",
        "---\n- a\n- b\n---\n# Project state\n",
        "",
    ] {
        assert_eq!(state_body(state), state);
    }
}

#[test]
fn an_entry_with_a_date_only_in_its_file_name_gets_that_date() {
    let entry = parse_entry("2026-04-02-note.md", "---\nkind: change\n---\nSummary.\n");
    assert_eq!(entry.date.as_deref(), Some("2026-04-02"));
    assert_eq!(entry.title, "Summary.");
}

#[test]
fn freshness_counts_the_workflows_ended_strictly_after_generated() {
    let generated = at("2026-03-10T08:30:00Z");
    let ended = [
        at("2026-03-10T08:29:59Z"),
        at("2026-03-10T08:30:00Z"),
        at("2026-03-10T08:30:01Z"),
        at("2026-03-11T00:00:00Z"),
    ];
    assert_eq!(
        freshness(Some(generated), &ended).workflows_done_since,
        Some(2)
    );
    assert_eq!(
        freshness(Some(generated), &ended[..2]).workflows_done_since,
        Some(0)
    );
    assert_eq!(
        freshness(Some(generated), &[]).workflows_done_since,
        Some(0)
    );
}

#[test]
fn freshness_is_unknown_without_generated() {
    let result = freshness(None, &[at("2026-03-11T00:00:00Z")]);
    assert_eq!(result.generated, None);
    assert_eq!(result.workflows_done_since, None);
}
