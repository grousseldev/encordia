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
use rusqlite::Connection;
use vibetrace_core::source::{SourceAdapter, SourceError};

use crate::archive::{self, IndexCounts, SessionChange};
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
    /// its id.
    CreateWorkflow {
        workflow: archive::NewWorkflow,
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
        reason: vibetrace_core::execution::StopReason,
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
                WriterRequest::CreateWorkflow { workflow, reply } => {
                    let _ = reply.send(archive::create_workflow(
                        &mut conn,
                        &workflow,
                        chrono::Utc::now(),
                    ));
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

    use vibetrace_core::claude_code::ClaudeCodeAdapter;
    use vibetrace_core::omp::OmpAdapter;
    use vibetrace_core::opencode::OpenCodeAdapter;
    use vibetrace_core::pricing::PriceHistory;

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
}
