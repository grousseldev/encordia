//! The batch handling function (ticket #36) and the watcher setup
//! (ticket #41's [`start_watching`], shared by `index --watch` and
//! `serve`): [`handle_batch`] is pure Rust, tested with
//! hand-built paths, no file-system watcher. The loop that reads
//! debounced batches off `start_watching`'s channel now lives in the
//! writer thread (`crate::writer`), the Archive's single writer.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::thread;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use notify_debouncer_full::notify::{RecommendedWatcher, RecursiveMode};
use notify_debouncer_full::{DebounceEventResult, Debouncer, RecommendedCache, new_debouncer};
use rusqlite::Connection;
use vibetrace_core::source::SourceAdapter;

use crate::archive::{self, SessionChange};
use crate::writer::WriterRequest;

/// One Source being watched: its adapter, its root, and that root's
/// canonical path (`fs::canonicalize`, computed once when watching
/// starts). A changed path is matched against both: macOS reports
/// resolved paths (a symlinked `~/.claude`), Linux reports paths as
/// watched.
pub struct WatchedSource {
    pub adapter: &'static (dyn SourceAdapter + Sync),
    pub root: PathBuf,
    pub canonical_root: PathBuf,
}

impl WatchedSource {
    /// Whether `path` lies under this Source's root or its canonical
    /// path, component-wise (`Path::starts_with`), so a sibling directory
    /// whose name merely starts like the root (`sessions-old` vs
    /// `sessions`) never matches.
    fn matches(&self, path: &Path) -> bool {
        path.starts_with(&self.root) || path.starts_with(&self.canonical_root)
    }
}

/// Handles one batch of changed file-system paths (ticket #36): every
/// watched Source touched by at least one path is re-indexed once, in the
/// order of `sources` (omp, then claude-code, for `index --watch`'s own
/// list), and the batch's [`SessionChange`]s are returned in that order.
///
/// Re-indexing a touched Source is the same two steps as a full index:
/// [`SourceAdapter::discover`] then [`archive::index_main_paths`], so an
/// unchanged session is skipped exactly as `index` skips it (size and
/// modification time), with no mapping from a changed path to a session.
/// A scan failure (e.g. the root was deleted) is a warning on stderr:
/// that Source is skipped for this batch only, the others go on. Only a
/// genuine Archive error (a failed SQL statement) ends the batch early,
/// as `Err`.
pub fn handle_batch(
    conn: &mut Connection,
    sources: &[WatchedSource],
    paths: &[PathBuf],
) -> Result<Vec<SessionChange>> {
    let mut changes = Vec::new();
    for source in sources {
        if !paths.iter().any(|path| source.matches(path)) {
            continue;
        }
        let main_paths = match source.adapter.discover(&source.root) {
            Ok(main_paths) => main_paths,
            Err(err) => {
                eprintln!(
                    "warning: skipping {} for this batch: {err}",
                    source.adapter.name()
                );
                continue;
            }
        };
        let (_counts, mut source_changes) =
            archive::index_main_paths(conn, source.adapter, &main_paths)?;
        changes.append(&mut source_changes);
    }
    Ok(changes)
}

/// A real file-system watcher.
type FsDebouncer = Debouncer<RecommendedWatcher, RecommendedCache>;

/// How often every watched Source is re-indexed whatever the file-system
/// watcher reported: FSEvents (macOS) reports no write made through a file
/// held open until it is closed, and oh-my-pi keeps its session file open
/// for the whole session. A pass over unchanged sessions only `stat`s
/// their files.
const RESCAN_INTERVAL: Duration = Duration::from_secs(2);

/// Watching in progress, alive for as long as watching should continue
/// (dropping it stops watching): the file-system watcher and the thread
/// that re-indexes the watched Sources every [`RESCAN_INTERVAL`].
pub struct Watching {
    _debouncer: FsDebouncer,
    stop_rescan: Arc<AtomicBool>,
}

impl Drop for Watching {
    fn drop(&mut self) {
        self.stop_rescan.store(true, Ordering::Relaxed);
    }
}

/// Starts watching every `adapters` Source whose default root under
/// `home` exists: for each, canonicalizes the root (macOS reports
/// resolved paths for a symlinked root, e.g. `~/.claude`) and watches
/// it recursively. Access events (a file opened or closed without
/// writing, reported by inotify on Linux) are filtered out before a
/// batch is sent, so re-indexing the roots never triggers a new batch
/// every second forever. On top of the file-system events, a batch naming
/// every watched root is sent every [`RESCAN_INTERVAL`].
///
/// Debounced path batches are sent to `requests` as
/// [`WriterRequest::Batch`] (the writer thread's one input channel, see
/// `crate::writer`). Returns the [`Watching`] guard (it must stay alive
/// for the whole watch: dropping it stops watching), and the
/// [`WatchedSource`]s actually watched. A missing
/// root is silently skipped (nothing to watch there); no selected
/// Source having a session directory to watch at all is the error
/// `index --watch` gives. Shared by `index --watch` and `serve`.
pub fn start_watching(
    adapters: &[&'static (dyn SourceAdapter + Sync)],
    home: &Path,
    requests: Sender<WriterRequest>,
) -> Result<(Watching, Vec<WatchedSource>)> {
    let batches = requests.clone();
    let mut debouncer = new_debouncer(
        Duration::from_secs(1),
        None,
        move |result: DebounceEventResult| match result {
            Ok(events) => {
                let paths: Vec<PathBuf> = events
                    .iter()
                    .filter(|event| !event.kind.is_access())
                    .flat_map(|event| event.paths.iter().cloned())
                    .collect();
                if !paths.is_empty() {
                    let _ = batches.send(WriterRequest::Batch(paths));
                }
            }
            Err(errors) => {
                for error in errors {
                    eprintln!("warning: file-system watcher error: {error}");
                }
            }
        },
    )
    .context("starting the file-system watcher")?;

    let mut watched = Vec::new();
    for &adapter in adapters {
        let root = adapter.default_root(home);
        if !root.exists() {
            continue;
        }
        let canonical_root =
            fs::canonicalize(&root).with_context(|| format!("cannot watch {}", root.display()))?;
        debouncer
            .watch(&root, RecursiveMode::Recursive)
            .with_context(|| format!("cannot watch {}", root.display()))?;
        watched.push(WatchedSource {
            adapter,
            root,
            canonical_root,
        });
    }
    if watched.is_empty() {
        bail!("no selected Source has a session directory to watch");
    }

    let stop_rescan = Arc::new(AtomicBool::new(false));
    let roots: Vec<PathBuf> = watched.iter().map(|source| source.root.clone()).collect();
    let stop = Arc::clone(&stop_rescan);
    thread::spawn(move || {
        loop {
            thread::sleep(RESCAN_INTERVAL);
            if stop.load(Ordering::Relaxed)
                || requests.send(WriterRequest::Batch(roots.clone())).is_err()
            {
                break;
            }
        }
    });
    Ok((
        Watching {
            _debouncer: debouncer,
            stop_rescan,
        },
        watched,
    ))
}

#[cfg(test)]
mod tests {
    use vibetrace_core::claude_code::ClaudeCodeAdapter;
    use vibetrace_core::omp::OmpAdapter;

    use super::*;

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
    /// fixture sessions not indexed yet, and an open, empty Archive: the
    /// shared setup for every batch-handling test.
    struct Setup {
        _temp: tempfile::TempDir,
        omp_root: PathBuf,
        claude_root: PathBuf,
        conn: Connection,
    }

    fn setup() -> Setup {
        let temp = tempfile::TempDir::new().unwrap();
        let omp_root = temp.path().join("omp-sessions");
        let claude_root = temp.path().join("claude-projects");
        copy_dir_recursive(&fixture_root("omp/sessions"), &omp_root);
        copy_dir_recursive(&fixture_root("claude-code/projects"), &claude_root);
        let conn = archive::open(&temp.path().join("archive.db")).unwrap();
        Setup {
            _temp: temp,
            omp_root,
            claude_root,
            conn,
        }
    }

    impl Setup {
        fn watched_sources(&self) -> [WatchedSource; 2] {
            [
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

    fn changes_as_strings(changes: &[SessionChange]) -> Vec<String> {
        let mut strings: Vec<String> = changes.iter().map(|c| c.to_string()).collect();
        strings.sort();
        strings
    }

    // The fixtures' own session ids (independent of this module's code,
    // copied from the archive module's tests): one small, hand-written
    // session and one real, anonymized one, per Source.
    const OMP_SESSION_IDS: [&str; 2] = [
        "01a0d900-1a2b-7000-8000-0a0b0c0d0e0f",
        "01a0d931-8e47-76b9-bc48-30070a3bd400",
    ];
    const CLAUDE_CODE_SESSION_IDS: [&str; 2] = [
        "0f6c2a4e-1111-4c2b-9d3e-5a6b7c8d9e0f",
        "91dd56c7-56fb-47d4-a6d2-90c6871099f8",
    ];

    #[test]
    fn a_path_under_one_sources_root_only_touches_only_that_source() {
        let mut setup = setup();
        let sources = setup.watched_sources();
        let paths = [setup.omp_root.join("some-bucket/some-session.jsonl")];

        let changes = handle_batch(&mut setup.conn, &sources, &paths).unwrap();

        let mut expected: Vec<String> = OMP_SESSION_IDS
            .iter()
            .map(|id| format!("omp {id}: new"))
            .collect();
        expected.sort();
        assert_eq!(changes_as_strings(&changes), expected);
    }

    #[test]
    fn paths_under_both_roots_index_omp_then_claude_code_in_order() {
        let mut setup = setup();
        let sources = setup.watched_sources();
        // Deliberately reversed: the batch's own path order must not
        // matter, only `sources`' order (omp, then claude-code).
        let paths = [
            setup.claude_root.join("some-bucket/some-session.jsonl"),
            setup.omp_root.join("some-bucket/some-session.jsonl"),
        ];

        let changes = handle_batch(&mut setup.conn, &sources, &paths).unwrap();

        assert_eq!(changes.len(), 4, "{changes:?}");
        assert!(
            changes[..2].iter().all(|c| c.source == "omp"),
            "{changes:?}"
        );
        assert!(
            changes[2..].iter().all(|c| c.source == "claude-code"),
            "{changes:?}"
        );
    }

    #[test]
    fn a_path_under_the_canonical_root_only_still_matches() {
        let mut setup = setup();
        // Simulates a symlinked root (macOS reports FSEvents under the
        // *resolved* path): `root` is the configured, scannable
        // location; `canonical_root` is a different value nothing is
        // ever scanned under, only matched against.
        let resolved = setup
            .omp_root
            .parent()
            .unwrap()
            .join("resolved-omp-sessions-symlink-target");
        let sources = [
            WatchedSource {
                adapter: &OmpAdapter,
                root: setup.omp_root.clone(),
                canonical_root: resolved.clone(),
            },
            WatchedSource {
                adapter: &ClaudeCodeAdapter,
                root: setup.claude_root.clone(),
                canonical_root: setup.claude_root.clone(),
            },
        ];
        let paths = [resolved.join("some-bucket/some-session.jsonl")];

        let changes = handle_batch(&mut setup.conn, &sources, &paths).unwrap();

        assert!(changes.iter().all(|c| c.source == "omp"), "{changes:?}");
        assert_eq!(changes.len(), 2, "{changes:?}");
    }

    #[test]
    fn a_path_under_no_root_or_a_similarly_named_sibling_is_ignored() {
        let mut setup = setup();
        let sources = setup.watched_sources();
        let sibling = PathBuf::from(format!("{}-old", setup.omp_root.display()))
            .join("some-bucket/some-session.jsonl");
        let unrelated = setup
            .omp_root
            .parent()
            .unwrap()
            .join("unrelated/some-file.txt");
        let paths = [sibling, unrelated];

        let changes = handle_batch(&mut setup.conn, &sources, &paths).unwrap();

        assert!(changes.is_empty(), "{changes:?}");
    }

    #[test]
    fn the_same_batch_run_again_reports_no_change() {
        let mut setup = setup();
        let sources = setup.watched_sources();
        let paths = [setup.omp_root.join("some-bucket/some-session.jsonl")];
        handle_batch(&mut setup.conn, &sources, &paths).unwrap();

        let changes = handle_batch(&mut setup.conn, &sources, &paths).unwrap();

        assert!(changes.is_empty(), "{changes:?}");
    }

    #[test]
    fn a_watched_root_deleted_before_the_batch_runs_warns_and_skips_that_source_only() {
        let mut setup = setup();
        let sources = setup.watched_sources();
        std::fs::remove_dir_all(&setup.omp_root).unwrap();
        let paths = [
            setup.omp_root.join("some-bucket/some-session.jsonl"),
            setup.claude_root.join("some-bucket/some-session.jsonl"),
        ];

        let changes = handle_batch(&mut setup.conn, &sources, &paths).unwrap();

        let mut expected: Vec<String> = CLAUDE_CODE_SESSION_IDS
            .iter()
            .map(|id| format!("claude-code {id}: new"))
            .collect();
        expected.sort();
        assert_eq!(changes_as_strings(&changes), expected);
    }

    #[test]
    fn the_real_watcher_sends_a_batch_naming_a_file_written_under_a_watched_root() {
        let temp = tempfile::TempDir::new().unwrap();
        let home = std::fs::canonicalize(temp.path()).unwrap();
        let root = OmpAdapter.default_root(&home);
        // The bucket exists before watching starts: inotify (Linux) arms the
        // watch of a directory created later only after reporting it, so a
        // file written right after its `mkdir` is never reported. That is
        // harmless for `serve` (the batch naming the new directory
        // re-indexes the whole Source), but this test wants the file's own
        // path.
        let bucket = root.join("some-bucket");
        std::fs::create_dir_all(&bucket).unwrap();
        let (requests, batches) = std::sync::mpsc::channel();
        let (_watching, watched) = start_watching(&[&OmpAdapter], &home, requests).unwrap();
        assert_eq!(watched.len(), 1);
        assert_eq!(watched[0].root, root);

        let session = bucket.join("some-session.jsonl");
        std::fs::write(&session, "{}\n").unwrap();

        // The debounced batch arrives; the loop only bounds a watcher that
        // never reports.
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        loop {
            let wait = deadline.saturating_duration_since(std::time::Instant::now());
            match batches.recv_timeout(wait) {
                Ok(WriterRequest::Batch(paths)) if paths.contains(&session) => break,
                Ok(_) => {}
                Err(err) => panic!("the watcher never reported {}: {err}", session.display()),
            }
        }
    }

    #[test]
    fn a_write_to_a_session_file_held_open_is_reported() {
        // oh-my-pi keeps its session file open for the whole session, and
        // FSEvents (macOS) reports nothing of the writes made through it
        // until the file is closed.
        let temp = tempfile::TempDir::new().unwrap();
        let home = std::fs::canonicalize(temp.path()).unwrap();
        let root = OmpAdapter.default_root(&home);
        let session = root.join("some-bucket").join("some-session.jsonl");
        std::fs::create_dir_all(session.parent().unwrap()).unwrap();
        let mut held = std::fs::File::create(&session).unwrap();
        let (requests, batches) = std::sync::mpsc::channel();
        let (_watching, watched) = start_watching(&[&OmpAdapter], &home, requests).unwrap();
        // Whatever creating the file made the watcher report.
        std::thread::sleep(Duration::from_secs(3));
        while batches.try_recv().is_ok() {}

        std::io::Write::write_all(&mut held, b"{}\n").unwrap();

        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            let wait = deadline.saturating_duration_since(std::time::Instant::now());
            match batches.recv_timeout(wait) {
                Ok(WriterRequest::Batch(paths)) if paths.iter().any(|p| watched[0].matches(p)) => {
                    break;
                }
                Ok(_) => {}
                Err(err) => panic!(
                    "the write to {} was never reported: {err}",
                    session.display()
                ),
            }
        }
        drop(held);
    }

    #[test]
    fn watching_when_no_source_has_a_session_directory_is_an_error() {
        let temp = tempfile::TempDir::new().unwrap();
        let (requests, _batches) = std::sync::mpsc::channel();

        let err = match start_watching(&[&OmpAdapter, &ClaudeCodeAdapter], temp.path(), requests) {
            Ok(_) => panic!("nothing to watch must be an error"),
            Err(err) => err,
        };

        assert!(err.to_string().contains("no selected Source"), "{err:#}");
    }
}
