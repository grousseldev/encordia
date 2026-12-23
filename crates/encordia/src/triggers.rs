//! The trigger manager (milestone 10, spec #387, ADR 0042): one thread in
//! `serve` that checks the armed Triggers and launches their Workflows.
//!
//! Threads and channels, no shared lock, on the model of the Workflow
//! engine's manager: a listener thread forwards the Workflow engine's
//! `workflow-change` broadcast to the manager's channel, and the manager
//! handles one event at a time. A check of a `workflow_end` trigger starts when
//! a Workflow of the project has ended; the cron timer (ticket #396) wakes the
//! manager on the clock's tick and a check of a `cron` trigger starts when a
//! due time has been reached since the last tick, never for a due time before
//! the Arming or while `serve` was off.
//!
//! Each check, in order: the fingerprint is read again (a trigger that needs
//! review runs no check), the kind's sensor yields Occurrences, the keys
//! already consumed are dropped, the Firing decision is applied to them and
//! to the Occurrences kept pending: a launch goes through the shared launch
//! path ([`crate::launch`]), which writes the Workflow, its Firing and the
//! consumed keys in one transaction; an Occurrence whose Subject has a
//! Workflow running or waiting is deferred and kept pending, and every
//! Workflow change retries the pending ones; a refusal of the launch path is
//! recorded once per reason (ADR 0043). A cron due time deferred that way lapses
//! instead of waiting: it is not kept pending and its Firing says so.
//!
//! While the Trigger pause is on or a trigger needs review nothing launches:
//! a Workflow that ends then produces no Occurrence and is recorded as
//! missed, and the pending Occurrences stay pending. A second listener
//! forwards the `trigger-change` broadcast (the arming and the pause route
//! send it, as the manager does itself): the manager then looks at the
//! trigger's pending Occurrences again, which launch once nothing holds the
//! trigger back.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::Result;
use chrono::{DateTime, Local, SubsecRound, Utc};
use encordia_core::arming::{
    ArmedTexts, ManualCheckBlock, TriggerState, manual_check_block, trigger_state,
};
use encordia_core::execution::{StepStatus, WorkflowStatus};
use encordia_core::firing::{self, FiringDecision, Occurrence};
use encordia_core::trigger::{
    self, CheckResult, CommandMode, EndStatus, EndedWorkflow, StructuredOutput, Trigger,
    TriggerKind, When, cron_manual_occurrence, edge_occurrence, workflow_end_check,
    workflow_end_occurrence,
};
use encordia_core::workflow::StepSource;
use tokio::runtime::Handle;
use tokio::sync::broadcast::{self, error::RecvError};

use crate::agent_check::{self, AgentSpec};
use crate::archive::{self, IncludeUse, StoredWorkflow};
use crate::command_check::{self, CommandOutput, CommandSpec};
use crate::launch::{self, LaunchContext, LaunchPlace, LaunchRequest};
use crate::template::{self, TriggerFile};
use crate::trigger_store::{
    self, ArmedPlace, CheckPhase, EdgeResult, FiringOutcome, LastCheck, MissedCause, NewFiring,
    StoredArming, TriggerChange,
};
use crate::workflows::{self, WorkflowChange, ask_writer};
use crate::writer::WriterRequest;

/// What the manager reads the time from, injectable so a test fixes it
/// instead of waiting for it.
#[derive(Clone)]
pub struct Clock {
    now: Arc<dyn Fn() -> DateTime<Utc> + Send + Sync>,
    /// How often the manager looks at the clock for a cron due time.
    tick: Duration,
}

impl Clock {
    /// The system's time.
    pub fn system() -> Clock {
        Clock {
            now: Arc::new(Utc::now),
            tick: Duration::from_secs(1),
        }
    }

    /// The time `now` gives, looked at every 10 ms so that a test that moves
    /// it is answered at once.
    #[cfg(test)]
    pub fn from_fn(now: impl Fn() -> DateTime<Utc> + Send + Sync + 'static) -> Clock {
        Clock {
            now: Arc::new(now),
            tick: Duration::from_millis(10),
        }
    }

    pub fn now(&self) -> DateTime<Utc> {
        (self.now)()
    }

    pub fn tick(&self) -> Duration {
        self.tick
    }
}

enum Event {
    /// A Workflow was created or one of its steps changed.
    WorkflowChange(WorkflowChange),
    /// A trigger changed: it was armed, the pause changed, a Firing was made.
    TriggerChange(TriggerChange),
    /// A command or agent check ended.
    CheckDone(CheckDone),
    /// The user asked for a Manual check of a trigger.
    ManualCheck(ManualRequest),
    /// The last [`Triggers`] handle is gone.
    Quit,
}

/// A request for a Manual check: the trigger and where the answer goes.
struct ManualRequest {
    project_id: i64,
    name: String,
    reply: tokio::sync::oneshot::Sender<ManualReply>,
}

/// The manager's answer to a Manual check request, sent once the check is
/// decided: before any work for `cron`, once the check started for `command`
/// and `agent`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManualReply {
    /// The check starts; its result comes through `trigger-change`.
    Accepted,
    /// The check does not start, for this reason.
    Refused(String),
}

/// A cloneable way to ask the trigger manager for a Manual check. It is made
/// before the manager (the application state holds it) and connected to it
/// by [`Triggers::start`]; until then, and once the manager is gone, a
/// request is refused.
#[derive(Clone, Default)]
pub struct TriggerHandle {
    events: Arc<Mutex<Option<Sender<Event>>>>,
}

impl TriggerHandle {
    /// Asks for a Manual check of trigger `name` of the project.
    pub async fn manual_check(&self, project_id: i64, name: &str) -> ManualReply {
        let (reply, answer) = tokio::sync::oneshot::channel();
        let request = Event::ManualCheck(ManualRequest {
            project_id,
            name: name.to_string(),
            reply,
        });
        let sent = match self.events.lock() {
            Ok(events) => events.as_ref().map(|events| events.send(request)),
            Err(_) => None,
        };
        let unavailable = || ManualReply::Refused("the trigger manager is not running".to_string());
        match sent {
            Some(Ok(())) => answer.await.unwrap_or_else(|_| unavailable()),
            _ => unavailable(),
        }
    }
}

/// The handle on the trigger manager: while it lives the manager runs.
pub struct Triggers {
    _quit: Quit,
}

/// Ends the manager thread when the handle is dropped.
struct Quit(Sender<Event>);

impl Drop for Quit {
    fn drop(&mut self) {
        let _ = self.0.send(Event::Quit);
    }
}

impl Triggers {
    /// Starts the manager thread and the thread that listens to the Workflow
    /// engine. `launch` is what the shared launch path needs, `changes` is
    /// where a `trigger-change` is announced, `handle` is connected to the
    /// manager. Call it from inside the Tokio runtime: the manager runs the
    /// launch path on it.
    pub fn start(
        launch: LaunchContext,
        changes: broadcast::Sender<TriggerChange>,
        writer: Sender<WriterRequest>,
        clock: Clock,
        handle: &TriggerHandle,
    ) -> Triggers {
        let (events, inbox) = mpsc::channel();
        if let Ok(mut connected) = handle.events.lock() {
            *connected = Some(events.clone());
        }
        let mut workflow_changes = launch.workflows.subscribe();
        let sender = events.clone();
        thread::spawn(move || {
            loop {
                match workflow_changes.blocking_recv() {
                    Ok(change) => {
                        if sender.send(Event::WorkflowChange(change)).is_err() {
                            break;
                        }
                    }
                    Err(RecvError::Lagged(skipped)) => {
                        tracing::warn!(skipped, "the triggers missed some Workflow changes");
                    }
                    Err(RecvError::Closed) => break,
                }
            }
        });
        let mut trigger_changes = changes.subscribe();
        let sender = events.clone();
        thread::spawn(move || {
            loop {
                match trigger_changes.blocking_recv() {
                    Ok(change) => {
                        if sender.send(Event::TriggerChange(change)).is_err() {
                            break;
                        }
                    }
                    Err(RecvError::Lagged(skipped)) => {
                        tracing::warn!(skipped, "the triggers missed some trigger changes");
                    }
                    Err(RecvError::Closed) => break,
                }
            }
        });
        let manager = Manager {
            launch,
            changes,
            writer,
            started: clock.now(),
            clock,
            runtime: Handle::current(),
            cursors: BTreeMap::new(),
            events: events.clone(),
            running: BTreeMap::new(),
            last_started: BTreeMap::new(),
            path_var: std::env::var_os("PATH"),
        };
        thread::spawn(move || manager.run(inbox));
        Triggers {
            _quit: Quit(events),
        }
    }
}

struct Manager {
    launch: LaunchContext,
    changes: broadcast::Sender<TriggerChange>,
    writer: Sender<WriterRequest>,
    clock: Clock,
    /// The time the manager started: the due times of a cron trigger before
    /// it passed while `serve` was off and are never caught up.
    started: DateTime<Utc>,
    runtime: Handle,
    /// For each armed cron trigger, the time up to which its due times were
    /// looked at.
    cursors: BTreeMap<(i64, String), CronCursor>,
    /// Where the threads that run a command report their end.
    events: Sender<Event>,
    /// The command check each trigger is running, if any: two checks of one
    /// trigger never overlap.
    running: BTreeMap<(i64, String), RunningCheck>,
    /// When the last command check of each trigger started, on the clock.
    last_started: BTreeMap<(i64, String), CheckStart>,
    /// The `PATH` a command's program is looked up in: `serve`'s.
    path_var: Option<std::ffi::OsString>,
}

/// A command check in progress.
struct RunningCheck {
    armed_at: DateTime<Utc>,
    /// Set to kill the check's process group.
    cancel: Arc<AtomicBool>,
}

/// When a command check started, for one Arming.
struct CheckStart {
    armed_at: DateTime<Utc>,
    at: DateTime<Utc>,
}

/// What a command or agent check that was recorded gave.
struct Finished {
    result: CheckResult,
    /// It was the Arming's Baseline check.
    baseline: bool,
}

/// How a command or agent check ended.
struct CheckDone {
    project_id: i64,
    name: String,
    armed_at: DateTime<Utc>,
    /// The clock's time when the check started: the date of its key.
    checked_at: DateTime<Utc>,
    /// A Manual check asked for the check.
    manual: bool,
    result: CheckOutput,
}

/// How the result of a check is taken: under the Trigger pause or not, and
/// whether a Manual check asked for it.
#[derive(Clone, Copy)]
struct CheckRun {
    paused: bool,
    manual: bool,
}

/// A launch the shared launch path refused: its Occurrence, the pending keys
/// it would have dropped, and whether a Manual check found it.
struct RefusedLaunch {
    occurrence: Occurrence,
    pending_drop: Vec<String>,
    manual: bool,
}

/// What a check gave: an `Err` is a Trigger check failure's reason.
enum CheckOutput {
    Command(Result<CommandOutput, String>),
    Agent(Result<StructuredOutput, String>),
}

/// What a Manual check that is accepted runs on.
struct ManualPlan {
    arming: StoredArming,
    files: Vec<TriggerFile>,
    paused: bool,
    root: String,
    trigger: Trigger,
}

/// How far the cron timer has looked for the due times of one Arming.
struct CronCursor {
    armed_at: DateTime<Utc>,
    looked_until: DateTime<Utc>,
}

/// What a check looks at to find Occurrences.
#[derive(Clone, Copy)]
enum Sensed<'a> {
    /// A Workflow changed: the one that ended, if it did.
    Workflow(Option<&'a EndedWorkflow>),
    /// A cron due time was reached.
    Due(DateTime<Utc>),
    /// The Occurrences a command or agent check found.
    /// The second field says a Manual check found them.
    Found(&'a [Occurrence], bool),
    /// A Manual check of a cron trigger, clicked at this time.
    ManualDue(DateTime<Utc>),
}

impl Sensed<'_> {
    /// The check came from a Manual check.
    fn is_manual(&self) -> bool {
        matches!(self, Sensed::ManualDue(_) | Sensed::Found(_, true))
    }
}

impl Manager {
    fn run(mut self, inbox: Receiver<Event>) {
        if let Err(err) = self.end_cut_checks() {
            tracing::warn!("ending the checks cut by a restart failed: {err:#}");
        }
        if let Err(err) = self.retry_every_pending() {
            tracing::warn!("looking at the pending Occurrences failed: {err:#}");
        }
        let tick = self.clock.tick();
        let mut last_tick = Instant::now();
        loop {
            match inbox.recv_timeout(tick.saturating_sub(last_tick.elapsed())) {
                Ok(Event::WorkflowChange(change)) => {
                    if let Err(err) = self.workflow_changed(&change) {
                        tracing::warn!(
                            workflow = change.workflow_id,
                            "checking the triggers failed: {err:#}"
                        );
                    }
                }
                Ok(Event::TriggerChange(change)) => {
                    if let Err(err) = self.retry_pending(change.project_id, &change.name) {
                        tracing::warn!(
                            trigger = change.name,
                            "looking at the pending Occurrences failed: {err:#}"
                        );
                    }
                }
                Ok(Event::ManualCheck(request)) => self.manual_check(request),
                Ok(Event::CheckDone(done)) => {
                    let name = done.name.clone();
                    if let Err(err) = self.check_done(done) {
                        tracing::warn!(trigger = name, "ending a check failed: {err:#}");
                    }
                }
                Ok(Event::Quit) | Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => {}
            }
            if last_tick.elapsed() >= tick {
                last_tick = Instant::now();
                if let Err(err) = self.cron_tick() {
                    tracing::warn!("checking the cron triggers failed: {err:#}");
                }
                if let Err(err) = self.check_tick() {
                    tracing::warn!("checking the command and agent triggers failed: {err:#}");
                }
            }
        }
        // `serve` stops: a check in progress is killed.
        for running in self.running.values() {
            running.cancel.store(true, Ordering::SeqCst);
        }
    }

    /// The cron timer: each armed `cron` trigger whose due time was reached
    /// since it was last looked at (never before its Arming nor before the
    /// manager started) is checked with the latest of its due times. The
    /// window moves on whatever the check does, so a due time that is not
    /// fired now (the trigger needs review, a Workflow is still running) is
    /// not looked at again.
    fn cron_tick(&mut self) -> Result<()> {
        let now = self.clock.now();
        let conn = archive::open_read_only(&self.launch.db_path)?;
        let armings = trigger_store::read_armings_of_kind(&conn, TriggerKind::Cron.name())?;
        let paused = trigger_store::read_pause(&conn)?.paused;
        self.cursors.retain(|(project_id, name), _| {
            armings
                .iter()
                .any(|arming| arming.project_id == *project_id && arming.name == *name)
        });
        let mut files: BTreeMap<i64, Vec<TriggerFile>> = BTreeMap::new();
        for arming in &armings {
            let key = (arming.project_id, arming.name.clone());
            let after = match self.cursors.get(&key) {
                Some(cursor) if cursor.armed_at == arming.armed_at => cursor.looked_until,
                _ => arming.armed_at.max(self.started),
            };
            if now <= after {
                continue;
            }
            self.cursors.insert(
                key,
                CronCursor {
                    armed_at: arming.armed_at,
                    looked_until: now,
                },
            );
            let project_files = match files.entry(arming.project_id) {
                Entry::Occupied(known) => known.into_mut(),
                Entry::Vacant(unread) => {
                    let Some(root) = archive::project_root(&conn, arming.project_id)? else {
                        continue;
                    };
                    unread.insert(template::read_triggers(
                        Path::new(&root),
                        &self.launch.include_cache,
                    )?)
                }
            };
            let Some(file) = project_files.iter().find(|file| file.name == arming.name) else {
                continue;
            };
            let Some(Trigger {
                when: When::Cron { rule, .. },
                ..
            }) = file.trigger.as_ref()
            else {
                continue;
            };
            let window = (after.with_timezone(&Local), now.with_timezone(&Local));
            let Some(due) = rule.latest_due_between(&window.0, &window.1) else {
                continue;
            };
            // The due time is the Last check, whatever the Firing decision
            // does with it; a due time lost while the trigger does not run
            // is no check at all.
            if matches!(standing(arming, file, paused), Standing::Runs) {
                self.write_instant_check(
                    arming,
                    due.with_timezone(&Utc),
                    CheckResult::Found { occurrences: 1 },
                    None,
                    false,
                );
            }
            let checked = self.check(
                &conn,
                arming,
                project_files,
                Sensed::Due(due.with_timezone(&Utc)),
                paused,
            );
            if let Err(err) = checked {
                tracing::warn!(trigger = arming.name, "the trigger check failed: {err:#}");
            }
        }
        Ok(())
    }

    /// A Manual check of a trigger was asked for. The trigger file and the
    /// Arming are read again; the answer is sent once the check is decided
    /// (a `command` or `agent` check is already in progress then, so the
    /// button is greyed as soon as the caller has its `202`). A `cron`
    /// trigger makes an Occurrence keyed by the click time at once, through
    /// the Firing decision of a due time; its cursor does not move, so the
    /// Next due time stays where it was. A `command` or `agent` trigger runs
    /// its usual check, which becomes the base of `every`.
    fn manual_check(&mut self, request: ManualRequest) {
        let ManualRequest {
            project_id,
            name,
            reply,
        } = request;
        let planned = match self.plan_manual_check(project_id, &name) {
            Ok(plan) => plan,
            Err(reason) => {
                let _ = reply.send(ManualReply::Refused(reason));
                return;
            }
        };
        let clicked = self.clock.now();
        let ManualPlan {
            arming,
            files,
            paused,
            root,
            trigger,
        } = planned;
        if matches!(trigger.when, When::Command { .. } | When::Agent { .. }) {
            self.start_check(&arming, &trigger, root, clicked, true);
            let _ = reply.send(ManualReply::Accepted);
            return;
        }
        let _ = reply.send(ManualReply::Accepted);
        self.write_instant_check(
            &arming,
            clicked,
            CheckResult::Found { occurrences: 1 },
            None,
            true,
        );
        let checked = archive::open_read_only(&self.launch.db_path).and_then(|conn| {
            self.check(&conn, &arming, &files, Sensed::ManualDue(clicked), paused)
        });
        if let Err(err) = checked {
            tracing::warn!(trigger = name, "the manual check failed: {err:#}");
        }
    }

    /// What a Manual check of trigger `name` runs on, or why it is refused.
    fn plan_manual_check(&self, project_id: i64, name: &str) -> Result<ManualPlan, String> {
        let read = || -> Result<_> {
            let conn = archive::open_read_only(&self.launch.db_path)?;
            let arming = trigger_store::read_arming(&conn, project_id, name)?;
            let paused = trigger_store::read_pause(&conn)?.paused;
            let root = archive::project_root(&conn, project_id)?;
            let files = match &root {
                Some(root) => template::read_triggers(Path::new(root), &self.launch.include_cache)?,
                None => Vec::new(),
            };
            Ok((arming, files, paused, root))
        };
        let (arming, files, paused, root) = read().map_err(|err| format!("{err:#}"))?;
        let file = files.iter().find(|file| file.name == name);
        let armed = arming.as_ref().map(|arming| ArmedTexts {
            removed: arming.removed,
            texts: arming.texts.clone(),
        });
        let state = match file {
            Some(file) => trigger_state(true, file.is_valid(), armed.as_ref(), &file.texts),
            None => trigger_state(false, false, armed.as_ref(), &[]),
        };
        let checking = arming
            .as_ref()
            .is_some_and(|arming| arming.check_in_progress)
            || self.running.contains_key(&(project_id, name.to_string()));
        if let Some(block) = manual_check_block(state, paused, checking) {
            return Err(block.reason().to_string());
        }
        let (Some(arming), Some(file), Some(root)) = (arming, file, root) else {
            return Err(ManualCheckBlock::NotArmed.reason().to_string());
        };
        let Some(trigger) = file.trigger.clone() else {
            return Err(ManualCheckBlock::Invalid.reason().to_string());
        };
        if matches!(trigger.when, When::WorkflowEnd { .. }) {
            return Err("a workflow_end trigger has nothing to check by hand".to_string());
        }
        Ok(ManualPlan {
            arming,
            files,
            paused,
            root,
            trigger,
        })
    }

    /// A Workflow changed: each armed trigger of its project is checked,
    /// against the Workflow's end when it ended and against the Occurrences
    /// it kept pending, which this change may have freed.
    fn workflow_changed(&self, change: &WorkflowChange) -> Result<()> {
        let conn = archive::open_read_only(&self.launch.db_path)?;
        let Some(stored) = archive::read_workflow(&conn, change.workflow_id)? else {
            return Ok(());
        };
        let ended = ended_workflow(&stored)?;
        let armings: Vec<StoredArming> = trigger_store::read_armings(&conn, change.project_id)?
            .into_iter()
            .filter(|arming| !arming.removed)
            .collect();
        if armings.is_empty() {
            return Ok(());
        }
        let Some(root) = archive::project_root(&conn, change.project_id)? else {
            return Ok(());
        };
        let files = template::read_triggers(Path::new(&root), &self.launch.include_cache)?;
        let paused = trigger_store::read_pause(&conn)?.paused;
        for arming in &armings {
            let checked = self.check(
                &conn,
                arming,
                &files,
                Sensed::Workflow(ended.as_ref()),
                paused,
            );
            if let Err(err) = checked {
                tracing::warn!(trigger = arming.name, "the trigger check failed: {err:#}");
            }
        }
        Ok(())
    }

    /// One check of the trigger `arming`: the Occurrence `sensed` gives (the
    /// end of a Workflow for a `workflow_end` trigger, a due time for a
    /// `cron` one), with the pending ones, goes through the Firing decision.
    /// While `paused` or while the trigger needs review the check launches
    /// nothing and the pending Occurrences stay pending: the end of a Workflow
    /// is recorded as missed instead, and a due time is lost.
    ///
    /// Gives whether a launch was refused.
    fn check(
        &self,
        conn: &rusqlite::Connection,
        arming: &StoredArming,
        files: &[TriggerFile],
        sensed: Sensed,
        paused: bool,
    ) -> Result<bool> {
        let Some(file) = files.iter().find(|file| file.name == arming.name) else {
            return Ok(false);
        };
        let held_back = match standing(arming, file, paused) {
            Standing::Runs => None,
            Standing::HeldBack(cause) => Some(cause),
            Standing::Idle => return Ok(false),
        };
        let Some(trigger) = &file.trigger else {
            return Ok(false);
        };
        if held_back.is_none() {
            self.record_workflow_end_check(arming, trigger, sensed);
        }
        // While its Baseline check is pending nothing launches, not even what
        // an earlier Arming left pending: the check consumes first.
        if arming.baseline_pending && trigger.has_baseline_check() {
            return Ok(false);
        }
        let found: Vec<Occurrence> = match (&trigger.when, sensed) {
            (When::WorkflowEnd { template, statuses }, Sensed::Workflow(Some(ended))) => {
                workflow_end_occurrence(template, statuses, arming.armed_at, ended)
                    .into_iter()
                    .collect()
            }
            (When::Cron { .. }, Sensed::Due(due)) => {
                vec![trigger::cron_occurrence(&due.with_timezone(&Local))]
            }
            (When::Cron { .. }, Sensed::ManualDue(clicked)) => {
                vec![cron_manual_occurrence(&clicked.with_timezone(&Local))]
            }
            (When::Command { .. } | When::Agent { .. }, Sensed::Found(occurrences, _)) => {
                occurrences.to_vec()
            }
            _ => Vec::new(),
        };
        let pending: Vec<Occurrence> =
            trigger_store::read_pending(conn, arming.project_id, &arming.name)?
                .into_iter()
                .map(|pending| pending.occurrence)
                .collect();
        if found.is_empty() && pending.is_empty() {
            return Ok(false);
        }
        let consumed: Vec<String> =
            trigger_store::read_consumed_keys(conn, arming.project_id, &arming.name)?
                .into_iter()
                .map(|key| key.key)
                .collect();
        let remaining = firing::unconsumed(found, &consumed);
        if let Some(cause) = held_back {
            if let Sensed::Workflow(Some(ended)) = sensed
                && !remaining.is_empty()
            {
                self.record_missed(arming, ended.id, cause)?;
            }
            return Ok(false);
        }
        let blocked = blocked_subjects(conn, arming.project_id, &arming.name)?;
        let kind = trigger.when.kind();
        let manual = sensed.is_manual();
        let mut last_refusal = arming.last_refusal.clone();
        let mut refused = false;
        for decision in firing::decide(&remaining, &pending, &blocked) {
            match decision {
                FiringDecision::Launch {
                    occurrence,
                    consumed_keys,
                    pending_drop,
                } => {
                    let manual = manual || deferred_by_hand(conn, arming, &pending_drop)?;
                    let launched = self.launch(
                        arming,
                        trigger,
                        occurrence.clone(),
                        consumed_keys,
                        pending_drop.clone(),
                        manual,
                    );
                    match launched {
                        Ok(()) => last_refusal = None,
                        Err(reason) => {
                            refused = true;
                            self.refuse(
                                arming,
                                kind,
                                RefusedLaunch {
                                    occurrence,
                                    pending_drop,
                                    manual,
                                },
                                reason,
                                &mut last_refusal,
                            )?
                        }
                    }
                }
                FiringDecision::Defer {
                    occurrence,
                    newly_pending,
                    refreshed,
                } => {
                    if newly_pending {
                        self.defer(arming, kind, occurrence, manual);
                    } else if refreshed {
                        self.refresh_pending(arming, occurrence)?;
                    }
                }
            }
        }
        Ok(refused)
    }

    /// The end of a Workflow of its template is the Last check of a
    /// `workflow_end` trigger that runs, dated by that Workflow's end: the
    /// end of another template is not a check, and an end the Arming already
    /// has (or a later one) is not written again.
    fn record_workflow_end_check(&self, arming: &StoredArming, trigger: &Trigger, sensed: Sensed) {
        let (When::WorkflowEnd { template, statuses }, Sensed::Workflow(Some(ended))) =
            (&trigger.when, sensed)
        else {
            return;
        };
        let Some(result) = workflow_end_check(template, statuses, arming.armed_at, ended) else {
            return;
        };
        // The Archive keeps a check's dates to the millisecond.
        let ended_at = ended.ended_at.trunc_subsecs(3);
        if arming
            .last_check
            .as_ref()
            .is_some_and(|last| last.ended_at >= ended_at)
        {
            return;
        }
        self.write_instant_check(arming, ended_at, result, Some(ended.id), false);
    }

    /// Writes the Last check of a check with no duration (a cron due time, a
    /// Workflow end looked at, a Manual check of a cron trigger): it starts and
    /// ends at `at`.
    fn write_instant_check(
        &self,
        arming: &StoredArming,
        at: DateTime<Utc>,
        result: CheckResult,
        workflow_id: Option<i64>,
        manual: bool,
    ) {
        let last_check = LastCheck {
            started_at: at,
            ended_at: at,
            result,
            baseline: false,
            manual,
            workflow_id,
        };
        let phase = CheckPhase::End {
            last_check: Some(last_check),
        };
        self.write_check(arming.project_id, &arming.name, arming.armed_at, phase);
    }

    /// Gives a pending Occurrence found again the Subject and values it was
    /// found with now, keeping its found date.
    fn refresh_pending(&self, arming: &StoredArming, occurrence: Occurrence) -> Result<()> {
        ask_writer(&self.writer, |reply| WriterRequest::UpdateTriggerPending {
            project_id: arming.project_id,
            name: arming.name.clone(),
            add: vec![occurrence],
            drop: Vec::new(),
            reply,
        })?;
        self.announce(arming);
        Ok(())
    }

    /// Records that the end of Workflow `workflow_id` produced no Occurrence
    /// of the trigger, and tells the open pages when it is new.
    fn record_missed(
        &self,
        arming: &StoredArming,
        workflow_id: i64,
        cause: MissedCause,
    ) -> Result<()> {
        let recorded = ask_writer(&self.writer, |reply| WriterRequest::RecordTriggerMissed {
            project_id: arming.project_id,
            name: arming.name.clone(),
            workflow_id,
            cause,
            reply,
        })?;
        if recorded {
            self.announce(arming);
        }
        Ok(())
    }

    /// Looks at the pending Occurrences of a trigger again, after the Trigger
    /// pause was lifted or the trigger was armed again: the check launches
    /// them unless the pause is on or the trigger does not run (disarmed,
    /// needs review, invalid).
    fn retry_pending(&self, project_id: i64, name: &str) -> Result<()> {
        let conn = archive::open_read_only(&self.launch.db_path)?;
        let Some(arming) = trigger_store::read_arming(&conn, project_id, name)? else {
            return Ok(());
        };
        if arming.removed || trigger_store::read_pending(&conn, project_id, name)?.is_empty() {
            return Ok(());
        }
        let Some(root) = archive::project_root(&conn, project_id)? else {
            return Ok(());
        };
        let files = template::read_triggers(Path::new(&root), &self.launch.include_cache)?;
        let paused = trigger_store::read_pause(&conn)?.paused;
        self.check(&conn, &arming, &files, Sensed::Workflow(None), paused)
            .map(|_| ())
    }

    /// Looks at the pending Occurrences of every armed trigger when the
    /// manager starts: the Workflow that blocked one may have ended while
    /// `serve` was off.
    fn retry_every_pending(&self) -> Result<()> {
        let armed = {
            let conn = archive::open_read_only(&self.launch.db_path)?;
            trigger_store::read_armed(&conn)?
        };
        for (project_id, name) in armed {
            if let Err(err) = self.retry_pending(project_id, &name) {
                tracing::warn!(
                    trigger = name,
                    "looking at the pending Occurrences failed: {err:#}"
                );
            }
        }
        Ok(())
    }

    /// The check timer: each armed `command` or `agent` trigger that is not
    /// paused, does not need review and whose `every` has passed since its
    /// last check started (a first check has none, so it starts at once) runs
    /// its command or its agent session on a thread of its own, which reports
    /// to the manager. A check that falls due while the previous one runs is
    /// skipped. A check in progress whose trigger was disarmed or armed
    /// again, or while the Trigger pause is on, is killed.
    fn check_tick(&mut self) -> Result<()> {
        let now = self.clock.now();
        let conn = archive::open_read_only(&self.launch.db_path)?;
        let mut armings = trigger_store::read_armings_of_kind(&conn, TriggerKind::Command.name())?;
        armings.extend(trigger_store::read_armings_of_kind(
            &conn,
            TriggerKind::Agent.name(),
        )?);
        let paused = trigger_store::read_pause(&conn)?.paused;
        for ((project_id, name), running) in &self.running {
            let same = armings.iter().any(|arming| {
                arming.project_id == *project_id
                    && arming.name == *name
                    && arming.armed_at == running.armed_at
            });
            if paused || !same {
                running.cancel.store(true, Ordering::SeqCst);
            }
        }
        self.last_started.retain(|(project_id, name), _| {
            armings
                .iter()
                .any(|arming| arming.project_id == *project_id && arming.name == *name)
        });
        if paused {
            return Ok(());
        }
        let mut files: BTreeMap<i64, Vec<TriggerFile>> = BTreeMap::new();
        for arming in &armings {
            let key = (arming.project_id, arming.name.clone());
            let project_files = match files.entry(arming.project_id) {
                Entry::Occupied(known) => known.into_mut(),
                Entry::Vacant(unread) => {
                    let Some(root) = archive::project_root(&conn, arming.project_id)? else {
                        continue;
                    };
                    unread.insert(template::read_triggers(
                        Path::new(&root),
                        &self.launch.include_cache,
                    )?)
                }
            };
            let Some(file) = project_files.iter().find(|file| file.name == arming.name) else {
                continue;
            };
            if !matches!(standing(arming, file, paused), Standing::Runs) {
                continue;
            }
            let Some(trigger) = &file.trigger else {
                continue;
            };
            let every = match &trigger.when {
                When::Command {
                    every: Some(every), ..
                }
                | When::Agent {
                    every: Some(every), ..
                } => *every,
                _ => continue,
            };
            let due = match self.last_started.get(&key) {
                Some(start) if start.armed_at == arming.armed_at => {
                    chrono::Duration::from_std(every).is_ok_and(|every| now - start.at >= every)
                }
                _ => true,
            };
            if !due {
                continue;
            }
            if self.running.contains_key(&key) {
                tracing::debug!(
                    trigger = arming.name,
                    "a check came due while the previous one runs: skipped"
                );
                continue;
            }
            let Some(root) = archive::project_root(&conn, arming.project_id)? else {
                continue;
            };
            self.start_check(arming, trigger, root, now, false);
        }
        Ok(())
    }

    /// Starts the check of a `command` or `agent` trigger at `now` on a thread
    /// of its own, which reports to the manager: the check is in progress, its
    /// start is the base of `every`, and `manual` says a Manual check asked
    /// for it.
    fn start_check(
        &mut self,
        arming: &StoredArming,
        trigger: &Trigger,
        root: String,
        now: DateTime<Utc>,
        manual: bool,
    ) {
        let key = (arming.project_id, arming.name.clone());
        let cancel = Arc::new(AtomicBool::new(false));
        self.running.insert(
            key.clone(),
            RunningCheck {
                armed_at: arming.armed_at,
                cancel: Arc::clone(&cancel),
            },
        );
        self.last_started.insert(
            key,
            CheckStart {
                armed_at: arming.armed_at,
                at: now,
            },
        );
        let phase = CheckPhase::Start { started_at: now };
        self.write_check(arming.project_id, &arming.name, arming.armed_at, phase);
        let events = self.events.clone();
        let (project_id, name, armed_at) =
            (arming.project_id, arming.name.clone(), arming.armed_at);
        let end = move |result| {
            let _ = events.send(Event::CheckDone(CheckDone {
                project_id,
                name,
                armed_at,
                checked_at: now,
                manual,
                result,
            }));
        };
        match &trigger.when {
            When::Command { run, timeout, .. } => {
                let spec = CommandSpec {
                    run: self.shared_run(arming, run),
                    root: PathBuf::from(root),
                    timeout: *timeout,
                    path_var: self.path_var.clone(),
                    kill_grace: command_check::KILL_GRACE,
                };
                thread::spawn(move || {
                    end(CheckOutput::Command(command_check::run(&spec, &cancel)));
                });
            }
            When::Agent { source, .. } => {
                let mut spec = self.agent_spec(
                    trigger,
                    *source,
                    PathBuf::from(root),
                    (arming.project_id, arming.name.clone()),
                );
                spec.skills_root = self.armed_extraction(arming);
                thread::spawn(move || {
                    end(CheckOutput::Agent(agent_check::run(&spec, &cancel)));
                });
            }
            _ => {}
        }
    }

    /// What the session of the agent check of `trigger` runs: the Source's
    /// program and delays are the Workflow engine's.
    fn agent_spec(
        &self,
        trigger: &Trigger,
        source: StepSource,
        root: PathBuf,
        (project_id, name): (i64, String),
    ) -> AgentSpec {
        let config = self.launch.workflows.config();
        let program = match source {
            StepSource::ClaudeCode => &config.claude_program,
            StepSource::Omp => &config.omp_program,
            StepSource::OpenCode => &config.opencode_program,
            StepSource::Copilot => &config.copilot_program,
        };
        AgentSpec {
            trigger: trigger.clone(),
            project_id,
            name,
            root,
            program: program.clone(),
            path_var: self.path_var.clone(),
            indexed: self.launch.sources.contains(&workflows::source_of(source)),
            db_path: self.launch.db_path.as_ref().clone(),
            writer: self.writer.clone(),
            index_delay: config.index_delay,
            kill_grace: config.kill_grace,
            skills_root: None,
        }
    }

    /// The extraction, at the armed commit, of the Include an Included
    /// trigger comes from; `None` for any other trigger. Read from the
    /// Include cache only: a check never fetches (ADR 0068).
    fn armed_extraction(&self, arming: &StoredArming) -> Option<PathBuf> {
        arming
            .includes
            .values()
            .find(|include| include.is_used_as(IncludeUse::Trigger))
            .map(|include| {
                self.launch
                    .include_cache
                    .extraction(&include.repository, &include.commit)
            })
    }

    /// The `run` of a command trigger as a check runs it: the program of an
    /// Included trigger that holds a `/` resolves in the extraction at the
    /// armed commit, while the process runs at the project root.
    fn shared_run(&self, arming: &StoredArming, run: &[String]) -> Vec<String> {
        let mut run = run.to_vec();
        if let (Some(extraction), Some(program)) = (self.armed_extraction(arming), run.first_mut())
            && program.contains('/')
        {
            *program = extraction.join(&*program).to_string_lossy().into_owned();
        }
        run
    }

    /// A command or agent check ended. Nothing is recorded when its Arming
    /// changed or the trigger no longer runs (paused, needs review, invalid).
    /// A check that could not give a result is a Trigger check failure,
    /// recorded without disarming.
    ///
    /// Whatever happens the Arming's check in progress ends: its result is
    /// the Last check when one was recorded, and nothing otherwise (the
    /// write only touches the Arming that ran the check).
    fn check_done(&mut self, done: CheckDone) -> Result<()> {
        let key = (done.project_id, done.name.clone());
        if self
            .running
            .get(&key)
            .is_some_and(|running| running.armed_at == done.armed_at)
        {
            self.running.remove(&key);
        }
        let (project_id, name) = (done.project_id, done.name.clone());
        let (armed_at, started_at, manual) = (done.armed_at, done.checked_at, done.manual);
        let recorded = self.record_result(done);
        let last_check = match &recorded {
            Ok(Some(finished)) => Some(LastCheck {
                started_at,
                ended_at: self.clock.now(),
                result: finished.result,
                baseline: finished.baseline,
                manual,
                workflow_id: None,
            }),
            _ => None,
        };
        let phase = CheckPhase::End { last_check };
        self.write_check(project_id, &name, armed_at, phase);
        recorded.map(|_| ())
    }

    /// Records what a command or agent check gave, and what it was: `None`
    /// when nothing was recorded because its Arming changed or the trigger
    /// no longer runs.
    fn record_result(&self, done: CheckDone) -> Result<Option<Finished>> {
        let conn = archive::open_read_only(&self.launch.db_path)?;
        let Some(arming) = trigger_store::read_arming(&conn, done.project_id, &done.name)? else {
            return Ok(None);
        };
        if arming.removed || arming.armed_at != done.armed_at {
            return Ok(None);
        }
        let Some(root) = archive::project_root(&conn, done.project_id)? else {
            return Ok(None);
        };
        let files = template::read_triggers(Path::new(&root), &self.launch.include_cache)?;
        let paused = trigger_store::read_pause(&conn)?.paused;
        let Some(file) = files.iter().find(|file| file.name == arming.name) else {
            return Ok(None);
        };
        let Some(trigger) = &file.trigger else {
            return Ok(None);
        };
        if !matches!(standing(&arming, file, paused), Standing::Runs) {
            return Ok(None);
        }
        let result = match (&trigger.when, done.result) {
            (When::Command { mode, .. }, CheckOutput::Command(result)) => {
                let checked_at = done.checked_at;
                let run = CheckRun {
                    paused,
                    manual: done.manual,
                };
                self.command_done(&conn, &arming, &files, run, (mode, checked_at), result)?
            }
            (When::Agent { .. }, CheckOutput::Agent(result)) => match result {
                Ok(parsed) => {
                    let run = CheckRun {
                        paused,
                        manual: done.manual,
                    };
                    self.found_done(&conn, &arming, &files, run, parsed)?
                }
                Err(reason) => {
                    self.record_failure(&arming, reason)?;
                    CheckResult::Failed
                }
            },
            // The file changed its kind: its Arming is not the one that ran.
            _ => return Ok(None),
        };
        Ok(Some(Finished {
            result,
            baseline: arming.baseline_pending,
        }))
    }

    /// Ends, with no Last check, every check still in progress in the
    /// Archive: no check runs when the manager starts, and a manual-only
    /// trigger has no due check that would end it.
    fn end_cut_checks(&self) -> Result<()> {
        let conn = archive::open_read_only(&self.launch.db_path)?;
        let mut armings = trigger_store::read_armings_of_kind(&conn, TriggerKind::Command.name())?;
        armings.extend(trigger_store::read_armings_of_kind(
            &conn,
            TriggerKind::Agent.name(),
        )?);
        for arming in armings.iter().filter(|arming| arming.check_in_progress) {
            let phase = CheckPhase::End { last_check: None };
            self.write_check(arming.project_id, &arming.name, arming.armed_at, phase);
        }
        Ok(())
    }

    /// Writes one phase of a Trigger check, dated by the clock, and tells the
    /// open pages when something was written (the Arming is still the one the
    /// check ran for).
    fn write_check(&self, project_id: i64, name: &str, armed_at: DateTime<Utc>, phase: CheckPhase) {
        let written = ask_writer(&self.writer, |reply| WriterRequest::RecordTriggerCheck {
            project_id,
            name: name.to_string(),
            armed_at,
            phase,
            reply,
        });
        match written {
            Ok(true) => {
                let _ = self.changes.send(TriggerChange {
                    project_id,
                    name: name.to_string(),
                });
            }
            Ok(false) => {}
            Err(err) => tracing::warn!(trigger = name, "recording a check failed: {err:#}"),
        }
    }

    /// The result of a command check. A command that could not give a result
    /// is a Trigger check failure. Otherwise the result is an Occurrence or
    /// not (edge mode), which goes through the Firing decision; the edge
    /// result is kept for the next check, unless the launch was refused, so
    /// that the transition comes back at the next check.
    fn command_done(
        &self,
        conn: &rusqlite::Connection,
        arming: &StoredArming,
        files: &[TriggerFile],
        run: CheckRun,
        (mode, checked_at): (&CommandMode, DateTime<Utc>),
        result: Result<CommandOutput, String>,
    ) -> Result<CheckResult> {
        let output = match result {
            Ok(output) => output,
            Err(reason) => {
                self.record_failure(arming, reason)?;
                return Ok(CheckResult::Failed);
            }
        };
        let on = match mode {
            CommandMode::Edge { on } => *on,
            CommandMode::Structured { values } => {
                return self.structured_done(conn, arming, files, run, values, &output);
            }
        };
        let previous = arming
            .edge_result
            .map(|result| result == EdgeResult::Success);
        let found: Vec<Occurrence> = edge_occurrence(
            on,
            previous,
            output.exit_code,
            &output.stdout,
            output.stdout_cut,
            &checked_at.with_timezone(&Local),
        )
        .into_iter()
        .collect();
        let occurrences = found.len() as u32;
        let refused = self.check(
            conn,
            arming,
            files,
            Sensed::Found(&found, run.manual),
            run.paused,
        )?;
        if !refused {
            let result = if output.exit_code == 0 {
                EdgeResult::Success
            } else {
                EdgeResult::Failure
            };
            ask_writer(&self.writer, |reply| WriterRequest::SetTriggerEdgeResult {
                project_id: arming.project_id,
                name: arming.name.clone(),
                result,
                reply,
            })?;
        }
        Ok(CheckResult::Found { occurrences })
    }

    /// Records a Trigger check failure and tells the open pages.
    fn record_failure(&self, arming: &StoredArming, reason: String) -> Result<()> {
        ask_writer(&self.writer, |reply| {
            WriterRequest::RecordTriggerCheckFailure {
                project_id: arming.project_id,
                name: arming.name.clone(),
                reason,
                reply,
            }
        })?;
        self.announce(arming);
        Ok(())
    }

    /// The result of a structured check. A non-zero exit is a Trigger check
    /// failure (stderr's last line), and so is each bad line of the output;
    /// the good lines are Occurrences all the same.
    fn structured_done(
        &self,
        conn: &rusqlite::Connection,
        arming: &StoredArming,
        files: &[TriggerFile],
        run: CheckRun,
        values: &[String],
        output: &CommandOutput,
    ) -> Result<CheckResult> {
        if output.exit_code != 0 {
            self.record_failure(arming, exit_failure(output))?;
            return Ok(CheckResult::Failed);
        }
        let parsed = trigger::parse_structured(&output.stdout, output.stdout_cut, values);
        self.found_done(conn, arming, files, run, parsed)
    }

    /// The Occurrences a structured command or an agent found. While the
    /// Arming's Baseline check is pending they are only consumed, nothing
    /// launches, and the Baseline check ends with the first check that had no
    /// bad line; afterwards they go through the Firing decision. Each bad
    /// line is a Trigger check failure.
    fn found_done(
        &self,
        conn: &rusqlite::Connection,
        arming: &StoredArming,
        files: &[TriggerFile],
        run: CheckRun,
        parsed: StructuredOutput,
    ) -> Result<CheckResult> {
        let occurrences = parsed.occurrences.len() as u32;
        let failed = parsed.failure().is_some();
        if arming.baseline_pending {
            let keys = parsed
                .occurrences
                .iter()
                .map(|occurrence| occurrence.key.clone())
                .collect();
            ask_writer(&self.writer, |reply| WriterRequest::ConsumeTriggerKeys {
                project_id: arming.project_id,
                name: arming.name.clone(),
                keys,
                ends_baseline: parsed.problems.is_empty(),
                reply,
            })?;
            self.announce(arming);
        }
        if let Some(reason) = parsed.failure() {
            self.record_failure(arming, reason)?;
        }
        if !arming.baseline_pending {
            self.check(
                conn,
                arming,
                files,
                Sensed::Found(&parsed.occurrences, run.manual),
                run.paused,
            )?;
        }
        Ok(if failed {
            CheckResult::Failed
        } else {
            CheckResult::Found { occurrences }
        })
    }

    /// Launches the Workflow of `trigger` for `occurrence` through the shared
    /// launch path; its Firing, `consumed_keys` and the pending keys it
    /// drops are written with it. The refusal's reason is the `Err`.
    fn launch(
        &self,
        arming: &StoredArming,
        trigger: &Trigger,
        occurrence: Occurrence,
        consumed_keys: Vec<String>,
        pending_drop: Vec<String>,
        manual: bool,
    ) -> Result<(), String> {
        let texts = trigger::launch_texts(trigger, &occurrence);
        let name = texts.name.unwrap_or_else(|| {
            workflows::default_name(&arming.name, self.clock.now().with_timezone(&Local))
        });
        let place = match &arming.place {
            ArmedPlace::Cwd(cwd) => LaunchPlace::Cwd(cwd.clone()),
            ArmedPlace::NewWorktree { from } => LaunchPlace::NewWorktree(from.clone()),
            ArmedPlace::StartRef => LaunchPlace::StartRef,
        };
        let request = LaunchRequest {
            project_id: arming.project_id,
            template: trigger.template.clone(),
            includes: (!arming.includes.is_empty()).then(|| arming.includes.clone()),
            name: Some(name),
            place,
            inputs: BTreeMap::new(),
            workflow_inputs: texts.inputs,
            firing: Some(NewFiring {
                project_id: arming.project_id,
                name: arming.name.clone(),
                occurrence,
                outcome: FiringOutcome::Launched,
                reason: None,
                workflow_id: None,
                lapsed: false,
                manual,
                consumed_keys,
                pending_add: Vec::new(),
                pending_drop,
            }),
        };
        match self
            .runtime
            .block_on(launch::launch_workflow(&self.launch, request))
        {
            Ok(_) => {
                self.announce(arming);
                Ok(())
            }
            Err(refusal) => Err(refusal.to_string()),
        }
    }

    /// Records the Firing of an Occurrence whose launch was refused for
    /// `reason`, unless the trigger's last recorded refusal had the same one
    /// (`last_refusal`, which this updates). Its key stays unconsumed and
    /// nothing is kept pending: the pending keys of the refused launch
    /// (`pending_drop`) are dropped, recorded or not.
    fn refuse(
        &self,
        arming: &StoredArming,
        kind: TriggerKind,
        refused: RefusedLaunch,
        reason: String,
        last_refusal: &mut Option<String>,
    ) -> Result<()> {
        let RefusedLaunch {
            occurrence,
            pending_drop,
            manual,
        } = refused;
        let Some(record) = firing::refusal_record(kind, last_refusal.as_deref(), &reason) else {
            tracing::debug!(
                trigger = arming.name,
                "the launch was refused again: {reason}"
            );
            if !pending_drop.is_empty() {
                ask_writer(&self.writer, |reply| WriterRequest::UpdateTriggerPending {
                    project_id: arming.project_id,
                    name: arming.name.clone(),
                    add: Vec::new(),
                    drop: pending_drop,
                    reply,
                })?;
                self.announce(arming);
            }
            return Ok(());
        };
        let recorded = self.record(
            arming,
            NewFiring {
                project_id: arming.project_id,
                name: arming.name.clone(),
                occurrence,
                outcome: FiringOutcome::Refused,
                reason: Some(reason.clone()),
                workflow_id: None,
                lapsed: record.lost,
                manual,
                consumed_keys: Vec::new(),
                pending_add: Vec::new(),
                pending_drop,
            },
        );
        if recorded {
            *last_refusal = Some(reason);
        }
        Ok(())
    }

    /// Records the Firing of an Occurrence deferred because a Workflow of its
    /// Subject runs or waits, its key unconsumed. It is kept pending, except
    /// a cron due time, which lapses: it is not kept and the Firing says so.
    fn defer(
        &self,
        arming: &StoredArming,
        kind: TriggerKind,
        occurrence: Occurrence,
        manual: bool,
    ) {
        let lapsed = firing::deferral_record(kind).lapsed;
        self.record(
            arming,
            NewFiring {
                project_id: arming.project_id,
                name: arming.name.clone(),
                pending_add: if lapsed {
                    Vec::new()
                } else {
                    vec![occurrence.clone()]
                },
                occurrence,
                outcome: FiringOutcome::Deferred,
                reason: Some(
                    if lapsed {
                        LAPSED_REASON
                    } else {
                        DEFERRED_REASON
                    }
                    .to_string(),
                ),
                workflow_id: None,
                lapsed,
                manual,
                consumed_keys: Vec::new(),
                pending_drop: Vec::new(),
            },
        );
    }

    /// Writes `firing` through the writer thread and tells the open pages;
    /// whether it was written.
    fn record(&self, arming: &StoredArming, firing: NewFiring) -> bool {
        match ask_writer(&self.writer, |reply| WriterRequest::RecordFiring {
            firing,
            reply,
        }) {
            Ok(_) => {
                self.announce(arming);
                true
            }
            Err(err) => {
                tracing::warn!(trigger = arming.name, "recording a Firing failed: {err:#}");
                false
            }
        }
    }

    fn announce(&self, arming: &StoredArming) {
        let _ = self.changes.send(TriggerChange {
            project_id: arming.project_id,
            name: arming.name.clone(),
        });
    }
}

/// Whether a trigger's checks run now.
enum Standing {
    /// Armed, nothing it accepted changed, no pause.
    Runs,
    /// Armed (or armed once) but paused or needing review: nothing launches.
    HeldBack(MissedCause),
    /// Not armed, or invalid: nothing happens.
    Idle,
}

/// The standing of the trigger `file` armed by `arming`, given the Trigger
/// pause.
fn standing(arming: &StoredArming, file: &TriggerFile, paused: bool) -> Standing {
    let armed = ArmedTexts {
        removed: arming.removed,
        texts: arming.texts.clone(),
    };
    match (
        trigger_state(true, file.is_valid(), Some(&armed), &file.texts),
        paused,
    ) {
        (TriggerState::Armed | TriggerState::NeedsReview, true) => {
            Standing::HeldBack(MissedCause::Paused)
        }
        (TriggerState::NeedsReview, false) => Standing::HeldBack(MissedCause::NeedsReview),
        (TriggerState::Armed, false) => Standing::Runs,
        _ => Standing::Idle,
    }
}

/// The reason of the Trigger check failure of a command that exited with a
/// code other than 0: the code and stderr's last line.
fn exit_failure(output: &CommandOutput) -> String {
    let last = output
        .stderr
        .lines()
        .rev()
        .map(str::trim)
        .find(|line| !line.is_empty());
    match last {
        Some(line) => format!("exited with code {}: {line}", output.exit_code),
        None => format!("exited with code {}", output.exit_code),
    }
}

/// Why a Firing was deferred.
const DEFERRED_REASON: &str =
    "a Workflow of this trigger for the same Subject is running or waiting";

/// Why a cron due time was deferred and lapsed.
const LAPSED_REASON: &str =
    "a Workflow of this trigger is still running or waiting: this due time lapsed";

/// Whether a Manual check deferred one of the pending Occurrences with these
/// keys: what it found keeps saying "by hand" when it launches later.
fn deferred_by_hand(
    conn: &rusqlite::Connection,
    arming: &StoredArming,
    keys: &[String],
) -> Result<bool> {
    if keys.is_empty() {
        return Ok(false);
    }
    let firings = trigger_store::read_firings(conn, arming.project_id, &arming.name)?;
    Ok(firings.iter().any(|firing| {
        firing.manual
            && firing.outcome == FiringOutcome::Deferred
            && keys.contains(&firing.occurrence.key)
    }))
}

/// The Subjects that block their group: those of the Workflows trigger `name`
/// launched in the project that are `running` or `waiting` now.
fn blocked_subjects(
    conn: &rusqlite::Connection,
    project_id: i64,
    name: &str,
) -> Result<Vec<Option<String>>> {
    let mut statuses = Vec::new();
    for stored in archive::list_workflows(conn, project_id)? {
        let Some(link) = &stored.trigger else {
            continue;
        };
        if link.name == name {
            statuses.push((workflows::view(&stored)?.status, link.subject.clone()));
        }
    }
    Ok(firing::blocking_subjects(&statuses))
}

/// The Workflow `stored` as a `workflow_end` trigger reads it, when it ended
/// `done` or `failed`; `None` for one that has not ended or ended any other
/// way (stopped, cancelled).
fn ended_workflow(stored: &StoredWorkflow) -> Result<Option<EndedWorkflow>> {
    let view = workflows::view(stored)?;
    let status = match view.status {
        WorkflowStatus::Done => EndStatus::Done,
        WorkflowStatus::Failed => EndStatus::Failed,
        _ => return Ok(None),
    };
    let Some(ended_at) = stored.ended_at else {
        return Ok(None);
    };
    // Only a `done` step hands its deliverable on: a failed one keeps its own
    // for the user to see, but a Trigger never reads it.
    let deliverables = view
        .steps
        .iter()
        .map(|(step, row)| {
            let deliverable = match row.status {
                StepStatus::Done => row.deliverable.clone().unwrap_or_default(),
                _ => String::new(),
            };
            (step.id.clone(), deliverable)
        })
        .collect();
    Ok(Some(EndedWorkflow {
        id: stored.id,
        name: stored.name.clone(),
        template: stored.template_name.clone(),
        status,
        ended_at,
        deliverables,
    }))
}
