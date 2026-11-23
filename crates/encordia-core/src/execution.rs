//! The rules of a Workflow's execution (milestones 6a and 6b, specs #97 and
//! #109, ADR 0008, ADR 0009): which steps can start, the derived Workflow
//! status, what a waiting step waits for, which steps can be taken over and
//! the prompt a step gets, and (milestone 6c, spec #123, ADR 0010) the order
//! and status of a repeated step's items, Retry and Resume. Pure: values in, values out, no process and no
//! disk. The engine inside `serve` applies them.
//!
//! Step statuses are passed as a slice in the same order as the steps
//! (the template's order, which is how the Archive stores them).

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::Serialize;

use crate::diff::DiffOverlap;
use crate::model::{Session, TimelineEntry};
use crate::workflow::{ITEMS_FORMAT_INSTRUCTION, Item, Step, placeholders, worktree_instruction};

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

/// Where a Workflow stands. Derived from its steps, its stop reason and
/// whether it was cancelled, never stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ts_rs::TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum WorkflowStatus {
    Running,
    Waiting,
    Failed,
    Stopped,
    Done,
    /// The user cancelled it (milestone 6g, ADR 0021): closed for good.
    Cancelled,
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

/// Whether a unit is in its Step terminal: it is interactive or was taken
/// over, and it is `running` or `waiting` (for the user). Derived, never
/// stored. "Step done", "Reopen terminal" and following a `/clear` apply to
/// such a unit whatever of the two statuses it is in; Approve and Refuse
/// never do, since a Step terminal has no gate.
pub fn in_step_terminal(step: &Step, status: StepStatus, taken_over: bool) -> bool {
    (step.interactive || taken_over) && matches!(status, StepStatus::Running | StepStatus::Waiting)
}

/// What a step or item spent a dated interval doing (the Status history,
/// ADR 0019, spec #214): the causes of its Waiting time, told apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnitState {
    /// Its session works: its process runs.
    Running,
    /// Waiting for the user's Approve or Refuse of its deliverable.
    Gate,
    /// Waiting for the user: an interactive step's Terminal, a Takeover.
    User,
    /// A ready item of a parallel step, waiting for a place.
    Queue,
    /// Stopped by a Stop or `serve`'s shutdown, until a Resume.
    Stopped,
    /// An item whose merge conflicted, while its own session resolves the
    /// conflict (ADR 0028). Its status stays `running`: the engine opens
    /// this state itself, no status change maps to it.
    Resolving,
}

const UNIT_STATES: [(&str, UnitState); 6] = [
    ("running", UnitState::Running),
    ("gate", UnitState::Gate),
    ("user", UnitState::User),
    ("queue", UnitState::Queue),
    ("stopped", UnitState::Stopped),
    ("resolving", UnitState::Resolving),
];

impl UnitState {
    /// The name the Archive stores.
    pub fn as_str(self) -> &'static str {
        UNIT_STATES
            .iter()
            .find(|(_, state)| *state == self)
            .map(|(name, _)| *name)
            .expect("every state is in the table")
    }

    /// The state an Archive name stands for; `None` for any other text.
    pub fn parse(name: &str) -> Option<UnitState> {
        UNIT_STATES
            .iter()
            .find(|(known, _)| *known == name)
            .map(|(_, state)| *state)
    }
}

/// The state a unit enters when its status changes to `status`, `waiting_for`
/// being what it then waits for ([`waiting_for`]): `running`, a gate or the
/// user while `waiting`, `stopped`. `None` for `pending`, `done` and
/// `failed`: the change only closes the unit's open interval. The `queue`
/// state is no status change (an item queued stays `pending`): the engine
/// opens it itself.
pub fn unit_state(status: StepStatus, waiting_for: Option<WaitingFor>) -> Option<UnitState> {
    match (status, waiting_for) {
        (StepStatus::Running, _) => Some(UnitState::Running),
        (StepStatus::Waiting, Some(WaitingFor::Gate)) => Some(UnitState::Gate),
        (StepStatus::Waiting, _) => Some(UnitState::User),
        (StepStatus::Stopped, _) => Some(UnitState::Stopped),
        (StepStatus::Pending | StepStatus::Done | StepStatus::Failed, _) => None,
    }
}

/// Where the Conflict resolution of an item stands (spec #285, ADR 0028):
/// what the API shows of the conflict an item recorded. Derived, never
/// stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ts_rs::TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum ConflictResolutionState {
    /// The item's session resolves the conflict.
    Running,
    /// The item is `done`: its merge went through after the resolution.
    Resolved,
    /// The item failed, or was taken over after a failed resolution.
    Failed,
    /// A Stop interrupted the resolution.
    Stopped,
}

/// The state of an item's recorded Conflict resolution: `failed` when the
/// item is `failed`, was taken over (a Takeover only follows a failed
/// resolution, since a running item cannot be taken over) or is in its
/// Step terminal ([`in_step_terminal`]: the user holds the item, whatever
/// its status, so no resolution runs), else `resolved` for a `done` item,
/// `stopped` for a `stopped` one and `running` for any other status.
pub fn conflict_resolution_state(
    step: &Step,
    status: StepStatus,
    taken_over: bool,
) -> ConflictResolutionState {
    match status {
        _ if taken_over || in_step_terminal(step, status, taken_over) => {
            ConflictResolutionState::Failed
        }
        StepStatus::Failed => ConflictResolutionState::Failed,
        StepStatus::Done => ConflictResolutionState::Resolved,
        StepStatus::Stopped => ConflictResolutionState::Stopped,
        StepStatus::Pending | StepStatus::Running | StepStatus::Waiting => {
            ConflictResolutionState::Running
        }
    }
}

/// Why the user cannot take a step over, the first that applies (see
/// [`takeover_refusal`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TakeoverRefusal {
    /// Its Workflow was cancelled: nothing of it can run again.
    Cancelled,
    /// Its Workflow has a stop reason: resuming it is milestone 6c.
    Stopped,
    /// The step is interactive: it is in its Step terminal.
    Interactive,
    /// The step was taken over already.
    AlreadyTakenOver,
    /// The step is neither `failed` nor waiting for its gate: its status.
    Status(StepStatus),
    /// The step has no session id to resume.
    NoSession,
}

/// Why the user cannot take a step over, `None` when they can: its
/// Workflow must not be cancelled, the step autonomous, its Workflow
/// without a stop reason, `failed` or waiting for its gate (not already
/// taken over), with a session id. The engine adds the checks that need the
/// disk (the session is in the Archive, no running Terminal has it as its
/// current session).
pub fn takeover_refusal(
    step: &Step,
    status: StepStatus,
    taken_over: bool,
    has_session: bool,
    stop_reason: Option<StopReason>,
    cancelled: bool,
) -> Option<TakeoverRefusal> {
    let failed_or_gated = status == StepStatus::Failed
        || waiting_for(step, status, taken_over) == Some(WaitingFor::Gate);
    if cancelled {
        Some(TakeoverRefusal::Cancelled)
    } else if stop_reason.is_some() {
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
    cancelled: bool,
) -> bool {
    takeover_refusal(
        step,
        status,
        taken_over,
        has_session,
        stop_reason,
        cancelled,
    )
    .is_none()
}

/// The Workflow's status. Precedence: cancelled > stopped (a stop reason) >
/// waiting (a step is waiting) > running (a step is running or can start) >
/// failed (a step failed) > done (every step done).
///
/// A stopped step without a stop reason (not produced by the engine, which
/// records both together) reads as stopped rather than as a Workflow that
/// will never progress yet claims to run.
pub fn workflow_status(
    steps: &[Step],
    statuses: &[StepStatus],
    stop_reason: Option<StopReason>,
    cancelled: bool,
) -> WorkflowStatus {
    let any = |wanted: StepStatus| statuses.contains(&wanted);
    if cancelled {
        WorkflowStatus::Cancelled
    } else if stop_reason.is_some() {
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

/// A skill copied into a step's prompt (an Inlined skill): where its
/// `SKILL.md` is, relative to the repository root, and its raw text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlinedSkill {
    pub path: String,
    pub text: String,
}

/// What a step's prompt is built from besides the step itself (see
/// [`build_prompt`]). `Default` is a step that runs once, with no skill, no
/// earlier deliverable and no input.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PromptContext {
    /// The step's skills, in the step's order.
    pub skills: Vec<InlinedSkill>,
    /// The deliverables of previous steps, in the order they are given.
    pub deliverables: Vec<PreviousDeliverable>,
    /// Whether another step repeats over this one.
    pub upstream: bool,
    /// The item the session runs, for a repeated step.
    pub item: Option<Item>,
    /// The step's Step input text (ADR 0011).
    pub input: Option<String>,
    /// The branch of the item's own worktree (ADR 0013).
    pub branch: Option<String>,
    /// The Workflow input texts, by input id (ADR 0031).
    pub workflow_inputs: BTreeMap<String, String>,
}

/// The text of a `SKILL.md` without its YAML front matter: a first line
/// that is exactly `---` up to and including the next line that is exactly
/// `---`. A text that does not start with `---`, or whose front matter is
/// never closed, is kept whole.
pub fn strip_front_matter(text: &str) -> &str {
    let mut lines = text.split_inclusive('\n');
    let Some(first) = lines.next() else {
        return text;
    };
    if first.trim_end_matches(['\r', '\n']) != "---" {
        return text;
    }
    let mut offset = first.len();
    for line in lines {
        offset += line.len();
        if line.trim_end_matches(['\r', '\n']) == "---" {
            return &text[offset..];
        }
    }
    text
}

/// The text without its leading blank lines (lines of whitespace only, the
/// indentation of the first other line is kept) and without trailing whitespace.
fn trim_blank_lines(text: &str) -> &str {
    let mut rest = text;
    while let Some(end) = rest.find('\n') {
        if !rest[..end].trim().is_empty() {
            break;
        }
        rest = &rest[end + 1..];
    }
    rest.trim_end()
}

/// The fixed sentence that asks for the session's deliverable (ADR 0012).
fn deliverable_instruction(step: &Step) -> String {
    let mut text = String::from(
        "Give this session's deliverable in one reply, between a line `<deliverable>` and a line `</deliverable>`; the last reply holding one",
    );
    text.push_str(if step.interactive {
        " when the user ends this step is handed to the steps that come next."
    } else {
        " is handed to the steps that come next."
    });
    text
}

/// The prompt a step's session gets, in this order (ADR 0052): what several
/// sessions share, then what varies.
///
/// 1. each Inlined skill (`skills`), under a line ``# Skill `<path>` ``,
///    without its YAML front matter and trimmed, a blank line between two;
///    then, when there is at least one, a line `# Step`;
/// 2. a note to give the session's deliverable in one reply, between a
///    line `<deliverable>` and a line `</deliverable>`, the last reply
///    holding one being handed on (for an interactive step: the last one
///    when the user ends the step);
/// 3. the step's `prompt` verbatim, in one pass every `{{input}}` of it
///    replaced by the step's `input` text and every `{{<id>}}` by the text
///    of the Workflow input of that id (`workflow_inputs`; ADR 0011 and
///    0031): the inserted texts are not scanned again, and a placeholder
///    naming no text, like anything else between braces, stays as written;
/// 4. the step's `deliverable` description; for a step another step repeats
///    over (`upstream`), the items format instruction and that the items
///    block goes inside the deliverable; when `input` holds a text and the
///    `prompt` has no `{{input}}`, an `## Input` section (a Workflow input
///    adds none) with the text verbatim; the deliverables of previous
///    steps, one heading per step, in the order given; for an `item`
///    running in its own worktree (`branch`, ADR 0013), the worktree
///    instruction; for an `item`, a last `## Item <id>` section with the
///    item's prompt verbatim.
pub fn build_prompt(step: &Step, context: &PromptContext) -> String {
    let PromptContext {
        skills,
        deliverables,
        upstream,
        item,
        input,
        branch,
        workflow_inputs,
    } = context;
    let input = input.as_deref();
    let placeholders = placeholders(&step.prompt);
    let uses_input = placeholders
        .iter()
        .any(|placeholder| placeholder.name == "input");
    let mut prompt = String::new();

    if !skills.is_empty() {
        let blocks: Vec<String> = skills
            .iter()
            .map(|skill| {
                format!(
                    "# Skill `{}`\n\n{}",
                    skill.path,
                    trim_blank_lines(strip_front_matter(&skill.text))
                )
            })
            .collect();
        prompt.push_str(&blocks.join("\n\n"));
        prompt.push_str("\n\n# Step\n\n");
    }
    prompt.push_str(&deliverable_instruction(step));
    end_paragraph(&mut prompt);

    let mut from = 0;
    for placeholder in &placeholders {
        let text = if placeholder.name == "input" {
            input
        } else {
            workflow_inputs.get(&placeholder.name).map(String::as_str)
        };
        if let Some(text) = text {
            prompt.push_str(&step.prompt[from..placeholder.range.start]);
            prompt.push_str(text);
            from = placeholder.range.end;
        }
    }
    prompt.push_str(&step.prompt[from..]);

    if let Some(description) = &step.deliverable {
        end_paragraph(&mut prompt);
        prompt.push_str(description);
    }

    if *upstream {
        end_paragraph(&mut prompt);
        prompt.push_str(ITEMS_FORMAT_INSTRUCTION);
        end_paragraph(&mut prompt);
        prompt.push_str("The items block goes inside the deliverable.");
    }

    if let Some(text) = input
        && !uses_input
    {
        end_paragraph(&mut prompt);
        prompt.push_str("## Input\n\n");
        prompt.push_str(text);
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

    if let Some(branch) = branch {
        end_paragraph(&mut prompt);
        prompt.push_str(&worktree_instruction(branch));
    }

    if let Some(item) = item {
        end_paragraph(&mut prompt);
        prompt.push_str("## Item ");
        prompt.push_str(&item.id);
        prompt.push_str("\n\n");
        prompt.push_str(&item.prompt);
    }
    prompt
}

/// The prompt of a Trigger's `agent` check step, which keeps the order of
/// before ADR 0052: the step's `prompt` verbatim, a line for each skill
/// telling to read and follow it (`skill_paths`, relative to the repository
/// root), the deliverable instruction, then the step's `deliverable`
/// description.
pub fn build_agent_prompt(step: &Step, skill_paths: &[String]) -> String {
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
    prompt.push_str(&deliverable_instruction(step));
    if let Some(description) = &step.deliverable {
        prompt.push('\n');
        prompt.push_str(description);
    }
    prompt
}

/// The items of a repeated step in the order they run: an item comes after
/// the items it needs, and among the items that are ready the earliest in
/// the list goes first. An item that can never be ready (a cycle or an
/// unknown need, which `check_items` refuses) comes last, in list order,
/// so that no item is lost.
pub fn item_order(items: &[Item]) -> Vec<String> {
    let mut placed = vec![false; items.len()];
    let mut order: Vec<String> = Vec::new();
    while order.len() < items.len() {
        let ready = items.iter().enumerate().position(|(index, item)| {
            !placed[index]
                && item
                    .needs
                    .iter()
                    .all(|need| order.iter().any(|done| done == need))
        });
        // Nothing is ready: take the first left, whatever it needs.
        let next = ready.or_else(|| placed.iter().position(|placed| !placed));
        let Some(index) = next else { break };
        placed[index] = true;
        order.push(items[index].id.clone());
    }
    order
}

/// The items that can start now, in run order: the `pending` ones whose
/// needs are all `done`. An item that needs a `failed` one is not ready, so
/// a failure only holds back what depends on it. `statuses` follow `items`,
/// in list order.
///
/// A step that runs its items one at a time (`parallel` is `false`) has at
/// most one item active: none is ready while one is running, waiting or
/// stopped (a failed one is not active), else only the first.
pub fn ready_items(items: &[Item], statuses: &[StepStatus], parallel: bool) -> Vec<String> {
    let status_of = |id: &str| {
        items
            .iter()
            .position(|item| item.id == id)
            .and_then(|index| statuses.get(index))
            .copied()
    };
    let active = statuses.iter().copied().any(is_active_item);
    if active && !parallel {
        return Vec::new();
    }
    let mut ready: Vec<String> = item_order(items)
        .into_iter()
        .filter(|id| {
            status_of(id) == Some(StepStatus::Pending)
                && items
                    .iter()
                    .find(|item| &item.id == id)
                    .is_some_and(|item| {
                        item.needs
                            .iter()
                            .all(|need| status_of(need) == Some(StepStatus::Done))
                    })
        })
        .collect();
    if !parallel {
        ready.truncate(1);
    }
    ready
}

/// Whether an item in `status` is active for a step that runs its items one
/// at a time: running, waiting or stopped. A failed one is not.
fn is_active_item(status: StepStatus) -> bool {
    matches!(
        status,
        StepStatus::Running | StepStatus::Waiting | StepStatus::Stopped
    )
}

/// The other item that is active (see [`ready_items`]) in a step that runs
/// its items one at a time (`parallel` is `false`), `None` when there is
/// none or the step is parallel. Retry and Take over of `item_id` are
/// refused while there is one: its session runs in the Workflow's
/// directory, which a second session would share. `statuses` follow
/// `items`, in list order.
pub fn other_active_item(
    items: &[Item],
    statuses: &[StepStatus],
    parallel: bool,
    item_id: &str,
) -> Option<String> {
    if parallel {
        return None;
    }
    items
        .iter()
        .zip(statuses)
        .find(|(item, status)| item.id != item_id && is_active_item(**status))
        .map(|(item, _)| item.id.clone())
}

/// The status of a repeated step, from its items and their statuses (in
/// list order): `waiting` if any item waits; else `running` if any runs or
/// a `pending` one has its needs done; else `stopped` if any is stopped;
/// else `failed` if any failed (nothing else can start); else `done` if
/// every item is; else `pending`.
pub fn repeated_step_status(items: &[Item], statuses: &[StepStatus]) -> StepStatus {
    let any = |status: StepStatus| statuses.contains(&status);
    if any(StepStatus::Waiting) {
        StepStatus::Waiting
    } else if any(StepStatus::Running) || !ready_items(items, statuses, true).is_empty() {
        StepStatus::Running
    } else if any(StepStatus::Stopped) {
        StepStatus::Stopped
    } else if any(StepStatus::Failed) {
        StepStatus::Failed
    } else if !statuses.is_empty() && statuses.iter().all(|status| *status == StepStatus::Done) {
        StepStatus::Done
    } else {
        StepStatus::Pending
    }
}

/// The content a Reply gives as its deliverable, `None` when it holds none
/// (the Reply is then not a Marked reply).
///
/// A tag counts only alone on its line (spaces and tabs around it ignored),
/// in exact lowercase. The first `<deliverable>` line opens and the last
/// `</deliverable>` line after it closes: no closing line, or a content
/// blank once trimmed, is no deliverable. The content is the lines between
/// the tags, verbatim, without the blank lines at its start and end.
fn marked_deliverable(reply: &str) -> Option<String> {
    let lines: Vec<&str> = reply.lines().collect();
    let is_tag = |line: &str, tag: &str| line.trim_matches([' ', '\t']) == tag;
    let open = lines
        .iter()
        .position(|line| is_tag(line, "<deliverable>"))?;
    let close = lines
        .iter()
        .rposition(|line| is_tag(line, "</deliverable>"))?;
    if close <= open {
        return None;
    }
    let mut content = &lines[open + 1..close];
    while content.first().is_some_and(|line| line.trim().is_empty()) {
        content = &content[1..];
    }
    while content.last().is_some_and(|line| line.trim().is_empty()) {
        content = &content[..content.len() - 1];
    }
    if content.is_empty() {
        return None;
    }
    Some(content.join("\n"))
}

/// The deliverable of a session: the content of the last Marked reply among
/// the main agent's Replies, in order.
pub fn deliverable(replies: &[String]) -> Option<String> {
    replies
        .iter()
        .rev()
        .find_map(|reply| marked_deliverable(reply))
}

/// The non-blank Replies of the session's main agent, in order: what
/// [`deliverable`] and [`marked_reply_count`] read, for the engine and for
/// the session detail. Subagents' Replies never count.
pub fn main_replies(session: &Session) -> Vec<String> {
    let Some(agent) = session.main_agent() else {
        return Vec::new();
    };
    agent
        .timeline
        .iter()
        .filter_map(|entry| match entry {
            TimelineEntry::Reply { text, .. } if !text.trim().is_empty() => Some(text.clone()),
            _ => None,
        })
        .collect()
}

/// How many of the main agent's Replies are Marked replies: a deliverable
/// is extracted from them, so an unclosed or blank one does not count. The
/// gate rule compares it before and after a resume.
pub fn marked_reply_count(replies: &[String]) -> usize {
    replies
        .iter()
        .filter(|reply| marked_deliverable(reply).is_some())
        .count()
}

/// The deliverable of one item of a repeated step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemDeliverable {
    pub item_id: String,
    pub text: String,
}

/// The deliverable of a repeated step once every item is done: each item's
/// deliverable, in the order given (run order), under a `#### <item id>`
/// heading, so that it sits inside the step's `### <step id>` heading in a
/// later step's prompt.
pub fn repeated_deliverable(deliverables: &[ItemDeliverable]) -> String {
    let mut text = String::new();
    for (index, deliverable) in deliverables.iter().enumerate() {
        if index > 0 {
            end_paragraph(&mut text);
        }
        text.push_str("#### ");
        text.push_str(&deliverable.item_id);
        text.push_str("\n\n");
        text.push_str(&deliverable.text);
    }
    text
}

/// Why a step cannot be retried, the first that applies (see
/// [`retry_refusal`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetryRefusal {
    /// Its Workflow was cancelled: nothing of it can run again.
    Cancelled,
    /// Its Workflow has a stop reason: resume the Workflow first.
    Stopped,
    /// The step or item is not `failed`: its status.
    Status(StepStatus),
}

/// Why a step or item cannot be retried, `None` when it can: its Workflow
/// is not cancelled and has no stop reason and it is `failed`. The engine
/// adds the checks that need the disk (directory, Sources, skills).
pub fn retry_refusal(
    status: StepStatus,
    stop_reason: Option<StopReason>,
    cancelled: bool,
) -> Option<RetryRefusal> {
    if cancelled {
        Some(RetryRefusal::Cancelled)
    } else if stop_reason.is_some() {
        Some(RetryRefusal::Stopped)
    } else if status != StepStatus::Failed {
        Some(RetryRefusal::Status(status))
    } else {
        None
    }
}

/// Whether a step can be retried: no [`retry_refusal`].
pub fn can_retry(status: StepStatus, stop_reason: Option<StopReason>, cancelled: bool) -> bool {
    retry_refusal(status, stop_reason, cancelled).is_none()
}

/// What a step or item was doing when its Workflow was stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoppedFrom {
    Running,
    Waiting,
}

const STOPPED_FROMS: [(&str, StoppedFrom); 2] = [
    ("running", StoppedFrom::Running),
    ("waiting", StoppedFrom::Waiting),
];

impl StoppedFrom {
    /// The name the Archive stores.
    pub fn as_str(self) -> &'static str {
        STOPPED_FROMS
            .iter()
            .find(|(_, from)| *from == self)
            .map(|(name, _)| *name)
            .expect("every value is in the table")
    }

    /// The value an Archive name stands for; `None` for any other text.
    pub fn parse(name: &str) -> Option<StoppedFrom> {
        STOPPED_FROMS
            .iter()
            .find(|(known, _)| *known == name)
            .map(|(_, from)| *from)
    }
}

/// What Resume does with a `stopped` step or item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResumeAction {
    /// Wait for the gate again, the deliverable kept.
    WaitForGate,
    /// Run again in a new session; the killed one stays linked to the step.
    RunAgain,
    /// Wait for the user, a Terminal reopened on the step's session.
    ReopenTerminal,
    /// A new Terminal with the step's prompt (the step had no session yet):
    /// its agent works on it.
    OpenTerminal,
    /// Merge the item again in its kept worktree: it was stopped while its
    /// session resolved a merge conflict (ADR 0028), and what the session
    /// committed is not thrown away.
    MergeAgain,
}

/// What Resume does with a stopped step. An interactive or taken-over step
/// waits for the user: its Terminal is reopened on its session, or opened
/// with the prompt when it has none. An autonomous step that is not taken
/// over waits for its gate again when it was stopped while `waiting`; one
/// stopped while `running` that has a recorded merge conflict
/// (`has_conflict`: an item stopped during its Conflict resolution) merges
/// again; else (`running` with no conflict, or `stopped_from` absent: a stop
/// recorded before schema v6) it runs again.
pub fn resume_action(
    step: &Step,
    stopped_from: Option<StoppedFrom>,
    taken_over: bool,
    has_session: bool,
    has_conflict: bool,
) -> ResumeAction {
    if step.interactive || taken_over {
        if has_session {
            ResumeAction::ReopenTerminal
        } else {
            ResumeAction::OpenTerminal
        }
    } else if stopped_from == Some(StoppedFrom::Waiting) {
        ResumeAction::WaitForGate
    } else if stopped_from == Some(StoppedFrom::Running) && has_conflict {
        ResumeAction::MergeAgain
    } else {
        ResumeAction::RunAgain
    }
}

/// The time one unit (a step that does not repeat, or one item) worked: what
/// [`diff_overlaps`] compares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnitWindow {
    pub step_id: String,
    /// `None` for a step that does not repeat.
    pub item_id: Option<String>,
    /// Whether the unit is an item of a parallel step, which works in its
    /// own worktree rather than in the Workflow's directory.
    pub parallel_item: bool,
    /// When the unit first started; `None` while it has not.
    pub started_at: Option<DateTime<Utc>>,
    /// When it ended; `None` while it is still open.
    pub ended_at: Option<DateTime<Utc>>,
}

/// The units that may have mixed their changes into `unit`'s Step diff
/// (milestone 6e, ADR 0014): those of `others` that worked in the Workflow's
/// directory (neither side is an item of a parallel step) while `unit` did.
/// A window runs from the unit's start to its end, or to `now` while it is
/// open, whatever the unit did in between (a gate wait included), and the
/// windows overlap when they intersect, ends included: a real overlap is
/// never missed, one that did not happen (a gate wait) may be reported. A
/// unit that has not started is never reported and gets no overlap. The
/// result follows the order of `others` (the caller gives the template's
/// order, then the run order); `unit` itself is skipped if it is among them.
pub fn diff_overlaps(
    unit: &UnitWindow,
    others: &[UnitWindow],
    now: DateTime<Utc>,
) -> Vec<DiffOverlap> {
    let Some(unit_start) = unit.started_at else {
        return Vec::new();
    };
    if unit.parallel_item {
        return Vec::new();
    }
    let unit_end = unit.ended_at.unwrap_or(now);
    others
        .iter()
        .filter(|other| !other.parallel_item)
        .filter(|other| (&other.step_id, &other.item_id) != (&unit.step_id, &unit.item_id))
        .filter(|other| {
            other.started_at.is_some_and(|start| {
                start <= unit_end && unit_start <= other.ended_at.unwrap_or(now)
            })
        })
        .map(|other| DiffOverlap {
            step_id: other.step_id.clone(),
            item_id: other.item_id.clone(),
        })
        .collect()
}

/// Ends the text with a blank line, without adding newlines it already
/// has (a YAML block prompt ends with one).
fn end_paragraph(text: &mut String) {
    while !text.ends_with("\n\n") {
        text.push('\n');
    }
}
