//! The writer thread (ticket #41): the single owner of the Archive's
//! write connection, shared by `index`, `index --watch` and `serve`.
//! Driven by channels: [`WriterRequest`]s in (batches of changed paths,
//! declare-project, hide-project, record-launched-session,
//! create-workflow, update-workflow-step and index-now requests),
//! writer events out, so it can be tested with hand-built channels and no
//! file-system watcher.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender};
use std::thread::{self, JoinHandle};

use anyhow::{Context, Result};
use encordia_core::source::{SourceAdapter, SourceError};
use rusqlite::Connection;

use crate::archive::{self, IndexCounts, SessionChange};
use crate::trigger_store;
use crate::watch::{self, WatchedSource};

/// One Source to fully index at startup: its adapter and the root to
/// scan (already resolved, e.g. via [`SourceAdapter::default_root`]).
pub struct FullIndexSource {
    pub adapter: &'static (dyn SourceAdapter + Sync),
    pub root: PathBuf,
}

/// One event the writer thread sends as it works, in the order
/// documented on [`spawn`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WriterEvent {
    /// One session written to the Archive, new or updated: from the
    /// full index or from a later batch.
    SessionChange(SessionChange),
    /// One selected Source's full index finished: its name
    /// ([`SourceAdapter::name`]) and how many sessions were new,
    /// updated, unchanged or skipped. A Source whose root does not
    /// exist gets zero counts here (the missing-directory warning still
    /// goes to stderr, as `index` does today).
    SourceIndexed {
        source: &'static str,
        counts: IndexCounts,
    },
    /// The full index of every selected Source is done.
    FullIndexDone,
}

/// One request the writer thread reads off its single input channel, in
/// arrival order: a request waits behind whatever the thread is doing (a
/// full index, a batch), which keeps the Archive's single-writer rule.
/// A request that expects an answer carries its own reply channel; a
/// failed send on it (the asker gave up) is ignored.
pub enum WriterRequest {
    /// Debounced paths a watched Source changed: re-indexed exactly as
    /// [`watch::handle_batch`] does.
    Batch(Vec<PathBuf>),
    /// Declare the project of the directory `path`
    /// ([`archive::declare_project`]).
    DeclareProject {
        path: PathBuf,
        reply: Sender<Result<archive::DeclaredProject, archive::DeclareError>>,
    },
    /// Set project `project_id`'s `hidden` flag
    /// ([`archive::set_project_hidden`]); the reply is whether such a
    /// project exists.
    SetProjectHidden {
        project_id: i64,
        hidden: bool,
        reply: Sender<Result<bool>>,
    },
    /// Record the user's choice to track `source`'s Subscription
    /// ([`archive::set_source_tracked`], `tracked_at` = now); the reply is
    /// whether the Source's tracking changed.
    SetSourceTracked {
        source: String,
        tracked: bool,
        reply: Sender<Result<bool>>,
    },
    /// Record an Arming, replacing the trigger's current one
    /// ([`trigger_store::arm`], `armed_at` = now).
    ArmTrigger {
        arming: trigger_store::NewArming,
        reply: Sender<Result<()>>,
    },
    /// Disarm a trigger ([`trigger_store::disarm`]); the reply is whether it
    /// had an Arming.
    DisarmTrigger {
        project_id: i64,
        name: String,
        removed: bool,
        reply: Sender<Result<bool>>,
    },
    /// Record a Firing with the keys it consumes and the pending entries it
    /// adds or drops, in one write ([`trigger_store::record_firing`], at
    /// now); the reply is the Firing's id.
    RecordFiring {
        firing: trigger_store::NewFiring,
        reply: Sender<Result<i64>>,
    },
    /// Consume keys with no Firing, as a Baseline check does
    /// ([`trigger_store::consume_keys`], at now); `ends_baseline` clears the
    /// trigger's pending Baseline check.
    ConsumeTriggerKeys {
        project_id: i64,
        name: String,
        keys: Vec<String>,
        ends_baseline: bool,
        reply: Sender<Result<()>>,
    },
    /// Add and drop pending Occurrences of a trigger
    /// ([`trigger_store::update_pending`], at now).
    UpdateTriggerPending {
        project_id: i64,
        name: String,
        add: Vec<trigger_store::Occurrence>,
        drop: Vec<String>,
        reply: Sender<Result<()>>,
    },
    /// Record a Trigger check failure
    /// ([`trigger_store::record_check_failure`], at now).
    RecordTriggerCheckFailure {
        project_id: i64,
        name: String,
        reason: String,
        reply: Sender<Result<()>>,
    },
    /// Keep the edge mode's last result with the trigger's Arming
    /// ([`trigger_store::set_edge_result`]).
    SetTriggerEdgeResult {
        project_id: i64,
        name: String,
        result: trigger_store::EdgeResult,
        reply: Sender<Result<()>>,
    },
    /// Write the start or the end of a trigger's check, dated by the caller
    /// ([`trigger_store::record_check`]); keyed by the Arming's `armed_at`,
    /// the reply is whether that Arming was still current and the write made.
    /// The trigger manager sends it.
    RecordTriggerCheck {
        project_id: i64,
        name: String,
        armed_at: chrono::DateTime<chrono::Utc>,
        phase: trigger_store::CheckPhase,
        reply: Sender<Result<bool>>,
    },
    /// Record that the end of a Workflow produced no Occurrence of a trigger
    /// ([`trigger_store::record_missed`], at now); the reply is whether it
    /// was recorded now.
    RecordTriggerMissed {
        project_id: i64,
        name: String,
        workflow_id: i64,
        cause: trigger_store::MissedCause,
        reply: Sender<Result<bool>>,
    },
    /// Turn the Trigger pause on or off ([`trigger_store::set_pause`], at
    /// now); the reply is whether the pause changed.
    SetTriggerPause {
        paused: bool,
        reply: Sender<Result<bool>>,
    },
    /// Link an agent check's session to its trigger
    /// ([`trigger_store::record_check_session`], at now).
    RecordTriggerCheckSession {
        source: String,
        session_id: String,
        project_id: i64,
        name: String,
        reply: Sender<Result<()>>,
    },
    /// Record that `session_id` of `source` ran in a Terminal
    /// ([`archive::record_launched_session`], `launched_at` = now).
    RecordLaunchedSession {
        source: String,
        session_id: String,
        requested_model: Option<String>,
        name: Option<String>,
        reply: Sender<Result<()>>,
    },
    /// Record a Workflow and its pending steps
    /// ([`archive::create_workflow`], `started_at` = now); the reply is
    /// its id. A Workflow a Trigger launches carries its `firing`, written
    /// in the same transaction with the keys it consumes and the pending
    /// Occurrences it drops, and linked from the Workflow
    /// ([`archive::create_triggered_workflow`]).
    CreateWorkflow {
        workflow: Box<archive::NewWorkflow>,
        firing: Option<trigger_store::NewFiring>,
        reply: Sender<Result<i64>>,
    },
    /// Record a change of a step of a Workflow
    /// ([`archive::update_workflow_step`], at now).
    UpdateWorkflowStep {
        update: Box<archive::StepUpdate>,
        reply: Sender<Result<()>>,
    },
    /// Record that an item of a parallel step waits in the queue for a
    /// place ([`archive::queue_unit`], at now).
    QueueUnit {
        workflow_id: i64,
        step_id: String,
        item_id: String,
        reply: Sender<Result<()>>,
    },
    /// Record, or clear (`None`), the Step warning of a step or item
    /// ([`archive::set_unit_warning`]).
    SetUnitWarning {
        workflow_id: i64,
        step_id: String,
        item_id: Option<String>,
        warning: Option<String>,
        reply: Sender<Result<()>>,
    },
    /// Record the stop of a Workflow ([`archive::stop_workflow`], at now),
    /// with the Step diff `frozen` of its units that were working.
    StopWorkflow {
        workflow_id: i64,
        reason: encordia_core::execution::StopReason,
        frozen: Vec<archive::FrozenDiff>,
        reply: Sender<Result<()>>,
    },
    /// Record the Cancel of a Workflow ([`archive::cancel_workflow`], at
    /// now), the stop of a running or waiting one included, with the Step
    /// diff `frozen` of its units that were working.
    CancelWorkflow {
        workflow_id: i64,
        frozen: Vec<archive::FrozenDiff>,
        reply: Sender<Result<()>>,
    },
    /// Record what the Worktree cleanup of a Workflow did
    /// ([`archive::record_worktree_cleanup`]).
    RecordWorktreeCleanup {
        workflow_id: i64,
        result: String,
        reply: Sender<Result<()>>,
    },
    /// Record the Resume of a stopped Workflow
    /// ([`archive::resume_workflow`], at now).
    ResumeWorkflow {
        update: archive::ResumeUpdate,
        reply: Sender<Result<()>>,
    },
    /// Stop every Workflow a previous `serve` left in progress
    /// ([`archive::stop_workflows_in_progress`], at now), with the Step diff
    /// `frozen` of their units that were working; the reply is the
    /// Workflows it stopped.
    StopWorkflowsInProgress {
        frozen: Vec<archive::FrozenDiff>,
        reply: Sender<Result<Vec<archive::StoppedWorkflow>>>,
    },
    /// Re-index the watched Source of `adapter` now (nothing when it is not
    /// watched), as a [`WriterRequest::Batch`] touching its root would;
    /// answered once it is done, so whatever that Source wrote before the
    /// request is in the Archive then. A failure is answered, never fatal.
    IndexNow {
        adapter: &'static (dyn SourceAdapter + Sync),
        reply: Sender<Result<()>>,
    },
}

/// Spawns the writer thread: it takes ownership of `conn`, the
/// Archive's one write connection, and returns its [`JoinHandle`]
/// immediately, without waiting for any work.
///
/// It first attaches every archived session that has a working directory
/// but no project yet ([`archive::backfill_projects`], before any Source
/// is scanned), then runs the full index over `full_index`, in the given order.
/// A root that does not exist gets the same warning on stderr and zero
/// [`IndexCounts`] as `index` gives today, not an error; so does a Session
/// store that cannot be read ([`SourceError::Store`]: OpenCode's database
/// busy, unreadable or without `session_v2`), whose Source is skipped. A
/// store that does not exist (no `opencode.db`) is no session and no
/// warning. Every session written sends a [`WriterEvent::SessionChange`]
/// first; once a Source's own index is done, a [`WriterEvent::SourceIndexed`]
/// follows; once every Source is done, one [`WriterEvent::FullIndexDone`]
/// is sent.
///
/// It then reads [`WriterRequest`]s off `request_rx` (`for request in
/// request_rx`, so an already-closed channel — plain `index`'s case — is
/// simply skipped), in arrival order. A [`WriterRequest::Batch`]
/// re-indexes the touched `watched` Sources exactly as
/// [`watch::handle_batch`] does, sending one `SessionChange` per change
/// it returns. A request that expects an answer gets it on its own reply
/// channel; its failure is answered, never fatal to the thread.
///
/// The thread ends `Ok(())` once `request_rx` closes (every
/// [`std::sync::mpsc::Sender`] on the other end dropped), or `Err` on
/// the first Archive error while indexing, which is also this join
/// handle's result. A failed send on `events_tx` (nobody listening any
/// more) is ignored: the thread keeps writing regardless.
pub fn spawn(
    mut conn: Connection,
    full_index: Vec<FullIndexSource>,
    mut watched: Vec<WatchedSource>,
    request_rx: Receiver<WriterRequest>,
    events_tx: Sender<WriterEvent>,
) -> JoinHandle<Result<()>> {
    thread::spawn(move || {
        archive::backfill_projects(&mut conn)
            .context("attaching archived sessions to their project")?;
        for source in &full_index {
            let counts = match archive::index_source(&mut conn, source.adapter, &source.root) {
                Ok((counts, changes)) => {
                    for change in changes {
                        let _ = events_tx.send(WriterEvent::SessionChange(change));
                    }
                    counts
                }
                Err(err) => match err.downcast_ref::<SourceError>() {
                    // A Session store that cannot be read (a busy or
                    // unreadable database, no `session_v2`): this Source
                    // is skipped, the next scan retries it. Its watched
                    // Source remembers the warning, so the rescans do not
                    // repeat it while the same error lasts.
                    Some(store @ SourceError::Store { .. }) => {
                        let reason = store.to_string();
                        let first = watched
                            .iter_mut()
                            .find(|watched| watched.adapter.name() == source.adapter.name())
                            .is_none_or(|watched| watched.should_warn(&reason));
                        if first {
                            eprintln!("warning: skipping {}: {reason}", source.adapter.name());
                        }
                        IndexCounts::default()
                    }
                    Some(SourceError::Io { .. }) if !source.root.exists() => {
                        eprintln!(
                            "warning: {} has no session directory at {}",
                            source.adapter.name(),
                            source.root.display()
                        );
                        IndexCounts::default()
                    }
                    _ => {
                        return Err(err).with_context(|| {
                            format!(
                                "indexing {} from {}",
                                source.adapter.name(),
                                source.root.display()
                            )
                        });
                    }
                },
            };
            let _ = events_tx.send(WriterEvent::SourceIndexed {
                source: source.adapter.name(),
                counts,
            });
        }
        let _ = events_tx.send(WriterEvent::FullIndexDone);

        for request in request_rx {
            match request {
                WriterRequest::Batch(batch) => {
                    for change in watch::handle_batch(&mut conn, &mut watched, &batch)? {
                        let _ = events_tx.send(WriterEvent::SessionChange(change));
                    }
                }
                WriterRequest::DeclareProject { path, reply } => {
                    let _ = reply.send(archive::declare_project(&mut conn, &path));
                }
                WriterRequest::SetProjectHidden {
                    project_id,
                    hidden,
                    reply,
                } => {
                    let _ = reply.send(archive::set_project_hidden(&conn, project_id, hidden));
                }
                WriterRequest::SetSourceTracked {
                    source,
                    tracked,
                    reply,
                } => {
                    let _ = reply.send(archive::set_source_tracked(
                        &conn,
                        &source,
                        tracked,
                        chrono::Utc::now(),
                    ));
                }
                WriterRequest::ArmTrigger { arming, reply } => {
                    let _ = reply.send(trigger_store::arm(&mut conn, &arming, chrono::Utc::now()));
                }
                WriterRequest::DisarmTrigger {
                    project_id,
                    name,
                    removed,
                    reply,
                } => {
                    let _ =
                        reply.send(trigger_store::disarm(&mut conn, project_id, &name, removed));
                }
                WriterRequest::RecordFiring { firing, reply } => {
                    let _ = reply.send(trigger_store::record_firing(
                        &mut conn,
                        &firing,
                        chrono::Utc::now(),
                    ));
                }
                WriterRequest::ConsumeTriggerKeys {
                    project_id,
                    name,
                    keys,
                    ends_baseline,
                    reply,
                } => {
                    let _ = reply.send(trigger_store::consume_keys(
                        &mut conn,
                        project_id,
                        &name,
                        &keys,
                        ends_baseline,
                        chrono::Utc::now(),
                    ));
                }
                WriterRequest::UpdateTriggerPending {
                    project_id,
                    name,
                    add,
                    drop,
                    reply,
                } => {
                    let _ = reply.send(trigger_store::update_pending(
                        &mut conn,
                        project_id,
                        &name,
                        &add,
                        &drop,
                        chrono::Utc::now(),
                    ));
                }
                WriterRequest::RecordTriggerCheckFailure {
                    project_id,
                    name,
                    reason,
                    reply,
                } => {
                    let _ = reply.send(trigger_store::record_check_failure(
                        &conn,
                        project_id,
                        &name,
                        &reason,
                        chrono::Utc::now(),
                    ));
                }
                WriterRequest::SetTriggerEdgeResult {
                    project_id,
                    name,
                    result,
                    reply,
                } => {
                    let _ = reply.send(trigger_store::set_edge_result(
                        &conn, project_id, &name, result,
                    ));
                }
                WriterRequest::RecordTriggerCheck {
                    project_id,
                    name,
                    armed_at,
                    phase,
                    reply,
                } => {
                    let _ = reply.send(trigger_store::record_check(
                        &conn, project_id, &name, armed_at, &phase,
                    ));
                }
                WriterRequest::RecordTriggerMissed {
                    project_id,
                    name,
                    workflow_id,
                    cause,
                    reply,
                } => {
                    let _ = reply.send(trigger_store::record_missed(
                        &conn,
                        project_id,
                        &name,
                        workflow_id,
                        cause,
                        chrono::Utc::now(),
                    ));
                }
                WriterRequest::SetTriggerPause { paused, reply } => {
                    let _ = reply.send(trigger_store::set_pause(&conn, paused, chrono::Utc::now()));
                }
                WriterRequest::RecordTriggerCheckSession {
                    source,
                    session_id,
                    project_id,
                    name,
                    reply,
                } => {
                    let _ = reply.send(trigger_store::record_check_session(
                        &conn,
                        &source,
                        &session_id,
                        project_id,
                        &name,
                        chrono::Utc::now(),
                    ));
                }
                WriterRequest::RecordLaunchedSession {
                    source,
                    session_id,
                    requested_model,
                    name,
                    reply,
                } => {
                    let _ = reply.send(archive::record_launched_session(
                        &conn,
                        &source,
                        &session_id,
                        requested_model.as_deref(),
                        name.as_deref(),
                        chrono::Utc::now(),
                    ));
                }
                WriterRequest::CreateWorkflow {
                    workflow,
                    firing,
                    reply,
                } => {
                    let now = chrono::Utc::now();
                    let created = match &firing {
                        Some(firing) => {
                            archive::create_triggered_workflow(&mut conn, &workflow, firing, now)
                        }
                        None => archive::create_workflow(&mut conn, &workflow, now),
                    };
                    let _ = reply.send(created);
                }
                WriterRequest::UpdateWorkflowStep { update, reply } => {
                    let _ = reply.send(archive::update_workflow_step(
                        &mut conn,
                        &update,
                        chrono::Utc::now(),
                    ));
                }
                WriterRequest::QueueUnit {
                    workflow_id,
                    step_id,
                    item_id,
                    reply,
                } => {
                    let _ = reply.send(archive::queue_unit(
                        &mut conn,
                        workflow_id,
                        &step_id,
                        &item_id,
                        chrono::Utc::now(),
                    ));
                }
                WriterRequest::SetUnitWarning {
                    workflow_id,
                    step_id,
                    item_id,
                    warning,
                    reply,
                } => {
                    let _ = reply.send(archive::set_unit_warning(
                        &mut conn,
                        workflow_id,
                        &step_id,
                        item_id.as_deref(),
                        warning.as_deref(),
                    ));
                }
                WriterRequest::StopWorkflow {
                    workflow_id,
                    reason,
                    frozen,
                    reply,
                } => {
                    let _ = reply.send(archive::stop_workflow(
                        &mut conn,
                        workflow_id,
                        reason,
                        chrono::Utc::now(),
                        &frozen,
                    ));
                }
                WriterRequest::CancelWorkflow {
                    workflow_id,
                    frozen,
                    reply,
                } => {
                    let _ = reply.send(archive::cancel_workflow(
                        &mut conn,
                        workflow_id,
                        chrono::Utc::now(),
                        &frozen,
                    ));
                }
                WriterRequest::RecordWorktreeCleanup {
                    workflow_id,
                    result,
                    reply,
                } => {
                    let _ = reply.send(archive::record_worktree_cleanup(
                        &conn,
                        workflow_id,
                        &result,
                    ));
                }
                WriterRequest::ResumeWorkflow { update, reply } => {
                    let _ = reply.send(archive::resume_workflow(
                        &mut conn,
                        &update,
                        chrono::Utc::now(),
                    ));
                }
                WriterRequest::StopWorkflowsInProgress { frozen, reply } => {
                    let _ = reply.send(archive::stop_workflows_in_progress(
                        &mut conn,
                        chrono::Utc::now(),
                        &frozen,
                    ));
                }
                WriterRequest::IndexNow { adapter, reply } => {
                    let roots: Vec<PathBuf> = watched
                        .iter()
                        .filter(|source| source.adapter.name() == adapter.name())
                        .flat_map(WatchedSource::paths)
                        .collect();
                    let indexed =
                        watch::handle_batch(&mut conn, &mut watched, &roots).map(|changes| {
                            for change in changes {
                                let _ = events_tx.send(WriterEvent::SessionChange(change));
                            }
                        });
                    let _ = reply.send(indexed);
                }
            }
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;
    use std::sync::mpsc;

    use encordia_core::claude_code::ClaudeCodeAdapter;
    use encordia_core::model::AgentTurn;
    use encordia_core::omp::OmpAdapter;
    use encordia_core::opencode::OpenCodeAdapter;
    use encordia_core::pricing::PriceHistory;

    use super::*;
    use crate::archive::SessionChangeKind;
    use crate::opencode_store::OpenCodeStore;

    fn fixture_root(sub: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("../../fixtures/{sub}"))
    }

    fn copy_dir_recursive(src: &Path, dst: &Path) {
        std::fs::create_dir_all(dst).unwrap();
        for entry in std::fs::read_dir(src).unwrap() {
            let entry = entry.unwrap();
            let from = entry.path();
            let to = dst.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                copy_dir_recursive(&from, &to);
            } else {
                std::fs::copy(&from, &to).unwrap();
            }
        }
    }

    /// One omp root and one claude-code root, each seeded with its
    /// fixture sessions not indexed yet, and an Archive file not opened
    /// yet: the shared setup for every writer-thread test.
    struct Setup {
        _temp: tempfile::TempDir,
        omp_root: PathBuf,
        claude_root: PathBuf,
        db_path: PathBuf,
    }

    fn setup() -> Setup {
        let temp = tempfile::TempDir::new().unwrap();
        let omp_root = temp.path().join("omp-sessions");
        let claude_root = temp.path().join("claude-projects");
        copy_dir_recursive(&fixture_root("omp/sessions"), &omp_root);
        copy_dir_recursive(&fixture_root("claude-code/projects"), &claude_root);
        Setup {
            db_path: temp.path().join("archive.db"),
            _temp: temp,
            omp_root,
            claude_root,
        }
    }

    impl Setup {
        fn full_index(&self) -> Vec<FullIndexSource> {
            vec![
                FullIndexSource {
                    adapter: &OmpAdapter,
                    root: self.omp_root.clone(),
                },
                FullIndexSource {
                    adapter: &ClaudeCodeAdapter,
                    root: self.claude_root.clone(),
                },
            ]
        }

        fn watched(&self) -> Vec<WatchedSource> {
            vec![
                WatchedSource::resolve(&OmpAdapter, self.omp_root.clone()).unwrap(),
                WatchedSource::resolve(&ClaudeCodeAdapter, self.claude_root.clone()).unwrap(),
            ]
        }
    }

    // The fixtures' own session ids (independent of this module's code,
    // copied from the archive and watch modules' own tests): one small,
    // hand-written session and one real, anonymized one, per Source.
    const OMP_SESSION_IDS: [&str; 2] = [
        "01a0d900-1a2b-7000-8000-0a0b0c0d0e0f",
        "01a0d931-8e47-76b9-bc48-30070a3bd400",
    ];
    const CLAUDE_CODE_SESSION_IDS: [&str; 2] = [
        "0f6c2a4e-1111-4c2b-9d3e-5a6b7c8d9e0f",
        "91dd56c7-56fb-47d4-a6d2-90c6871099f8",
    ];

    /// The [`SessionChange`] strings of `events`, sorted: discovery
    /// order within one Source is not guaranteed, only the boundary
    /// between Sources ([`WriterEvent::SourceIndexed`]) is.
    fn session_change_strings(events: &[WriterEvent]) -> Vec<String> {
        let mut strings: Vec<String> = events
            .iter()
            .map(|event| match event {
                WriterEvent::SessionChange(change) => change.to_string(),
                other => panic!("expected a SessionChange, got {other:?}"),
            })
            .collect();
        strings.sort();
        strings
    }

    #[test]
    fn a_full_index_emits_new_changes_then_source_indexed_then_full_index_done_and_ends_ok_on_an_already_closed_batch_channel()
     {
        let setup = setup();
        let conn = archive::open(&setup.db_path).unwrap();
        // Already closed: `index` (no `--watch`) hands the writer
        // thread a batch channel with no sender at all.
        let (batch_tx, batch_rx) = mpsc::channel();
        drop(batch_tx);
        let (events_tx, events_rx) = mpsc::channel();

        let handle = spawn(conn, setup.full_index(), Vec::new(), batch_rx, events_tx);
        let events: Vec<WriterEvent> = events_rx.iter().collect();

        assert_eq!(events.len(), 7, "{events:?}");
        let mut expected_omp: Vec<String> = OMP_SESSION_IDS
            .iter()
            .map(|id| format!("omp {id}: new"))
            .collect();
        expected_omp.sort();
        assert_eq!(session_change_strings(&events[0..2]), expected_omp);
        assert_eq!(
            events[2],
            WriterEvent::SourceIndexed {
                source: "omp",
                counts: IndexCounts {
                    new: 2,
                    ..IndexCounts::default()
                },
            }
        );
        let mut expected_claude: Vec<String> = CLAUDE_CODE_SESSION_IDS
            .iter()
            .map(|id| format!("claude-code {id}: new"))
            .collect();
        expected_claude.sort();
        assert_eq!(session_change_strings(&events[3..5]), expected_claude);
        assert_eq!(
            events[5],
            WriterEvent::SourceIndexed {
                source: "claude-code",
                counts: IndexCounts {
                    new: 2,
                    ..IndexCounts::default()
                },
            }
        );
        assert_eq!(events[6], WriterEvent::FullIndexDone);

        let result = handle.join().unwrap();
        assert!(result.is_ok(), "{result:?}");
    }

    #[test]
    fn a_batch_after_modifying_a_session_file_yields_an_updated_change_and_dropping_the_sender_ends_the_thread_ok()
     {
        let setup = setup();
        let conn = archive::open(&setup.db_path).unwrap();
        let (batch_tx, batch_rx) = mpsc::channel();
        let (events_tx, events_rx) = mpsc::channel();

        let handle = spawn(
            conn,
            setup.full_index(),
            setup.watched(),
            batch_rx,
            events_tx,
        );
        loop {
            if events_rx.recv().unwrap() == WriterEvent::FullIndexDone {
                break;
            }
        }

        let session_file = setup.omp_root.join(
            "-Users-demo-code-omp-app/\
             2026-09-20T10-00-00-000Z_01a0d900-1a2b-7000-8000-0a0b0c0d0e0f.jsonl",
        );
        let mut content = fs::read_to_string(&session_file).unwrap();
        content.push('\n');
        fs::write(&session_file, content).unwrap();
        batch_tx
            .send(WriterRequest::Batch(vec![session_file]))
            .unwrap();

        assert_eq!(
            events_rx.recv().unwrap(),
            WriterEvent::SessionChange(SessionChange {
                source: "omp".to_string(),
                session_id: "01a0d900-1a2b-7000-8000-0a0b0c0d0e0f".to_string(),
                kind: SessionChangeKind::Updated,
                // The fixture's last message is a tool call with no result.
                main_agent_turn: Some(AgentTurn::InProgress),
                main_agent_turn_facts: 8,
            })
        );

        drop(batch_tx);
        let result = handle.join().unwrap();
        assert!(result.is_ok(), "{result:?}");
    }

    #[test]
    fn index_now_indexes_the_named_source_only() {
        let setup = setup();
        let conn = archive::open(&setup.db_path).unwrap();
        let (request_tx, request_rx) = mpsc::channel();
        let (events_tx, events_rx) = mpsc::channel();
        // Both Sources watched, no full index: the Archive is empty.
        let handle = spawn(conn, Vec::new(), setup.watched(), request_rx, events_tx);

        let (reply, answer) = mpsc::channel();
        request_tx
            .send(WriterRequest::IndexNow {
                adapter: &OmpAdapter,
                reply,
            })
            .unwrap();
        answer.recv().unwrap().unwrap();
        drop(request_tx);
        handle.join().unwrap().unwrap();

        let mut expected: Vec<String> = OMP_SESSION_IDS
            .iter()
            .map(|id| format!("omp {id}: new"))
            .collect();
        expected.sort();
        let events: Vec<WriterEvent> = events_rx
            .iter()
            .filter(|event| matches!(event, WriterEvent::SessionChange(_)))
            .collect();
        assert_eq!(session_change_strings(&events), expected);
    }

    fn full_index_events(full_index: Vec<FullIndexSource>, db_path: &Path) -> Vec<WriterEvent> {
        let conn = archive::open(db_path).unwrap();
        let (batch_tx, batch_rx) = mpsc::channel();
        drop(batch_tx);
        let (events_tx, events_rx) = mpsc::channel();
        let handle = spawn(conn, full_index, Vec::new(), batch_rx, events_tx);
        let events: Vec<WriterEvent> = events_rx.iter().collect();
        let result = handle.join().unwrap();
        assert!(result.is_ok(), "{result:?}");
        events
    }

    fn source_indexed(events: &[WriterEvent], name: &str) -> IndexCounts {
        events
            .iter()
            .find_map(|event| match event {
                WriterEvent::SourceIndexed { source, counts } if *source == name => Some(*counts),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no SourceIndexed for {name}: {events:?}"))
    }

    #[test]
    fn the_full_index_indexes_an_opencode_store_with_the_other_sources() {
        let setup = setup();
        let store = OpenCodeStore::fixture();
        let mut full_index = setup.full_index();
        full_index.push(FullIndexSource {
            adapter: &OpenCodeAdapter,
            root: store.root().to_path_buf(),
        });

        let events = full_index_events(full_index, &setup.db_path);

        assert_eq!(source_indexed(&events, "omp").new, 2);
        assert_eq!(source_indexed(&events, "claude-code").new, 2);
        assert_eq!(source_indexed(&events, "opencode").new, 6);
        assert_eq!(events.last(), Some(&WriterEvent::FullIndexDone));
    }

    #[test]
    fn an_opencode_store_that_cannot_be_read_is_skipped_and_the_other_sources_go_on() {
        let setup = setup();
        let broken = OpenCodeStore::not_a_database();
        let mut full_index = vec![FullIndexSource {
            adapter: &OpenCodeAdapter,
            root: broken.root().to_path_buf(),
        }];
        full_index.extend(setup.full_index());

        let events = full_index_events(full_index, &setup.db_path);

        assert_eq!(source_indexed(&events, "opencode"), IndexCounts::default());
        assert_eq!(source_indexed(&events, "omp").new, 2);
        assert_eq!(source_indexed(&events, "claude-code").new, 2);
        assert_eq!(events.last(), Some(&WriterEvent::FullIndexDone));
    }

    #[test]
    fn a_database_without_the_v2_table_is_skipped_too() {
        let setup = setup();
        let v1_only = OpenCodeStore::from_sql("CREATE TABLE session (id text PRIMARY KEY);");

        let events = full_index_events(
            vec![FullIndexSource {
                adapter: &OpenCodeAdapter,
                root: v1_only.root().to_path_buf(),
            }],
            &setup.db_path,
        );

        assert_eq!(source_indexed(&events, "opencode"), IndexCounts::default());
        assert_eq!(events.last(), Some(&WriterEvent::FullIndexDone));
    }

    #[test]
    fn a_missing_opencode_data_directory_indexes_nothing_and_fails_nothing() {
        let setup = setup();
        let nowhere = setup.db_path.with_file_name("no-opencode-here");

        let events = full_index_events(
            vec![FullIndexSource {
                adapter: &OpenCodeAdapter,
                root: nowhere,
            }],
            &setup.db_path,
        );

        assert_eq!(source_indexed(&events, "opencode"), IndexCounts::default());
        assert_eq!(events.last(), Some(&WriterEvent::FullIndexDone));
    }

    #[test]
    fn the_full_index_first_attaches_an_archived_session_with_a_cwd_and_no_project_even_though_its_files_are_gone()
     {
        let setup = setup();
        let conn = archive::open(&setup.db_path).unwrap();
        // What an Archive created before projects holds for a session whose
        // Source already deleted its files: a derived row, no attachment.
        conn.execute(
            "INSERT INTO sessions (source, session_id, cwd)
             VALUES ('omp', 'deleted-session', '/no/such/dir/app')",
            [],
        )
        .unwrap();
        let (batch_tx, batch_rx) = mpsc::channel();
        drop(batch_tx);
        let (events_tx, _events_rx) = mpsc::channel();

        let handle = spawn(conn, Vec::new(), Vec::new(), batch_rx, events_tx);
        handle.join().unwrap().unwrap();

        let read_conn = archive::open_read_only(&setup.db_path).unwrap();
        let sessions = archive::list_sessions(&read_conn, &PriceHistory::default()).unwrap();
        assert_eq!(sessions.len(), 1);
        let project = sessions[0].project.as_ref().expect("session is attached");
        assert_eq!(project.root, "/no/such/dir/app");
        assert_eq!(project.worktree, None);
    }

    /// A writer thread on an empty Archive at `db_path`, no Source to
    /// index and nothing watched: only the requests a test sends it.
    fn spawn_idle_writer(db_path: &Path) -> (Sender<WriterRequest>, JoinHandle<Result<()>>) {
        let conn = archive::open(db_path).unwrap();
        let (request_tx, request_rx) = mpsc::channel();
        let (events_tx, _events_rx) = mpsc::channel();
        let handle = spawn(conn, Vec::new(), Vec::new(), request_rx, events_tx);
        (request_tx, handle)
    }

    fn declare(
        request_tx: &Sender<WriterRequest>,
        path: &Path,
    ) -> Result<archive::DeclaredProject, archive::DeclareError> {
        let (reply_tx, reply_rx) = mpsc::channel();
        request_tx
            .send(WriterRequest::DeclareProject {
                path: path.to_path_buf(),
                reply: reply_tx,
            })
            .unwrap();
        reply_rx.recv().unwrap()
    }

    #[test]
    fn declaring_a_new_repository_creates_its_project_and_declaring_a_subdirectory_again_returns_the_same_one()
     {
        let temp = tempfile::TempDir::new().unwrap();
        // Physical, as declaring resolves symlinks (macOS's temp dir has one).
        let repo = fs::canonicalize(temp.path()).unwrap().join("app");
        fs::create_dir_all(repo.join(".git")).unwrap();
        fs::create_dir_all(repo.join("web/src")).unwrap();
        let db_path = temp.path().join("archive.db");
        let (request_tx, handle) = spawn_idle_writer(&db_path);

        let first = declare(&request_tx, &repo).unwrap();
        let again = declare(&request_tx, &repo.join("web/src")).unwrap();

        assert!(first.created);
        assert!(!again.created);
        assert_eq!(again.id, first.id);
        drop(request_tx);
        handle.join().unwrap().unwrap();
        let read_conn = archive::open_read_only(&db_path).unwrap();
        let projects = archive::list_projects(&read_conn, &PriceHistory::default()).unwrap();
        assert_eq!(projects.len(), 1);
        assert_eq!(projects[0].id, Some(first.id));
        assert_eq!(
            projects[0].root.as_deref(),
            Some(repo.to_str().unwrap()),
            "the repository's root, not the typed subdirectory"
        );
        assert!(projects[0].declared);
    }

    #[test]
    fn declaring_a_relative_a_missing_or_a_file_path_is_refused_and_creates_no_project() {
        let temp = tempfile::TempDir::new().unwrap();
        let file = temp.path().join("notes.txt");
        fs::write(&file, "not a directory").unwrap();
        let db_path = temp.path().join("archive.db");
        let (request_tx, handle) = spawn_idle_writer(&db_path);

        for path in [
            PathBuf::from("relative/dir"),
            temp.path().join("missing"),
            file,
        ] {
            let result = declare(&request_tx, &path);
            assert!(
                matches!(result, Err(archive::DeclareError::Invalid(_))),
                "{}: {result:?}",
                path.display()
            );
        }

        drop(request_tx);
        handle.join().unwrap().unwrap();
        let read_conn = archive::open_read_only(&db_path).unwrap();
        assert!(
            archive::list_projects(&read_conn, &PriceHistory::default())
                .unwrap()
                .is_empty()
        );
    }

    fn set_hidden(
        request_tx: &Sender<WriterRequest>,
        project_id: i64,
        hidden: bool,
    ) -> Result<bool> {
        let (reply_tx, reply_rx) = mpsc::channel();
        request_tx
            .send(WriterRequest::SetProjectHidden {
                project_id,
                hidden,
                reply: reply_tx,
            })
            .unwrap();
        reply_rx.recv().unwrap()
    }

    #[test]
    fn hiding_and_unhiding_only_changes_the_hidden_flag_and_declaring_a_hidden_project_shows_it_again()
     {
        let temp = tempfile::TempDir::new().unwrap();
        let repo = temp.path().join("app");
        fs::create_dir_all(repo.join(".git")).unwrap();
        let db_path = temp.path().join("archive.db");
        let (request_tx, handle) = spawn_idle_writer(&db_path);
        let read_project = || {
            let read_conn = archive::open_read_only(&db_path).unwrap();
            let mut projects =
                archive::list_projects(&read_conn, &PriceHistory::default()).unwrap();
            assert_eq!(projects.len(), 1);
            projects.remove(0)
        };
        let declared = declare(&request_tx, &repo).unwrap();

        assert!(set_hidden(&request_tx, declared.id, true).unwrap());
        let hidden = read_project();
        assert!(hidden.hidden && hidden.declared, "{hidden:?}");

        assert!(set_hidden(&request_tx, declared.id, false).unwrap());
        let unhidden = read_project();
        assert!(!unhidden.hidden && unhidden.declared, "{unhidden:?}");

        assert!(set_hidden(&request_tx, declared.id, true).unwrap());
        let again = declare(&request_tx, &repo).unwrap();
        assert_eq!(again.id, declared.id);
        assert!(
            !read_project().hidden,
            "declaring shows a hidden project again"
        );

        assert!(
            !set_hidden(&request_tx, declared.id + 100, true).unwrap(),
            "an unknown project id is reported, not an error"
        );
        drop(request_tx);
        handle.join().unwrap().unwrap();
    }

    fn record_launch(
        request_tx: &Sender<WriterRequest>,
        session_id: &str,
        requested_model: Option<&str>,
        name: Option<&str>,
    ) {
        let (reply_tx, reply_rx) = mpsc::channel();
        request_tx
            .send(WriterRequest::RecordLaunchedSession {
                source: "claude-code".to_string(),
                session_id: session_id.to_string(),
                requested_model: requested_model.map(str::to_string),
                name: name.map(str::to_string),
                reply: reply_tx,
            })
            .unwrap();
        reply_rx.recv().unwrap().unwrap();
    }

    #[test]
    fn recording_a_launched_session_writes_it_once_and_keeps_what_an_empty_value_does_not_replace()
    {
        let temp = tempfile::TempDir::new().unwrap();
        let db_path = temp.path().join("archive.db");
        let (request_tx, handle) = spawn_idle_writer(&db_path);
        let read_row = || {
            archive::open_read_only(&db_path)
                .unwrap()
                .query_row(
                    "SELECT requested_model, name, launched_at FROM launched_sessions
                     WHERE source = 'claude-code' AND session_id = 's1'",
                    [],
                    |row| {
                        Ok((
                            row.get::<_, Option<String>>(0)?,
                            row.get::<_, Option<String>>(1)?,
                            row.get::<_, String>(2)?,
                        ))
                    },
                )
                .unwrap()
        };

        record_launch(&request_tx, "s1", Some("opus"), Some("first"));
        let (model, name, launched_at) = read_row();
        assert_eq!(model.as_deref(), Some("opus"));
        assert_eq!(name.as_deref(), Some("first"));
        let launched = chrono::DateTime::parse_from_rfc3339(&launched_at).unwrap();
        let age = chrono::Utc::now().signed_duration_since(launched);
        assert!(
            age.num_seconds().abs() < 60,
            "launched_at is now: {launched_at}"
        );

        record_launch(&request_tx, "s1", None, Some("renamed"));
        let (model, name, again_at) = read_row();
        assert_eq!(model.as_deref(), Some("opus"));
        assert_eq!(name.as_deref(), Some("renamed"));
        assert_eq!(again_at, launched_at);

        drop(request_tx);
        handle.join().unwrap().unwrap();
    }

    // --- Trigger user data (spec #387, ticket #389): one round trip per
    // request, through the writer thread and the read-only connection.

    use crate::trigger_store::{
        self, ArmedPlace, ArmingText, EdgeResult, FiringOutcome, MissedCause, NewArming, NewFiring,
        Occurrence, StoredPause,
    };

    fn ask<T>(
        request_tx: &Sender<WriterRequest>,
        request: impl FnOnce(Sender<Result<T>>) -> WriterRequest,
    ) -> T {
        let (reply_tx, reply_rx) = mpsc::channel();
        request_tx.send(request(reply_tx)).unwrap();
        reply_rx.recv().unwrap().unwrap()
    }

    fn text(role: &str, path: &str, text: &str) -> ArmingText {
        ArmingText {
            role: role.to_string(),
            path: path.to_string(),
            text: text.to_string(),
        }
    }

    fn arming(project_id: i64, name: &str) -> NewArming {
        NewArming {
            project_id,
            name: name.to_string(),
            kind: "workflow_end".to_string(),
            place: ArmedPlace::Cwd("/work/app".to_string()),
            baseline_pending: false,
            includes: Default::default(),
            texts: vec![
                text("trigger", ".encordia/triggers/a.yaml", "version: 1\n"),
                text("template", ".encordia/workflows/t.yaml", "steps: []\n"),
            ],
        }
    }

    fn arm(request_tx: &Sender<WriterRequest>, arming: NewArming) {
        ask(request_tx, |reply| WriterRequest::ArmTrigger {
            arming,
            reply,
        });
    }

    fn disarm(
        request_tx: &Sender<WriterRequest>,
        project_id: i64,
        name: &str,
        removed: bool,
    ) -> bool {
        ask(request_tx, |reply| WriterRequest::DisarmTrigger {
            project_id,
            name: name.to_string(),
            removed,
            reply,
        })
    }

    /// A declared project of a temporary repository, the one a trigger belongs to.
    fn declared_project(request_tx: &Sender<WriterRequest>, temp: &Path) -> i64 {
        let repo = temp.join("app");
        fs::create_dir_all(repo.join(".git")).unwrap();
        declare(request_tx, &repo).unwrap().id
    }

    fn age_seconds(date: chrono::DateTime<chrono::Utc>) -> i64 {
        chrono::Utc::now()
            .signed_duration_since(date)
            .num_seconds()
            .abs()
    }

    #[test]
    fn arming_records_the_place_and_the_texts_and_arming_again_replaces_them() {
        let temp = tempfile::TempDir::new().unwrap();
        let db_path = temp.path().join("archive.db");
        let (request_tx, handle) = spawn_idle_writer(&db_path);
        let project = declared_project(&request_tx, temp.path());

        let mut first = arming(project, "chain");
        first.baseline_pending = true;
        arm(&request_tx, first);
        arm(&request_tx, arming(project, "other"));
        let read = |name: &str| {
            let conn = archive::open_read_only(&db_path).unwrap();
            trigger_store::read_arming(&conn, project, name).unwrap()
        };

        let stored = read("chain").expect("armed");
        assert_eq!(stored.kind, "workflow_end");
        assert_eq!(stored.place, ArmedPlace::Cwd("/work/app".to_string()));
        assert!(stored.baseline_pending);
        assert_eq!(stored.edge_result, None);
        assert_eq!(stored.last_refusal, None);
        assert!(!stored.removed);
        assert!(age_seconds(stored.armed_at) < 60, "{:?}", stored.armed_at);
        assert_eq!(
            stored.texts,
            vec![
                text("trigger", ".encordia/triggers/a.yaml", "version: 1\n"),
                text("template", ".encordia/workflows/t.yaml", "steps: []\n"),
            ]
        );

        let mut again = arming(project, "chain");
        again.place = ArmedPlace::NewWorktree {
            from: "origin/main".to_string(),
        };
        again.texts = vec![text(
            "trigger",
            ".encordia/triggers/a.yaml",
            "version: 1\n# v2\n",
        )];
        arm(&request_tx, again);

        let stored = read("chain").expect("still armed");
        assert_eq!(
            stored.place,
            ArmedPlace::NewWorktree {
                from: "origin/main".to_string()
            }
        );
        assert!(!stored.baseline_pending);
        assert_eq!(
            stored.texts,
            vec![text(
                "trigger",
                ".encordia/triggers/a.yaml",
                "version: 1\n# v2\n"
            )]
        );
        assert_eq!(read("other").expect("untouched").texts.len(), 2);
        let conn = archive::open_read_only(&db_path).unwrap();
        let names: Vec<String> = trigger_store::read_armings(&conn, project)
            .unwrap()
            .into_iter()
            .map(|arming| arming.name)
            .collect();
        assert_eq!(names, ["chain", "other"]);
        assert!(
            trigger_store::read_armings(&conn, project + 1)
                .unwrap()
                .is_empty()
        );

        drop(request_tx);
        handle.join().unwrap().unwrap();
    }

    #[test]
    fn disarming_deletes_the_arming_and_a_removed_trigger_keeps_its_row_without_texts() {
        let temp = tempfile::TempDir::new().unwrap();
        let db_path = temp.path().join("archive.db");
        let (request_tx, handle) = spawn_idle_writer(&db_path);
        let project = declared_project(&request_tx, temp.path());
        let read = || {
            let conn = archive::open_read_only(&db_path).unwrap();
            trigger_store::read_arming(&conn, project, "chain").unwrap()
        };

        assert!(
            !disarm(&request_tx, project, "chain", false),
            "nothing was armed"
        );
        arm(&request_tx, arming(project, "chain"));
        assert!(disarm(&request_tx, project, "chain", false));
        assert_eq!(read(), None);

        arm(&request_tx, arming(project, "chain"));
        assert!(disarm(&request_tx, project, "chain", true));
        let removed = read().expect("the row of a removed trigger is kept");
        assert!(removed.removed);
        assert_eq!(removed.kind, "workflow_end");
        assert!(removed.texts.is_empty());

        arm(&request_tx, arming(project, "chain"));
        let rearmed = read().unwrap();
        assert!(!rearmed.removed);
        assert_eq!(rearmed.texts.len(), 2);

        drop(request_tx);
        handle.join().unwrap().unwrap();
    }

    fn occurrence(key: &str, subject: Option<&str>, values: &[(&str, &str)]) -> Occurrence {
        Occurrence {
            key: key.to_string(),
            subject: subject.map(str::to_string),
            values: values
                .iter()
                .map(|(id, value)| (id.to_string(), value.to_string()))
                .collect(),
        }
    }

    fn firing(project_id: i64, name: &str, outcome: FiringOutcome, key: &str) -> NewFiring {
        NewFiring {
            project_id,
            name: name.to_string(),
            occurrence: occurrence(key, None, &[]),
            outcome,
            reason: None,
            workflow_id: None,
            lapsed: false,
            manual: false,
            consumed_keys: Vec::new(),
            pending_add: Vec::new(),
            pending_drop: Vec::new(),
        }
    }

    fn record_firing(request_tx: &Sender<WriterRequest>, firing: NewFiring) -> i64 {
        ask(request_tx, |reply| WriterRequest::RecordFiring {
            firing,
            reply,
        })
    }

    fn update_pending(
        request_tx: &Sender<WriterRequest>,
        project_id: i64,
        add: Vec<Occurrence>,
        drop: &[&str],
    ) {
        ask(request_tx, |reply| WriterRequest::UpdateTriggerPending {
            project_id,
            name: "chain".to_string(),
            add,
            drop: drop.iter().map(|key| key.to_string()).collect(),
            reply,
        });
    }

    #[test]
    fn firings_are_recorded_newest_first_with_their_consumed_keys_and_pending_changes() {
        let temp = tempfile::TempDir::new().unwrap();
        let db_path = temp.path().join("archive.db");
        let (request_tx, handle) = spawn_idle_writer(&db_path);
        let project = declared_project(&request_tx, temp.path());
        arm(&request_tx, arming(project, "chain"));
        let conn = || archive::open_read_only(&db_path).unwrap();

        // A deferral keeps its Occurrence pending, and a lapsed one says so.
        let mut deferred = firing(project, "chain", FiringOutcome::Deferred, "pr-12@aa");
        deferred.occurrence = occurrence("pr-12@aa", Some("pr-12"), &[("pr", "12")]);
        deferred.reason = Some("workflow 3 of pr-12 is running".to_string());
        deferred.pending_add = vec![deferred.occurrence.clone()];
        let deferred_id = record_firing(&request_tx, deferred);
        let pending = trigger_store::read_pending(&conn(), project, "chain").unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(
            pending[0].occurrence,
            occurrence("pr-12@aa", Some("pr-12"), &[("pr", "12")])
        );
        assert!(age_seconds(pending[0].found_at) < 60);
        assert!(
            trigger_store::read_consumed_keys(&conn(), project, "chain")
                .unwrap()
                .is_empty(),
            "a deferral consumes nothing"
        );

        // A refusal is remembered as the last one.
        let mut refused = firing(project, "chain", FiringOutcome::Refused, "pr-13@bb");
        refused.reason = Some("skill \"review\" not found".to_string());
        refused.lapsed = true;
        let refused_id = record_firing(&request_tx, refused);
        let arming = trigger_store::read_arming(&conn(), project, "chain")
            .unwrap()
            .unwrap();
        assert_eq!(
            arming.last_refusal.as_deref(),
            Some("skill \"review\" not found")
        );

        // A launch consumes its key and the pending ones of its Subject, in
        // the same write, and forgets the last refusal.
        let mut launched = firing(project, "chain", FiringOutcome::Launched, "pr-12@bb");
        launched.occurrence = occurrence("pr-12@bb", Some("pr-12"), &[("pr", "12")]);
        launched.workflow_id = Some(7);
        launched.consumed_keys = vec!["pr-12@aa".to_string(), "pr-12@bb".to_string()];
        launched.pending_drop = vec!["pr-12@aa".to_string()];
        let launched_id = record_firing(&request_tx, launched);

        let read = conn();
        let firings = trigger_store::read_firings(&read, project, "chain").unwrap();
        assert_eq!(
            firings.iter().map(|firing| firing.id).collect::<Vec<_>>(),
            [launched_id, refused_id, deferred_id]
        );
        let launched = &firings[0];
        assert_eq!(launched.outcome, FiringOutcome::Launched);
        assert_eq!(launched.workflow_id, Some(7));
        assert_eq!(launched.occurrence.subject.as_deref(), Some("pr-12"));
        assert_eq!(launched.occurrence.values["pr"], "12");
        assert_eq!(launched.consumed_keys, ["pr-12@aa", "pr-12@bb"]);
        assert!(!launched.lapsed);
        assert!(age_seconds(launched.fired_at) < 60);
        assert_eq!(firings[1].outcome, FiringOutcome::Refused);
        assert_eq!(
            firings[1].reason.as_deref(),
            Some("skill \"review\" not found")
        );
        assert!(firings[1].lapsed);
        assert_eq!(firings[2].outcome, FiringOutcome::Deferred);
        let consumed = trigger_store::read_consumed_keys(&read, project, "chain").unwrap();
        assert_eq!(
            consumed
                .iter()
                .map(|key| (key.key.as_str(), key.firing_id))
                .collect::<Vec<_>>(),
            [
                ("pr-12@aa", Some(launched_id)),
                ("pr-12@bb", Some(launched_id))
            ]
        );
        assert!(
            trigger_store::read_pending(&read, project, "chain")
                .unwrap()
                .is_empty()
        );
        let arming = trigger_store::read_arming(&read, project, "chain")
            .unwrap()
            .unwrap();
        assert_eq!(arming.last_refusal, None);

        drop(request_tx);
        handle.join().unwrap().unwrap();
    }

    fn new_workflow(project_id: i64) -> archive::NewWorkflow {
        archive::NewWorkflow {
            includes: Default::default(),
            project_id,
            template_name: "impl".to_string(),
            template_text: "version: 1\n".to_string(),
            name: "impl run".to_string(),
            cwd: "/repo".to_string(),
            workflow_inputs: Default::default(),
            start: None,
            steps: vec![archive::NewWorkflowStep {
                step_id: "build".to_string(),
                source: "omp".to_string(),
                input: None,
            }],
        }
    }

    fn create_workflow(
        request_tx: &Sender<WriterRequest>,
        workflow: archive::NewWorkflow,
        firing: Option<NewFiring>,
    ) -> Result<i64> {
        let (reply, answer) = std::sync::mpsc::channel();
        request_tx
            .send(WriterRequest::CreateWorkflow {
                workflow: Box::new(workflow),
                firing,
                reply,
            })
            .unwrap();
        answer.recv().unwrap()
    }

    fn workflow_count(db_path: &std::path::Path) -> i64 {
        archive::open_read_only(db_path)
            .unwrap()
            .query_row("SELECT COUNT(*) FROM workflows", [], |row| row.get(0))
            .unwrap()
    }

    #[test]
    fn a_workflow_launched_by_a_trigger_is_written_with_its_firing_keys_and_link_in_one_write() {
        let temp = tempfile::TempDir::new().unwrap();
        let db_path = temp.path().join("archive.db");
        let (request_tx, handle) = spawn_idle_writer(&db_path);
        let project = declared_project(&request_tx, temp.path());
        arm(&request_tx, arming(project, "chain"));
        let mut launched = firing(project, "chain", FiringOutcome::Launched, "12");
        launched.occurrence = occurrence("12", Some("12"), &[("workflow-id", "12")]);
        launched.consumed_keys = vec!["12".to_string()];

        let id =
            create_workflow(&request_tx, new_workflow(project), Some(launched.clone())).unwrap();

        let conn = archive::open_read_only(&db_path).unwrap();
        let firings = trigger_store::read_firings(&conn, project, "chain").unwrap();
        assert_eq!(firings.len(), 1);
        assert_eq!(
            firings[0].workflow_id,
            Some(id),
            "the Firing names the Workflow"
        );
        assert_eq!(firings[0].outcome, FiringOutcome::Launched);
        let consumed = trigger_store::read_consumed_keys(&conn, project, "chain").unwrap();
        assert_eq!(consumed.len(), 1);
        assert_eq!(consumed[0].firing_id, Some(firings[0].id));
        let stored = archive::read_workflow(&conn, id).unwrap().unwrap();
        let link = stored.trigger.expect("the Workflow names its Firing");
        assert_eq!(
            (
                link.name.as_str(),
                link.key.as_str(),
                link.subject.as_deref()
            ),
            ("chain", "12", Some("12"))
        );
        assert_eq!(link.firing_id, firings[0].id);

        // A Workflow of the Run box has no link.
        let plain = create_workflow(&request_tx, new_workflow(project), None).unwrap();
        let conn = archive::open_read_only(&db_path).unwrap();
        assert_eq!(
            archive::read_workflow(&conn, plain)
                .unwrap()
                .unwrap()
                .trigger,
            None
        );

        drop(request_tx);
        handle.join().unwrap().unwrap();
    }

    #[test]
    fn a_workflow_whose_firing_cannot_be_written_is_not_written_either() {
        let temp = tempfile::TempDir::new().unwrap();
        let db_path = temp.path().join("archive.db");
        let (request_tx, handle) = spawn_idle_writer(&db_path);
        let project = declared_project(&request_tx, temp.path());
        arm(&request_tx, arming(project, "chain"));
        rusqlite::Connection::open(&db_path)
            .unwrap()
            .execute_batch("DROP TABLE trigger_consumed_keys")
            .unwrap();
        let mut launched = firing(project, "chain", FiringOutcome::Launched, "12");
        launched.consumed_keys = vec!["12".to_string()];

        let created = create_workflow(&request_tx, new_workflow(project), Some(launched));

        assert!(created.is_err());
        assert_eq!(workflow_count(&db_path), 0);
        let conn = archive::open_read_only(&db_path).unwrap();
        assert!(
            trigger_store::read_firings(&conn, project, "chain")
                .unwrap()
                .is_empty()
        );

        drop(request_tx);
        handle.join().unwrap().unwrap();
    }

    #[test]
    fn consumed_keys_without_a_firing_end_the_baseline_check_and_a_key_is_consumed_once() {
        let temp = tempfile::TempDir::new().unwrap();
        let db_path = temp.path().join("archive.db");
        let (request_tx, handle) = spawn_idle_writer(&db_path);
        let project = declared_project(&request_tx, temp.path());
        let mut pending_baseline = arming(project, "chain");
        pending_baseline.baseline_pending = true;
        arm(&request_tx, pending_baseline);
        let consume = |keys: &[&str], ends_baseline: bool| {
            ask(&request_tx, |reply| WriterRequest::ConsumeTriggerKeys {
                project_id: project,
                name: "chain".to_string(),
                keys: keys.iter().map(|key| key.to_string()).collect(),
                ends_baseline,
                reply,
            })
        };

        consume(&["a", "b"], false);
        let read = || {
            let conn = archive::open_read_only(&db_path).unwrap();
            (
                trigger_store::read_arming(&conn, project, "chain")
                    .unwrap()
                    .unwrap()
                    .baseline_pending,
                trigger_store::read_consumed_keys(&conn, project, "chain").unwrap(),
            )
        };
        let (baseline_pending, keys) = read();
        assert!(baseline_pending, "a check that did not succeed leaves it");
        assert_eq!(keys.len(), 2);
        assert!(keys.iter().all(|key| key.firing_id.is_none()));
        let first_date = keys[0].consumed_at;

        consume(&["a", "c"], true);
        let (baseline_pending, keys) = read();
        assert!(!baseline_pending);
        assert_eq!(
            keys.iter().map(|key| key.key.as_str()).collect::<Vec<_>>(),
            ["a", "b", "c"]
        );
        assert_eq!(keys[0].consumed_at, first_date, "kept, not consumed again");

        drop(request_tx);
        handle.join().unwrap().unwrap();
    }

    #[test]
    fn a_key_consumed_by_a_baseline_check_is_no_longer_pending() {
        let temp = tempfile::TempDir::new().unwrap();
        let db_path = temp.path().join("archive.db");
        let (request_tx, handle) = spawn_idle_writer(&db_path);
        let project = declared_project(&request_tx, temp.path());
        arm(&request_tx, arming(project, "chain"));
        let occurrence = |key: &str| trigger_store::Occurrence {
            key: key.to_string(),
            subject: Some("7".to_string()),
            values: std::collections::BTreeMap::new(),
        };
        ask(&request_tx, |reply| WriterRequest::UpdateTriggerPending {
            project_id: project,
            name: "chain".to_string(),
            add: vec![occurrence("a"), occurrence("b")],
            drop: Vec::new(),
            reply,
        });

        ask(&request_tx, |reply| WriterRequest::ConsumeTriggerKeys {
            project_id: project,
            name: "chain".to_string(),
            keys: vec!["a".to_string()],
            ends_baseline: false,
            reply,
        });

        let conn = archive::open_read_only(&db_path).unwrap();
        let pending: Vec<String> = trigger_store::read_pending(&conn, project, "chain")
            .unwrap()
            .into_iter()
            .map(|pending| pending.occurrence.key)
            .collect();
        assert_eq!(pending, ["b"]);

        drop(request_tx);
        handle.join().unwrap().unwrap();
    }

    #[test]
    fn pending_occurrences_are_added_updated_and_dropped() {
        let temp = tempfile::TempDir::new().unwrap();
        let db_path = temp.path().join("archive.db");
        let (request_tx, handle) = spawn_idle_writer(&db_path);
        let project = declared_project(&request_tx, temp.path());
        arm(&request_tx, arming(project, "chain"));
        let read = || {
            let conn = archive::open_read_only(&db_path).unwrap();
            trigger_store::read_pending(&conn, project, "chain").unwrap()
        };

        update_pending(
            &request_tx,
            project,
            vec![
                occurrence("a", Some("s"), &[("n", "1")]),
                occurrence("b", None, &[]),
            ],
            &[],
        );
        let first = read();
        assert_eq!(
            first
                .iter()
                .map(|p| p.occurrence.key.as_str())
                .collect::<Vec<_>>(),
            ["a", "b"]
        );

        // The same key again carries its newest values, found date kept.
        update_pending(
            &request_tx,
            project,
            vec![occurrence("a", Some("s"), &[("n", "2")])],
            &["b", "never-pending"],
        );
        let second = read();
        assert_eq!(second.len(), 1);
        assert_eq!(second[0].occurrence.values["n"], "2");
        assert_eq!(second[0].found_at, first[0].found_at);

        drop(request_tx);
        handle.join().unwrap().unwrap();
    }

    #[test]
    fn disarming_drops_the_pending_occurrences_and_keeps_the_keys_and_the_history_and_arming_again_keeps_them_all()
     {
        let temp = tempfile::TempDir::new().unwrap();
        let db_path = temp.path().join("archive.db");
        let (request_tx, handle) = spawn_idle_writer(&db_path);
        let project = declared_project(&request_tx, temp.path());
        arm(&request_tx, arming(project, "chain"));
        let mut launched = firing(project, "chain", FiringOutcome::Launched, "a");
        launched.consumed_keys = vec!["a".to_string()];
        launched.pending_add = vec![occurrence("p", None, &[])];
        record_firing(&request_tx, launched);
        let counts = || {
            let conn = archive::open_read_only(&db_path).unwrap();
            (
                trigger_store::read_pending(&conn, project, "chain")
                    .unwrap()
                    .len(),
                trigger_store::read_consumed_keys(&conn, project, "chain")
                    .unwrap()
                    .len(),
                trigger_store::read_firings(&conn, project, "chain")
                    .unwrap()
                    .len(),
            )
        };
        assert_eq!(counts(), (1, 1, 1));

        disarm(&request_tx, project, "chain", false);
        assert_eq!(counts(), (0, 1, 1));

        update_pending(&request_tx, project, vec![occurrence("q", None, &[])], &[]);
        arm(&request_tx, arming(project, "chain"));
        assert_eq!(counts(), (1, 1, 1), "re-arming keeps all three");

        drop(request_tx);
        handle.join().unwrap().unwrap();
    }

    #[test]
    fn check_failures_are_recorded_newest_first_without_disarming() {
        let temp = tempfile::TempDir::new().unwrap();
        let db_path = temp.path().join("archive.db");
        let (request_tx, handle) = spawn_idle_writer(&db_path);
        let project = declared_project(&request_tx, temp.path());
        arm(&request_tx, arming(project, "chain"));

        for reason in ["program \"check.sh\" not found", "timed out after 60 s"] {
            ask(&request_tx, |reply| {
                WriterRequest::RecordTriggerCheckFailure {
                    project_id: project,
                    name: "chain".to_string(),
                    reason: reason.to_string(),
                    reply,
                }
            });
        }

        let conn = archive::open_read_only(&db_path).unwrap();
        let failures = trigger_store::read_check_failures(&conn, project, "chain").unwrap();
        assert_eq!(
            failures
                .iter()
                .map(|failure| failure.reason.as_str())
                .collect::<Vec<_>>(),
            ["timed out after 60 s", "program \"check.sh\" not found"]
        );
        assert!(age_seconds(failures[0].failed_at) < 60);
        assert!(
            trigger_store::read_check_failures(&conn, project, "other")
                .unwrap()
                .is_empty()
        );
        assert!(
            trigger_store::read_arming(&conn, project, "chain")
                .unwrap()
                .is_some()
        );

        drop(request_tx);
        handle.join().unwrap().unwrap();
    }

    #[test]
    fn the_edge_result_is_kept_with_the_arming_and_reset_by_the_next_one() {
        let temp = tempfile::TempDir::new().unwrap();
        let db_path = temp.path().join("archive.db");
        let (request_tx, handle) = spawn_idle_writer(&db_path);
        let project = declared_project(&request_tx, temp.path());
        arm(&request_tx, arming(project, "chain"));
        let read = || {
            let conn = archive::open_read_only(&db_path).unwrap();
            trigger_store::read_arming(&conn, project, "chain")
                .unwrap()
                .unwrap()
                .edge_result
        };
        let set = |result: EdgeResult| {
            ask(&request_tx, |reply| WriterRequest::SetTriggerEdgeResult {
                project_id: project,
                name: "chain".to_string(),
                result,
                reply,
            })
        };
        assert_eq!(read(), None);

        set(EdgeResult::Failure);
        assert_eq!(read(), Some(EdgeResult::Failure));
        set(EdgeResult::Success);
        assert_eq!(read(), Some(EdgeResult::Success));
        arm(&request_tx, arming(project, "chain"));
        assert_eq!(read(), None);

        drop(request_tx);
        handle.join().unwrap().unwrap();
    }

    // --- A trigger's Last check (spec #407, ticket #414, ADR 0047).

    use crate::trigger_store::{CheckPhase, LastCheck};
    use encordia_core::trigger::CheckResult;

    fn at(text: &str) -> chrono::DateTime<chrono::Utc> {
        text.parse().unwrap()
    }

    fn finished(started: &str, ended: &str, result: CheckResult) -> LastCheck {
        LastCheck {
            started_at: at(started),
            ended_at: at(ended),
            result,
            baseline: false,
            manual: false,
            workflow_id: None,
        }
    }

    fn record_check(
        request_tx: &Sender<WriterRequest>,
        project_id: i64,
        armed_at: chrono::DateTime<chrono::Utc>,
        phase: CheckPhase,
    ) -> bool {
        ask(request_tx, |reply| WriterRequest::RecordTriggerCheck {
            project_id,
            name: "chain".to_string(),
            armed_at,
            phase,
            reply,
        })
    }

    fn read_chain(db_path: &Path, project: i64) -> trigger_store::StoredArming {
        let conn = archive::open_read_only(db_path).unwrap();
        trigger_store::read_arming(&conn, project, "chain")
            .unwrap()
            .expect("armed")
    }

    #[test]
    fn a_check_start_and_end_are_written_with_the_dates_they_carry_and_read_back() {
        let temp = tempfile::TempDir::new().unwrap();
        let db_path = temp.path().join("archive.db");
        let (request_tx, handle) = spawn_idle_writer(&db_path);
        let project = declared_project(&request_tx, temp.path());
        arm(&request_tx, arming(project, "chain"));
        let armed_at = read_chain(&db_path, project).armed_at;
        let fresh = read_chain(&db_path, project);
        assert_eq!(fresh.check_started_at, None);
        assert!(!fresh.check_in_progress);
        assert_eq!(fresh.last_check, None);

        assert!(record_check(
            &request_tx,
            project,
            armed_at,
            CheckPhase::Start {
                started_at: at("2026-11-02T10:00:00Z")
            }
        ));
        let running = read_chain(&db_path, project);
        assert_eq!(running.check_started_at, Some(at("2026-11-02T10:00:00Z")));
        assert!(running.check_in_progress);
        assert_eq!(running.last_check, None);

        let check = LastCheck {
            baseline: true,
            ..finished(
                "2026-11-02T10:00:00Z",
                "2026-11-02T10:00:07Z",
                CheckResult::Found { occurrences: 3 },
            )
        };
        assert!(record_check(
            &request_tx,
            project,
            armed_at,
            CheckPhase::End {
                last_check: Some(check.clone())
            }
        ));
        let done = read_chain(&db_path, project);
        assert_eq!(done.check_started_at, Some(at("2026-11-02T10:00:00Z")));
        assert!(!done.check_in_progress);
        assert_eq!(done.last_check, Some(check));

        let failed = LastCheck {
            workflow_id: Some(12),
            ..finished(
                "2026-11-02T10:10:00Z",
                "2026-11-02T10:10:00Z",
                CheckResult::Failed,
            )
        };
        assert!(record_check(
            &request_tx,
            project,
            armed_at,
            CheckPhase::End {
                last_check: Some(failed.clone())
            }
        ));
        assert_eq!(read_chain(&db_path, project).last_check, Some(failed));

        drop(request_tx);
        handle.join().unwrap().unwrap();
    }

    #[test]
    fn a_check_end_with_no_result_clears_in_progress_and_keeps_the_last_check_and_the_start() {
        let temp = tempfile::TempDir::new().unwrap();
        let db_path = temp.path().join("archive.db");
        let (request_tx, handle) = spawn_idle_writer(&db_path);
        let project = declared_project(&request_tx, temp.path());
        arm(&request_tx, arming(project, "chain"));
        let armed_at = read_chain(&db_path, project).armed_at;
        let check = finished(
            "2026-11-02T10:00:00Z",
            "2026-11-02T10:00:07Z",
            CheckResult::Found { occurrences: 0 },
        );
        record_check(
            &request_tx,
            project,
            armed_at,
            CheckPhase::Start {
                started_at: at("2026-11-02T10:00:00Z"),
            },
        );
        record_check(
            &request_tx,
            project,
            armed_at,
            CheckPhase::End {
                last_check: Some(check.clone()),
            },
        );
        record_check(
            &request_tx,
            project,
            armed_at,
            CheckPhase::Start {
                started_at: at("2026-11-02T10:10:00Z"),
            },
        );
        assert!(read_chain(&db_path, project).check_in_progress);

        assert!(record_check(
            &request_tx,
            project,
            armed_at,
            CheckPhase::End { last_check: None }
        ));

        let stored = read_chain(&db_path, project);
        assert!(!stored.check_in_progress);
        assert_eq!(stored.check_started_at, Some(at("2026-11-02T10:10:00Z")));
        assert_eq!(stored.last_check, Some(check));

        drop(request_tx);
        handle.join().unwrap().unwrap();
    }

    #[test]
    fn a_check_write_for_an_arming_that_is_no_longer_current_changes_nothing() {
        let temp = tempfile::TempDir::new().unwrap();
        let db_path = temp.path().join("archive.db");
        let (request_tx, handle) = spawn_idle_writer(&db_path);
        let project = declared_project(&request_tx, temp.path());
        arm(&request_tx, arming(project, "chain"));
        let old_arming = read_chain(&db_path, project).armed_at;
        std::thread::sleep(std::time::Duration::from_millis(5));
        arm(&request_tx, arming(project, "chain"));
        assert_ne!(read_chain(&db_path, project).armed_at, old_arming);
        let before = read_chain(&db_path, project);

        assert!(!record_check(
            &request_tx,
            project,
            old_arming,
            CheckPhase::Start {
                started_at: at("2026-11-02T10:00:00Z")
            }
        ));
        assert!(!record_check(
            &request_tx,
            project,
            old_arming,
            CheckPhase::End {
                last_check: Some(finished(
                    "2026-11-02T10:00:00Z",
                    "2026-11-02T10:00:07Z",
                    CheckResult::Failed
                ))
            }
        ));
        assert!(!record_check(
            &request_tx,
            project,
            old_arming,
            CheckPhase::End { last_check: None }
        ));

        assert_eq!(read_chain(&db_path, project), before);

        drop(request_tx);
        handle.join().unwrap().unwrap();
    }

    #[test]
    fn arming_again_resets_the_check_and_disarming_deletes_it_while_a_removed_file_keeps_it() {
        let temp = tempfile::TempDir::new().unwrap();
        let db_path = temp.path().join("archive.db");
        let (request_tx, handle) = spawn_idle_writer(&db_path);
        let project = declared_project(&request_tx, temp.path());
        let record_all = |request_tx: &Sender<WriterRequest>| {
            let armed_at = read_chain(&db_path, project).armed_at;
            record_check(
                request_tx,
                project,
                armed_at,
                CheckPhase::Start {
                    started_at: at("2026-11-02T10:00:00Z"),
                },
            );
            record_check(
                request_tx,
                project,
                armed_at,
                CheckPhase::Start {
                    started_at: at("2026-11-02T10:10:00Z"),
                },
            );
            record_check(
                request_tx,
                project,
                armed_at,
                CheckPhase::End {
                    last_check: Some(finished(
                        "2026-11-02T10:00:00Z",
                        "2026-11-02T10:00:07Z",
                        CheckResult::Found { occurrences: 1 },
                    )),
                },
            );
            record_check(
                request_tx,
                project,
                armed_at,
                CheckPhase::Start {
                    started_at: at("2026-11-02T10:20:00Z"),
                },
            );
        };

        arm(&request_tx, arming(project, "chain"));
        record_all(&request_tx);
        let used = read_chain(&db_path, project);
        assert!(used.check_in_progress);
        assert!(used.last_check.is_some());
        arm(&request_tx, arming(project, "chain"));
        let reset = read_chain(&db_path, project);
        assert_eq!(reset.check_started_at, None);
        assert!(!reset.check_in_progress);
        assert_eq!(reset.last_check, None);

        record_all(&request_tx);
        assert!(disarm(&request_tx, project, "chain", true));
        let removed = read_chain(&db_path, project);
        assert!(removed.removed);
        assert!(removed.check_in_progress);
        assert!(
            removed.last_check.is_some(),
            "a removed file keeps its check"
        );
        assert!(disarm(&request_tx, project, "chain", false));
        let conn = archive::open_read_only(&db_path).unwrap();
        assert_eq!(
            trigger_store::read_arming(&conn, project, "chain").unwrap(),
            None
        );

        drop(request_tx);
        handle.join().unwrap().unwrap();
    }

    #[test]
    fn the_pause_is_recorded_with_its_date_reported_when_it_changes_and_survives_a_restart() {
        let temp = tempfile::TempDir::new().unwrap();
        let db_path = temp.path().join("archive.db");
        let (request_tx, handle) = spawn_idle_writer(&db_path);
        let read = |path: &Path| {
            trigger_store::read_pause(&archive::open_read_only(path).unwrap()).unwrap()
        };
        let set = |request_tx: &Sender<WriterRequest>, paused: bool| {
            ask(request_tx, |reply| WriterRequest::SetTriggerPause {
                paused,
                reply,
            })
        };
        assert_eq!(
            read(&db_path),
            StoredPause {
                paused: false,
                since: None
            }
        );

        assert!(!set(&request_tx, false), "already running");
        assert!(set(&request_tx, true));
        let paused = read(&db_path);
        assert!(paused.paused);
        let since = paused.since.expect("a pause says since when");
        assert!(age_seconds(since) < 60);
        assert!(!set(&request_tx, true), "already paused");
        assert_eq!(read(&db_path).since, Some(since), "the date is kept");

        drop(request_tx);
        handle.join().unwrap().unwrap();
        let (request_tx, handle) = spawn_idle_writer(&db_path);
        assert_eq!(read(&db_path).since, Some(since), "survives a restart");
        assert!(set(&request_tx, false));
        assert!(!read(&db_path).paused);
        drop(request_tx);
        handle.join().unwrap().unwrap();
    }

    #[test]
    fn a_missed_workflow_end_is_recorded_once_with_its_cause_and_date() {
        let temp = tempfile::TempDir::new().unwrap();
        let db_path = temp.path().join("archive.db");
        let (request_tx, handle) = spawn_idle_writer(&db_path);
        let project = declared_project(&request_tx, temp.path());
        let miss = |workflow_id: i64, cause: MissedCause| {
            ask(&request_tx, |reply| WriterRequest::RecordTriggerMissed {
                project_id: project,
                name: "chain".to_string(),
                workflow_id,
                cause,
                reply,
            })
        };

        assert!(miss(7, MissedCause::Paused));
        assert!(miss(9, MissedCause::NeedsReview));
        assert!(!miss(7, MissedCause::NeedsReview), "once per Workflow");

        let conn = archive::open_read_only(&db_path).unwrap();
        let missed = trigger_store::read_missed(&conn, project, "chain").unwrap();
        assert_eq!(
            missed
                .iter()
                .map(|missed| (missed.workflow_id, missed.cause))
                .collect::<Vec<_>>(),
            [(9, MissedCause::NeedsReview), (7, MissedCause::Paused)]
        );
        assert!(age_seconds(missed[0].missed_at) < 60);
        assert!(
            trigger_store::read_missed(&conn, project, "other")
                .unwrap()
                .is_empty()
        );

        drop(request_tx);
        handle.join().unwrap().unwrap();
    }

    #[test]
    fn an_agent_check_session_is_linked_to_its_trigger() {
        let temp = tempfile::TempDir::new().unwrap();
        let db_path = temp.path().join("archive.db");
        let (request_tx, handle) = spawn_idle_writer(&db_path);
        let project = declared_project(&request_tx, temp.path());
        let link = |session_id: &str| {
            let conn = archive::open_read_only(&db_path).unwrap();
            trigger_store::read_check_session(&conn, "opencode", session_id).unwrap()
        };

        ask(&request_tx, |reply| {
            WriterRequest::RecordTriggerCheckSession {
                source: "opencode".to_string(),
                session_id: "ses_check".to_string(),
                project_id: project,
                name: "rebase-my-prs".to_string(),
                reply,
            }
        });

        let found = link("ses_check").expect("linked");
        assert_eq!(found.project_id, project);
        assert_eq!(found.name, "rebase-my-prs");
        assert!(age_seconds(found.checked_at) < 60);
        assert_eq!(link("ses_other"), None);

        drop(request_tx);
        handle.join().unwrap().unwrap();
    }
}
