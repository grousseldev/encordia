//! Triggers (milestone 10, spec #387, ADR 0044): [`check`] turns the YAML
//! text of `.vibetrace/triggers/<name>.yaml` into the validated
//! [`Trigger`], or into **every** error it has, each with its line when
//! known (ADR 0007, extended).
//!
//! Pure: no I/O. Like the templates, the text is read leniently into the
//! tree of [`Node`]s of [`crate::workflow`], then checked by hand, so one
//! pass lists every error.

use std::collections::{BTreeMap, HashSet};
use std::time::Duration;

use chrono::{DateTime, TimeZone, Utc};
use serde::Serialize;
use serde_saphyr::Spanned;

use crate::arming::TriggerState;
use crate::cron::{self, Cron};
use crate::execution::{PromptContext, build_prompt};
use crate::firing::Occurrence;
use crate::workflow::{
    EFFORTS, Effort, Entry, ID_RULE, Node, PERMISSIONS, Permissions, SOURCES, Step, StepSource,
    Template, TemplateError, describe, describe_as_text, fenced_block, find, invalid_yaml,
    is_valid_id, line_of, opencode_model_problem, opencode_permissions_problem, parse,
    placeholders, text_of,
};

/// The kinds a Trigger can name under `when`.
pub const AVAILABLE_KINDS: [&str; 4] = ["cron", "workflow_end", "command", "agent"];

/// The values a `command` Occurrence adds in edge mode.
const COMMAND_VALUES: [&str; 2] = ["stdout", "exit-code"];

const COMMAND_KEYS: [&str; 5] = ["run", "every", "timeout", "mode", "on"];

/// The keys of a `command` in structured mode: `values` takes `on`'s place.
const STRUCTURED_COMMAND_KEYS: [&str; 5] = ["run", "every", "timeout", "mode", "values"];

/// The modes of a `command` this version of vibetrace runs.
const AVAILABLE_COMMAND_MODES: [&str; 2] = ["edge", "structured"];

/// The keys of an `agent`: it has no `timeout`, a check runs until its
/// process exits.
const AGENT_KEYS: [&str; 8] = [
    "every",
    "source",
    "model",
    "effort",
    "permissions",
    "skills",
    "values",
    "prompt",
];

/// The shortest `every` of a command (and of an agent).
const MIN_EVERY: Duration = Duration::from_secs(60);

/// A command's timeout when the file gives none.
pub const DEFAULT_COMMAND_TIMEOUT: Duration = Duration::from_secs(60);

/// The longest timeout a command may ask for.
pub const MAX_COMMAND_TIMEOUT: Duration = Duration::from_secs(600);

/// The values every Occurrence provides, whatever the kind.
const OCCURRENCE_VALUES: [&str; 2] = ["key", "subject"];

/// The values a `workflow_end` Occurrence adds, besides
/// `deliverable-<step>`.
const WORKFLOW_END_VALUES: [&str; 3] = ["workflow-id", "workflow-name", "workflow-status"];

/// The value a `cron` Occurrence adds.
const CRON_VALUES: [&str; 1] = ["scheduled-at"];

/// Each value a trigger inserts into the Workflow's name or inputs is cut
/// past this many bytes.
pub const MAX_VALUE_BYTES: usize = 64 * 1024;

/// What a cut value ends with.
const TRUNCATION_MARK: &str = "… [truncated]";

/// The longest Workflow name a trigger gives (`validate_name`'s rule).
const MAX_NAME_CHARS: usize = 100;

const TOP_LEVEL_KEYS: [&str; 6] = [
    "version",
    "description",
    "when",
    "template",
    "name",
    "inputs",
];
const WORKFLOW_END_KEYS: [&str; 2] = ["template", "status"];

/// What a Trigger watches, as the API names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum TriggerKind {
    Cron,
    WorkflowEnd,
    Command,
    Agent,
}

impl TriggerKind {
    /// How a file spells the kind.
    pub fn name(self) -> &'static str {
        match self {
            TriggerKind::Cron => "cron",
            TriggerKind::WorkflowEnd => "workflow_end",
            TriggerKind::Command => "command",
            TriggerKind::Agent => "agent",
        }
    }

    /// The kind a file spells `name`, available or not.
    pub fn parse(name: &str) -> Option<TriggerKind> {
        match name {
            "cron" => Some(TriggerKind::Cron),
            "workflow_end" => Some(TriggerKind::WorkflowEnd),
            "command" => Some(TriggerKind::Command),
            "agent" => Some(TriggerKind::Agent),
            _ => None,
        }
    }
}

/// A validated trigger: what the file says, defaults applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trigger {
    pub description: Option<String>,
    pub when: When,
    /// The template the trigger launches.
    pub template: String,
    /// The Workflow's name, with its markers; `None` for the default.
    pub name: Option<String>,
    /// The text of each Workflow input, in the file's order.
    pub inputs: Vec<(String, String)>,
}

impl Trigger {
    /// The kind's name, as the file spells it.
    pub fn kind(&self) -> &'static str {
        self.when.kind().name()
    }

    /// The session an `agent` check runs, as the step it is run like (the
    /// arguments and rules of a step, ADR 0026 for OpenCode): autonomous,
    /// with no gate, no item and no Step input. `None` for any other kind.
    pub fn agent_step(&self) -> Option<Step> {
        let When::Agent {
            source,
            model,
            effort,
            permissions,
            skills,
            prompt,
            ..
        } = &self.when
        else {
            return None;
        };
        Some(Step {
            id: "trigger-check".to_string(),
            source: *source,
            model: model.clone(),
            effort: *effort,
            interactive: false,
            gate: false,
            skills: skills.clone(),
            needs: Vec::new(),
            for_each: None,
            parallel: false,
            input: None,
            prompt: prompt.clone(),
            deliverable: None,
            permissions: *permissions,
            deliverables_from: Vec::new(),
        })
    }

    /// The prompt of an `agent` check, in this order: the file's `prompt`, a
    /// line for each skill (`skill_paths`, relative to the repository root),
    /// the deliverable instruction of a step, the format of the occurrences
    /// block ([`occurrences_format_instruction`]) and where it goes, then the
    /// values each Occurrence holds. The keys already consumed are never
    /// part of it: vibetrace drops them, not the model. `None` for any other
    /// kind.
    pub fn agent_prompt(&self, skill_paths: &[String]) -> Option<String> {
        let step = self.agent_step()?;
        let When::Agent { values, .. } = &self.when else {
            return None;
        };
        let mut prompt = build_prompt(
            &step,
            &PromptContext {
                skill_paths: skill_paths.to_vec(),
                ..PromptContext::default()
            },
        );
        prompt.push_str("\n\n");
        prompt.push_str(&occurrences_format_instruction(values));
        prompt.push_str("\n\nThe occurrences block goes inside the deliverable.\n\n");
        prompt.push_str("Each occurrence's `values` object holds a string for ");
        if values.is_empty() {
            prompt.push_str("no value: leave it empty.");
        } else {
            let names: Vec<String> = values.iter().map(|id| format!("`{id}`")).collect();
            prompt.push_str(&format!(
                "each of these values, and for no other: {}.",
                names.join(", ")
            ));
        }
        Some(prompt)
    }

    /// Whether arming runs a Baseline check, which consumes the Occurrences
    /// present at that moment without launching anything: a structured
    /// command does, and so does an agent (a paid session). Edge mode has
    /// none (its previous result is unknown), nor do `cron` and
    /// `workflow_end`, whose Baseline is the Arming's date.
    pub fn has_baseline_check(&self) -> bool {
        !self.is_manual_only()
            && matches!(
                self.when,
                When::Command {
                    mode: CommandMode::Structured { .. },
                    ..
                } | When::Agent { .. }
            )
    }

    /// Whether the trigger is a `command` or an `agent` without `every`: it
    /// is checked only by a Manual check, has no Next due time and no
    /// Baseline check.
    pub fn is_manual_only(&self) -> bool {
        self.when.is_manual_only()
    }
}

/// What a trigger watches, with the kind's own fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum When {
    Command {
        /// The program and its arguments, one per value: never a shell.
        run: Vec<String>,
        /// How often the command runs, since the last check started.
        /// `None`: manual only, checked only by a Manual check.
        every: Option<Duration>,
        /// How long a check may last before its process group is killed.
        timeout: Duration,
        mode: CommandMode,
    },
    Cron {
        /// The expression as the file writes it.
        expression: String,
        rule: Cron,
    },
    WorkflowEnd {
        /// The watched template.
        template: String,
        statuses: Vec<EndStatus>,
    },
    /// A short autonomous session, with the arguments and rules of a step.
    Agent {
        /// How often the agent runs, since the last check started.
        /// `None`: manual only, checked only by a Manual check.
        every: Option<Duration>,
        source: StepSource,
        model: String,
        effort: Effort,
        permissions: Permissions,
        /// The skills it is told to read, in the file's order.
        skills: Vec<String>,
        /// The values each Occurrence it gives holds.
        values: Vec<String>,
        /// What the file asks the agent to look for.
        prompt: String,
    },
}

impl When {
    /// A `command` or `agent` with no `every`.
    pub fn is_manual_only(&self) -> bool {
        matches!(
            self,
            When::Command { every: None, .. } | When::Agent { every: None, .. }
        )
    }

    /// The kind this `when` names.
    pub fn kind(&self) -> TriggerKind {
        match self {
            When::Cron { .. } => TriggerKind::Cron,
            When::WorkflowEnd { .. } => TriggerKind::WorkflowEnd,
            When::Command { .. } => TriggerKind::Command,
            When::Agent { .. } => TriggerKind::Agent,
        }
    }
}

/// When vibetrace will next check a trigger on its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NextDue {
    /// At this time.
    At(DateTime<Utc>),
    /// The first check of an Arming, or one whose time has passed with
    /// nothing running: it starts right away.
    AtOnce,
    /// `every` has passed while a check is still running: the next check
    /// waits for it to end.
    AfterCurrentCheck,
}

/// The Next due time of a trigger (spec #407, ADR 0047), computed when read
/// and never stored. `None` when there is none: a `workflow_end` trigger, and
/// a trigger that does not run (`state` is not `Armed`, or `paused`).
/// `last_check_started` is the start of the latest `command` or `agent`
/// check, `checking` whether one is running now, and `zone` the time zone a
/// cron expression is read in.
pub fn next_due<Tz: TimeZone>(
    when: &When,
    state: TriggerState,
    paused: bool,
    last_check_started: Option<DateTime<Utc>>,
    checking: bool,
    now: DateTime<Utc>,
    zone: &Tz,
) -> Option<NextDue> {
    if state != TriggerState::Armed || paused {
        return None;
    }
    match when {
        When::Cron { rule, .. } => rule
            .next_after(&now.with_timezone(zone))
            .map(|due| NextDue::At(due.with_timezone(&Utc))),
        When::Command { every, .. } | When::Agent { every, .. } => {
            let every = (*every)?;
            let Some(started) = last_check_started else {
                return Some(NextDue::AtOnce);
            };
            let due = started.checked_add_signed(chrono::Duration::from_std(every).ok()?)?;
            if due > now {
                Some(NextDue::At(due))
            } else if checking {
                Some(NextDue::AfterCurrentCheck)
            } else {
                Some(NextDue::AtOnce)
            }
        }
        _ => None,
    }
}

/// How a `command` turns its results into Occurrences.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandMode {
    /// Fires once on the transition into the result `on` names.
    Edge { on: EdgeOn },
    /// Prints one JSON line per Occurrence ([`parse_structured`]), with the
    /// `values` it declares.
    Structured { values: Vec<String> },
}

/// The result of a command an edge-mode trigger fires on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EdgeOn {
    Failure,
    Success,
}

/// A status a Workflow end can fire on. `cancelled` is not one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndStatus {
    Done,
    Failed,
}

/// What the validation needs to know of one template of the repository: the
/// names a trigger refers to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemplateFacts {
    pub name: String,
    /// Whether the template passes `workflow::check`; the other fields are
    /// empty when it does not.
    pub valid: bool,
    /// Its Workflow input ids, in declaration order.
    pub inputs: Vec<String>,
    /// Its step ids.
    pub steps: Vec<String>,
    /// Whether a step declares the deprecated Step input.
    pub uses_step_input: bool,
}

impl TemplateFacts {
    pub fn of(name: &str, template: &Template) -> TemplateFacts {
        TemplateFacts {
            name: name.to_string(),
            valid: true,
            inputs: template
                .inputs
                .iter()
                .map(|input| input.id.clone())
                .collect(),
            steps: template.steps.iter().map(|step| step.id.clone()).collect(),
            uses_step_input: template.steps.iter().any(|step| step.input.is_some()),
        }
    }

    /// A template that exists but fails its own validation.
    pub fn invalid(name: &str) -> TemplateFacts {
        TemplateFacts {
            name: name.to_string(),
            valid: false,
            inputs: Vec::new(),
            steps: Vec::new(),
            uses_step_input: false,
        }
    }
}

/// What can be read of a trigger file whether it is valid or not: its
/// description, its kind (when `when` holds exactly one kind) and the
/// template it names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Peek {
    pub description: Option<String>,
    pub kind: Option<TriggerKind>,
    pub template: Option<String>,
}

/// [`Peek`] at `text`; every field is `None` for a text that is not a
/// mapping.
pub fn peek(text: &str) -> Peek {
    let mut found = Peek {
        description: None,
        kind: None,
        template: None,
    };
    let Ok(root) = parse(text) else {
        return found;
    };
    let Node::Map(entries) = &root.value else {
        return found;
    };
    found.description = find(entries, "description").and_then(|entry| text_of(&entry.value.value));
    found.template = find(entries, "template").and_then(|entry| text_of(&entry.value.value));
    if let Some(entry) = find(entries, "when")
        && let Node::Map(kinds) = &entry.value.value
        && let [only] = kinds.as_slice()
    {
        found.kind = TriggerKind::parse(&only.key.value);
    }
    found
}

/// Whether `text` is a trigger file rather than a template: a mapping with a
/// top-level `when` key.
pub fn is_trigger(text: &str) -> bool {
    match parse(text) {
        Ok(root) => match &root.value {
            Node::Map(entries) => find(entries, "when").is_some(),
            _ => false,
        },
        Err(_) => false,
    }
}

/// One `workflow_end` trigger as the cycle rule sees it: the Workflows of the
/// `watched` template launch Workflows of the `launched` one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edge {
    /// The trigger's name (its file's stem).
    pub trigger: String,
    pub watched: String,
    pub launched: String,
}

/// The edge of the trigger `trigger` whose text is `text`, when it is a
/// `workflow_end` trigger that names both templates, even if it has other
/// errors.
pub fn edge_of(trigger: &str, text: &str) -> Option<Edge> {
    let root = parse(text).ok()?;
    edge_in(trigger, &root).map(|(edge, _)| edge)
}

/// The edge of a parsed trigger and the line of its `workflow_end` key.
fn edge_in(trigger: &str, root: &Spanned<Node>) -> Option<(Edge, Option<u32>)> {
    let Node::Map(entries) = &root.value else {
        return None;
    };
    let Node::Map(kinds) = &find(entries, "when")?.value.value else {
        return None;
    };
    let end = find(kinds, "workflow_end")?;
    let Node::Map(body) = &end.value.value else {
        return None;
    };
    let edge = Edge {
        trigger: trigger.to_string(),
        watched: text_of(&find(body, "template")?.value.value)?,
        launched: text_of(&find(entries, "template")?.value.value)?,
    };
    Some((edge, line_of(&end.key.referenced)))
}

/// The cycle the edge of `trigger` closes among `edges`, as the templates
/// along it (the first one repeated at the end), or `None` when it closes
/// none. The triggers are added in name order, which is the order of their
/// files; an edge that closes a cycle is left out, so a later trigger is
/// judged without it.
pub fn closing_cycle(edges: &[Edge], trigger: &str) -> Option<Vec<String>> {
    let mut sorted = edges.to_vec();
    sorted.sort_by(|a, b| a.trigger.cmp(&b.trigger));
    let mut added: Vec<Edge> = Vec::new();
    for edge in sorted {
        match path(&added, &edge.launched, &edge.watched) {
            Some(back) if edge.trigger == trigger => {
                let mut cycle = vec![edge.watched.clone()];
                cycle.extend(back);
                return Some(cycle);
            }
            Some(_) => {}
            None => added.push(edge),
        }
    }
    None
}

/// The templates from `from` to `to` by following `edges` (`from` first,
/// `to` last), the shortest way; `[from]` when they are the same.
fn path(edges: &[Edge], from: &str, to: &str) -> Option<Vec<String>> {
    let mut reached: Vec<(String, Option<String>)> = vec![(from.to_string(), None)];
    let mut next = 0;
    while next < reached.len() {
        let node = reached[next].0.clone();
        if node == to {
            let mut way = vec![node];
            let mut at = next;
            while let Some(previous) = &reached[at].1 {
                way.push(previous.clone());
                at = reached.iter().position(|(name, _)| name == previous)?;
            }
            way.reverse();
            return Some(way);
        }
        for edge in edges.iter().filter(|edge| edge.watched == node) {
            if !reached.iter().any(|(name, _)| *name == edge.launched) {
                reached.push((edge.launched.clone(), Some(node.clone())));
            }
        }
        next += 1;
    }
    None
}

/// A Workflow name given by a trigger: control characters become spaces and
/// the name is cut to 100 characters. Never a refusal. Empty when the name
/// is blank: the default name applies.
pub fn sanitize_name(raw: &str) -> String {
    raw.trim()
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(MAX_NAME_CHARS)
        .collect()
}

/// `value`, cut to [`MAX_VALUE_BYTES`] on a character boundary and ending
/// with a truncation mark when it was longer.
pub fn cap_value(value: &str) -> String {
    if value.len() <= MAX_VALUE_BYTES {
        return value.to_string();
    }
    let mut end = MAX_VALUE_BYTES;
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{TRUNCATION_MARK}", &value[..end])
}

/// `text` with each marker that names one of `values` replaced by its
/// (capped) value, in one pass: an inserted text is never read again. A
/// marker that names no value stays as written.
pub fn substitute(text: &str, values: &[(String, String)]) -> String {
    let mut out = String::new();
    let mut from = 0;
    for placeholder in placeholders(text) {
        let Some((_, value)) = values.iter().find(|(name, _)| *name == placeholder.name) else {
            continue;
        };
        out.push_str(&text[from..placeholder.range.start]);
        out.push_str(&cap_value(value));
        from = placeholder.range.end;
    }
    out.push_str(&text[from..]);
    out
}

/// A Workflow that ended, as a `workflow_end` trigger reads it: the facts of
/// its end and the deliverable of each of its steps (`""` for a step with
/// none).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EndedWorkflow {
    pub id: i64,
    pub name: String,
    pub template: String,
    pub status: EndStatus,
    pub ended_at: DateTime<Utc>,
    pub deliverables: Vec<(String, String)>,
}

impl EndStatus {
    /// The status as the `workflow-status` value spells it.
    pub fn name(self) -> &'static str {
        match self {
            EndStatus::Done => "done",
            EndStatus::Failed => "failed",
        }
    }
}

/// The result of a finished Trigger check (spec #407, ADR 0047): it found
/// `occurrences` Occurrences (possibly none, counted before the consumed keys
/// are set aside), or it failed (the reason is the Trigger check failure the
/// manager records, not copied here).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckResult {
    Found { occurrences: u32 },
    Failed,
}

/// The Trigger check the end of `ended` is for a `workflow_end` trigger
/// (spec #407, ADR 0047): `None` when it is not a check of this trigger (a
/// Workflow of another template than `watched`, or an end at or before
/// `armed_at`), otherwise a check that found one Occurrence when the status is
/// one of `statuses` and none when it is not.
pub fn workflow_end_check(
    watched: &str,
    statuses: &[EndStatus],
    armed_at: DateTime<Utc>,
    ended: &EndedWorkflow,
) -> Option<CheckResult> {
    if ended.template != watched || ended.ended_at <= armed_at {
        return None;
    }
    let occurrences = u32::from(statuses.contains(&ended.status));
    Some(CheckResult::Found { occurrences })
}

/// The Occurrence a `workflow_end` trigger finds in `ended`, if any: the
/// Workflow is of the `watched` template, ended in one of `statuses` and
/// strictly after the trigger was armed (`armed_at`: the Baseline of this
/// kind, so arming never replays the past). The key and the Subject are the
/// Workflow's id; the values are `workflow-id`, `workflow-name`,
/// `workflow-status` and `deliverable-<step>` for each step.
pub fn workflow_end_occurrence(
    watched: &str,
    statuses: &[EndStatus],
    armed_at: DateTime<Utc>,
    ended: &EndedWorkflow,
) -> Option<Occurrence> {
    if ended.template != watched || !statuses.contains(&ended.status) || ended.ended_at <= armed_at
    {
        return None;
    }
    let id = ended.id.to_string();
    let mut values = BTreeMap::new();
    values.insert("workflow-id".to_string(), id.clone());
    values.insert("workflow-name".to_string(), ended.name.clone());
    values.insert(
        "workflow-status".to_string(),
        ended.status.name().to_string(),
    );
    for (step, deliverable) in &ended.deliverables {
        values.insert(format!("deliverable-{step}"), deliverable.clone());
    }
    Some(Occurrence {
        key: id.clone(),
        subject: Some(id),
        values,
    })
}

/// The Occurrence of the cron due time `due`: its key is [`cron::due_key`]
/// (so a repeated hour has two), it has no Subject and its one value is
/// `scheduled-at`, the due time on its wall clock.
pub fn cron_occurrence<Tz: chrono::TimeZone>(due: &DateTime<Tz>) -> Occurrence
where
    Tz::Offset: std::fmt::Display,
{
    let mut values = BTreeMap::new();
    values.insert("scheduled-at".to_string(), cron::scheduled_at(due));
    Occurrence {
        key: cron::due_key(due),
        subject: None,
        values,
    }
}

/// The Occurrence of a Manual check of a `cron` trigger, made at `clicked`:
/// its key is `manual:` followed by [`cron::due_key`] (so it never collides
/// with a due time), it has no Subject and its one value is `scheduled-at`,
/// the click time on its wall clock.
pub fn cron_manual_occurrence<Tz: chrono::TimeZone>(clicked: &DateTime<Tz>) -> Occurrence
where
    Tz::Offset: std::fmt::Display,
{
    let mut occurrence = cron_occurrence(clicked);
    occurrence.key = format!("manual:{}", occurrence.key);
    occurrence
}

/// The Occurrence an edge-mode `command` finds in one result: it fires when
/// the result is the one `on` names and the previous result was not (or there
/// was none yet since the Arming: `previous_succeeded` is `None`). Its key is
/// `exit:<n>@<check date>` (RFC 3339, to the second), it has no Subject and
/// its values are `exit-code` and `stdout`. `stdout_cut` says the runner cut
/// stdout at 64 KiB: the value then ends with the truncation mark, within
/// the [`MAX_VALUE_BYTES`] cap.
pub fn edge_occurrence<Tz: chrono::TimeZone>(
    on: EdgeOn,
    previous_succeeded: Option<bool>,
    exit_code: i32,
    stdout: &str,
    stdout_cut: bool,
    checked_at: &DateTime<Tz>,
) -> Option<Occurrence>
where
    Tz::Offset: std::fmt::Display,
{
    let succeeded = exit_code == 0;
    let matches = |succeeded: bool| match on {
        EdgeOn::Failure => !succeeded,
        EdgeOn::Success => succeeded,
    };
    if !matches(succeeded) || previous_succeeded.is_some_and(matches) {
        return None;
    }
    let mut values = BTreeMap::new();
    values.insert("exit-code".to_string(), exit_code.to_string());
    let stdout = if stdout_cut {
        let mut end = stdout.len().min(MAX_VALUE_BYTES - TRUNCATION_MARK.len());
        while !stdout.is_char_boundary(end) {
            end -= 1;
        }
        format!("{}{TRUNCATION_MARK}", &stdout[..end])
    } else {
        stdout.to_string()
    };
    values.insert("stdout".to_string(), stdout);
    Some(Occurrence {
        key: format!("exit:{exit_code}@{}", cron::due_key(checked_at)),
        subject: None,
        values,
    })
}

/// What a structured `command` printed: the Occurrences of its good lines and
/// a problem for each bad one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StructuredOutput {
    pub occurrences: Vec<Occurrence>,
    pub problems: Vec<StructuredProblem>,
}

/// A line of structured output that is no Occurrence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StructuredProblem {
    /// Its number in the output, from 1, blank lines counted.
    pub line: usize,
    pub reason: String,
}

impl StructuredOutput {
    /// The reason of the Trigger check failure the bad lines make: the first
    /// one, and how many others there are; `None` when every line is good.
    pub fn failure(&self) -> Option<String> {
        let (first, others) = self.problems.split_first()?;
        let mut reason = format!("line {}: {}", first.line, first.reason);
        match others.len() {
            0 => {}
            1 => reason.push_str(" (and 1 more bad line)"),
            more => reason.push_str(&format!(" (and {more} more bad lines)")),
        }
        Some(reason)
    }
}

/// Reads the output of a structured `command`: one JSON object per line,
/// `{"key", "subject"?, "values"}`, with a non-empty one-line string `key`,
/// an optional one-line string `subject` and a `values` object that holds a
/// string for each of the `declared` values (the others are ignored). Blank
/// lines are ignored; a bad line is a problem with its number and the other
/// lines still count. `cut` says the output was cut at 64 KiB: what followed
/// is lost, which is a problem too.
pub fn parse_structured(output: &str, cut: bool, declared: &[String]) -> StructuredOutput {
    let mut occurrences = Vec::new();
    let mut problems = Vec::new();
    let mut lines = 0;
    for (index, text) in output.lines().enumerate() {
        lines = index + 1;
        if text.trim().is_empty() {
            continue;
        }
        match structured_line(text, declared) {
            Ok(occurrence) => occurrences.push(occurrence),
            Err(reason) => problems.push(StructuredProblem {
                line: lines,
                reason,
            }),
        }
    }
    if cut {
        problems.push(StructuredProblem {
            line: lines + 1,
            reason: "the output is longer than 64 KiB, the rest was ignored".to_string(),
        });
    }
    StructuredOutput {
        occurrences,
        problems,
    }
}

/// What an agent check is told about the occurrences block its deliverable
/// must hold: the block, its lines and their keys, with an example whose
/// values are the `declared` ones. It lives next to [`parse_occurrences`] so
/// that what vibetrace asks for and what it accepts cannot diverge.
pub fn occurrences_format_instruction(declared: &[String]) -> String {
    let values = |value: &str| -> String {
        let pairs: Vec<String> = declared
            .iter()
            .map(|id| format!("\"{id}\":\"{value}\""))
            .collect();
        format!("{{{}}}", pairs.join(","))
    };
    format!(
        "The deliverable must list what you found, one occurrence per thing that should launch a workflow. Put the list in exactly one fenced code block whose info string is `occurrences`, with one JSON object per line and nothing else in the block (an empty block means you found nothing). Each object has these keys, and no other:\n\n\
         - `key` (required, one line, not empty): a stable identity of the occurrence. The same thing found again must get the same key, and a new thing a new one.\n\
         - `subject` (optional, one line): what the occurrence is about, such as a pull request. Occurrences of the same subject launch one workflow at a time.\n\
         - `values` (required): an object of strings.\n\n\
         Example with two occurrences, the second one about no subject:\n\n\
         ```occurrences\n\
         {{\"key\":\"item-12@3f9c2ab\",\"subject\":\"item-12\",\"values\":{}}}\n\
         {{\"key\":\"item-15@81d0e4c\",\"values\":{}}}\n\
         ```",
        values("example"),
        values("example"),
    )
}

/// Reads the occurrences block of an agent check's deliverable: the one
/// fenced block whose info string is `occurrences`, with the line rules of
/// [`parse_structured`] (line 1 is the first line after the opening fence).
/// An empty block means no Occurrence. `Err` is the reason of the Trigger
/// check failure when the deliverable has no such block, several, or one
/// that is never closed.
pub fn parse_occurrences(
    deliverable: &str,
    declared: &[String],
) -> Result<StructuredOutput, String> {
    let block = fenced_block(deliverable, "occurrences")?;
    Ok(parse_structured(&block, false, declared))
}

fn structured_line(text: &str, declared: &[String]) -> Result<Occurrence, String> {
    let parsed: serde_json::Value =
        serde_json::from_str(text.trim()).map_err(|err| format!("not a JSON object: {err}"))?;
    let serde_json::Value::Object(object) = parsed else {
        return Err("not a JSON object".to_string());
    };
    let key = one_line(object.get("key"), "key")?.ok_or("missing \"key\"")?;
    let subject = one_line(object.get("subject"), "subject")?;
    let values = match object.get("values") {
        None => return Err("missing \"values\"".to_string()),
        Some(serde_json::Value::Object(values)) => values,
        Some(_) => return Err("\"values\" must be an object of strings".to_string()),
    };
    let mut kept = BTreeMap::new();
    for id in declared {
        match values.get(id) {
            None => return Err(format!("missing value {id:?}")),
            Some(serde_json::Value::String(value)) => {
                kept.insert(id.clone(), value.clone());
            }
            Some(_) => return Err(format!("value {id:?} must be a string")),
        }
    }
    Ok(Occurrence {
        key,
        subject,
        values: kept,
    })
}

/// The text of the optional field `name`: a non-empty string of one line.
/// `None` when it is absent or `null`.
fn one_line(field: Option<&serde_json::Value>, name: &str) -> Result<Option<String>, String> {
    let text = match field {
        None | Some(serde_json::Value::Null) => return Ok(None),
        Some(serde_json::Value::String(text)) => text,
        Some(_) => return Err(format!("\"{name}\" must be a string")),
    };
    if text.trim().is_empty() {
        return Err(format!("\"{name}\" must not be empty"));
    }
    if text.contains(['\n', '\r']) {
        return Err(format!("\"{name}\" must be a single line"));
    }
    Ok(Some(text.clone()))
}

/// What a trigger gives the Workflow it launches for one Occurrence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchTexts {
    /// The Workflow's name, cleaned and cut ([`sanitize_name`]); `None` when
    /// the file gives none or it is blank, and the default name applies.
    pub name: Option<String>,
    /// The text of each Workflow input, by input id.
    pub inputs: BTreeMap<String, String>,
}

/// The name and the Workflow inputs of the Workflow `trigger` launches for
/// `occurrence`: each marker is replaced in one pass by `{{key}}`,
/// `{{subject}}` (empty without a Subject) or one of the Occurrence's
/// values, so an inserted text is never read for markers again.
pub fn launch_texts(trigger: &Trigger, occurrence: &Occurrence) -> LaunchTexts {
    let mut values = vec![
        ("key".to_string(), occurrence.key.clone()),
        (
            "subject".to_string(),
            occurrence.subject.clone().unwrap_or_default(),
        ),
    ];
    values.extend(
        occurrence
            .values
            .iter()
            .map(|(name, value)| (name.clone(), value.clone())),
    );
    let name = trigger
        .name
        .as_ref()
        .map(|name| sanitize_name(&substitute(name, &values)))
        .filter(|name| !name.trim().is_empty());
    let inputs = trigger
        .inputs
        .iter()
        .map(|(id, text)| (id.clone(), substitute(text, &values)))
        .collect();
    LaunchTexts { name, inputs }
}

/// A duration as a trigger file writes it (`every`, `timeout`): a positive
/// integer and one unit, `s`, `m` or `h`.
pub fn parse_duration(text: &str) -> Result<Duration, String> {
    let malformed = || {
        format!(
            "malformed duration {text:?}, use a positive integer and one unit s, m or h (90s, 30m, 2h)"
        )
    };
    let digits = text.strip_suffix(['s', 'm', 'h']).ok_or_else(malformed)?;
    if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
        return Err(malformed());
    }
    let count: u64 = digits.parse().map_err(|_| malformed())?;
    let seconds = match text.chars().last() {
        Some('m') => count.checked_mul(60),
        Some('h') => count.checked_mul(3600),
        _ => Some(count),
    };
    match seconds {
        Some(seconds) if seconds > 0 => Ok(Duration::from_secs(seconds)),
        _ => Err(malformed()),
    }
}

/// Validates a trigger's text. A trigger with any error is invalid as a
/// whole: the result is the trigger, or every error, sorted by line with the
/// errors that have no line last. `name` is the trigger's name (its file's
/// stem), `templates` are the repository's, `edges` those of its
/// `workflow_end` triggers, for the cycle rule, and `skills` the names of its
/// skills, which an agent may list.
pub fn check(
    name: &str,
    text: &str,
    templates: &[TemplateFacts],
    edges: &[Edge],
    skills: &HashSet<String>,
) -> Result<Trigger, Vec<TemplateError>> {
    let root = match parse(text) {
        Ok(root) => root,
        Err(err) => return Err(vec![invalid_yaml(&err)]),
    };
    let mut checker = Checker {
        errors: Vec::new(),
        templates: templates.to_vec(),
        skills: skills.clone(),
        markers: None,
    };
    let trigger = checker.trigger(&root);
    // A future format is not judged by version 1's rules.
    let supported = matches!(&root.value, Node::Map(entries)
        if matches!(find(entries, "version").map(|entry| &entry.value.value), Some(Node::Int(1))));
    if supported && let Some((own, line)) = edge_in(name, &root) {
        let mut all: Vec<Edge> = edges
            .iter()
            .filter(|edge| edge.trigger != name)
            .cloned()
            .collect();
        all.push(own);
        if let Some(cycle) = closing_cycle(&all, name) {
            checker.error(
                line,
                format!(
                    "workflow_end closes a cycle of triggers: {}",
                    cycle.join(" -> ")
                ),
            );
        }
    }
    let mut errors = checker.errors;
    match trigger {
        Some(trigger) if errors.is_empty() => Ok(trigger),
        _ => {
            errors.sort_by_key(|error| (error.line.is_none(), error.line));
            Err(errors)
        }
    }
}

struct Checker {
    errors: Vec<TemplateError>,
    templates: Vec<TemplateFacts>,
    /// The names of the repository's skills.
    skills: HashSet<String>,
    /// The values the kind provides, once the kind is known.
    markers: Option<Markers>,
}

/// The markers a trigger's texts may use, besides `key` and `subject`.
struct Markers {
    /// The kind's name, for the messages.
    kind: &'static str,
    /// The values the kind provides.
    values: &'static [&'static str],
    /// The values the file declares (a structured command's `values`).
    declared: Vec<String>,
    /// Whether the kind provides `deliverable-<step>`.
    deliverables: bool,
    /// The watched template, whose steps `deliverable-<step>` names. `None`
    /// when it is unknown or invalid (already reported).
    watched: Option<TemplateFacts>,
}

impl Checker {
    fn error(&mut self, line: Option<u32>, message: String) {
        self.errors.push(TemplateError { line, message });
    }

    fn trigger(&mut self, root: &Spanned<Node>) -> Option<Trigger> {
        let Node::Map(entries) = &root.value else {
            self.error(
                line_of(&root.referenced),
                format!(
                    "a trigger must be a mapping with the keys {}, found {}",
                    TOP_LEVEL_KEYS.join(", "),
                    describe(&root.value)
                ),
            );
            return None;
        };

        match find(entries, "version") {
            None => self.error(None, "missing required key \"version\"".to_string()),
            Some(entry) => {
                if !matches!(entry.value.value, Node::Int(1)) {
                    self.errors.clear();
                    self.error(
                        line_of(&entry.value.referenced),
                        format!(
                            "unsupported version: found {}, only version 1 is supported",
                            describe(&entry.value.value)
                        ),
                    );
                    return None;
                }
            }
        }

        for entry in entries {
            if !TOP_LEVEL_KEYS.contains(&entry.key.value.as_str()) {
                self.error(
                    line_of(&entry.key.referenced),
                    format!(
                        "unknown key {:?} at the top level, expected {}",
                        entry.key.value,
                        TOP_LEVEL_KEYS.join(", ")
                    ),
                );
            }
        }

        let description = self.optional_text(entries, "description");
        let when = self.when(entries);
        let template = self.required_text(entries, "template");
        let target = template.as_deref().and_then(|template| {
            let line = find(entries, "template").and_then(|e| line_of(&e.value.referenced));
            self.target(template, line)
        });
        let name = self.optional_text(entries, "name");
        if let (Some(Some(name)), Some(entry)) = (&name, find(entries, "name")) {
            self.markers_of("\"name\"", name, line_of(&entry.value.referenced));
        }
        let inputs = self.inputs(entries, target.as_ref());
        Some(Trigger {
            description: description?,
            when: when?,
            template: template?,
            name: name?,
            inputs: inputs?,
        })
    }

    /// A key that may be absent (`Some(None)`) and otherwise holds a string;
    /// `None` when it holds something else.
    fn optional_text(&mut self, entries: &[Entry], key: &str) -> Option<Option<String>> {
        let Some(entry) = find(entries, key) else {
            return Some(None);
        };
        match text_of(&entry.value.value) {
            Some(text) => Some(Some(text)),
            None => {
                self.error(
                    line_of(&entry.value.referenced),
                    format!(
                        "{key:?} must be a string, found {}",
                        describe_as_text(&entry.value.value)
                    ),
                );
                None
            }
        }
    }

    fn required_text(&mut self, entries: &[Entry], key: &str) -> Option<String> {
        if find(entries, key).is_none() {
            self.error(None, format!("missing required key {key:?}"));
            return None;
        }
        self.optional_text(entries, key)?
    }

    /// The facts of the template a trigger launches, when it can be launched.
    fn target(&mut self, name: &str, line: Option<u32>) -> Option<TemplateFacts> {
        let facts = self.known_template(name, line, "")?;
        if facts.uses_step_input {
            self.error(
                line,
                format!(
                    "template {name:?} asks a Step input, which a trigger cannot give: declare Workflow inputs instead"
                ),
            );
            return None;
        }
        Some(facts)
    }

    /// The facts of the repository's template `name`, or the error saying it
    /// is unknown or invalid (`prefix` starts the message).
    fn known_template(
        &mut self,
        name: &str,
        line: Option<u32>,
        prefix: &str,
    ) -> Option<TemplateFacts> {
        match self.templates.iter().find(|facts| facts.name == name) {
            None => {
                self.error(
                    line,
                    format!("{prefix}template {name:?} is not a template of this repository"),
                );
                None
            }
            Some(facts) if !facts.valid => {
                self.error(
                    line,
                    format!("{prefix}template {name:?} is invalid, fix its errors first"),
                );
                None
            }
            Some(facts) => Some(facts.clone()),
        }
    }

    /// Reports each marker of `text` that names no value of the kind, once
    /// per name. `label` says which text it is. Nothing is checked while the
    /// kind is not known.
    fn markers_of(&mut self, label: &str, text: &str, line: Option<u32>) {
        let Some(markers) = &self.markers else {
            return;
        };
        let kind = markers.kind;
        let mut problems: Vec<String> = Vec::new();
        let mut seen: Vec<String> = Vec::new();
        for placeholder in placeholders(text) {
            let name = placeholder.name;
            if seen.contains(&name) {
                continue;
            }
            seen.push(name.clone());
            if OCCURRENCE_VALUES.contains(&name.as_str())
                || markers.values.contains(&name.as_str())
                || markers.declared.contains(&name)
            {
                continue;
            }
            let step = name
                .strip_prefix("deliverable-")
                .filter(|_| markers.deliverables);
            match (step, &markers.watched) {
                (Some(_), None) => {}
                (Some(step), Some(watched)) if watched.steps.iter().any(|known| known == step) => {}
                (Some(step), Some(watched)) => problems.push(format!(
                    "{label} uses {{{{{name}}}}}, but template {:?} has no step {step:?}",
                    watched.name
                )),
                (None, _) => problems.push(format!(
                    "{label} uses {{{{{name}}}}}, which names no value of the {kind} kind"
                )),
            }
        }
        for problem in problems {
            self.error(line, problem);
        }
    }

    fn when(&mut self, entries: &[Entry]) -> Option<When> {
        let Some(entry) = find(entries, "when") else {
            self.error(None, "missing required key \"when\"".to_string());
            return None;
        };
        let line = line_of(&entry.key.referenced);
        let Node::Map(kinds) = &entry.value.value else {
            self.error(
                line,
                format!(
                    "\"when\" must be a mapping naming one kind, found {}",
                    describe(&entry.value.value)
                ),
            );
            return None;
        };
        let available = AVAILABLE_KINDS.join(", ");
        match kinds.as_slice() {
            [] => {
                self.error(
                    line,
                    format!("\"when\" names no kind, available kinds: {available}"),
                );
                None
            }
            [kind] => self.kind(kind),
            several => {
                let names: Vec<&str> = several.iter().map(|k| k.key.value.as_str()).collect();
                self.error(
                    line,
                    format!(
                        "\"when\" names {} kinds ({}), name exactly one",
                        several.len(),
                        names.join(", ")
                    ),
                );
                None
            }
        }
    }

    fn kind(&mut self, entry: &Entry) -> Option<When> {
        let name = entry.key.value.as_str();
        let line = line_of(&entry.key.referenced);
        let available = AVAILABLE_KINDS.join(", ");
        if !AVAILABLE_KINDS.contains(&name) {
            self.error(
                line,
                format!("unknown kind {name:?}, available kinds: {available}"),
            );
            return None;
        }
        match name {
            "cron" => self.cron(entry),
            "command" => self.command(entry),
            "agent" => self.agent(entry),
            _ => self.workflow_end(entry),
        }
    }

    fn command(&mut self, entry: &Entry) -> Option<When> {
        self.markers = Some(Markers {
            kind: "command",
            values: &COMMAND_VALUES,
            deliverables: false,
            declared: Vec::new(),
            watched: None,
        });
        let line = line_of(&entry.key.referenced);
        let Node::Map(body) = &entry.value.value else {
            self.error(
                line,
                format!(
                    "\"command\" must be a mapping with the keys {}, found {}",
                    COMMAND_KEYS.join(", "),
                    describe(&entry.value.value)
                ),
            );
            return None;
        };
        let structured = find(body, "mode")
            .and_then(|field| text_of(&field.value.value))
            .is_some_and(|mode| mode == "structured");
        let keys = if structured {
            &STRUCTURED_COMMAND_KEYS
        } else {
            &COMMAND_KEYS
        };
        let mut valid = true;
        for field in body {
            let key = field.key.value.as_str();
            if structured && key == "on" {
                self.error(
                    line_of(&field.key.referenced),
                    "command: \"on\" is for edge mode, structured mode reads every Occurrence from the output".to_string(),
                );
                valid = false;
            } else if !keys.contains(&key) {
                self.error(
                    line_of(&field.key.referenced),
                    format!("command: unknown key {key:?}, expected {}", keys.join(", ")),
                );
                valid = false;
            }
        }
        let run = self.command_run(body, line);
        let every = self.every_of("command", body);
        let timeout = self.command_timeout(body);
        let mode = self.command_mode(body, line);
        if let Some(CommandMode::Structured { values }) = &mode
            && let Some(markers) = &mut self.markers
        {
            markers.values = &[];
            markers.declared = values.clone();
        }
        if !valid {
            return None;
        }
        Some(When::Command {
            run: run?,
            every: every?,
            timeout: timeout?,
            mode: mode?,
        })
    }

    /// The program and arguments of `run`.
    fn command_run(&mut self, body: &[Entry], line: Option<u32>) -> Option<Vec<String>> {
        let Some(field) = find(body, "run") else {
            self.error(line, "command: missing required key \"run\"".to_string());
            return None;
        };
        let field_line = line_of(&field.value.referenced);
        let Node::Seq(items) = &field.value.value else {
            self.error(
                field_line,
                format!(
                    "command: \"run\" must be a list [program, arg...], found {}",
                    describe(&field.value.value)
                ),
            );
            return None;
        };
        if items.is_empty() {
            self.error(
                field_line,
                "command: \"run\" must name a program".to_string(),
            );
            return None;
        }
        let mut run = Vec::new();
        let mut valid = true;
        for item in items {
            match text_of(&item.value) {
                Some(text) => run.push(text),
                None => {
                    self.error(
                        line_of(&item.referenced),
                        format!(
                            "command: \"run\" must hold strings, found {}",
                            describe_as_text(&item.value)
                        ),
                    );
                    valid = false;
                }
            }
        }
        if valid && run[0].trim().is_empty() {
            self.error(
                line_of(&items[0].referenced),
                "command: the program of \"run\" must not be empty".to_string(),
            );
            return None;
        }
        valid.then_some(run)
    }

    /// The optional `every` duration of the kind `kind`, one minute at least:
    /// `Some(None)` when it is left out (manual only), `None` when it is
    /// present and refused.
    fn every_of(&mut self, kind: &str, body: &[Entry]) -> Option<Option<Duration>> {
        let Some(field) = find(body, "every") else {
            return Some(None);
        };
        let field_line = line_of(&field.value.referenced);
        let Some(text) = text_of(&field.value.value) else {
            self.error(
                field_line,
                format!(
                    "{kind}: \"every\" must be a string like 30m, found {}",
                    describe_as_text(&field.value.value)
                ),
            );
            return None;
        };
        match parse_duration(&text) {
            Ok(every) if every < MIN_EVERY => {
                self.error(
                    field_line,
                    format!("{kind}: every: {text} is under the minimum of 1m"),
                );
                None
            }
            Ok(every) => Some(Some(every)),
            Err(message) => {
                self.error(field_line, format!("{kind}: every: {message}"));
                None
            }
        }
    }

    /// The `timeout` duration, 60 s when absent, 10 min at most.
    fn command_timeout(&mut self, body: &[Entry]) -> Option<Duration> {
        let Some(field) = find(body, "timeout") else {
            return Some(DEFAULT_COMMAND_TIMEOUT);
        };
        let field_line = line_of(&field.value.referenced);
        let Some(text) = text_of(&field.value.value) else {
            self.error(
                field_line,
                format!(
                    "command: \"timeout\" must be a string like 90s, found {}",
                    describe_as_text(&field.value.value)
                ),
            );
            return None;
        };
        match parse_duration(&text) {
            Ok(timeout) if timeout > MAX_COMMAND_TIMEOUT => {
                self.error(
                    field_line,
                    format!("command: timeout: {text} is over the maximum of 10m"),
                );
                None
            }
            Ok(timeout) => Some(timeout),
            Err(message) => {
                self.error(field_line, format!("command: timeout: {message}"));
                None
            }
        }
    }

    /// The `values` a structured command declares: required, `[]` for none.
    fn structured_values(&mut self, body: &[Entry], line: Option<u32>) -> Option<CommandMode> {
        if find(body, "values").is_none() {
            self.error(
                line,
                "command: structured mode needs \"values\": a list of ids, [] for none".to_string(),
            );
            return None;
        }
        let values = self.declared_values(body);
        Some(CommandMode::Structured { values })
    }

    /// The `mode` (edge when absent) and, in edge mode, the `on` it needs.
    fn command_mode(&mut self, body: &[Entry], line: Option<u32>) -> Option<CommandMode> {
        let available = AVAILABLE_COMMAND_MODES.join(", ");
        if let Some(field) = find(body, "mode") {
            let field_line = line_of(&field.value.referenced);
            let Some(text) = text_of(&field.value.value) else {
                self.error(
                    field_line,
                    format!(
                        "command: \"mode\" must be a string, found {}",
                        describe_as_text(&field.value.value)
                    ),
                );
                return None;
            };
            match text.as_str() {
                "edge" => {}
                "structured" => return self.structured_values(body, line),
                _ => {
                    self.error(
                        field_line,
                        format!("command: unknown mode {text:?}, available modes: {available}"),
                    );
                    return None;
                }
            }
        }
        let Some(field) = find(body, "on") else {
            self.error(
                line,
                "command: edge mode needs \"on\": failure or success".to_string(),
            );
            return None;
        };
        let field_line = line_of(&field.value.referenced);
        let Some(text) = text_of(&field.value.value) else {
            self.error(
                field_line,
                format!(
                    "command: \"on\" must be a string, found {}",
                    describe_as_text(&field.value.value)
                ),
            );
            return None;
        };
        match text.as_str() {
            "failure" => Some(CommandMode::Edge {
                on: EdgeOn::Failure,
            }),
            "success" => Some(CommandMode::Edge {
                on: EdgeOn::Success,
            }),
            _ => {
                self.error(
                    field_line,
                    format!("command: unknown \"on\" value {text:?}, expected failure or success"),
                );
                None
            }
        }
    }

    fn cron(&mut self, entry: &Entry) -> Option<When> {
        self.markers = Some(Markers {
            kind: "cron",
            values: &CRON_VALUES,
            deliverables: false,
            declared: Vec::new(),
            watched: None,
        });
        let Some(expression) = text_of(&entry.value.value) else {
            self.error(
                line_of(&entry.key.referenced),
                format!(
                    "cron: must be a string, found {}",
                    describe_as_text(&entry.value.value)
                ),
            );
            return None;
        };
        match cron::parse(&expression) {
            Ok(rule) => Some(When::Cron { expression, rule }),
            Err(message) => {
                self.error(line_of(&entry.value.referenced), format!("cron: {message}"));
                None
            }
        }
    }

    fn agent(&mut self, entry: &Entry) -> Option<When> {
        self.markers = Some(Markers {
            kind: "agent",
            values: &[],
            deliverables: false,
            declared: Vec::new(),
            watched: None,
        });
        let line = line_of(&entry.key.referenced);
        let Node::Map(body) = &entry.value.value else {
            self.error(
                line,
                format!(
                    "\"agent\" must be a mapping with the keys {}, found {}",
                    AGENT_KEYS.join(", "),
                    describe(&entry.value.value)
                ),
            );
            return None;
        };
        let mut valid = true;
        for field in body {
            let key = field.key.value.as_str();
            if !AGENT_KEYS.contains(&key) {
                self.error(
                    line_of(&field.key.referenced),
                    format!(
                        "agent: unknown key {key:?}, expected {}",
                        AGENT_KEYS.join(", ")
                    ),
                );
                valid = false;
            }
        }
        let every = self.every_of("agent", body);
        let source = self.agent_choice(body, "source", &SOURCES, None, line);
        let model = self.agent_text(body, "model", line);
        let model = match (source, model) {
            (Some(StepSource::OpenCode), Some(model)) => {
                match opencode_model_problem(&model, "agent") {
                    Some(problem) => {
                        let model_line =
                            find(body, "model").and_then(|e| line_of(&e.value.referenced));
                        self.error(model_line, format!("agent: {problem}"));
                        None
                    }
                    None => Some(model),
                }
            }
            (_, model) => model,
        };
        let effort = self.agent_choice(body, "effort", &EFFORTS, None, line);
        let permissions = self.agent_choice(
            body,
            "permissions",
            &PERMISSIONS,
            Some(Permissions::Default),
            line,
        );
        let permissions = match (source, permissions) {
            (Some(StepSource::OpenCode), Some(permissions)) => {
                match opencode_permissions_problem(false, permissions) {
                    Some(problem) => {
                        let permissions_line =
                            find(body, "permissions").and_then(|e| line_of(&e.value.referenced));
                        self.error(permissions_line, format!("agent: {problem}"));
                        None
                    }
                    None => Some(permissions),
                }
            }
            (_, permissions) => permissions,
        };
        let skills = self.agent_skills(body);
        let values = if find(body, "values").is_some() {
            let values = self.declared_values(body);
            if let Some(markers) = &mut self.markers {
                markers.declared = values.clone();
            }
            Some(values)
        } else {
            self.error(line, "agent: missing required key \"values\"".to_string());
            None
        };
        let prompt = self.agent_text(body, "prompt", line);
        if !valid {
            return None;
        }
        Some(When::Agent {
            every: every?,
            source: source?,
            model: model?,
            effort: effort?,
            permissions: permissions?,
            skills: skills?,
            values: values?,
            prompt: prompt?,
        })
    }

    /// A required, non-empty string key of an `agent`.
    fn agent_text(&mut self, body: &[Entry], key: &str, line: Option<u32>) -> Option<String> {
        let Some(field) = find(body, key) else {
            self.error(line, format!("agent: missing required key {key:?}"));
            return None;
        };
        let field_line = line_of(&field.value.referenced);
        match text_of(&field.value.value) {
            Some(text) if text.trim().is_empty() => {
                self.error(field_line, format!("agent: {key:?} must not be empty"));
                None
            }
            Some(text) => Some(text),
            None => {
                self.error(
                    field_line,
                    format!(
                        "agent: {key:?} must be a string, found {}",
                        describe_as_text(&field.value.value)
                    ),
                );
                None
            }
        }
    }

    /// A key of an `agent` whose value is one of `accepted`'s names, as a
    /// step's. `default` is what an absent key means; `None` makes it
    /// required.
    fn agent_choice<T: Copy>(
        &mut self,
        body: &[Entry],
        key: &str,
        accepted: &[(&str, T)],
        default: Option<T>,
        line: Option<u32>,
    ) -> Option<T> {
        let Some(field) = find(body, key) else {
            if default.is_none() {
                self.error(line, format!("agent: missing required key {key:?}"));
            }
            return default;
        };
        let names: Vec<&str> = accepted.iter().map(|(name, _)| *name).collect();
        let field_line = line_of(&field.value.referenced);
        let Node::Str(text) = &field.value.value else {
            self.error(
                field_line,
                format!(
                    "agent: {key:?} must be one of {}, found {}",
                    names.join(", "),
                    describe(&field.value.value)
                ),
            );
            return None;
        };
        let found = accepted
            .iter()
            .find(|(name, _)| name == text)
            .map(|(_, value)| *value);
        if found.is_none() {
            self.error(
                field_line,
                format!(
                    "agent: unknown {key} {text:?}, expected one of {}",
                    names.join(", ")
                ),
            );
        }
        found
    }

    /// The `skills` an agent reads (none when absent): each must be a skill
    /// of the repository and be listed once.
    fn agent_skills(&mut self, body: &[Entry]) -> Option<Vec<String>> {
        let Some(field) = find(body, "skills") else {
            return Some(Vec::new());
        };
        let Node::Seq(items) = &field.value.value else {
            self.error(
                line_of(&field.value.referenced),
                format!(
                    "agent: \"skills\" must be a list, found {}",
                    describe(&field.value.value)
                ),
            );
            return None;
        };
        let mut skills: Vec<String> = Vec::new();
        let mut valid = true;
        for item in items {
            let line = line_of(&item.referenced);
            let Some(name) = text_of(&item.value).filter(|name| !name.trim().is_empty()) else {
                self.error(
                    line,
                    format!(
                        "agent: \"skills\" must hold names, found {}",
                        describe_as_text(&item.value)
                    ),
                );
                valid = false;
                continue;
            };
            if skills.contains(&name) {
                self.error(line, format!("agent: \"skills\" lists {name:?} twice"));
                valid = false;
            } else if !self.skills.contains(&name) {
                self.error(
                    line,
                    format!(
                        "agent: skill {name:?} not found in .agents/skills/ or .claude/skills/"
                    ),
                );
                valid = false;
            }
            skills.push(name);
        }
        valid.then_some(skills)
    }

    fn workflow_end(&mut self, entry: &Entry) -> Option<When> {
        let line = line_of(&entry.key.referenced);
        let Node::Map(body) = &entry.value.value else {
            self.error(
                line,
                format!(
                    "\"workflow_end\" must be a mapping with the keys {}, found {}",
                    WORKFLOW_END_KEYS.join(", "),
                    describe(&entry.value.value)
                ),
            );
            return None;
        };
        for field in body {
            if !WORKFLOW_END_KEYS.contains(&field.key.value.as_str()) {
                self.error(
                    line_of(&field.key.referenced),
                    format!(
                        "workflow_end: unknown key {:?}, expected {}",
                        field.key.value,
                        WORKFLOW_END_KEYS.join(", ")
                    ),
                );
            }
        }
        self.markers = Some(Markers {
            kind: "workflow_end",
            values: &WORKFLOW_END_VALUES,
            deliverables: true,
            declared: Vec::new(),
            watched: None,
        });
        let template = match find(body, "template") {
            None => {
                self.error(
                    line,
                    "workflow_end: missing required key \"template\"".to_string(),
                );
                None
            }
            Some(field) => match text_of(&field.value.value) {
                Some(text) => {
                    let watched = self.known_template(
                        &text,
                        line_of(&field.value.referenced),
                        "workflow_end: ",
                    );
                    if let Some(markers) = &mut self.markers {
                        markers.watched = watched;
                    }
                    Some(text)
                }
                None => {
                    self.error(
                        line_of(&field.value.referenced),
                        format!(
                            "workflow_end: \"template\" must be a string, found {}",
                            describe_as_text(&field.value.value)
                        ),
                    );
                    None
                }
            },
        };
        let statuses = self.statuses(body);
        Some(When::WorkflowEnd {
            template: template?,
            statuses: statuses?,
        })
    }

    /// The `status` list; `[done]` when absent.
    fn statuses(&mut self, body: &[Entry]) -> Option<Vec<EndStatus>> {
        let Some(field) = find(body, "status") else {
            return Some(vec![EndStatus::Done]);
        };
        let Node::Seq(items) = &field.value.value else {
            self.error(
                line_of(&field.value.referenced),
                format!(
                    "workflow_end: \"status\" must be a list, found {}",
                    describe(&field.value.value)
                ),
            );
            return None;
        };
        if items.is_empty() {
            self.error(
                line_of(&field.value.referenced),
                "workflow_end: \"status\" must not be empty".to_string(),
            );
            return None;
        }
        let mut statuses = Vec::new();
        let mut valid = true;
        for item in items {
            let line = line_of(&item.referenced);
            let Some(text) = text_of(&item.value) else {
                self.error(
                    line,
                    format!(
                        "workflow_end: \"status\" must hold strings, found {}",
                        describe_as_text(&item.value)
                    ),
                );
                valid = false;
                continue;
            };
            let status = match text.as_str() {
                "done" => EndStatus::Done,
                "failed" => EndStatus::Failed,
                "cancelled" => {
                    self.error(
                        line,
                        "workflow_end: status \"cancelled\" is refused, a cancelled Workflow never triggers"
                            .to_string(),
                    );
                    valid = false;
                    continue;
                }
                _ => {
                    self.error(
                        line,
                        format!("workflow_end: unknown status {text:?}, expected done or failed"),
                    );
                    valid = false;
                    continue;
                }
            };
            if statuses.contains(&status) {
                self.error(
                    line,
                    format!("workflow_end: status {text:?} is listed twice"),
                );
                valid = false;
            } else {
                statuses.push(status);
            }
        }
        valid.then_some(statuses)
    }

    /// Reports the ids a kind declares in `values` that break the id rule,
    /// repeat, or are provided by every Occurrence, and gives the good ones.
    fn declared_values(&mut self, body: &[Entry]) -> Vec<String> {
        let Some(field) = find(body, "values") else {
            return Vec::new();
        };
        let Node::Seq(items) = &field.value.value else {
            self.error(
                line_of(&field.value.referenced),
                format!(
                    "\"values\" must be a list of ids, found {}",
                    describe(&field.value.value)
                ),
            );
            return Vec::new();
        };
        let mut seen: Vec<String> = Vec::new();
        let mut good: Vec<String> = Vec::new();
        for item in items {
            let line = line_of(&item.referenced);
            let Some(id) = text_of(&item.value) else {
                self.error(
                    line,
                    format!(
                        "values: an id must be a string, found {}",
                        describe_as_text(&item.value)
                    ),
                );
                continue;
            };
            if !is_valid_id(&id) {
                self.error(line, format!("values: malformed id {id:?}, {ID_RULE}"));
            } else if OCCURRENCE_VALUES.contains(&id.as_str()) {
                self.error(
                    line,
                    format!("values: {id:?} is provided by every Occurrence, declare another id"),
                );
            } else if seen.contains(&id) {
                self.error(line, format!("values: {id:?} is declared twice"));
            } else {
                good.push(id.clone());
            }
            seen.push(id);
        }
        good
    }

    /// The `inputs` mapping, in the file's order; none when absent. Every
    /// input of the launched template must be given and no other id may be.
    fn inputs(
        &mut self,
        entries: &[Entry],
        target: Option<&TemplateFacts>,
    ) -> Option<Vec<(String, String)>> {
        let mut inputs = Vec::new();
        let mut line = find(entries, "template").and_then(|e| line_of(&e.value.referenced));
        if let Some(entry) = find(entries, "inputs") {
            line = line_of(&entry.value.referenced);
            let Node::Map(fields) = &entry.value.value else {
                self.error(
                    line,
                    format!(
                        "\"inputs\" must be a mapping from each Workflow input id to a text, found {}",
                        describe(&entry.value.value)
                    ),
                );
                return None;
            };
            for field in fields {
                let id = &field.key.value;
                let field_line = line_of(&field.value.referenced);
                if let Some(target) = target
                    && !target.inputs.contains(id)
                {
                    let declared = if target.inputs.is_empty() {
                        "declares no input".to_string()
                    } else {
                        format!("declares {}", target.inputs.join(", "))
                    };
                    self.error(
                        line_of(&field.key.referenced),
                        format!(
                            "unknown input {id:?}, template {:?} {declared}",
                            target.name
                        ),
                    );
                }
                match text_of(&field.value.value) {
                    Some(text) => {
                        self.markers_of(&format!("input {id:?}"), &text, field_line);
                        inputs.push((id.clone(), text));
                    }
                    None => self.error(
                        field_line,
                        format!(
                            "input {id:?} must be a string, found {}",
                            describe_as_text(&field.value.value)
                        ),
                    ),
                }
            }
        }
        if let Some(target) = target {
            for id in &target.inputs {
                if !inputs.iter().any(|(given, _)| given == id)
                    && !self.given_unreadable(entries, id)
                {
                    self.error(
                        line,
                        format!(
                            "missing input {id:?}, template {:?} asks for it",
                            target.name
                        ),
                    );
                }
            }
        }
        Some(inputs)
    }

    /// Whether `inputs` holds a key `id` whose value was refused (already
    /// reported), so it is not missing as well.
    fn given_unreadable(&self, entries: &[Entry], id: &str) -> bool {
        match find(entries, "inputs").map(|entry| &entry.value.value) {
            Some(Node::Map(fields)) => find(fields, id).is_some(),
            _ => false,
        }
    }
}
