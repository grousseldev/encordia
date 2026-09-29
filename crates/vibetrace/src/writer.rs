//! The writer thread (ticket #41): the single owner of the Archive's
//! write connection, shared by `index`, `index --watch` and `serve`.
//! Driven by channels: a batch of changed paths in, writer
//! events out, so it can be tested with hand-built channels and no
//! file-system watcher.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender};
use std::thread::{self, JoinHandle};

use anyhow::{Context, Result};
use rusqlite::Connection;
use vibetrace_core::source::SourceAdapter;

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

/// Spawns the writer thread: it takes ownership of `conn`, the
/// Archive's one write connection, and returns its [`JoinHandle`]
/// immediately, without waiting for any work.
///
/// It first attaches every archived session that has a working directory
/// but no project yet ([`archive::backfill_projects`], before any Source
/// is scanned), then runs the full index over `full_index`, in the given order.
/// A root that does not exist gets the same warning on stderr and zero
/// [`IndexCounts`] as `index` gives today, not an error. Every session
/// written sends a [`WriterEvent::SessionChange`] first; once a Source's
/// own index is done, a [`WriterEvent::SourceIndexed`] follows; once
/// every Source is done, one [`WriterEvent::FullIndexDone`] is sent.
///
/// It then reads batches off `batch_rx` (`for batch in batch_rx`, so an
/// already-closed channel — plain `index`'s case — is simply skipped)
/// and re-indexes the touched `watched` Sources exactly as
/// [`watch::handle_batch`] does, sending one `SessionChange` per change
/// it returns.
///
/// The thread ends `Ok(())` once `batch_rx` closes (every
/// [`std::sync::mpsc::Sender`] on the other end dropped), or `Err` on
/// the first Archive error, which is also this join handle's result. A
/// failed send on `events_tx` (nobody listening any more) is ignored:
/// the thread keeps writing regardless.
pub fn spawn(
    mut conn: Connection,
    full_index: Vec<FullIndexSource>,
    watched: Vec<WatchedSource>,
    batch_rx: Receiver<Vec<PathBuf>>,
    events_tx: Sender<WriterEvent>,
) -> JoinHandle<Result<()>> {
    thread::spawn(move || {
        archive::backfill_projects(&mut conn)
            .context("attaching archived sessions to their project")?;
        for source in &full_index {
            let counts = if source.root.exists() {
                let (counts, changes) =
                    archive::index_source(&mut conn, source.adapter, &source.root).with_context(
                        || {
                            format!(
                                "indexing {} from {}",
                                source.adapter.name(),
                                source.root.display()
                            )
                        },
                    )?;
                for change in changes {
                    let _ = events_tx.send(WriterEvent::SessionChange(change));
                }
                counts
            } else {
                eprintln!(
                    "warning: {} has no session directory at {}",
                    source.adapter.name(),
                    source.root.display()
                );
                IndexCounts::default()
            };
            let _ = events_tx.send(WriterEvent::SourceIndexed {
                source: source.adapter.name(),
                counts,
            });
        }
        let _ = events_tx.send(WriterEvent::FullIndexDone);

        for batch in batch_rx {
            for change in watch::handle_batch(&mut conn, &watched, &batch)? {
                let _ = events_tx.send(WriterEvent::SessionChange(change));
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

    use super::*;
    use crate::archive::SessionChangeKind;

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
                WatchedSource {
                    adapter: &OmpAdapter,
                    root: self.omp_root.clone(),
                    canonical_root: self.omp_root.clone(),
                },
                WatchedSource {
                    adapter: &ClaudeCodeAdapter,
                    root: self.claude_root.clone(),
                    canonical_root: self.claude_root.clone(),
                },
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
        batch_tx.send(vec![session_file]).unwrap();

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
        let sessions = archive::list_sessions(&read_conn, None).unwrap();
        assert_eq!(sessions.len(), 1);
        let project = sessions[0].project.as_ref().expect("session is attached");
        assert_eq!(project.root, "/no/such/dir/app");
        assert_eq!(project.worktree, None);
    }
}
