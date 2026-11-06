//! The trigger manager (milestone 10, spec #387, ADR 0042): one thread in
//! `serve` that checks the armed Triggers and launches their Workflows.
//!
//! Threads and channels, no shared lock, on the model of the Workflow
//! engine's manager: a listener thread forwards the Workflow engine's
//! `workflow-change` broadcast to the manager's channel, and the manager
//! handles one event at a time. Only the `workflow_end` kind is built so far:
//! a check starts when a Workflow of the project has ended.
//!
//! Each check, in order: the fingerprint is read again (a trigger that needs
//! review runs no check), the kind's sensor yields Occurrences, the keys
//! already consumed are dropped, the Firing decision is applied. A launch
//! goes through the shared launch path ([`crate::launch`]), which writes the
//! Workflow, its Firing and the consumed keys in one transaction.
//!
//! While the Trigger pause is on or a trigger needs review nothing launches:
//! a Workflow that ends then produces no Occurrence and is recorded as
//! missed, and the pending Occurrences stay pending. A second listener
//! forwards the `trigger-change` broadcast (the arming and the pause route
//! send it, as the manager does itself): the manager then looks at the
//! trigger's pending Occurrences again, which launch once nothing holds the
//! trigger back.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

use anyhow::{Result, anyhow};
use chrono::{DateTime, Local, Utc};
use tokio::runtime::Handle;
use tokio::sync::broadcast::{self, error::RecvError};
use vibetrace_core::arming::{ArmedTexts, TriggerState, trigger_state};
use vibetrace_core::execution::WorkflowStatus;
use vibetrace_core::firing::{self, FiringDecision, Occurrence};
use vibetrace_core::trigger::{
    self, EndStatus, EndedWorkflow, Trigger, TriggerKind, When, workflow_end_occurrence,
};

use crate::archive::{self, StoredWorkflow};
use crate::launch::{self, LaunchContext, LaunchPlace, LaunchRequest};
use crate::template::{self, TriggerFile};
use crate::trigger_store::{
    self, ArmedPlace, FiringOutcome, MissedCause, NewFiring, StoredArming, TriggerChange,
};
use crate::workflows::{self, WorkflowChange};
use crate::writer::WriterRequest;

/// What the manager reads the time from, injectable so a test fixes it
/// instead of waiting for it.
#[derive(Clone)]
pub struct Clock {
    now: Arc<dyn Fn() -> DateTime<Utc> + Send + Sync>,
}

impl Clock {
    /// The system's time.
    pub fn system() -> Clock {
        Clock {
            now: Arc::new(Utc::now),
        }
    }

    /// The time `now` gives.
    #[cfg(test)]
    pub fn from_fn(now: impl Fn() -> DateTime<Utc> + Send + Sync + 'static) -> Clock {
        Clock { now: Arc::new(now) }
    }

    pub fn now(&self) -> DateTime<Utc> {
        (self.now)()
    }
}

enum Event {
    /// A Workflow was created or one of its steps changed.
    WorkflowChange(WorkflowChange),
    /// A trigger changed: it was armed, the pause changed, a Firing was made.
    TriggerChange(TriggerChange),
    /// The last [`Triggers`] handle is gone.
    Quit,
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
    /// where a `trigger-change` is announced. Call it from inside the Tokio
    /// runtime: the manager runs the launch path on it.
    pub fn start(
        launch: LaunchContext,
        changes: broadcast::Sender<TriggerChange>,
        clock: Clock,
    ) -> Triggers {
        let (events, inbox) = mpsc::channel();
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
            clock,
            runtime: Handle::current(),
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
    clock: Clock,
    runtime: Handle,
}

impl Manager {
    fn run(self, inbox: Receiver<Event>) {
        for event in inbox {
            match event {
                Event::WorkflowChange(change) => {
                    if let Err(err) = self.workflow_changed(&change) {
                        tracing::warn!(
                            workflow = change.workflow_id,
                            "checking the triggers failed: {err:#}"
                        );
                    }
                }
                Event::TriggerChange(change) => {
                    if let Err(err) = self.retry_pending(change.project_id, &change.name) {
                        tracing::warn!(
                            trigger = change.name,
                            "looking at the pending Occurrences failed: {err:#}"
                        );
                    }
                }
                Event::Quit => break,
            }
        }
    }

    /// A Workflow changed: when it has ended, each armed `workflow_end`
    /// trigger of its project is checked against it.
    fn workflow_changed(&self, change: &WorkflowChange) -> Result<()> {
        let conn = archive::open_read_only(&self.launch.db_path)?;
        let Some(stored) = archive::read_workflow(&conn, change.workflow_id)? else {
            return Ok(());
        };
        let Some(ended) = ended_workflow(&stored)? else {
            return Ok(());
        };
        let armings: Vec<StoredArming> = trigger_store::read_armings(&conn, change.project_id)?
            .into_iter()
            .filter(|arming| {
                !arming.removed
                    && TriggerKind::parse(&arming.kind) == Some(TriggerKind::WorkflowEnd)
            })
            .collect();
        if armings.is_empty() {
            return Ok(());
        }
        let Some(root) = archive::project_root(&conn, change.project_id)? else {
            return Ok(());
        };
        let files = template::read_triggers(Path::new(&root))?;
        let paused = trigger_store::read_pause(&conn)?.paused;
        for arming in &armings {
            let checked = self.check(&conn, arming, &files, &ended, paused);
            if let Err(err) = checked {
                tracing::warn!(trigger = arming.name, "the trigger check failed: {err:#}");
            }
        }
        Ok(())
    }

    /// One check of the trigger `arming` against the Workflow that ended.
    /// While `paused` or while the trigger needs review the check launches
    /// nothing: the end is recorded as missed instead.
    fn check(
        &self,
        conn: &rusqlite::Connection,
        arming: &StoredArming,
        files: &[TriggerFile],
        ended: &EndedWorkflow,
        paused: bool,
    ) -> Result<()> {
        let Some(file) = files.iter().find(|file| file.name == arming.name) else {
            return Ok(());
        };
        let armed = ArmedTexts {
            removed: arming.removed,
            texts: arming.texts.clone(),
        };
        let held_back = match (
            trigger_state(true, file.is_valid(), Some(&armed), &file.texts),
            paused,
        ) {
            (TriggerState::Armed | TriggerState::NeedsReview, true) => Some(MissedCause::Paused),
            (TriggerState::NeedsReview, false) => Some(MissedCause::NeedsReview),
            (TriggerState::Armed, false) => None,
            _ => return Ok(()),
        };
        let Some(trigger) = &file.trigger else {
            return Ok(());
        };
        let When::WorkflowEnd { template, statuses } = &trigger.when else {
            return Ok(());
        };
        let Some(found) = workflow_end_occurrence(template, statuses, arming.armed_at, ended)
        else {
            return Ok(());
        };
        let consumed: Vec<String> =
            trigger_store::read_consumed_keys(conn, arming.project_id, &arming.name)?
                .into_iter()
                .map(|key| key.key)
                .collect();
        let remaining = firing::unconsumed(vec![found], &consumed);
        if let Some(cause) = held_back {
            for _ in &remaining {
                self.record_missed(arming, ended.id, cause)?;
            }
            return Ok(());
        }
        for decision in firing::decide(&remaining) {
            match decision {
                FiringDecision::Launch {
                    occurrence,
                    consumed_keys,
                } => self.launch(arming, trigger, occurrence, consumed_keys, Vec::new()),
            }
        }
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
        let (reply, answer) = mpsc::channel();
        self.launch
            .writer
            .send(WriterRequest::RecordTriggerMissed {
                project_id: arming.project_id,
                name: arming.name.clone(),
                workflow_id,
                cause,
                reply,
            })
            .map_err(|_| anyhow!("the writer thread is gone"))?;
        let recorded = answer
            .recv()
            .map_err(|_| anyhow!("the writer thread dropped the request"))??;
        if recorded {
            let _ = self.changes.send(TriggerChange {
                project_id: arming.project_id,
                name: arming.name.clone(),
            });
        }
        Ok(())
    }

    /// Looks at the pending Occurrences of a trigger again: unless the
    /// Trigger pause is on or the trigger no longer runs (disarmed, needs
    /// review, invalid), each one launches and leaves the pending ones.
    fn retry_pending(&self, project_id: i64, name: &str) -> Result<()> {
        let conn = archive::open_read_only(&self.launch.db_path)?;
        let pending = trigger_store::read_pending(&conn, project_id, name)?;
        if pending.is_empty() || trigger_store::read_pause(&conn)?.paused {
            return Ok(());
        }
        let Some(arming) = trigger_store::read_arming(&conn, project_id, name)? else {
            return Ok(());
        };
        let Some(root) = archive::project_root(&conn, project_id)? else {
            return Ok(());
        };
        let files = template::read_triggers(Path::new(&root))?;
        let Some(file) = files.iter().find(|file| file.name == name) else {
            return Ok(());
        };
        let armed = ArmedTexts {
            removed: arming.removed,
            texts: arming.texts.clone(),
        };
        if trigger_state(true, file.is_valid(), Some(&armed), &file.texts) != TriggerState::Armed {
            return Ok(());
        }
        let Some(trigger) = &file.trigger else {
            return Ok(());
        };
        let consumed: Vec<String> = trigger_store::read_consumed_keys(&conn, project_id, name)?
            .into_iter()
            .map(|key| key.key)
            .collect();
        let found = pending
            .into_iter()
            .map(|pending| pending.occurrence)
            .collect();
        let remaining = firing::unconsumed(found, &consumed);
        for decision in firing::decide(&remaining) {
            match decision {
                FiringDecision::Launch {
                    occurrence,
                    consumed_keys,
                } => {
                    let leaves = vec![occurrence.key.clone()];
                    self.launch(&arming, trigger, occurrence, consumed_keys, leaves);
                }
            }
        }
        Ok(())
    }

    /// Launches the Workflow of `trigger` for `occurrence` through the shared
    /// launch path; its Firing, `consumed_keys` and the `pending_drop` keys
    /// that leave the pending Occurrences are written with it. A refusal is
    /// logged: recording it comes with a later ticket.
    fn launch(
        &self,
        arming: &StoredArming,
        trigger: &Trigger,
        occurrence: Occurrence,
        consumed_keys: Vec<String>,
        pending_drop: Vec<String>,
    ) {
        let texts = trigger::launch_texts(trigger, &occurrence);
        let name = texts.name.unwrap_or_else(|| {
            workflows::default_name(&arming.name, self.clock.now().with_timezone(&Local))
        });
        let place = match &arming.place {
            ArmedPlace::Cwd(cwd) => LaunchPlace::Cwd(cwd.clone()),
            ArmedPlace::NewWorktree { from } => LaunchPlace::NewWorktree(from.clone()),
        };
        let request = LaunchRequest {
            project_id: arming.project_id,
            template: trigger.template.clone(),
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
                let _ = self.changes.send(TriggerChange {
                    project_id: arming.project_id,
                    name: arming.name.clone(),
                });
            }
            Err(refusal) => {
                tracing::warn!(
                    trigger = arming.name,
                    "the trigger launched nothing: {refusal}"
                );
            }
        }
    }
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
    let deliverables = view
        .steps
        .iter()
        .map(|(step, row)| (step.id.clone(), row.deliverable.clone().unwrap_or_default()))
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
