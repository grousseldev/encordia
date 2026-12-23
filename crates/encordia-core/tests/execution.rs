//! The rules of a Workflow's execution, on values: which steps can start,
//! the derived Workflow status, and the prompt a step gets (milestone 6a,
//! spec #97).
//!
//! Prompt wording is fixed by insta snapshots: first run or intended
//! change, `cargo insta review` to accept them.

use std::collections::{BTreeMap, HashSet};

use chrono::{DateTime, TimeZone, Utc};
use encordia_core::diff::DiffOverlap;
use encordia_core::execution::{
    ConflictResolutionState, InlinedSkill, ItemDeliverable, PreviousDeliverable, PromptContext,
    ResumeAction, RetryRefusal, StepStatus, StopReason, StoppedFrom, TakeoverRefusal, UnitState,
    UnitWindow, WaitingFor, WorkflowStatus, build_prompt, can_retry, can_take_over,
    conflict_resolution_state, deliverable, diff_overlaps, in_step_terminal, item_order,
    marked_reply_count, other_active_item, ready_items, repeated_deliverable, repeated_step_status,
    resume_action, retry_refusal, startable_steps, strip_front_matter, takeover_refusal,
    unit_state, waiting_for, workflow_status,
};
use encordia_core::workflow::{Item, Step, check};

use StepStatus::{Done, Failed, Pending, Running, Stopped, Waiting};

/// Steps from template text, skills all known.
fn steps_of(text: &str) -> Vec<Step> {
    let skills: HashSet<String> = ["grilling", "tdd"].map(String::from).into();
    check(text, &skills).unwrap().steps
}

/// `a`, then `b` and `c` in parallel, then `d` needing both.
fn diamond() -> Vec<Step> {
    let step = |id: &str, needs: &str| {
        format!(
            "  - id: {id}\n    source: omp\n    model: m\n    effort: low\n    interactive: false\n    prompt: do\n    needs: [{needs}]\n"
        )
    };
    steps_of(&format!(
        "version: 1\nsteps:\n{}{}{}{}",
        step("a", ""),
        step("b", "a"),
        step("c", "a"),
        step("d", "b, c"),
    ))
}

struct Case {
    name: &'static str,
    /// Statuses of a, b, c, d.
    statuses: [StepStatus; 4],
    stop: Option<StopReason>,
    startable: &'static [&'static str],
    status: WorkflowStatus,
}

fn cases() -> Vec<Case> {
    vec![
        Case {
            name: "nothing started: only the root can start",
            statuses: [Pending, Pending, Pending, Pending],
            stop: None,
            startable: &["a"],
            status: WorkflowStatus::Running,
        },
        Case {
            name: "parallel branches both start once their need is done",
            statuses: [Done, Pending, Pending, Pending],
            stop: None,
            startable: &["b", "c"],
            status: WorkflowStatus::Running,
        },
        Case {
            name: "a running step is not started again, its sibling is",
            statuses: [Done, Running, Pending, Pending],
            stop: None,
            startable: &["c"],
            status: WorkflowStatus::Running,
        },
        Case {
            name: "a step waits for every step it needs",
            statuses: [Done, Done, Running, Pending],
            stop: None,
            startable: &[],
            status: WorkflowStatus::Running,
        },
        Case {
            name: "a failure with a branch still running keeps the workflow running",
            statuses: [Done, Failed, Running, Pending],
            stop: None,
            startable: &[],
            status: WorkflowStatus::Running,
        },
        Case {
            name: "a failure with a branch that can still start keeps it running",
            statuses: [Done, Failed, Pending, Pending],
            stop: None,
            startable: &["c"],
            status: WorkflowStatus::Running,
        },
        Case {
            name: "a failure with nothing left to start fails the workflow",
            statuses: [Done, Failed, Done, Pending],
            stop: None,
            startable: &[],
            status: WorkflowStatus::Failed,
        },
        Case {
            name: "a waiting gate beside a running step is waiting",
            statuses: [Done, Waiting, Running, Pending],
            stop: None,
            startable: &[],
            status: WorkflowStatus::Waiting,
        },
        Case {
            name: "a waiting gate blocks the steps that need it",
            statuses: [Waiting, Pending, Pending, Pending],
            stop: None,
            startable: &[],
            status: WorkflowStatus::Waiting,
        },
        Case {
            name: "a stop reason beats everything and starts nothing",
            statuses: [Done, Waiting, Pending, Pending],
            stop: Some(StopReason::User),
            startable: &[],
            status: WorkflowStatus::Stopped,
        },
        Case {
            name: "stopped beats failed",
            statuses: [Done, Failed, Stopped, Pending],
            stop: Some(StopReason::Serve),
            startable: &[],
            status: WorkflowStatus::Stopped,
        },
        Case {
            name: "a stopped step without a stop reason still reads as stopped",
            statuses: [Done, Stopped, Done, Pending],
            stop: None,
            startable: &[],
            status: WorkflowStatus::Stopped,
        },
        Case {
            name: "every step done",
            statuses: [Done, Done, Done, Done],
            stop: None,
            startable: &[],
            status: WorkflowStatus::Done,
        },
    ]
}

#[test]
fn steps_that_can_start_over_the_status_table() {
    let steps = diamond();
    for case in cases() {
        assert_eq!(
            startable_steps(&steps, &case.statuses, case.stop),
            case.startable,
            "{}",
            case.name
        );
    }
}

#[test]
fn workflow_status_over_the_status_table() {
    let steps = diamond();
    for case in cases() {
        assert_eq!(
            workflow_status(&steps, &case.statuses, case.stop, false),
            case.status,
            "{}",
            case.name
        );
    }
}

/// Cancelled wins over every other status: a stop reason, a waiting gate, a
/// running or startable step, a failure, all done (ADR 0021).
#[test]
fn a_cancelled_workflow_is_cancelled_whatever_its_steps_and_stop_reason() {
    let steps = diamond();
    for case in cases() {
        assert_eq!(
            workflow_status(&steps, &case.statuses, case.stop, true),
            WorkflowStatus::Cancelled,
            "{}",
            case.name
        );
    }
}

/// The names the Archive stores (a persisted format, so spelled out here
/// and not derived from the code under test).
#[test]
fn statuses_and_stop_reasons_are_read_back_from_the_names_the_archive_stores() {
    for (status, name) in [
        (Pending, "pending"),
        (Running, "running"),
        (Waiting, "waiting"),
        (Done, "done"),
        (Failed, "failed"),
        (Stopped, "stopped"),
    ] {
        assert_eq!(status.as_str(), name);
        assert_eq!(StepStatus::parse(name), Some(status));
    }
    for (reason, name) in [(StopReason::User, "user"), (StopReason::Serve, "serve")] {
        assert_eq!(reason.as_str(), name);
        assert_eq!(StopReason::parse(name), Some(reason));
    }
    assert_eq!(StepStatus::parse("Done"), None);
    assert_eq!(StopReason::parse(""), None);
}

/// One step `id` with the extra lines, after a first step `spec`.
fn step_text(extra: &str) -> String {
    let extra: String = extra.lines().map(|line| format!("    {line}\n")).collect();
    format!(
        "version: 1\nsteps:\n  - id: spec\n    source: omp\n    model: m\n    effort: low\n    interactive: false\n    prompt: spec it\n  - id: tickets\n    source: omp\n    model: m\n    effort: low\n    interactive: false\n    prompt: split it\n    needs: [spec]\n  - id: implement\n    source: omp\n    model: m\n    effort: low\n    interactive: false\n    prompt: |\n      Implement the tickets.\n      Keep the commits small.\n    needs: [tickets]\n{extra}"
    )
}

fn last_step(extra: &str) -> Step {
    steps_of(&step_text(extra)).pop().unwrap()
}

fn previous(step_id: &str, text: &str) -> PreviousDeliverable {
    PreviousDeliverable {
        step_id: step_id.to_string(),
        text: text.to_string(),
    }
}

/// Skills at `paths`, each holding one line of text.
fn paths(paths: &[&str]) -> Vec<InlinedSkill> {
    paths
        .iter()
        .map(|path| InlinedSkill {
            path: path.to_string(),
            text: format!("Text of the skill at {path}."),
        })
        .collect()
}

fn skill(path: &str, text: &str) -> InlinedSkill {
    InlinedSkill {
        path: path.to_string(),
        text: text.to_string(),
    }
}

#[test]
fn prompt_without_skills_nor_deliverable_description() {
    let step = last_step("deliverables_from: []");
    insta::assert_snapshot!(build_prompt(&step, &PromptContext::default()));
}

#[test]
fn prompt_with_skills() {
    let step = last_step("skills: [grilling, tdd]\ndeliverables_from: []");
    let skills = paths(&[
        ".agents/skills/grilling/SKILL.md",
        ".claude/skills/tdd/SKILL.md",
    ]);
    insta::assert_snapshot!(build_prompt(
        &step,
        &PromptContext {
            skills: skills.to_vec(),
            ..PromptContext::default()
        }
    ));
}

#[test]
fn prompt_with_a_shared_skill_gives_its_absolute_path_in_the_include_cache() {
    let step = last_step("skills: [grilling, tdd]\ndeliverables_from: []");
    let skills = paths(&[
        ".agents/skills/grilling/SKILL.md",
        "/data/encordia/includes/0f3a9c1d5b7e2a64/extractions/0123456789abcdef0123456789abcdef01234567/.agents/skills/review/SKILL.md",
    ]);
    insta::assert_snapshot!(build_prompt(
        &step,
        &PromptContext {
            skills,
            ..PromptContext::default()
        }
    ));
}

#[test]
fn prompt_with_a_deliverable_description() {
    let step = last_step("deliverable: The list of commits made.\ndeliverables_from: []");
    insta::assert_snapshot!(build_prompt(&step, &PromptContext::default()));
}

#[test]
fn prompt_with_several_deliverables_in_the_given_order() {
    let step = last_step("deliverables_from: [spec, tickets]");
    let deliverables = [
        previous("spec", "The spec.\n\nWith two paragraphs."),
        previous("tickets", "- ticket 1\n- ticket 2"),
    ];
    insta::assert_snapshot!(build_prompt(
        &step,
        &PromptContext {
            deliverables: deliverables.to_vec(),
            ..PromptContext::default()
        }
    ));
}

#[test]
fn prompt_with_everything() {
    let step = last_step(
        "skills: [tdd]\ndeliverable: The list of commits made.\ndeliverables_from: [tickets]",
    );
    let skills = paths(&[".agents/skills/tdd/SKILL.md"]);
    let deliverables = [previous("tickets", "- ticket 1")];
    insta::assert_snapshot!(build_prompt(
        &step,
        &PromptContext {
            skills: skills.to_vec(),
            deliverables: deliverables.to_vec(),
            ..PromptContext::default()
        }
    ));
}

/// The last step of `step_text`, made interactive.
fn last_interactive_step(extra: &str) -> Step {
    let text = step_text(extra).replace(
        "interactive: false\n    prompt: |",
        "interactive: true\n    prompt: |",
    );
    steps_of(&text).pop().unwrap()
}

#[test]
fn prompt_of_an_interactive_step_announces_the_deliverable_tags() {
    let step =
        last_interactive_step("deliverable: The list of commits made.\ndeliverables_from: []");
    assert!(step.interactive);
    insta::assert_snapshot!(build_prompt(&step, &PromptContext::default()));
}

#[test]
fn prompt_of_an_interactive_step_with_everything() {
    let step = last_interactive_step(
        "skills: [tdd]\ndeliverable: The list of commits made.\ndeliverables_from: [tickets]",
    );
    let skills = paths(&[".agents/skills/tdd/SKILL.md"]);
    let deliverables = [previous("tickets", "- ticket 1")];
    insta::assert_snapshot!(build_prompt(
        &step,
        &PromptContext {
            skills: skills.to_vec(),
            deliverables: deliverables.to_vec(),
            ..PromptContext::default()
        }
    ));
}

/// An autonomous step and an interactive one.
fn autonomous_and_interactive() -> [(&'static str, Step); 2] {
    [
        ("autonomous", last_step("deliverables_from: []")),
        (
            "interactive",
            last_interactive_step("deliverables_from: []"),
        ),
    ]
}

const ALL_STATUSES: [StepStatus; 6] = [Pending, Running, Waiting, Done, Failed, Stopped];

#[test]
fn what_a_step_waits_for_is_derived_from_how_it_is_driven() {
    for (kind, step) in autonomous_and_interactive() {
        for status in ALL_STATUSES {
            for taken_over in [false, true] {
                let expected = if status != Waiting {
                    None
                } else if step.interactive || taken_over {
                    Some(WaitingFor::User)
                } else {
                    Some(WaitingFor::Gate)
                };
                assert_eq!(
                    waiting_for(&step, status, taken_over),
                    expected,
                    "{kind} step, {status:?}, taken over: {taken_over}"
                );
            }
        }
    }
}

#[test]
fn a_unit_is_in_its_step_terminal_when_interactive_or_taken_over_and_running_or_waiting() {
    // (status, taken over, in its Step terminal) for an autonomous step.
    let autonomous = [
        (Running, false, false),
        (Waiting, false, false), // waiting for its gate
        (Running, true, true),
        (Waiting, true, true), // taken over: waiting for the user
        (Pending, true, false),
        (Done, true, false),
        (Failed, true, false),
        (Stopped, true, false),
        (Pending, false, false),
        (Done, false, false),
        (Failed, false, false),
        (Stopped, false, false),
    ];
    let step = last_step("deliverables_from: []");
    for (status, taken_over, expected) in autonomous {
        assert_eq!(
            in_step_terminal(&step, status, taken_over),
            expected,
            "autonomous step, {status:?}, taken over: {taken_over}"
        );
    }
    // An interactive step, taken over or not.
    let interactive = [
        (Running, true),
        (Waiting, true),
        (Pending, false),
        (Done, false),
        (Failed, false),
        (Stopped, false),
    ];
    let step = last_interactive_step("deliverables_from: []");
    for taken_over in [false, true] {
        for (status, expected) in interactive {
            assert_eq!(
                in_step_terminal(&step, status, taken_over),
                expected,
                "interactive step, {status:?}, taken over: {taken_over}"
            );
        }
    }
}

#[test]
fn a_step_can_be_taken_over_only_when_autonomous_failed_or_gated_with_a_session_and_not_stopped() {
    for (kind, step) in autonomous_and_interactive() {
        for status in ALL_STATUSES {
            for taken_over in [false, true] {
                for has_session in [false, true] {
                    for stop in [None, Some(StopReason::User), Some(StopReason::Serve)] {
                        let expected = kind == "autonomous"
                            && !taken_over
                            && has_session
                            && stop.is_none()
                            && matches!(status, Failed | Waiting);
                        assert_eq!(
                            can_take_over(&step, status, taken_over, has_session, stop, false),
                            expected,
                            "{kind} step, {status:?}, taken over: {taken_over}, \
                             session: {has_session}, stop: {stop:?}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn a_step_of_a_cancelled_workflow_can_never_be_taken_over() {
    for (kind, step) in autonomous_and_interactive() {
        for status in ALL_STATUSES {
            for taken_over in [false, true] {
                for has_session in [false, true] {
                    for stop in [None, Some(StopReason::User)] {
                        assert!(
                            !can_take_over(&step, status, taken_over, has_session, stop, true),
                            "{kind} step, {status:?}, taken over: {taken_over}, \
                             session: {has_session}, stop: {stop:?}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn a_refused_takeover_says_the_first_reason_stop_then_interactive_taken_over_status_session() {
    let [(_, autonomous), (_, interactive)] = autonomous_and_interactive();
    let stop = Some(StopReason::User);
    let cases = [
        // Everything is wrong at once: the stop comes first.
        (
            &interactive,
            Done,
            true,
            false,
            stop,
            Some(TakeoverRefusal::Stopped),
        ),
        (
            &interactive,
            Done,
            true,
            false,
            None,
            Some(TakeoverRefusal::Interactive),
        ),
        (
            &autonomous,
            Done,
            true,
            false,
            None,
            Some(TakeoverRefusal::AlreadyTakenOver),
        ),
        (
            &autonomous,
            Done,
            false,
            false,
            None,
            Some(TakeoverRefusal::Status(Done)),
        ),
        (
            &autonomous,
            Running,
            false,
            true,
            None,
            Some(TakeoverRefusal::Status(Running)),
        ),
        (
            &autonomous,
            Failed,
            false,
            false,
            None,
            Some(TakeoverRefusal::NoSession),
        ),
        (&autonomous, Failed, false, true, None, None),
        (&autonomous, Waiting, false, true, None, None),
    ];
    for (step, status, taken_over, has_session, stop, expected) in cases {
        assert_eq!(
            takeover_refusal(step, status, taken_over, has_session, stop, false),
            expected,
            "interactive: {}, {status:?}, taken over: {taken_over}, session: {has_session}, \
             stop: {stop:?}",
            step.interactive
        );
    }
}

/// The Cancel comes before every other reason, the stop included: a
/// cancelled Workflow that was stopped also has a stop reason.
#[test]
fn a_refused_takeover_of_a_cancelled_workflow_says_cancelled_before_every_other_reason() {
    let [(_, autonomous), (_, interactive)] = autonomous_and_interactive();
    for (step, status, taken_over, has_session, stop) in [
        (&interactive, Done, true, false, Some(StopReason::User)),
        (&interactive, Done, true, false, None),
        (&autonomous, Done, true, false, None),
        (&autonomous, Running, false, true, None),
        (&autonomous, Failed, false, false, None),
        (&autonomous, Failed, false, true, None),
        (&autonomous, Waiting, false, true, Some(StopReason::Serve)),
    ] {
        assert_eq!(
            takeover_refusal(step, status, taken_over, has_session, stop, true),
            Some(TakeoverRefusal::Cancelled),
            "interactive: {}, {status:?}, taken over: {taken_over}, session: {has_session}, \
             stop: {stop:?}",
            step.interactive
        );
    }
}

#[test]
fn a_waiting_interactive_step_makes_the_workflow_waiting() {
    let text = "version: 1\nsteps:\n  - id: talk\n    source: omp\n    model: m\n    effort: low\n    interactive: true\n    prompt: talk\n  - id: after\n    source: omp\n    model: m\n    effort: low\n    interactive: false\n    prompt: go\n    needs: [talk]\n";
    let steps = steps_of(text);
    assert_eq!(
        workflow_status(&steps, &[Waiting, Pending], None, false),
        WorkflowStatus::Waiting
    );
    assert!(startable_steps(&steps, &[Waiting, Pending], None).is_empty());
}

/// Takeover of a failed step: the step goes `failed` → `waiting`, and the
/// failed Workflow is `waiting` again until the step is ended.
#[test]
fn a_failed_workflow_is_waiting_again_when_its_failed_step_is_taken_over() {
    let steps = diamond();
    assert_eq!(
        workflow_status(&steps, &[Done, Failed, Done, Pending], None, false),
        WorkflowStatus::Failed
    );
    assert_eq!(
        workflow_status(&steps, &[Done, Waiting, Done, Pending], None, false),
        WorkflowStatus::Waiting
    );
}

// Repeated steps, Retry and Resume (milestone 6c, spec #123).

fn item(id: &str, needs: &[&str]) -> Item {
    Item {
        id: id.to_string(),
        needs: needs.iter().map(|need| need.to_string()).collect(),
        prompt: format!("Do {id}."),
    }
}

fn ids(ids: &[&str]) -> Vec<String> {
    ids.iter().map(|id| id.to_string()).collect()
}

#[test]
fn items_run_in_an_order_their_needs_allow_line_order_breaking_ties() {
    let cases = [
        (
            "no needs: line order",
            vec![item("a", &[]), item("b", &[]), item("c", &[])],
            vec!["a", "b", "c"],
        ),
        (
            "a need later in the list runs first, the others keep their line order",
            vec![item("a", &["c"]), item("b", &[]), item("c", &[])],
            vec!["b", "c", "a"],
        ),
        (
            "an item whose need is done is ready again in its line position",
            vec![item("a", &["b"]), item("b", &[]), item("c", &[])],
            vec!["b", "a", "c"],
        ),
        (
            "a chain against the line order",
            vec![item("a", &["b"]), item("b", &["c"]), item("c", &[])],
            vec!["c", "b", "a"],
        ),
        (
            "several needs",
            vec![item("a", &["c", "b"]), item("b", &[]), item("c", &["b"])],
            vec!["b", "c", "a"],
        ),
        ("no item", vec![], vec![]),
    ];
    for (name, items, expected) in cases {
        assert_eq!(item_order(&items), ids(&expected), "{name}");
    }
}

#[test]
fn item_order_never_loses_an_item_even_on_a_list_check_items_would_refuse() {
    // A cycle and an unknown need: the engine only freezes valid lists, but
    // the order must still hold every item once.
    let items = [item("a", &["b"]), item("b", &["a"]), item("c", &["nope"])];
    let mut order = item_order(&items);
    order.sort();
    assert_eq!(order, ids(&["a", "b", "c"]));
}

#[test]
fn the_items_ready_to_start_are_the_pending_ones_whose_needs_are_done_in_run_order() {
    let items = [item("a", &["c"]), item("b", &[]), item("c", &[])];
    // Statuses follow the items' order in the list: a, b, c. Run order: b, c, a.
    // (name, statuses, one at a time, in parallel)
    let cases = [
        (
            "nothing started: a needs c",
            [Pending, Pending, Pending],
            vec!["b"],
            vec!["b", "c"],
        ),
        ("b done", [Pending, Done, Pending], vec!["c"], vec!["c"]),
        (
            "c done: both b and a are ready",
            [Pending, Pending, Done],
            vec!["b"],
            vec!["b", "a"],
        ),
        ("b and c done", [Pending, Done, Done], vec!["a"], vec!["a"]),
        ("all done", [Done, Done, Done], vec![], vec![]),
        (
            "one running",
            [Pending, Running, Pending],
            vec![],
            vec!["c"],
        ),
        ("one waiting", [Pending, Done, Waiting], vec![], vec![]),
        ("one stopped", [Pending, Done, Stopped], vec![], vec![]),
        (
            "a failed item does not count as active: the independent one is ready",
            [Pending, Failed, Pending],
            vec!["c"],
            vec!["c"],
        ),
        (
            "an item that needs the failed one is not ready",
            [Pending, Pending, Failed],
            vec!["b"],
            vec!["b"],
        ),
        (
            "nothing independent is left after the failure",
            [Pending, Done, Failed],
            vec![],
            vec![],
        ),
    ];
    for (name, statuses, one_at_a_time, in_parallel) in cases {
        assert_eq!(
            ready_items(&items, &statuses, false),
            ids(&one_at_a_time),
            "one at a time: {name}"
        );
        assert_eq!(
            ready_items(&items, &statuses, true),
            ids(&in_parallel),
            "in parallel: {name}"
        );
    }
}

#[test]
fn a_one_at_a_time_step_names_the_other_item_that_is_active() {
    let items = [item("a", &[]), item("b", &[]), item("c", &[])];
    // (name, statuses of a, b, c, the item asked about, one at a time)
    let cases = [
        ("nothing else active", [Failed, Done, Pending], "a", None),
        ("another runs", [Failed, Running, Pending], "a", Some("b")),
        ("another waits", [Failed, Done, Waiting], "a", Some("c")),
        (
            "another is stopped",
            [Failed, Stopped, Done],
            "a",
            Some("b"),
        ),
        (
            "a failed one is not active",
            [Failed, Failed, Done],
            "a",
            None,
        ),
        (
            "the item itself is not another",
            [Waiting, Done, Pending],
            "a",
            None,
        ),
    ];
    for (name, statuses, asked, expected) in cases {
        assert_eq!(
            other_active_item(&items, &statuses, false, asked),
            expected.map(str::to_string),
            "one at a time: {name}"
        );
        assert_eq!(
            other_active_item(&items, &statuses, true, asked),
            None,
            "in parallel: {name}"
        );
    }
}

#[test]
fn a_repeated_step_follows_its_items() {
    let free = [item("a", &[]), item("b", &[]), item("c", &[])];
    let chain = [item("a", &[]), item("b", &["a"]), item("c", &["b"])];
    let cases = [
        ("no item", &[][..], vec![], Pending),
        (
            "none started: the first can start",
            &free[..],
            vec![Pending, Pending, Pending],
            Running,
        ),
        ("all done", &free[..], vec![Done, Done, Done], Done),
        (
            "between two items",
            &free[..],
            vec![Done, Pending, Pending],
            Running,
        ),
        (
            "one running",
            &free[..],
            vec![Done, Running, Pending],
            Running,
        ),
        (
            "one waiting for its gate or the user",
            &free[..],
            vec![Done, Waiting, Pending],
            Waiting,
        ),
        (
            "waiting comes before running",
            &free[..],
            vec![Running, Waiting, Pending],
            Waiting,
        ),
        (
            "waiting comes before failed",
            &free[..],
            vec![Failed, Waiting, Done],
            Waiting,
        ),
        (
            "a failed item with an independent one left: still running",
            &free[..],
            vec![Done, Failed, Pending],
            Running,
        ),
        (
            "a failed item and a running one",
            &free[..],
            vec![Failed, Running, Done],
            Running,
        ),
        (
            "a failed item and nothing left to start",
            &free[..],
            vec![Done, Failed, Done],
            Failed,
        ),
        (
            "the items that need the failed one cannot start",
            &chain[..],
            vec![Done, Failed, Pending],
            Failed,
        ),
        (
            "the last one failed",
            &chain[..],
            vec![Done, Done, Failed],
            Failed,
        ),
        (
            "stopped, the items that need it cannot start",
            &chain[..],
            vec![Done, Stopped, Pending],
            Stopped,
        ),
        (
            "stopped comes before failed",
            &free[..],
            vec![Stopped, Failed, Done],
            Stopped,
        ),
        (
            "a running item comes before stopped and failed",
            &free[..],
            vec![Stopped, Failed, Running],
            Running,
        ),
        (
            "an item that can never start",
            &[item("a", &["ghost"])][..],
            vec![Pending],
            Pending,
        ),
    ];
    for (name, items, statuses, expected) in cases {
        assert_eq!(repeated_step_status(items, &statuses), expected, "{name}");
    }
}

#[test]
fn a_step_is_retried_only_when_failed_in_a_workflow_without_a_stop_reason() {
    let cases = [
        (Failed, None, None),
        (Failed, Some(StopReason::User), Some(RetryRefusal::Stopped)),
        (Failed, Some(StopReason::Serve), Some(RetryRefusal::Stopped)),
        // The stop comes first, as for a takeover.
        (Done, Some(StopReason::User), Some(RetryRefusal::Stopped)),
        (Stopped, Some(StopReason::User), Some(RetryRefusal::Stopped)),
        (Pending, None, Some(RetryRefusal::Status(Pending))),
        (Running, None, Some(RetryRefusal::Status(Running))),
        (Waiting, None, Some(RetryRefusal::Status(Waiting))),
        (Done, None, Some(RetryRefusal::Status(Done))),
        (Stopped, None, Some(RetryRefusal::Status(Stopped))),
    ];
    for (status, stop, expected) in cases {
        assert_eq!(
            retry_refusal(status, stop, false),
            expected,
            "{status:?}, {stop:?}"
        );
        assert_eq!(
            can_retry(status, stop, false),
            expected.is_none(),
            "{status:?}, {stop:?}"
        );
    }
}

/// The Cancel comes before the stop and before every per-step refusal.
#[test]
fn a_step_of_a_cancelled_workflow_is_never_retried_and_the_refusal_says_cancelled_first() {
    for status in ALL_STATUSES {
        for stop in [None, Some(StopReason::User), Some(StopReason::Serve)] {
            assert_eq!(
                retry_refusal(status, stop, true),
                Some(RetryRefusal::Cancelled),
                "{status:?}, {stop:?}"
            );
            assert!(!can_retry(status, stop, true), "{status:?}, {stop:?}");
        }
    }
}

#[test]
fn a_stopped_step_resumes_as_the_stop_found_it() {
    let [(_, autonomous), (_, interactive)] = autonomous_and_interactive();
    let cases = [
        // (step, stopped_from, taken_over, has_session, expected)
        (
            &autonomous,
            Some(StoppedFrom::Waiting),
            false,
            true,
            ResumeAction::WaitForGate,
        ),
        (
            &autonomous,
            Some(StoppedFrom::Running),
            false,
            true,
            ResumeAction::RunAgain,
        ),
        (
            &autonomous,
            Some(StoppedFrom::Running),
            false,
            false,
            ResumeAction::RunAgain,
        ),
        // Stopped before schema v6: nothing recorded.
        (&autonomous, None, false, true, ResumeAction::RunAgain),
        (&autonomous, None, false, false, ResumeAction::RunAgain),
        // Taken over: waits for the user on its session.
        (
            &autonomous,
            Some(StoppedFrom::Waiting),
            true,
            true,
            ResumeAction::ReopenTerminal,
        ),
        (&autonomous, None, true, true, ResumeAction::ReopenTerminal),
        // Interactive: the Terminal comes back on its session, or opens fresh.
        (
            &interactive,
            Some(StoppedFrom::Waiting),
            false,
            true,
            ResumeAction::ReopenTerminal,
        ),
        (
            &interactive,
            Some(StoppedFrom::Running),
            false,
            true,
            ResumeAction::ReopenTerminal,
        ),
        (
            &interactive,
            None,
            false,
            true,
            ResumeAction::ReopenTerminal,
        ),
        (
            &interactive,
            Some(StoppedFrom::Waiting),
            false,
            false,
            ResumeAction::OpenTerminal,
        ),
        (&interactive, None, false, false, ResumeAction::OpenTerminal),
        (
            &autonomous,
            Some(StoppedFrom::Waiting),
            true,
            false,
            ResumeAction::OpenTerminal,
        ),
        // Stopped while its agent worked (`running`): the user's Terminal
        // still comes first, whatever `stopped_from` says.
        (
            &interactive,
            Some(StoppedFrom::Running),
            false,
            false,
            ResumeAction::OpenTerminal,
        ),
        (
            &autonomous,
            Some(StoppedFrom::Running),
            true,
            true,
            ResumeAction::ReopenTerminal,
        ),
        (
            &autonomous,
            Some(StoppedFrom::Running),
            true,
            false,
            ResumeAction::OpenTerminal,
        ),
    ];
    for (step, stopped_from, taken_over, has_session, expected) in cases {
        assert_eq!(
            resume_action(step, stopped_from, taken_over, has_session, false),
            expected,
            "interactive: {}, {stopped_from:?}, taken over: {taken_over}, session: {has_session}",
            step.interactive
        );
    }
}

/// ADR 0028: an item stopped while its session resolved a merge conflict
/// merges again in its kept worktree instead of running again from scratch.
#[test]
fn an_autonomous_item_stopped_during_its_conflict_resolution_merges_again() {
    let [(_, autonomous), (_, interactive)] = autonomous_and_interactive();
    let cases = [
        // (step, stopped_from, taken_over, has_conflict, expected)
        (
            &autonomous,
            Some(StoppedFrom::Running),
            false,
            true,
            ResumeAction::MergeAgain,
        ),
        // No conflict recorded: it runs again, as before.
        (
            &autonomous,
            Some(StoppedFrom::Running),
            false,
            false,
            ResumeAction::RunAgain,
        ),
        // The recorded conflict of a stop before schema v6 cannot exist, and
        // one stopped from its gate waits for it again.
        (&autonomous, None, false, true, ResumeAction::RunAgain),
        (
            &autonomous,
            Some(StoppedFrom::Waiting),
            false,
            true,
            ResumeAction::WaitForGate,
        ),
        // A user holds it: the Terminal comes back, whatever the conflict.
        (
            &autonomous,
            Some(StoppedFrom::Running),
            true,
            true,
            ResumeAction::ReopenTerminal,
        ),
        (
            &interactive,
            Some(StoppedFrom::Running),
            false,
            true,
            ResumeAction::ReopenTerminal,
        ),
    ];
    for (step, stopped_from, taken_over, has_conflict, expected) in cases {
        assert_eq!(
            resume_action(step, stopped_from, taken_over, true, has_conflict),
            expected,
            "interactive: {}, {stopped_from:?}, taken over: {taken_over}, conflict: {has_conflict}",
            step.interactive
        );
    }
}

#[test]
fn stopped_from_is_stored_under_its_status_name_and_nothing_else_parses() {
    assert_eq!(StoppedFrom::Running.as_str(), "running");
    assert_eq!(StoppedFrom::Waiting.as_str(), "waiting");
    for from in [StoppedFrom::Running, StoppedFrom::Waiting] {
        assert_eq!(StoppedFrom::parse(from.as_str()), Some(from));
    }
    assert_eq!(StoppedFrom::parse("pending"), None);
    assert_eq!(StoppedFrom::parse(""), None);
}
#[test]
fn prompt_of_a_step_another_step_repeats_over_gets_the_items_format() {
    let step = last_step("deliverable: One item per ticket.\ndeliverables_from: [spec]");
    let deliverables = [previous("spec", "The spec.")];
    insta::assert_snapshot!(build_prompt(
        &step,
        &PromptContext {
            deliverables: deliverables.to_vec(),
            upstream: true,
            ..PromptContext::default()
        }
    ));
}

#[test]
fn prompt_of_an_interactive_step_repeated_over_says_the_items_block_goes_inside_the_deliverable() {
    let step = last_interactive_step("deliverable: One item per ticket.\ndeliverables_from: []");
    insta::assert_snapshot!(build_prompt(
        &step,
        &PromptContext {
            upstream: true,
            ..PromptContext::default()
        }
    ));
}

#[test]
fn prompt_of_an_item_ends_with_its_own_section_verbatim() {
    let step = last_step(
        "skills: [tdd]\ndeliverable: The list of commits made.\ndeliverables_from: [tickets]",
    );
    let skills = paths(&[".agents/skills/tdd/SKILL.md"]);
    let deliverables = [previous("tickets", "- t1\n- t2")];
    let item = Item {
        id: "t2".to_string(),
        needs: ids(&["t1"]),
        prompt: "Implement ticket #2.\n\nKeep `## Headings` as they are.\n".to_string(),
    };
    insta::assert_snapshot!(build_prompt(
        &step,
        &PromptContext {
            skills: skills.to_vec(),
            deliverables: deliverables.to_vec(),
            item: Some(item.clone()),
            ..PromptContext::default()
        }
    ));
}

#[test]
fn prompt_of_an_item_of_a_parallel_step_has_the_worktree_instruction_just_before_its_own_section() {
    let step = last_step("deliverable: The list of commits made.\ndeliverables_from: [tickets]");
    let deliverables = [previous("tickets", "- t1\n- t2")];
    let item = Item {
        id: "t2".to_string(),
        needs: ids(&["t1"]),
        prompt: "Implement ticket #2.".to_string(),
    };
    insta::assert_snapshot!(build_prompt(
        &step,
        &PromptContext {
            deliverables: deliverables.to_vec(),
            item: Some(item.clone()),
            branch: Some("encordia/7/t2".to_string()),
            ..PromptContext::default()
        }
    ));
}

#[test]
fn the_deliverable_of_a_repeated_step_holds_each_item_under_its_heading_in_run_order() {
    let deliverables = [
        ItemDeliverable {
            item_id: "t2".to_string(),
            text: "Done t2.\n\nTwo paragraphs.".to_string(),
        },
        ItemDeliverable {
            item_id: "t1".to_string(),
            text: "Done t1.\n".to_string(),
        },
        ItemDeliverable {
            item_id: "t3".to_string(),
            text: String::new(),
        },
    ];
    insta::assert_snapshot!(repeated_deliverable(&deliverables));
}

/// A step that asks for an input, whose own prompt is `prompt`.
fn step_asking_for_input(prompt: &str, extra: &str) -> Step {
    let mut step = last_step(&format!("input: The feature idea\n{extra}"));
    step.prompt = prompt.to_string();
    step
}

#[test]
fn input_without_a_placeholder_is_the_first_section_after_the_step_notes() {
    let step = step_asking_for_input(
        "Refine the idea.\n",
        "skills: [tdd]\ndeliverable: The refined idea.\ndeliverables_from: []",
    );
    let skills = paths(&[".agents/skills/tdd/SKILL.md"]);
    insta::assert_snapshot!(build_prompt(
        &step,
        &PromptContext {
            skills: skills.to_vec(),
            input: Some(
                "Add a dark mode.\n\n## Not a heading of ours\n  indented, kept".to_string()
            ),
            ..PromptContext::default()
        }
    ));
}

#[test]
fn input_section_comes_before_the_previous_deliverables_and_the_item() {
    let step = step_asking_for_input("Implement.", "deliverables_from: [tickets]");
    let deliverables = [previous("tickets", "- t1\n- t2")];
    let item = Item {
        id: "t2".to_string(),
        needs: ids(&["t1"]),
        prompt: "Implement ticket #2.".to_string(),
    };
    insta::assert_snapshot!(build_prompt(
        &step,
        &PromptContext {
            deliverables: deliverables.to_vec(),
            item: Some(item.clone()),
            input: Some("Be quick.".to_string()),
            ..PromptContext::default()
        }
    ));
}

#[test]
fn input_section_comes_after_the_items_format_of_an_upstream_step() {
    let step = step_asking_for_input("Split the work.", "deliverables_from: [spec]");
    let deliverables = [previous("spec", "The spec.")];
    insta::assert_snapshot!(build_prompt(
        &step,
        &PromptContext {
            deliverables: deliverables.to_vec(),
            upstream: true,
            input: Some("Small tickets.".to_string()),
            ..PromptContext::default()
        }
    ));
}

#[test]
fn input_section_of_an_interactive_step_comes_after_its_notes() {
    let text = step_text("input: The feature idea\ndeliverables_from: []").replace(
        "interactive: false\n    prompt: |",
        "interactive: true\n    prompt: |",
    );
    let step = steps_of(&text).pop().unwrap();
    insta::assert_snapshot!(build_prompt(
        &step,
        &PromptContext {
            upstream: true,
            input: Some("Add a dark mode.".to_string()),
            ..PromptContext::default()
        }
    ));
}

#[test]
fn every_placeholder_is_replaced_and_no_input_section_is_added() {
    let step = step_asking_for_input(
        "Grill me on {{input}}.\nAgain, {{input}}, then {{input}}{{input}}.",
        "deliverables_from: [tickets]",
    );
    let deliverables = [previous("tickets", "- t1")];
    insta::assert_snapshot!(build_prompt(
        &step,
        &PromptContext {
            deliverables: deliverables.to_vec(),
            input: Some("a dark mode".to_string()),
            ..PromptContext::default()
        }
    ));
}

#[test]
fn spaced_placeholders_are_replaced_and_other_names_are_left_as_written() {
    let step = step_asking_for_input(
        "Idea: {{ input }} / {{\tinput\t}}\nKeep {{other}}, {{Input}} and {{ input\n}} as they are.",
        "deliverables_from: []",
    );
    insta::assert_snapshot!(build_prompt(
        &step,
        &PromptContext {
            input: Some("a dark mode".to_string()),
            ..PromptContext::default()
        }
    ));
}

#[test]
fn the_inserted_text_is_not_scanned_again() {
    let step = step_asking_for_input("Idea: {{input}} and {{input}}.", "deliverables_from: []");
    insta::assert_snapshot!(build_prompt(
        &step,
        &PromptContext {
            input: Some("use {{input}} literally".to_string()),
            ..PromptContext::default()
        }
    ));
}

#[test]
fn the_text_of_the_input_section_is_not_scanned_either() {
    let step = step_asking_for_input("Refine the idea.", "deliverables_from: []");
    insta::assert_snapshot!(build_prompt(
        &step,
        &PromptContext {
            input: Some("use {{input}} literally".to_string()),
            ..PromptContext::default()
        }
    ));
}

#[test]
fn a_placeholder_in_a_previous_deliverable_or_an_item_prompt_is_not_replaced() {
    let step = step_asking_for_input("Idea: {{input}}.", "deliverables_from: [tickets]");
    let deliverables = [previous("tickets", "Echo {{input}} and {{ input }}.")];
    let item = Item {
        id: "t1".to_string(),
        needs: Vec::new(),
        prompt: "Item says {{input}}.".to_string(),
    };
    insta::assert_snapshot!(build_prompt(
        &step,
        &PromptContext {
            deliverables: deliverables.to_vec(),
            item: Some(item.clone()),
            input: Some("a dark mode".to_string()),
            ..PromptContext::default()
        }
    ));
}

#[test]
fn a_placeholder_in_a_previous_deliverable_does_not_stop_the_input_section() {
    let step = step_asking_for_input("Refine the idea.", "deliverables_from: [tickets]");
    let deliverables = [previous("tickets", "Echo {{input}}.")];
    insta::assert_snapshot!(build_prompt(
        &step,
        &PromptContext {
            deliverables: deliverables.to_vec(),
            input: Some("a dark mode".to_string()),
            ..PromptContext::default()
        }
    ));
}

#[test]
fn without_a_text_the_prompt_is_unchanged_even_with_a_placeholder() {
    let step = step_asking_for_input("Idea: {{input}}.", "deliverables_from: []");
    insta::assert_snapshot!(build_prompt(&step, &PromptContext::default()));
}

fn texts(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(id, text)| (id.to_string(), text.to_string()))
        .collect()
}

fn step_with_prompt(prompt: &str, extra: &str) -> Step {
    let mut step = last_step(extra);
    step.prompt = prompt.to_string();
    step
}

/// The step's own prompt as the session reads it: the first paragraph after
/// the deliverable note encordia adds.
fn own_prompt(built: &str) -> &str {
    let (_, after) = built
        .split_once(" is handed to the steps that come next.\n\n")
        .unwrap();
    after.split("\n\n").next().unwrap()
}

#[test]
fn several_workflow_inputs_are_replaced_and_one_used_twice_each_time() {
    let step = step_with_prompt(
        "Start from {{branch}} to build {{idea}}.\nAgain {{ branch }} and {{\tidea\t}}.",
        "deliverables_from: []",
    );
    let inputs = texts(&[("branch", "release/2"), ("idea", "a dark mode")]);
    let built = build_prompt(
        &step,
        &PromptContext {
            workflow_inputs: inputs.clone(),
            ..PromptContext::default()
        },
    );
    assert_eq!(
        own_prompt(&built),
        "Start from release/2 to build a dark mode.\nAgain release/2 and a dark mode."
    );
}

#[test]
fn a_workflow_input_text_holding_a_placeholder_is_inserted_as_written() {
    let step = step_with_prompt(
        "Branch {{branch}}, idea {{idea}}, input {{input}}.",
        "input: The feature idea\ndeliverables_from: []",
    );
    let inputs = texts(&[("branch", "{{idea}} and {{input}}"), ("idea", "{{branch}}")]);
    let built = build_prompt(
        &step,
        &PromptContext {
            input: Some("{{branch}}".to_string()),
            workflow_inputs: inputs.clone(),
            ..PromptContext::default()
        },
    );
    assert_eq!(
        own_prompt(&built),
        "Branch {{idea}} and {{input}}, idea {{branch}}, input {{branch}}."
    );
}

#[test]
fn workflow_inputs_and_the_step_input_share_one_prompt_without_an_input_section() {
    let step = step_with_prompt(
        "Build {{idea}} on {{branch}}, noting {{input}}.",
        "input: Any constraint\ndeliverables_from: []",
    );
    let inputs = texts(&[("branch", "main"), ("idea", "a dark mode")]);
    let built = build_prompt(
        &step,
        &PromptContext {
            input: Some("be quick".to_string()),
            workflow_inputs: inputs.clone(),
            ..PromptContext::default()
        },
    );
    assert_eq!(
        own_prompt(&built),
        "Build a dark mode on main, noting be quick."
    );
    assert!(!built.contains("## Input"));
}

#[test]
fn a_workflow_input_adds_no_section_and_the_input_section_depends_on_input_alone() {
    let inputs = texts(&[("branch", "main")]);

    let without_step_input = step_with_prompt("Start from {{branch}}.", "deliverables_from: []");
    let built = build_prompt(
        &without_step_input,
        &PromptContext {
            workflow_inputs: inputs.clone(),
            ..PromptContext::default()
        },
    );
    assert!(!built.contains("## Input"));
    assert!(own_prompt(&built).starts_with("Start from main."));

    // A prompt using {{branch}} but not {{input}} still gets the section.
    let with_step_input = step_with_prompt(
        "Start from {{branch}}.",
        "input: Any constraint\ndeliverables_from: []",
    );
    let built = build_prompt(
        &with_step_input,
        &PromptContext {
            input: Some("be quick".to_string()),
            workflow_inputs: inputs.clone(),
            ..PromptContext::default()
        },
    );
    assert!(own_prompt(&built).starts_with("Start from main."));
    assert!(built.contains("\n\n## Input\n\nbe quick"));
}

#[test]
fn only_the_step_prompt_is_substituted() {
    let step = step_with_prompt(
        "Start from {{branch}}.",
        "deliverable: Report on {{branch}}.\nskills: [tdd]\ndeliverables_from: [tickets]",
    );
    let deliverables = [previous("tickets", "Echo {{branch}}.")];
    let item = Item {
        id: "t1".to_string(),
        needs: Vec::new(),
        prompt: "Item says {{branch}}.".to_string(),
    };
    let skills = paths(&[".agents/skills/{{branch}}/SKILL.md"]);
    let built = build_prompt(
        &step,
        &PromptContext {
            skills: skills.to_vec(),
            deliverables: deliverables.to_vec(),
            item: Some(item.clone()),
            workflow_inputs: texts(&[("branch", "main")]),
            ..PromptContext::default()
        },
    );
    assert!(own_prompt(&built).starts_with("Start from main."));
    assert!(built.contains("Report on {{branch}}."));
    assert!(built.contains("`.agents/skills/{{branch}}/SKILL.md`"));
    assert!(built.contains("Echo {{branch}}."));
    assert!(built.contains("Item says {{branch}}."));
    // The skill heading, the skill text, the description, the deliverable and the item.
    assert_eq!(built.matches("{{branch}}").count(), 5);
}

#[test]
fn a_placeholder_with_no_text_is_left_as_written() {
    let step = step_with_prompt(
        "Start from {{branch}} for {{idea}} ({{ other }}).",
        "deliverables_from: []",
    );
    let built = build_prompt(
        &step,
        &PromptContext {
            workflow_inputs: texts(&[("idea", "a dark mode")]),
            ..PromptContext::default()
        },
    );
    assert_eq!(
        own_prompt(&built),
        "Start from {{branch}} for a dark mode ({{ other }})."
    );
}

fn replies(texts: &[&str]) -> Vec<String> {
    texts.iter().map(|text| text.to_string()).collect()
}

#[test]
fn the_deliverable_is_what_a_reply_holds_between_the_tags() {
    let replies = replies(&["Here is the plan.\n<deliverable>\nThe plan.\n</deliverable>\nBye."]);
    assert_eq!(deliverable(&replies), Some("The plan.".to_string()));
}

#[test]
fn without_a_marked_reply_there_is_no_deliverable() {
    assert_eq!(deliverable(&replies(&["Just chatting.", "More."])), None);
    assert_eq!(deliverable(&[]), None);
}

#[test]
fn a_tag_counts_only_alone_on_its_line_spaces_and_tabs_ignored() {
    let spaced = replies(&["  <deliverable>\t\nThe plan.\n\t</deliverable>  "]);
    assert_eq!(deliverable(&spaced), Some("The plan.".to_string()));

    let inline = replies_of_inline();
    assert_eq!(deliverable(&inline), None);

    // Only spaces and tabs are ignored: a non-breaking space or another
    // blank is part of the line, so the tag is not alone on it.
    let other_blanks = replies(&[
        "\u{a0}<deliverable>\nThe plan.\n</deliverable>",
        "<deliverable>\nThe plan.\n</deliverable>\u{3000}",
    ]);
    assert_eq!(deliverable(&other_blanks), None);
}

fn replies_of_inline() -> Vec<String> {
    replies(&[
        "Wrap it in <deliverable> and </deliverable> please.",
        "<deliverable>The plan.</deliverable>",
        "see <deliverable>\nThe plan.\n</deliverable> here",
    ])
}

#[test]
fn the_tags_are_matched_in_exact_lowercase_only() {
    let replies = replies(&[
        "<Deliverable>\nThe plan.\n</Deliverable>",
        "<DELIVERABLE>\nThe plan.\n</DELIVERABLE>",
        "```deliverable\nThe plan.\n```",
    ]);
    assert_eq!(deliverable(&replies), None);
}

#[test]
fn the_content_keeps_its_indentation_without_its_edge_blank_lines() {
    let replies =
        replies(&["<deliverable>\n\n  \n# Plan\n\n    indented\n- item\n\n \t\n</deliverable>"]);
    assert_eq!(
        deliverable(&replies),
        Some("# Plan\n\n    indented\n- item".to_string())
    );
}

#[test]
fn the_first_opening_and_the_last_closing_after_it_delimit_the_content() {
    let replies = replies(&[
        "<deliverable>\nTo close a deliverable, write:\n</deliverable>\nthen go on.\n</deliverable>\nAfter.",
    ]);
    assert_eq!(
        deliverable(&replies),
        Some("To close a deliverable, write:\n</deliverable>\nthen go on.".to_string())
    );

    let twice = self::replies(&[
        "<deliverable>\nOne.\n</deliverable>\n<deliverable>\nTwo.\n</deliverable>",
    ]);
    assert_eq!(
        deliverable(&twice),
        Some("One.\n</deliverable>\n<deliverable>\nTwo.".to_string())
    );
}

#[test]
fn an_opening_without_a_closing_after_it_holds_no_deliverable() {
    let replies = replies(&["</deliverable>\n<deliverable>\nCut off"]);
    assert_eq!(deliverable(&replies), None);
}

#[test]
fn a_blank_content_holds_no_deliverable() {
    let replies = replies(&[
        "<deliverable>\n\n \t\n</deliverable>",
        "<deliverable>\n</deliverable>",
    ]);
    assert_eq!(deliverable(&replies), None);
}

#[test]
fn an_unclosed_or_blank_reply_falls_back_on_the_previous_marked_reply() {
    let replies = replies(&[
        "<deliverable>\nFirst.\n</deliverable>",
        "<deliverable>\nCut off",
        "<deliverable>\n\n</deliverable>",
    ]);
    assert_eq!(deliverable(&replies), Some("First.".to_string()));
}

#[test]
fn a_marked_reply_followed_by_unmarked_replies_stays_the_deliverable() {
    let replies = replies(&[
        "<deliverable>\nThe plan.\n</deliverable>",
        "Anything else?",
        "Still there.",
    ]);
    assert_eq!(deliverable(&replies), Some("The plan.".to_string()));
}

#[test]
fn a_newer_marked_reply_replaces_an_older_one() {
    let replies = replies(&[
        "<deliverable>\nDraft.\n</deliverable>",
        "chatter",
        "<deliverable>\nFinal.\n</deliverable>",
    ]);
    assert_eq!(deliverable(&replies), Some("Final.".to_string()));
}

#[test]
fn only_replies_a_deliverable_is_extracted_from_count_as_marked() {
    let replies = replies(&[
        "<deliverable>\nA.\n</deliverable>",
        "chatter",
        "<deliverable>\nunclosed",
        "<deliverable>\n  \n</deliverable>",
        "<deliverable>\nB.\n</deliverable>",
    ]);
    assert_eq!(marked_reply_count(&replies), 2);
}

fn minute(minutes: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 1, 1, 10, minutes, 0).unwrap()
}

/// A unit of the Workflow's directory (an item or not) that ran from minute
/// `from` to minute `to`, still open when `to` is `None`.
fn window(step: &str, item: Option<&str>, from: u32, to: Option<u32>) -> UnitWindow {
    UnitWindow {
        step_id: step.to_string(),
        item_id: item.map(String::from),
        parallel_item: false,
        started_at: Some(minute(from)),
        ended_at: to.map(minute),
    }
}

fn overlap(step: &str, item: Option<&str>) -> DiffOverlap {
    DiffOverlap {
        step_id: step.to_string(),
        item_id: item.map(String::from),
    }
}

#[test]
fn units_whose_windows_intersect_overlap() {
    let unit = window("b", None, 10, Some(20));
    let others = [
        window("a", None, 0, Some(12)),
        window("c", None, 15, Some(30)),
        window("d", None, 11, Some(19)),
        window("e", None, 5, Some(40)),
    ];
    assert_eq!(
        diff_overlaps(&unit, &others, minute(50)),
        [
            overlap("a", None),
            overlap("c", None),
            overlap("d", None),
            overlap("e", None)
        ]
    );
}

#[test]
fn units_whose_windows_are_disjoint_do_not_overlap() {
    let unit = window("b", None, 10, Some(20));
    let others = [
        window("a", None, 0, Some(9)),
        window("c", None, 21, Some(30)),
    ];
    assert_eq!(diff_overlaps(&unit, &others, minute(50)), []);
}

#[test]
fn windows_that_only_touch_overlap() {
    // Never miss a real overlap: a start on the other's end second counts.
    let unit = window("b", None, 10, Some(20));
    let others = [
        window("a", None, 0, Some(10)),
        window("c", None, 20, Some(30)),
    ];
    assert_eq!(
        diff_overlaps(&unit, &others, minute(50)),
        [overlap("a", None), overlap("c", None)]
    );
}

#[test]
fn an_open_window_lasts_until_now() {
    let others = [window("a", None, 30, None)];
    let before = window("b", None, 0, Some(20));
    assert_eq!(diff_overlaps(&before, &others, minute(40)), []);
    let during = window("b", None, 0, Some(35));
    assert_eq!(
        diff_overlaps(&during, &others, minute(40)),
        [overlap("a", None)]
    );

    // The unit asked about may be the open one.
    let open = window("b", None, 25, None);
    let ended = [
        window("a", None, 0, Some(20)),
        window("c", None, 0, Some(28)),
    ];
    assert_eq!(
        diff_overlaps(&open, &ended, minute(40)),
        [overlap("c", None)]
    );
}

#[test]
fn an_item_of_a_parallel_step_overlaps_nothing_on_either_side() {
    let parallel = |item: &str| UnitWindow {
        parallel_item: true,
        ..window("p", Some(item), 0, Some(30))
    };
    let step = window("s", None, 0, Some(30));
    let item = parallel("one");
    assert_eq!(
        diff_overlaps(
            &step,
            &[item.clone(), window("t", None, 5, Some(6))],
            minute(50)
        ),
        [overlap("t", None)]
    );
    assert_eq!(
        diff_overlaps(&item, &[step, parallel("two")], minute(50)),
        []
    );
}

#[test]
fn items_of_a_repeated_step_that_is_not_parallel_overlap_by_their_windows() {
    let unit = window("r", Some("one"), 0, Some(10));
    let others = [
        window("r", Some("two"), 5, Some(15)),
        window("r", Some("three"), 20, Some(25)),
    ];
    assert_eq!(
        diff_overlaps(&unit, &others, minute(50)),
        [overlap("r", Some("two"))]
    );
}

#[test]
fn a_unit_not_started_is_never_reported_and_gets_none() {
    let not_started = UnitWindow {
        started_at: None,
        ended_at: None,
        ..window("a", None, 0, None)
    };
    let started = window("b", None, 0, None);
    assert_eq!(
        diff_overlaps(&started, std::slice::from_ref(&not_started), minute(50)),
        []
    );
    assert_eq!(diff_overlaps(&not_started, &[started], minute(50)), []);
}

#[test]
fn the_unit_asked_about_is_not_its_own_overlap() {
    let unit = window("a", Some("one"), 0, None);
    assert_eq!(
        diff_overlaps(&unit, std::slice::from_ref(&unit), minute(50)),
        []
    );
}

#[test]
fn overlaps_keep_the_order_of_the_units_given() {
    let unit = window("m", None, 0, Some(30));
    let others = [
        window("z", None, 1, Some(2)),
        window("a", Some("two"), 1, Some(2)),
        window("a", Some("one"), 1, Some(2)),
    ];
    assert_eq!(
        diff_overlaps(&unit, &others, minute(50)),
        [
            overlap("z", None),
            overlap("a", Some("two")),
            overlap("a", Some("one"))
        ]
    );
}

#[test]
fn a_status_change_opens_the_state_it_puts_the_unit_in_and_done_failed_pending_only_close() {
    let cases = [
        (Running, None, Some(UnitState::Running)),
        (Waiting, Some(WaitingFor::Gate), Some(UnitState::Gate)),
        (Waiting, Some(WaitingFor::User), Some(UnitState::User)),
        (Stopped, None, Some(UnitState::Stopped)),
        (Pending, None, None),
        (Done, None, None),
        (Failed, None, None),
    ];
    for (status, waiting_for, expected) in cases {
        assert_eq!(
            unit_state(status, waiting_for),
            expected,
            "{status:?}, waiting for {waiting_for:?}"
        );
    }
}

#[test]
fn unit_states_are_stored_under_their_names_and_nothing_else_parses() {
    for (state, name) in [
        (UnitState::Running, "running"),
        (UnitState::Gate, "gate"),
        (UnitState::User, "user"),
        (UnitState::Queue, "queue"),
        (UnitState::Stopped, "stopped"),
        (UnitState::Resolving, "resolving"),
    ] {
        assert_eq!(state.as_str(), name);
        assert_eq!(UnitState::parse(name), Some(state));
    }
    assert_eq!(UnitState::parse("waiting"), None);
    assert_eq!(UnitState::parse("Gate"), None);
}

#[test]
fn the_waiting_a_unit_does_decides_its_state_with_the_same_rule_as_waiting_for() {
    let autonomous = last_step("");
    let interactive = last_interactive_step("");
    // A gate for an autonomous step, the user for an interactive or taken-over one.
    for (step, taken_over, expected) in [
        (&autonomous, false, UnitState::Gate),
        (&autonomous, true, UnitState::User),
        (&interactive, false, UnitState::User),
    ] {
        assert_eq!(
            unit_state(Waiting, waiting_for(step, Waiting, taken_over)),
            Some(expected),
            "interactive: {}, taken over: {taken_over}",
            step.interactive
        );
    }
}

#[test]
fn a_conflict_resolution_is_failed_for_a_failed_or_taken_over_item_else_follows_the_items_status() {
    use ConflictResolutionState as State;
    let step = last_step("deliverables_from: []");
    let cases = [
        (Pending, false, State::Running),
        (Running, false, State::Running),
        (Waiting, false, State::Running),
        (Done, false, State::Resolved),
        (Failed, false, State::Failed),
        (Stopped, false, State::Stopped),
        // A Takeover can only follow a failed resolution: whatever the
        // status of the taken-over item, the resolution failed.
        (Waiting, true, State::Failed),
        (Running, true, State::Failed),
        (Done, true, State::Failed),
        (Failed, true, State::Failed),
    ];
    for (status, taken_over, expected) in cases {
        assert_eq!(
            conflict_resolution_state(&step, status, taken_over),
            expected,
            "{status:?}, taken over: {taken_over}"
        );
    }
}

#[test]
fn an_item_in_its_step_terminal_is_never_in_conflict_resolution_whatever_its_status() {
    let step = last_interactive_step("deliverables_from: []");
    for status in [Running, Waiting] {
        assert_eq!(
            conflict_resolution_state(&step, status, false),
            ConflictResolutionState::Failed,
            "{status:?}"
        );
    }
}

#[test]
fn prompt_with_two_skills_in_template_order_then_step_then_the_step_part() {
    let step = last_step("skills: [grilling, tdd]\ndeliverables_from: []");
    let skills = [
        skill(
            ".agents/skills/grilling/SKILL.md",
            "---\nname: grilling\ndescription: Ask.\n---\n\n# Grilling\n\nAsk questions.\n\n",
        ),
        skill(".claude/skills/tdd/SKILL.md", "# TDD\n\nRed, green.\n"),
    ];
    let built = build_prompt(
        &step,
        &PromptContext {
            skills: skills.to_vec(),
            ..PromptContext::default()
        },
    );
    assert!(!built.contains("description: Ask."), "{built}");
    insta::assert_snapshot!(built);
}

#[test]
fn front_matter_is_stripped_only_when_closed() {
    assert_eq!(strip_front_matter("---\na: b\n---\nBody\n"), "Body\n");
    assert_eq!(strip_front_matter("---\r\na: b\r\n---\r\nBody"), "Body");
    assert_eq!(strip_front_matter("Body\n---\nmore\n"), "Body\n---\nmore\n");
    let unclosed = "---\na: b\nBody\n";
    assert_eq!(strip_front_matter(unclosed), unclosed);
    assert_eq!(strip_front_matter("--- not it\n---\n"), "--- not it\n---\n");
    assert_eq!(strip_front_matter(""), "");
}

#[test]
fn an_inlined_skill_is_trimmed_of_blank_lines_made_of_spaces_but_keeps_its_indentation() {
    let step = last_step("skills: [tdd]\ndeliverables_from: []");
    let skills = [skill(
        ".agents/skills/tdd/SKILL.md",
        "---\nname: x\n---\n  \n\t\n    indented first line\nbody\n  \n",
    )];
    let built = build_prompt(
        &step,
        &PromptContext {
            skills: skills.to_vec(),
            ..PromptContext::default()
        },
    );
    assert!(
        built.starts_with(
            "# Skill `.agents/skills/tdd/SKILL.md`\n\n    indented first line\nbody\n\n# Step\n\n"
        ),
        "{built}"
    );
}

#[test]
fn a_skill_with_an_unclosed_front_matter_is_kept_whole() {
    let step = last_step("skills: [tdd]\ndeliverables_from: []");
    let skills = [skill(".agents/skills/tdd/SKILL.md", "---\nname: tdd\nBody")];
    insta::assert_snapshot!(build_prompt(
        &step,
        &PromptContext {
            skills: skills.to_vec(),
            ..PromptContext::default()
        }
    ));
}

#[test]
fn a_step_with_no_skill_starts_with_the_deliverable_instruction() {
    let step = last_step("deliverables_from: []");
    let built = build_prompt(&step, &PromptContext::default());
    assert!(
        built.starts_with("Give this session's deliverable"),
        "{built}"
    );
    assert!(!built.contains("# Step"), "{built}");
}

#[test]
fn prompt_of_an_interactive_item_with_skills_input_and_worktree() {
    let step = {
        let text = step_text(
            "skills: [tdd]\ninput: The idea\ndeliverable: Commits.\ndeliverables_from: [tickets]",
        )
        .replace(
            "interactive: false\n    prompt: |",
            "interactive: true\n    prompt: |",
        );
        steps_of(&text).pop().unwrap()
    };
    let skills = [skill(".agents/skills/tdd/SKILL.md", "Red, green.")];
    let deliverables = [previous("tickets", "- t1")];
    let item = Item {
        id: "t1".to_string(),
        needs: Vec::new(),
        prompt: "Do t1.".to_string(),
    };
    insta::assert_snapshot!(build_prompt(
        &step,
        &PromptContext {
            skills: skills.to_vec(),
            deliverables: deliverables.to_vec(),
            upstream: true,
            item: Some(item),
            input: Some("Be quick.".to_string()),
            branch: Some("encordia/7/t1".to_string()),
            ..PromptContext::default()
        }
    ));
}
