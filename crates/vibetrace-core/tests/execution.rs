//! The rules of a Workflow's execution, on values: which steps can start,
//! the derived Workflow status, and the prompt a step gets (milestone 6a,
//! spec #97).
//!
//! Prompt wording is fixed by insta snapshots: first run or intended
//! change, `cargo insta review` to accept them.

use std::collections::HashSet;

use vibetrace_core::execution::{
    PreviousDeliverable, StepStatus, StopReason, TakeoverRefusal, WaitingFor, WorkflowStatus,
    build_prompt, can_take_over, startable_steps, takeover_refusal, waiting_for, workflow_status,
};
use vibetrace_core::workflow::{Step, check};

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
            workflow_status(&steps, &case.statuses, case.stop),
            case.status,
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

fn paths(paths: &[&str]) -> Vec<String> {
    paths.iter().map(|path| path.to_string()).collect()
}

#[test]
fn prompt_without_skills_nor_deliverable_description() {
    let step = last_step("deliverables_from: []");
    insta::assert_snapshot!(build_prompt(&step, &[], &[]));
}

#[test]
fn prompt_with_skills() {
    let step = last_step("skills: [grilling, tdd]\ndeliverables_from: []");
    let skills = paths(&[
        ".agents/skills/grilling/SKILL.md",
        ".claude/skills/tdd/SKILL.md",
    ]);
    insta::assert_snapshot!(build_prompt(&step, &skills, &[]));
}

#[test]
fn prompt_with_a_deliverable_description() {
    let step = last_step("deliverable: The list of commits made.\ndeliverables_from: []");
    insta::assert_snapshot!(build_prompt(&step, &[], &[]));
}

#[test]
fn prompt_with_several_deliverables_in_the_given_order() {
    let step = last_step("deliverables_from: [spec, tickets]");
    let deliverables = [
        previous("spec", "The spec.\n\nWith two paragraphs."),
        previous("tickets", "- ticket 1\n- ticket 2"),
    ];
    insta::assert_snapshot!(build_prompt(&step, &[], &deliverables));
}

#[test]
fn prompt_with_everything() {
    let step = last_step(
        "skills: [tdd]\ndeliverable: The list of commits made.\ndeliverables_from: [tickets]",
    );
    let skills = paths(&[".agents/skills/tdd/SKILL.md"]);
    let deliverables = [previous("tickets", "- ticket 1")];
    insta::assert_snapshot!(build_prompt(&step, &skills, &deliverables));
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
fn prompt_of_an_interactive_step_says_the_last_reply_is_its_deliverable() {
    let step =
        last_interactive_step("deliverable: The list of commits made.\ndeliverables_from: []");
    assert!(step.interactive);
    insta::assert_snapshot!(build_prompt(&step, &[], &[]));
}

#[test]
fn prompt_of_an_interactive_step_with_everything() {
    let step = last_interactive_step(
        "skills: [tdd]\ndeliverable: The list of commits made.\ndeliverables_from: [tickets]",
    );
    let skills = paths(&[".agents/skills/tdd/SKILL.md"]);
    let deliverables = [previous("tickets", "- ticket 1")];
    insta::assert_snapshot!(build_prompt(&step, &skills, &deliverables));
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
                            can_take_over(&step, status, taken_over, has_session, stop),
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
            takeover_refusal(step, status, taken_over, has_session, stop),
            expected,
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
        workflow_status(&steps, &[Waiting, Pending], None),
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
        workflow_status(&steps, &[Done, Failed, Done, Pending], None),
        WorkflowStatus::Failed
    );
    assert_eq!(
        workflow_status(&steps, &[Done, Waiting, Done, Pending], None),
        WorkflowStatus::Waiting
    );
}
