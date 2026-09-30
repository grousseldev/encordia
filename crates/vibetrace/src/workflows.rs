//! Workflows (milestone 6a, spec #97, ADR 0008): the executions of a
//! Template, kept in the Archive with their template frozen at launch.
//!
//! [`Workflows`] is the handle `serve` shares: cheap to clone, every method
//! talks through a channel to one manager thread, so no lock is shared. The
//! manager records a launch through the writer thread (the Archive's only
//! writer) and announces every change on a broadcast channel. The status of
//! a Workflow is never stored: [`view`] derives it with the pure rules of
//! `vibetrace_core::execution`.

use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

use anyhow::{Result, anyhow};
use chrono::{DateTime, Local};
use tokio::sync::{broadcast, oneshot};
use vibetrace_core::execution::{self, WorkflowStatus};
use vibetrace_core::workflow::{self, Step, StepSource};

use crate::Source;
use crate::archive::{NewWorkflow, StoredWorkflow, StoredWorkflowStep};
use crate::writer::WriterRequest;

/// How many Workflow changes a subscriber may lag behind.
const CHANGES_CAPACITY: usize = 64;

/// A Workflow was created or one of its steps changed: what
/// [`Workflows::subscribe`] receives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowChange {
    pub workflow_id: i64,
    pub project_id: i64,
}

enum Request {
    Launch {
        workflow: NewWorkflow,
        reply: oneshot::Sender<Result<i64>>,
    },
}

/// The handle on the Workflows: cheap to clone, every method talks to the
/// manager thread through a channel.
#[derive(Clone)]
pub struct Workflows {
    requests: Sender<Request>,
    changes: broadcast::Sender<WorkflowChange>,
}

impl Workflows {
    /// Starts the manager thread, which records through `writer`. It ends
    /// once every handle is dropped.
    pub fn start(writer: Sender<WriterRequest>) -> Workflows {
        let (requests, inbox) = mpsc::channel();
        let (changes, _) = broadcast::channel(CHANGES_CAPACITY);
        let manager = Manager {
            writer,
            changes: changes.clone(),
        };
        thread::spawn(move || manager.run(inbox));
        Workflows { requests, changes }
    }

    /// Every change of a Workflow from now on.
    pub fn subscribe(&self) -> broadcast::Receiver<WorkflowChange> {
        self.changes.subscribe()
    }

    /// Records `workflow` and its pending steps: its id, once it is in the
    /// Archive. Nothing runs yet.
    pub async fn launch(&self, workflow: NewWorkflow) -> Result<i64> {
        let (reply, answer) = oneshot::channel();
        self.requests
            .send(Request::Launch { workflow, reply })
            .map_err(|_| manager_gone())?;
        answer.await.map_err(|_| manager_gone())?
    }
}

fn manager_gone() -> anyhow::Error {
    anyhow!("the workflow manager thread is gone")
}

/// The manager thread's state.
struct Manager {
    writer: Sender<WriterRequest>,
    changes: broadcast::Sender<WorkflowChange>,
}

impl Manager {
    fn run(self, inbox: Receiver<Request>) {
        for request in inbox {
            match request {
                Request::Launch { workflow, reply } => {
                    let project_id = workflow.project_id;
                    let created = self.create(workflow);
                    if let Ok(workflow_id) = &created {
                        self.announce(*workflow_id, project_id);
                    }
                    let _ = reply.send(created);
                }
            }
        }
    }

    /// Asks the writer thread to record the Workflow and waits for it.
    fn create(&self, workflow: NewWorkflow) -> Result<i64> {
        let (reply, answer) = mpsc::channel();
        self.writer
            .send(WriterRequest::CreateWorkflow { workflow, reply })
            .map_err(|_| anyhow!("the writer thread is gone"))?;
        answer
            .recv()
            .map_err(|_| anyhow!("the writer thread dropped the request"))?
    }

    fn announce(&self, workflow_id: i64, project_id: i64) {
        let _ = self.changes.send(WorkflowChange {
            workflow_id,
            project_id,
        });
    }
}

/// The name of a Workflow launched without one: `<template> <YYYY-MM-DD
/// HH:MM>`, at `now` in local time.
pub fn default_name(template: &str, now: DateTime<Local>) -> String {
    format!("{template} {}", now.format("%Y-%m-%d %H:%M"))
}

/// The Archive's name of the Source a step runs on.
pub fn source_name(source: StepSource) -> &'static str {
    match source {
        StepSource::ClaudeCode => Source::ClaudeCode,
        StepSource::Omp => Source::Omp,
    }
    .adapter()
    .name()
}

/// Why a template cannot be launched yet, naming the steps: 6a runs
/// autonomous steps only (interactive steps are 6b, `for_each` 6c).
/// `None` when every step can run.
pub fn unsupported_steps(steps: &[Step]) -> Option<String> {
    let ids = |wanted: fn(&Step) -> bool| -> Vec<&str> {
        steps
            .iter()
            .filter(|step| wanted(step))
            .map(|step| step.id.as_str())
            .collect()
    };
    let interactive = ids(|step| step.interactive);
    let for_each = ids(|step| step.for_each.is_some());
    let mut parts = Vec::new();
    if !interactive.is_empty() {
        parts.push(format!("interactive steps ({})", interactive.join(", ")));
    }
    if !for_each.is_empty() {
        parts.push(format!("for_each steps ({})", for_each.join(", ")));
    }
    if parts.is_empty() {
        None
    } else {
        Some(format!(
            "this template cannot run yet: it has {}",
            parts.join(" and ")
        ))
    }
}

/// A stored Workflow read through its frozen template: its steps in
/// template order, each with its row, and its derived status.
pub struct WorkflowView {
    pub status: WorkflowStatus,
    pub steps: Vec<(Step, StoredWorkflowStep)>,
}

/// Reads `stored` through the template text it froze at launch (whatever
/// the repository says now) and derives its status.
pub fn view(stored: &StoredWorkflow) -> Result<WorkflowView> {
    let template = workflow::check_frozen(&stored.template_text).map_err(|errors| {
        anyhow!(
            "workflow {} froze an invalid template: {errors:?}",
            stored.id
        )
    })?;
    let mut steps = Vec::new();
    for step in template.steps {
        let row = stored
            .steps
            .iter()
            .find(|row| row.step_id == step.id)
            .ok_or_else(|| anyhow!("workflow {} has no row for step {}", stored.id, step.id))?
            .clone();
        steps.push((step, row));
    }
    let template_steps: Vec<Step> = steps.iter().map(|(step, _)| step.clone()).collect();
    let statuses: Vec<_> = steps.iter().map(|(_, row)| row.status).collect();
    let status = execution::workflow_status(&template_steps, &statuses, stored.stop_reason);
    Ok(WorkflowView { status, steps })
}

#[cfg(test)]
mod seam_tests;
