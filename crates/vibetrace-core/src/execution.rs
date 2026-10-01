//! The rules of a Workflow's execution (milestones 6a and 6b, specs #97 and
//! #109, ADR 0008, ADR 0009): which steps can start, the derived Workflow
//! status, what a waiting step waits for, which steps can be taken over and
//! the prompt a step gets. Pure: values in, values out, no process and no
//! disk. The engine inside `serve` applies them.
//!
//! Step statuses are passed as a slice in the same order as the steps
//! (the template's order, which is how the Archive stores them).

use serde::Serialize;

use crate::workflow::Step;

/// Where one step of a Workflow stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ts_rs::TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum StepStatus {
    Pending,
    Running,
    /// Waiting for its gate (or, in 6b, for the user in its terminal).
    Waiting,
    Done,
    Failed,
    Stopped,
}

/// Why a Workflow was stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ts_rs::TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum StopReason {
    /// The user pressed Stop.
    User,
    /// `serve` stopped, or was found dead at startup.
    Serve,
}

const STEP_STATUSES: [(&str, StepStatus); 6] = [
    ("pending", StepStatus::Pending),
    ("running", StepStatus::Running),
    ("waiting", StepStatus::Waiting),
    ("done", StepStatus::Done),
    ("failed", StepStatus::Failed),
    ("stopped", StepStatus::Stopped),
];

const STOP_REASONS: [(&str, StopReason); 2] =
    [("user", StopReason::User), ("serve", StopReason::Serve)];

impl StepStatus {
    /// The name the Archive stores, the one the API serializes.
    pub fn as_str(self) -> &'static str {
        STEP_STATUSES
            .iter()
            .find(|(_, status)| *status == self)
            .map(|(name, _)| *name)
            .expect("every status is in the table")
    }

    /// The status an Archive name stands for; `None` for any other text.
    pub fn parse(name: &str) -> Option<StepStatus> {
        STEP_STATUSES
            .iter()
            .find(|(known, _)| *known == name)
            .map(|(_, status)| *status)
    }
}

impl StopReason {
    /// The name the Archive stores, the one the API serializes.
    pub fn as_str(self) -> &'static str {
        STOP_REASONS
            .iter()
            .find(|(_, reason)| *reason == self)
            .map(|(name, _)| *name)
            .expect("every reason is in the table")
    }

    /// The reason an Archive name stands for; `None` for any other text.
    pub fn parse(name: &str) -> Option<StopReason> {
        STOP_REASONS
            .iter()
            .find(|(known, _)| *known == name)
            .map(|(_, reason)| *reason)
    }
}

/// Where a Workflow stands. Derived from its steps and its stop reason,
/// never stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ts_rs::TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum WorkflowStatus {
    Running,
    Waiting,
    Failed,
    Stopped,
    Done,
}

/// The ids of the steps that can start now, in template order: pending,
/// in a Workflow with no stop reason, every needed step done. A step whose
/// needed step failed, stopped or is still going stays pending.
pub fn startable_steps(
    steps: &[Step],
    statuses: &[StepStatus],
    stop_reason: Option<StopReason>,
) -> Vec<String> {
    assert_eq!(steps.len(), statuses.len(), "one status per step");
    if stop_reason.is_some() {
        return Vec::new();
    }
    let is_done = |id: &String| {
        steps
            .iter()
            .position(|step| &step.id == id)
            .is_some_and(|index| statuses[index] == StepStatus::Done)
    };
    steps
        .iter()
        .zip(statuses)
        .filter(|(step, status)| **status == StepStatus::Pending && step.needs.iter().all(is_done))
        .map(|(step, _)| step.id.clone())
        .collect()
}

/// What a `waiting` step waits for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ts_rs::TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum WaitingFor {
    /// The user's Approve or Refuse of its deliverable.
    Gate,
    /// The user, in the step's Terminal: "Step done" ends the step and
    /// approves it, "Reopen terminal" resumes its session.
    User,
}

/// What a step waits for: `None` unless it is `waiting`. Derived, never
/// stored: the user when the step is interactive or was taken over, else
/// its gate. Approve and Refuse apply only to a step waiting for its
/// [`Gate`](WaitingFor::Gate), "Step done" and "Reopen terminal" only to a
/// step waiting for the [`User`](WaitingFor::User).
pub fn waiting_for(step: &Step, status: StepStatus, taken_over: bool) -> Option<WaitingFor> {
    if status != StepStatus::Waiting {
        None
    } else if step.interactive || taken_over {
        Some(WaitingFor::User)
    } else {
        Some(WaitingFor::Gate)
    }
}

/// Why the user cannot take a step over, the first that applies (see
/// [`takeover_refusal`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TakeoverRefusal {
    /// Its Workflow has a stop reason: resuming it is milestone 6c.
    Stopped,
    /// The step is interactive: it already waits for the user.
    Interactive,
    /// The step was taken over already.
    AlreadyTakenOver,
    /// The step is neither `failed` nor waiting for its gate: its status.
    Status(StepStatus),
    /// The step has no session id to resume.
    NoSession,
}

/// Why the user cannot take a step over, `None` when they can: it must be
/// autonomous, its Workflow without a stop reason, `failed` or waiting for
/// its gate (not already taken over), with a session id. The engine adds
/// the checks that need the disk (the session is in the Archive, no
/// running Terminal has it as its current session).
pub fn takeover_refusal(
    step: &Step,
    status: StepStatus,
    taken_over: bool,
    has_session: bool,
    stop_reason: Option<StopReason>,
) -> Option<TakeoverRefusal> {
    let failed_or_gated = status == StepStatus::Failed
        || waiting_for(step, status, taken_over) == Some(WaitingFor::Gate);
    if stop_reason.is_some() {
        Some(TakeoverRefusal::Stopped)
    } else if step.interactive {
        Some(TakeoverRefusal::Interactive)
    } else if taken_over {
        Some(TakeoverRefusal::AlreadyTakenOver)
    } else if !failed_or_gated {
        Some(TakeoverRefusal::Status(status))
    } else if !has_session {
        Some(TakeoverRefusal::NoSession)
    } else {
        None
    }
}

/// Whether the user can take a step over: no [`takeover_refusal`].
pub fn can_take_over(
    step: &Step,
    status: StepStatus,
    taken_over: bool,
    has_session: bool,
    stop_reason: Option<StopReason>,
) -> bool {
    takeover_refusal(step, status, taken_over, has_session, stop_reason).is_none()
}

/// The Workflow's status. Precedence: stopped (a stop reason) > waiting (a
/// step is waiting) > running (a step is running or can start) > failed (a
/// step failed) > done (every step done).
///
/// A stopped step without a stop reason (not produced by the engine, which
/// records both together) reads as stopped rather than as a Workflow that
/// will never progress yet claims to run.
pub fn workflow_status(
    steps: &[Step],
    statuses: &[StepStatus],
    stop_reason: Option<StopReason>,
) -> WorkflowStatus {
    let any = |wanted: StepStatus| statuses.contains(&wanted);
    if stop_reason.is_some() {
        WorkflowStatus::Stopped
    } else if any(StepStatus::Waiting) {
        WorkflowStatus::Waiting
    } else if any(StepStatus::Running) || !startable_steps(steps, statuses, stop_reason).is_empty()
    {
        WorkflowStatus::Running
    } else if any(StepStatus::Failed) {
        WorkflowStatus::Failed
    } else if any(StepStatus::Stopped) {
        WorkflowStatus::Stopped
    } else {
        WorkflowStatus::Done
    }
}

/// The deliverable of one earlier step, as handed to a later step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviousDeliverable {
    pub step_id: String,
    pub text: String,
}

/// The prompt a step's session gets, in this order: the step's `prompt`
/// verbatim; one line per skill telling to read and follow it
/// (`skill_paths`: the paths of their `SKILL.md`, relative to the
/// repository root, in the step's order); a note that the session's final
/// message is its deliverable (for an interactive step: that the last reply
/// when the user ends the step is), then the step's `deliverable`
/// description; the deliverables of previous steps, one heading per step,
/// in the order given.
pub fn build_prompt(
    step: &Step,
    skill_paths: &[String],
    deliverables: &[PreviousDeliverable],
) -> String {
    let mut prompt = step.prompt.clone();

    if !skill_paths.is_empty() {
        end_paragraph(&mut prompt);
        let lines: Vec<String> = skill_paths
            .iter()
            .map(|path| format!("Read and follow the skill at `{path}`."))
            .collect();
        prompt.push_str(&lines.join("\n"));
    }

    end_paragraph(&mut prompt);
    prompt.push_str(if step.interactive {
        "When the user ends this step, the last reply of this session is its deliverable, handed to the steps that come next."
    } else {
        "The final message of this session is its deliverable, handed to the steps that come next."
    });
    if let Some(description) = &step.deliverable {
        prompt.push('\n');
        prompt.push_str(description);
    }

    if !deliverables.is_empty() {
        end_paragraph(&mut prompt);
        prompt.push_str("## Deliverables of previous steps");
        for previous in deliverables {
            prompt.push_str("\n\n### ");
            prompt.push_str(&previous.step_id);
            prompt.push_str("\n\n");
            prompt.push_str(&previous.text);
        }
    }
    prompt
}

/// Ends the text with a blank line, without adding newlines it already
/// has (a YAML block prompt ends with one).
fn end_paragraph(text: &mut String) {
    while !text.ends_with("\n\n") {
        text.push('\n');
    }
}
