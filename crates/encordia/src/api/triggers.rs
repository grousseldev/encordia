//! The Triggers' routes (milestone 10, spec #387, ticket #392, ADR 0042):
//! listing, detail, arming and disarming. A trigger is a file of the
//! project's repository, read at each request, and an Arming in the Archive;
//! the state that comes out of both is the pure rule of
//! `encordia_core::arming`. Every write goes through the writer thread.

use std::collections::BTreeMap;
use std::path::{Path as FsPath, PathBuf};
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Local, Utc};
use encordia_core::arming::{
    ArmedTexts, ArmingText, ManualCheckBlock, TriggerState, fingerprint, manual_check_block,
    trigger_state,
};
use encordia_core::diff::{FileDiff, line_diff};
use encordia_core::pricing::CostSum;
use encordia_core::stats::CallsStats;
use encordia_core::trigger::{CheckResult, NextDue as CoreNextDue, TriggerKind, next_due};
use encordia_core::workflow::TemplateError;
use serde::{Deserialize, Serialize};

use super::{
    AppState, CostJson, NewWorkflowWorktree, ask_writer, internal_error, parse_project_key,
    read_project_outcome, run_blocking,
};
use crate::launch;
use crate::template::{self, TriggerFile};
use crate::trigger_store::{
    self, ArmedPlace, FiringOutcome, MissedCause, NewArming, StoredArming, StoredCheckFailure,
    StoredFiring, StoredMissed, StoredPause, StoredPending, TriggerChange,
};
use crate::triggers::ManualReply;
use crate::writer::WriterRequest;
use crate::{archive, project, workflow_worktree, worktree};

/// Body of `GET` and `PUT /api/trigger-pause`: whether every Trigger check is
/// suspended, and since when (`None` when it is not).
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
struct TriggerPause {
    paused: bool,
    since: Option<DateTime<Utc>>,
}

impl From<StoredPause> for TriggerPause {
    fn from(stored: StoredPause) -> TriggerPause {
        TriggerPause {
            paused: stored.paused,
            since: stored.since,
        }
    }
}

/// Body of `PUT /api/trigger-pause`.
#[derive(Debug, Deserialize)]
pub(super) struct PauseBody {
    paused: bool,
}

/// The last Trigger check failure of a trigger.
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
struct TriggerFailure {
    at: DateTime<Utc>,
    reason: String,
}

/// One row of `GET /api/projects/{project_id}/triggers`. `kind` and
/// `template` are read from the file even when it is invalid, and are `None`
/// when it names none (or is gone).
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
struct TriggerRow {
    name: String,
    description: Option<String>,
    kind: Option<TriggerKind>,
    template: Option<String>,
    state: TriggerState,
    /// The file's errors; `[]` when it is valid or gone.
    errors: Vec<TemplateError>,
    /// Arming runs a Baseline check, which the arming dialog lets the user
    /// skip ("include current occurrences"): a structured command. `false`
    /// for an invalid or gone file.
    baseline_check: bool,
    /// A valid `command` or `agent` trigger with no `every`: checked only by
    /// a Manual check, so it has no Next due time and no Baseline check.
    manual_only: bool,
    latest_failure: Option<TriggerFailure>,
    /// The latest finished Trigger check of the current Arming (spec #407);
    /// `None` when it has none, and for an unarmed, invalid or removed
    /// trigger. Still served while paused or needing review.
    last_check: Option<LastCheck>,
    /// The start of the `command` or `agent` check in progress; `None` for
    /// any other kind, when none runs, and while the trigger does not run.
    checking_since: Option<DateTime<Utc>>,
    /// When encordia next checks the trigger on its own, computed now;
    /// `None` when there is none.
    next_due: Option<NextDue>,
    /// What "Check now" can do: `None` for a `workflow_end` trigger, which has
    /// nothing to check by hand.
    manual_check: Option<ManualCheck>,
}

/// Whether a Manual check can start now, and if not why. `reason` is `None`
/// exactly when `available` is true.
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
struct ManualCheck {
    available: bool,
    reason: Option<ManualCheckBlock>,
}

/// How a finished Trigger check ended.
#[derive(Debug, Serialize, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
enum CheckOutcome {
    Found,
    Failed,
}

/// The Last check of a trigger. For a `cron` due time or a `workflow_end` end
/// looked at, `started_at` and `ended_at` are the same instant.
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
struct LastCheck {
    started_at: DateTime<Utc>,
    ended_at: DateTime<Utc>,
    outcome: CheckOutcome,
    /// The Occurrences found, counted before the consumed keys are set aside;
    /// `None` for a failed check.
    found: Option<u32>,
    baseline: bool,
    /// The check was a Manual check.
    manual: bool,
    /// The Workflow whose end a `workflow_end` check looked at.
    workflow_id: Option<i64>,
}

impl From<&trigger_store::LastCheck> for LastCheck {
    fn from(stored: &trigger_store::LastCheck) -> LastCheck {
        let (outcome, found) = match stored.result {
            CheckResult::Found { occurrences } => (CheckOutcome::Found, Some(occurrences)),
            CheckResult::Failed => (CheckOutcome::Failed, None),
        };
        LastCheck {
            started_at: stored.started_at,
            ended_at: stored.ended_at,
            outcome,
            found,
            baseline: stored.baseline,
            manual: stored.manual,
            workflow_id: stored.workflow_id,
        }
    }
}

/// The Next due time of a trigger: a time, or one of the two things a client
/// must not guess from a past date.
#[derive(Debug, Serialize, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
enum NextDue {
    At(DateTime<Utc>),
    AtOnce,
    AfterCurrentCheck,
}

impl From<CoreNextDue> for NextDue {
    fn from(due: CoreNextDue) -> NextDue {
        match due {
            CoreNextDue::At(at) => NextDue::At(at),
            CoreNextDue::AtOnce => NextDue::AtOnce,
            CoreNextDue::AfterCurrentCheck => NextDue::AfterCurrentCheck,
        }
    }
}

/// One text an Arming accepts or accepted, as the arming dialog shows it:
/// the text now, the text armed, and their line diff (`None` when they are
/// equal; a first Arming shows every file as added).
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
struct TriggerText {
    role: String,
    path: String,
    current: Option<String>,
    armed: Option<String>,
    diff: Option<FileDiff>,
    /// The text is only referred to (`current` and `armed` are null, `diff`
    /// keeps its status and line counts but has no patch, and is null when the
    /// text did not change) because the Arming texts passed the 100 KB size
    /// limit; its content and patch come from
    /// `GET .../triggers/{name}/text?path=`.
    content_omitted: bool,
}

/// What the texts of an Arming may total in a [`TriggerDetail`] (ADR 0042
/// counts on under 100 KB), each text weighing what it sends: its current
/// text, its armed text and its diff patch. Past it, the `skill-file` texts
/// are only referred to; the fingerprint still covers their whole content.
const TEXTS_SIZE_LIMIT: usize = 100_000;

/// Query of `GET /api/projects/{project_id}/triggers/{name}/text`.
#[derive(Debug, Deserialize)]
pub(super) struct TextQuery {
    path: String,
}

/// A Workflow end the trigger produced no Occurrence for, because the Trigger
/// pause was on or the trigger needed review: the trigger page says "missed:
/// Workflow <id> ended while paused / needing review".
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
struct MissedEnd {
    workflow_id: i64,
    cause: MissedCause,
    at: DateTime<Utc>,
}

/// One Firing of a trigger, as its page lists it: when, for which Occurrence
/// (key, Subject and values), what was decided and why, and the Workflow it
/// launched. `lapsed` is a cron due time that lapsed or a refused one that is
/// lost.
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
struct Firing {
    id: i64,
    at: DateTime<Utc>,
    key: String,
    subject: Option<String>,
    values: BTreeMap<String, String>,
    outcome: FiringOutcome,
    reason: Option<String>,
    workflow_id: Option<i64>,
    lapsed: bool,
    /// The check that made this Firing was a Manual check.
    manual: bool,
}

impl From<&StoredFiring> for Firing {
    fn from(stored: &StoredFiring) -> Firing {
        Firing {
            id: stored.id,
            at: stored.fired_at,
            key: stored.occurrence.key.clone(),
            subject: stored.occurrence.subject.clone(),
            values: stored.occurrence.values.clone(),
            outcome: stored.outcome,
            reason: stored.reason.clone(),
            workflow_id: stored.workflow_id,
            lapsed: stored.lapsed,
            manual: stored.manual,
        }
    }
}

/// A deferred Occurrence waiting for its Subject's Workflow to leave
/// `running` and `waiting`.
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
struct PendingOccurrence {
    key: String,
    subject: Option<String>,
    values: BTreeMap<String, String>,
    found_at: DateTime<Utc>,
}

impl From<&StoredPending> for PendingOccurrence {
    fn from(stored: &StoredPending) -> PendingOccurrence {
        PendingOccurrence {
            key: stored.occurrence.key.clone(),
            subject: stored.occurrence.subject.clone(),
            values: stored.occurrence.values.clone(),
            found_at: stored.found_at,
        }
    }
}

/// One session of a trigger's agent checks, as its page lists it: the
/// session (`source` and `session_id`, which the session page is at), when
/// the check started and what it cost.
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
struct TriggerCheckSession {
    source: String,
    session_id: String,
    at: DateTime<Utc>,
    cost: CostJson,
}

/// The sessions of a trigger's agent checks and their total cost.
#[derive(Default)]
struct CheckSessions {
    sessions: Vec<TriggerCheckSession>,
    cost: CostSum,
}

/// The local choice of an Arming.
#[derive(Debug, Serialize, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
enum TriggerPlace {
    /// The project's root or one of its worktrees.
    Cwd(String),
    /// A new Workflow worktree at each launch, started from this Start point.
    NewWorktree { from: String },
    /// No place: the template's Start ref, at each launch.
    StartRef,
}

/// Body of `GET /api/projects/{project_id}/triggers/{name}`.
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
struct TriggerDetail {
    #[serde(flatten)]
    #[ts(flatten)]
    row: TriggerRow,
    texts: Vec<TriggerText>,
    /// The hash of the current texts: what an arm request sends back.
    fingerprint: String,
    armed_at: Option<DateTime<Utc>>,
    place: Option<TriggerPlace>,
    /// The Workflow ends missed, newest first.
    missed: Vec<MissedEnd>,
    /// The Firings, newest first.
    firings: Vec<Firing>,
    /// The deferred Occurrences, in the order they were found.
    pending: Vec<PendingOccurrence>,
    /// The Trigger check failures, newest first.
    failures: Vec<TriggerFailure>,
    /// The sessions of its agent checks, newest first; `[]` for any other
    /// kind (ADR 0046).
    check_sessions: Vec<TriggerCheckSession>,
    /// The total cost of its agent checks, the Recorded cost before the
    /// Estimated one (ADR 0002); `null` for any other kind.
    check_cost: Option<CostJson>,
}

/// A trigger as the routes see it: its file (if it still exists), its Arming
/// (if it ever had one) and its latest check failure.
struct Entry {
    name: String,
    file: Option<TriggerFile>,
    arming: Option<StoredArming>,
    failures: Vec<StoredCheckFailure>,
    missed: Vec<StoredMissed>,
    firings: Vec<StoredFiring>,
    pending: Vec<StoredPending>,
    /// The Trigger pause is on.
    paused: bool,
}

impl Entry {
    /// An entry with no file, no Arming and no history yet.
    fn empty(name: String, paused: bool) -> Entry {
        Entry {
            name,
            file: None,
            arming: None,
            failures: Vec::new(),
            missed: Vec::new(),
            firings: Vec::new(),
            pending: Vec::new(),
            paused,
        }
    }

    /// The Arming that counts: not the row kept for a removed trigger.
    fn live_arming(&self) -> Option<&StoredArming> {
        self.arming.as_ref().filter(|arming| !arming.removed)
    }

    fn state(&self) -> TriggerState {
        let armed = match &self.arming {
            Some(arming) => Some(ArmedTexts {
                removed: arming.removed,
                texts: arming.texts.clone(),
            }),
            // No file and no Arming: only its history is left.
            None if self.file.is_none() => Some(ArmedTexts {
                removed: true,
                texts: Vec::new(),
            }),
            None => None,
        };
        match &self.file {
            Some(file) => trigger_state(true, file.is_valid(), armed.as_ref(), &file.texts),
            None => trigger_state(false, false, armed.as_ref(), &[]),
        }
    }

    fn row(&self) -> TriggerRow {
        let file = self.file.as_ref();
        let state = self.state();
        // Only a trigger that is armed here, or waits to be armed again, has
        // a Last check to show.
        let arming = self
            .live_arming()
            .filter(|_| matches!(state, TriggerState::Armed | TriggerState::NeedsReview));
        let when = file
            .and_then(|file| file.trigger.as_ref())
            .map(|trigger| &trigger.when);
        let runs = state == TriggerState::Armed && !self.paused;
        let checks_every = matches!(
            when.map(|when| when.kind()),
            Some(TriggerKind::Command | TriggerKind::Agent)
        );
        TriggerRow {
            name: self.name.clone(),
            description: file.and_then(|file| file.description.clone()),
            kind: self.kind(),
            template: file.and_then(|file| file.template.clone()),
            state,
            errors: file.map(|file| file.errors.clone()).unwrap_or_default(),
            baseline_check: file
                .and_then(|file| file.trigger.as_ref())
                .is_some_and(|trigger| trigger.has_baseline_check()),
            manual_only: when.is_some_and(|when| when.is_manual_only()),
            latest_failure: self.failures.first().map(failure_of),
            last_check: arming
                .and_then(|arming| arming.last_check.as_ref())
                .map(LastCheck::from),
            checking_since: arming
                .filter(|arming| runs && checks_every && arming.check_in_progress)
                .and_then(|arming| arming.check_started_at),
            next_due: when
                .and_then(|when| {
                    next_due(
                        when,
                        state,
                        self.paused,
                        arming.and_then(|arming| arming.check_started_at),
                        arming.is_some_and(|arming| arming.check_in_progress),
                        Utc::now(),
                        &Local,
                    )
                })
                .map(NextDue::from),
            manual_check: self.manual_check(state),
        }
    }

    /// The Manual check block of the trigger now, `None` when it can start:
    /// the rule the route answers by.
    fn manual_check_block(&self, state: TriggerState) -> Option<ManualCheckBlock> {
        let checking = self
            .live_arming()
            .is_some_and(|arming| arming.check_in_progress);
        manual_check_block(state, self.paused, checking)
    }

    fn manual_check(&self, state: TriggerState) -> Option<ManualCheck> {
        if self.kind() == Some(TriggerKind::WorkflowEnd) {
            return None;
        }
        let reason = self.manual_check_block(state);
        Some(ManualCheck {
            available: reason.is_none(),
            reason,
        })
    }

    /// The kind of the trigger: its file's, even when invalid, else its
    /// Arming's.
    fn kind(&self) -> Option<TriggerKind> {
        match &self.file {
            Some(file) => file.kind,
            None => self
                .arming
                .as_ref()
                .and_then(|arming| TriggerKind::parse(&arming.kind)),
        }
    }

    fn current_texts(&self) -> &[ArmingText] {
        self.file.as_ref().map_or(&[], |file| file.texts.as_slice())
    }

    /// Every text with its content and diff, the size limit not applied.
    fn full_texts(&self) -> Vec<TriggerText> {
        let current = self.current_texts();
        let armed = self
            .live_arming()
            .map_or(&[][..], |arming| arming.texts.as_slice());
        let same = |a: &ArmingText, b: &ArmingText| a.role == b.role && a.path == b.path;
        let mut texts = Vec::new();
        for text in current {
            let before = armed.iter().find(|old| same(old, text));
            texts.push(TriggerText {
                role: text.role.clone(),
                path: text.path.clone(),
                current: Some(text.text.clone()),
                armed: before.map(|old| old.text.clone()),
                diff: line_diff(
                    &text.path,
                    before.map(|old| old.text.as_str()),
                    Some(&text.text),
                ),
                content_omitted: false,
            });
        }
        for old in armed
            .iter()
            .filter(|old| !current.iter().any(|t| same(old, t)))
        {
            texts.push(TriggerText {
                role: old.role.clone(),
                path: old.path.clone(),
                current: None,
                armed: Some(old.text.clone()),
                diff: line_diff(&old.path, Some(&old.text), None),
                content_omitted: false,
            });
        }
        texts
    }

    /// The texts of the dialog: in order, a `skill-file` text that would
    /// take the total past [`TEXTS_SIZE_LIMIT`] is only referred to. A text
    /// weighs its current text, its armed text and its diff patch.
    fn limited_texts(&self) -> Vec<TriggerText> {
        let mut total = 0;
        let mut texts = Vec::new();
        for text in self.full_texts() {
            let size = text.current.as_ref().map_or(0, String::len)
                + text.armed.as_ref().map_or(0, String::len)
                + text.diff.as_ref().map_or(0, |diff| diff.patch.len());
            if text.role == "skill-file" && total + size > TEXTS_SIZE_LIMIT {
                texts.push(TriggerText {
                    role: text.role,
                    path: text.path,
                    current: None,
                    armed: None,
                    diff: text.diff.map(|diff| FileDiff {
                        patch: String::new(),
                        ..diff
                    }),
                    content_omitted: true,
                });
            } else {
                total += size;
                texts.push(text);
            }
        }
        texts
    }

    fn detail(&self, checks: CheckSessions) -> TriggerDetail {
        let current = self.current_texts();
        let texts = self.limited_texts();
        TriggerDetail {
            row: self.row(),
            texts,
            fingerprint: fingerprint(current),
            armed_at: self.live_arming().map(|arming| arming.armed_at),
            place: self.live_arming().map(|arming| match &arming.place {
                ArmedPlace::Cwd(cwd) => TriggerPlace::Cwd(cwd.clone()),
                ArmedPlace::NewWorktree { from } => {
                    TriggerPlace::NewWorktree { from: from.clone() }
                }
                ArmedPlace::StartRef => TriggerPlace::StartRef,
            }),
            missed: self
                .missed
                .iter()
                .map(|missed| MissedEnd {
                    workflow_id: missed.workflow_id,
                    cause: missed.cause,
                    at: missed.missed_at,
                })
                .collect(),
            firings: self.firings.iter().map(Firing::from).collect(),
            pending: self.pending.iter().map(PendingOccurrence::from).collect(),
            failures: self.failures.iter().map(failure_of).collect(),
            // Only agent triggers have check sessions: a trigger with no
            // file and no Arming has no kind but can still have some.
            check_cost: (self.row().kind == Some(TriggerKind::Agent)
                || !checks.sessions.is_empty())
            .then(|| CostJson::from(checks.cost)),
            check_sessions: checks.sessions,
        }
    }
}

/// Reads the sessions of the agent checks of trigger `name` and prices them
/// with the server's Price history: each one's cost and their total, which
/// adds the Recorded and the Estimated parts as the core's `CostSum` does.
async fn read_check_sessions(
    state: &AppState,
    project_id: i64,
    name: &str,
) -> Result<CheckSessions, Box<Response>> {
    let db_path = Arc::clone(&state.db_path);
    let prices = Arc::clone(&state.prices);
    let name = name.to_string();
    run_blocking(move || {
        let conn = archive::open_read_only(&db_path)?;
        let mut checks = CheckSessions::default();
        for stored in trigger_store::read_check_sessions(&conn, project_id, &name)? {
            let mut cost = CostSum::default();
            for agent in
                archive::read_session_agent_calls(&conn, &stored.source, &stored.session_id)?
            {
                cost += CallsStats::of_agent(&agent, &prices).cost;
            }
            checks.cost += cost;
            checks.sessions.push(TriggerCheckSession {
                source: stored.source,
                session_id: stored.session_id,
                at: stored.checked_at,
                cost: CostJson::from(cost),
            });
        }
        Ok(checks)
    })
    .await
}

fn failure_of(failure: &StoredCheckFailure) -> TriggerFailure {
    TriggerFailure {
        at: failure.failed_at,
        reason: failure.reason.clone(),
    }
}

/// The triggers of one project, by name.
struct View {
    project_id: i64,
    root: PathBuf,
    entries: Vec<Entry>,
}

impl View {
    fn entry(&self, name: &str) -> Option<&Entry> {
        self.entries.iter().find(|entry| entry.name == name)
    }
}

fn not_found(what: &str) -> Box<Response> {
    Box::new((StatusCode::NOT_FOUND, what.to_string()).into_response())
}

fn plain(status: StatusCode, message: String) -> Box<Response> {
    Box::new((status, message).into_response())
}

/// Tells the open pages that trigger `name` of the project changed.
fn publish(state: &AppState, project_id: i64, name: &str) {
    let _ = state.trigger_changes.send(TriggerChange {
        project_id,
        name: name.to_string(),
    });
}

/// Reads the project's trigger files, Armings and history. A trigger whose
/// file is gone is disarmed here (its Arming row stays, flagged `removed`,
/// with its history), so the listing and the next check see it as removed. A
/// name with history but no file and no Arming is listed as `removed` too.
/// `Err` is the response to send: `404` for `none`, an unknown id or a
/// project with no root.
async fn read_view(state: &AppState, project_segment: &str) -> Result<View, Box<Response>> {
    let Some(archive::ProjectKey::Id(project_id)) = parse_project_key(project_segment) else {
        return Err(not_found("unknown project"));
    };
    let db_path = Arc::clone(&state.db_path);
    let cache = state.launch_context().include_cache;
    let read = run_blocking(move || {
        let conn = archive::open_read_only(&db_path)?;
        let Some(root) = archive::project_root(&conn, project_id)? else {
            return Ok(None);
        };
        let files = template::read_triggers(&PathBuf::from(&root), &cache)?;
        let armings = trigger_store::read_armings(&conn, project_id)?;
        let paused = trigger_store::read_pause(&conn)?.paused;
        let mut entries: BTreeMap<String, Entry> = BTreeMap::new();
        for file in files {
            let mut entry = Entry::empty(file.name.clone(), paused);
            entry.file = Some(file);
            entries.insert(entry.name.clone(), entry);
        }
        for arming in armings {
            let name = arming.name.clone();
            entries
                .entry(name.clone())
                .or_insert_with(|| Entry::empty(name, paused))
                .arming = Some(arming);
        }
        for name in trigger_store::read_names_with_history(&conn, project_id)? {
            entries
                .entry(name.clone())
                .or_insert_with(|| Entry::empty(name, paused));
        }
        for entry in entries.values_mut() {
            entry.failures = trigger_store::read_check_failures(&conn, project_id, &entry.name)?;
            entry.missed = trigger_store::read_missed(&conn, project_id, &entry.name)?;
            entry.firings = trigger_store::read_firings(&conn, project_id, &entry.name)?;
            entry.pending = trigger_store::read_pending(&conn, project_id, &entry.name)?;
        }
        Ok(Some((
            PathBuf::from(root),
            entries.into_values().collect::<Vec<_>>(),
        )))
    })
    .await?;
    let Some((root, mut entries)) = read else {
        return Err(not_found("unknown project"));
    };
    // A root that cannot be read (moved away, an unmounted drive) says nothing
    // of the files: no trigger is disarmed for it.
    let root_is_readable = root.is_dir();
    for entry in &mut entries {
        let gone = root_is_readable && entry.file.is_none();
        let Some(arming) = entry.arming.as_mut().filter(|a| gone && !a.removed) else {
            continue;
        };
        let name = entry.name.clone();
        let disarmed = ask_writer(state, |reply| WriterRequest::DisarmTrigger {
            project_id,
            name: name.clone(),
            removed: true,
            reply,
        })
        .await?;
        disarmed.map_err(|err| Box::new(internal_error(err)))?;
        arming.removed = true;
        arming.texts.clear();
        publish(state, project_id, &name);
    }
    Ok(View {
        project_id,
        root,
        entries,
    })
}

/// `GET /api/projects/{project_id}/triggers`: the project's triggers in name
/// order, `TriggerRow[]`: every `.encordia/triggers/*.yaml` (invalid ones
/// with their errors) and every trigger that has an Arming or history but no
/// file any more (state `removed`). Reads the files at each request. `404`
/// for an unknown project and `none`. A trigger whose file vanished is
/// disarmed (a write, see [`read_view`]).
pub(super) async fn list_triggers(
    State(state): State<AppState>,
    Path(project_segment): Path<String>,
) -> Response {
    match read_view(&state, &project_segment).await {
        Ok(view) => Json(view.entries.iter().map(Entry::row).collect::<Vec<_>>()).into_response(),
        Err(response) => *response,
    }
}

/// `GET /api/projects/{project_id}/triggers/{name}`: a [`TriggerDetail`],
/// `404` for an unknown project or a name with no file, no Arming and no
/// history (history alone gives a `removed` trigger). The name is only
/// compared to the listed names, never joined to a path.
pub(super) async fn trigger_detail(
    State(state): State<AppState>,
    Path((project_segment, name)): Path<(String, String)>,
) -> Response {
    let view = match read_view(&state, &project_segment).await {
        Ok(view) => view,
        Err(response) => return *response,
    };
    match view.entry(&name) {
        Some(entry) => match read_check_sessions(&state, view.project_id, &name).await {
            Ok(checks) => Json(entry.detail(checks)).into_response(),
            Err(response) => *response,
        },
        None => *not_found("unknown trigger"),
    }
}

/// `GET /api/projects/{project_id}/triggers/{name}/text?path=<path>`: the
/// [`TriggerText`] of one text of the trigger with its content, even one the
/// detail only refers to; `404` for an unknown project, trigger or path. The
/// path is only compared to the listed paths, never joined to a path.
pub(super) async fn trigger_text(
    State(state): State<AppState>,
    Path((project_segment, name)): Path<(String, String)>,
    Query(query): Query<TextQuery>,
) -> Response {
    let view = match read_view(&state, &project_segment).await {
        Ok(view) => view,
        Err(response) => return *response,
    };
    let text = view.entry(&name).and_then(|entry| {
        entry
            .full_texts()
            .into_iter()
            .find(|t| t.path == query.path)
    });
    match text {
        Some(text) => Json(text).into_response(),
        None => *not_found("unknown text"),
    }
}

/// Body of `POST /api/projects/{project_id}/triggers/{name}/arm`: the
/// fingerprint the user read, one place (`cwd`, or `new_worktree.from`) and
/// whether the Baseline check is skipped. A body with both places or neither
/// is malformed (`422`, as for the Run box).
#[derive(Debug, Deserialize)]
#[serde(try_from = "RawArmBody")]
pub(super) struct ArmBody {
    fingerprint: String,
    place: ArmedPlace,
    include_current: bool,
}

#[derive(Debug, Deserialize)]
struct RawArmBody {
    fingerprint: String,
    cwd: Option<String>,
    new_worktree: Option<NewWorkflowWorktree>,
    #[serde(default)]
    include_current: bool,
}

impl TryFrom<RawArmBody> for ArmBody {
    type Error = &'static str;

    fn try_from(raw: RawArmBody) -> Result<ArmBody, Self::Error> {
        let place = match (raw.cwd, raw.new_worktree) {
            (Some(cwd), None) => ArmedPlace::Cwd(cwd),
            (None, Some(worktree)) => ArmedPlace::NewWorktree {
                from: worktree.from,
            },
            (None, None) => ArmedPlace::StartRef,
            _ => return Err("arming takes at most one of `cwd` and `new_worktree`"),
        };
        Ok(ArmBody {
            fingerprint: raw.fingerprint,
            place,
            include_current: raw.include_current,
        })
    }
}

/// `POST /api/projects/{project_id}/triggers/{name}/arm` `{"fingerprint",
/// "cwd" | "new_worktree": {"from"} | none, "include_current"?}`: records the
/// Arming of the trigger as it is now, replacing its current one (its
/// consumed keys, Firings and pending Occurrences are kept), and answers
/// `200` with the new [`TriggerDetail`]. In this order: `404` for an unknown
/// project or trigger; `422` for an invalid file (an unreadable `SKILL.md`
/// included), a `cwd` that is not the project's root or one of its worktrees
/// or is gone, and a Start point that is none of the project's or when the
/// project has no git working tree; `409` when the Start point is not clean,
/// then when the fingerprint is not that of the files now. Every `422`
/// comes before any `409`, and nothing is written for any of them. A template
/// with a Start ref (`start_from`) is armed with no place, and only it (`422`
/// otherwise). No
/// Workflow worktree is made: each launch makes its own.
pub(super) async fn arm_trigger(
    State(state): State<AppState>,
    Path((project_segment, name)): Path<(String, String)>,
    Json(body): Json<ArmBody>,
) -> Response {
    match arm(&state, &project_segment, &name, body).await {
        Ok(response) | Err(response) => *response,
    }
}

async fn arm(
    state: &AppState,
    project_segment: &str,
    name: &str,
    body: ArmBody,
) -> Result<Box<Response>, Box<Response>> {
    let view = read_view(state, project_segment).await?;
    let Some(file) = view.entry(name).and_then(|entry| entry.file.as_ref()) else {
        return Err(not_found("unknown trigger"));
    };
    if !file.is_valid() {
        return Err(plain(
            StatusCode::UNPROCESSABLE_ENTITY,
            invalid_message(name, &file.errors),
        ));
    }
    let Some(kind) = file.kind else {
        return Err(Box::new(internal_error(anyhow::anyhow!(
            "the valid trigger {name:?} names no kind"
        ))));
    };
    check_place_fits_template(state, &view, file.template.as_deref(), &body.place).await?;
    match &body.place {
        ArmedPlace::StartRef => {}
        ArmedPlace::Cwd(cwd) => check_cwd(state, view.project_id, cwd).await?,
        ArmedPlace::NewWorktree { from } => check_start_point(state, &view.root, from).await?,
    }
    if fingerprint(&file.texts) != body.fingerprint {
        return Err(plain(
            StatusCode::CONFLICT,
            format!("the files of trigger {name:?} changed since you read them: read them again"),
        ));
    }
    // Only a structured command and an agent have a Baseline check.
    let baseline_pending = !body.include_current
        && file
            .trigger
            .as_ref()
            .is_some_and(|trigger| trigger.has_baseline_check());
    let arming = NewArming {
        project_id: view.project_id,
        name: name.to_string(),
        kind: kind.name().to_string(),
        place: body.place,
        baseline_pending,
        includes: file.includes.clone(),
        texts: file.texts.clone(),
    };
    let project_id = view.project_id;
    ask_writer(state, |reply| WriterRequest::ArmTrigger { arming, reply })
        .await?
        .map_err(|err| Box::new(internal_error(err)))?;
    publish(state, project_id, name);

    let view = read_view(state, project_segment).await?;
    match view.entry(name) {
        Some(entry) => {
            let checks = read_check_sessions(state, view.project_id, name).await?;
            Ok(Box::new(Json(entry.detail(checks)).into_response()))
        }
        None => Err(not_found("unknown trigger")),
    }
}

/// `422` unless the place fits the template: no place for a template with a
/// Start ref (`start_from`), one for any other.
async fn check_place_fits_template(
    state: &AppState,
    view: &View,
    template_name: Option<&str>,
    place: &ArmedPlace,
) -> Result<(), Box<Response>> {
    let (root, name) = (PathBuf::from(&view.root), template_name.map(str::to_string));
    let cache = state.launch_context().include_cache;
    let start_from = run_blocking(move || {
        let reports = template::read_templates_with_includes(&root, &cache)?;
        Ok(reports
            .into_iter()
            .find(|report| Some(&report.name) == name.as_ref())
            .and_then(|report| report.result.ok())
            .and_then(|template| template.start_from))
    })
    .await?;
    let place_given = !matches!(place, ArmedPlace::StartRef);
    match launch::place_misfit(start_from.as_deref(), place_given) {
        None => Ok(()),
        Some(launch::PlaceMisfit::TakesNoPlace(start_from)) => Err(plain(
            StatusCode::UNPROCESSABLE_ENTITY,
            format!(
                "the template starts from {start_from:?}: arm it with no `cwd` and no `new_worktree`"
            ),
        )),
        Some(launch::PlaceMisfit::NeedsPlace) => Err(plain(
            StatusCode::UNPROCESSABLE_ENTITY,
            "arming needs one of `cwd` and `new_worktree`: the template has no `start_from`"
                .to_string(),
        )),
    }
}

/// The message of the `422` for an invalid trigger: its name, then one line
/// per error, as `template check` prints them.
fn invalid_message(name: &str, errors: &[TemplateError]) -> String {
    let mut message = format!("trigger {name:?} is invalid");
    for error in errors {
        match error.line {
            Some(line) => message.push_str(&format!("\n  line {line}: {}", error.message)),
            None => message.push_str(&format!("\n  {}", error.message)),
        }
    }
    message
}

/// `Ok` when `cwd` is the project's root or one of its worktrees, as a
/// Workflow may run there, and exists; else the `422` to send.
async fn check_cwd(state: &AppState, project_id: i64, cwd: &str) -> Result<(), Box<Response>> {
    let unprocessable = |message: String| plain(StatusCode::UNPROCESSABLE_ENTITY, message);
    let (project, sessions) =
        match read_project_outcome(state, archive::ProjectKey::Id(project_id)).await? {
            archive::ProjectReadOutcome::Found { project, sessions } => (project, sessions),
            archive::ProjectReadOutcome::NotFound => return Err(not_found("unknown project")),
        };
    let item_worktrees = state.workflows.worktree_root().to_path_buf();
    let root = project.root.clone();
    let cwd = PathBuf::from(cwd);
    let allowed = {
        let cwd = cwd.clone();
        run_blocking(move || {
            let worktrees = project::project_worktrees(
                root.as_deref().map(FsPath::new),
                &sessions,
                &item_worktrees,
            );
            Ok(project::is_allowed_dir(root.as_deref(), &worktrees, &cwd))
        })
        .await?
    };
    if !allowed {
        return Err(unprocessable(
            "cwd must be the project's root or one of its worktrees".to_string(),
        ));
    }
    if !cwd.is_dir() {
        return Err(unprocessable(format!(
            "directory {} does not exist",
            cwd.display()
        )));
    }
    Ok(())
}

/// `Ok` when a Workflow worktree can be made at the Start point `from` of the
/// project now ([`workflow_worktree::check_start`]); else the response to
/// send: `422` for a Start point that is not the project's or a project that
/// cannot give one, `409` for one that is not clean, `500` for a git failure.
async fn check_start_point(
    state: &AppState,
    root: &FsPath,
    from: &str,
) -> Result<(), Box<Response>> {
    let git = state.workflows.git().clone();
    let root = root.to_path_buf();
    let from = from.to_string();
    let checked = run_blocking(move || {
        Ok(workflow_worktree::check_start(&git, Some(&root), &from).map(|_| ()))
    })
    .await?;
    match checked {
        Ok(()) => Ok(()),
        Err(workflow_worktree::Refusal::UnknownStart(message))
        | Err(workflow_worktree::Refusal::Shared(worktree::Refusal::Unprocessable(message))) => {
            Err(plain(StatusCode::UNPROCESSABLE_ENTITY, message))
        }
        Err(workflow_worktree::Refusal::FetchFailed(message))
        | Err(workflow_worktree::Refusal::UnknownRef(message))
        | Err(workflow_worktree::Refusal::Shared(worktree::Refusal::Conflict(message))) => {
            Err(plain(StatusCode::CONFLICT, message))
        }
        Err(workflow_worktree::Refusal::Shared(worktree::Refusal::Failed(err))) => {
            Err(Box::new(internal_error(err)))
        }
    }
}

/// `POST /api/projects/{project_id}/triggers/{name}/disarm`: drops the
/// trigger's armed texts and pending Occurrences and keeps its consumed keys
/// and Firings; `204`, also for a trigger that is not armed. `404` for an
/// unknown project or a name with no file, no Arming and no history (history
/// alone is a `removed` trigger: `204`, nothing to drop). A trigger whose
/// file is gone keeps its Arming row, flagged `removed`.
pub(super) async fn disarm_trigger(
    State(state): State<AppState>,
    Path((project_segment, name)): Path<(String, String)>,
) -> Response {
    match disarm(&state, &project_segment, &name).await {
        Ok(response) | Err(response) => *response,
    }
}

async fn disarm(
    state: &AppState,
    project_segment: &str,
    name: &str,
) -> Result<Box<Response>, Box<Response>> {
    let view = read_view(state, project_segment).await?;
    let Some(entry) = view.entry(name) else {
        return Err(not_found("unknown trigger"));
    };
    if entry.state() == TriggerState::Removed {
        return Ok(Box::new(StatusCode::NO_CONTENT.into_response()));
    }
    let removed = entry.file.is_none();
    let project_id = view.project_id;
    let had_arming = ask_writer(state, |reply| WriterRequest::DisarmTrigger {
        project_id,
        name: name.to_string(),
        removed,
        reply,
    })
    .await?
    .map_err(|err| Box::new(internal_error(err)))?;
    if had_arming {
        publish(state, project_id, name);
    }
    Ok(Box::new(StatusCode::NO_CONTENT.into_response()))
}

/// `POST /api/projects/{project_id}/triggers/{name}/check`, no body: asks the
/// trigger manager for a Manual check ("Check now"). In this order: `404` for
/// an unknown project or a name with no file, no Arming and no history
/// (history alone is a `removed` trigger: `409`); `422`
/// for a `workflow_end` trigger and an invalid file; `409` for a trigger that
/// is not armed, needs review or was removed, while the Trigger pause is on
/// or while a check of it runs, and when the manager refuses; else `202` with
/// an empty body. The result comes through `trigger-change`.
pub(super) async fn check_trigger(
    State(state): State<AppState>,
    Path((project_segment, name)): Path<(String, String)>,
) -> Response {
    match check(&state, &project_segment, &name).await {
        Ok(response) | Err(response) => *response,
    }
}

async fn check(
    state: &AppState,
    project_segment: &str,
    name: &str,
) -> Result<Box<Response>, Box<Response>> {
    let view = read_view(state, project_segment).await?;
    let Some(entry) = view.entry(name) else {
        return Err(not_found("unknown trigger"));
    };
    let trigger_state = entry.state();
    if entry.kind() == Some(TriggerKind::WorkflowEnd) {
        return Err(plain(
            StatusCode::UNPROCESSABLE_ENTITY,
            format!(
                "trigger {name:?} is a workflow_end trigger: there is nothing to check by hand"
            ),
        ));
    }
    if trigger_state == TriggerState::Invalid {
        let errors = entry.file.as_ref().map_or(&[][..], |file| &file.errors);
        return Err(plain(
            StatusCode::UNPROCESSABLE_ENTITY,
            invalid_message(name, errors),
        ));
    }
    if let Some(block) = entry.manual_check_block(trigger_state) {
        return Err(plain(StatusCode::CONFLICT, block.reason().to_string()));
    }
    match state
        .trigger_manager
        .manual_check(view.project_id, name)
        .await
    {
        ManualReply::Accepted => Ok(Box::new(StatusCode::ACCEPTED.into_response())),
        ManualReply::Refused(reason) => Err(plain(StatusCode::CONFLICT, reason)),
    }
}

/// `GET /api/trigger-pause`: the global Trigger pause, `{paused, since}`. It
/// is outside the project prefix: one switch for every project.
pub(super) async fn trigger_pause(State(state): State<AppState>) -> Response {
    match read_pause(&state).await {
        Ok(pause) => Json(pause).into_response(),
        Err(response) => *response,
    }
}

/// `PUT /api/trigger-pause` `{"paused"}`: turns the Trigger pause on or off
/// and answers `200` with the new `{paused, since}`. While it is on no
/// Trigger check runs and nothing launches; pausing again keeps the date it
/// began. The state survives a restart of `serve`. Every armed trigger is
/// announced as changed, so the open pages refresh and the manager looks at
/// the pending Occurrences again once the pause is lifted.
pub(super) async fn set_trigger_pause(
    State(state): State<AppState>,
    Json(body): Json<PauseBody>,
) -> Response {
    match pause(&state, body.paused).await {
        Ok(pause) => Json(pause).into_response(),
        Err(response) => *response,
    }
}

async fn pause(state: &AppState, paused: bool) -> Result<TriggerPause, Box<Response>> {
    let changed = ask_writer(state, |reply| WriterRequest::SetTriggerPause {
        paused,
        reply,
    })
    .await?
    .map_err(|err| Box::new(internal_error(err)))?;
    if changed {
        let db_path = Arc::clone(&state.db_path);
        let armed =
            run_blocking(move || trigger_store::read_armed(&archive::open_read_only(&db_path)?))
                .await?;
        for (project_id, name) in armed {
            publish(state, project_id, &name);
        }
    }
    read_pause(state).await
}

async fn read_pause(state: &AppState) -> Result<TriggerPause, Box<Response>> {
    let db_path = Arc::clone(&state.db_path);
    let stored =
        run_blocking(move || trigger_store::read_pause(&archive::open_read_only(&db_path)?))
            .await?;
    Ok(stored.into())
}
