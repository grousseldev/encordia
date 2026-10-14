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
use vibetrace_core::source::{SourceAdapter, UserDirs};

use crate::archive::{self, SessionChange};
use crate::writer::WriterRequest;

/// One path watching registered for a Source, as the adapter gave it and
/// canonicalized (`fs::canonicalize`, computed once when watching starts):
/// a changed path is matched against both, as macOS reports resolved paths
/// (a symlinked `~/.claude`) and Linux reports paths as watched.
pub struct WatchedLocation {
    pub path: PathBuf,
    pub canonical_path: PathBuf,
    pub recursive: bool,
}

/// One Source being watched: its adapter, its root, and the paths
/// [`SourceAdapter::watched_paths`] gave for that root, those that do not
/// exist yet included (the rescan names them, so a store that appears after
/// watching started is indexed; only the file-system watcher cannot be
/// registered on them).
pub struct WatchedSource {
    pub adapter: &'static (dyn SourceAdapter + Sync),
    pub root: PathBuf,
    pub locations: Vec<WatchedLocation>,
    /// The reason of the last warning about this Source's Session store,
    /// cleared by a read that succeeds ([`WatchedSource::should_warn`]).
    last_warning: Option<String>,
}

impl WatchedSource {
    /// Every path `adapter` asks to watch for `root`, each canonicalized
    /// when it exists (as itself when it does not); no watcher is involved.
    pub fn resolve(
        adapter: &'static (dyn SourceAdapter + Sync),
        root: PathBuf,
    ) -> Result<WatchedSource> {
        let mut locations = Vec::new();
        for watched in adapter.watched_paths(&root) {
            let canonical_path = if watched.path.exists() {
                fs::canonicalize(&watched.path)
                    .with_context(|| format!("cannot watch {}", watched.path.display()))?
            } else {
                watched.path.clone()
            };
            locations.push(WatchedLocation {
                path: watched.path,
                canonical_path,
                recursive: watched.recursive,
            });
        }
        Ok(WatchedSource {
            adapter,
            root,
            locations,
            last_warning: None,
        })
    }

    /// Whether there is anything to watch now: the root or one of the
    /// watched paths exists. A Source that has none is not selected for
    /// watching, as a Source that is not installed.
    fn is_present(&self) -> bool {
        self.root.exists() || self.locations.iter().any(|location| location.path.exists())
    }

    /// The watched paths, as the adapter gave them.
    pub fn paths(&self) -> Vec<PathBuf> {
        self.locations
            .iter()
            .map(|location| location.path.clone())
            .collect()
    }

    /// Whether `path` lies under one of the watched paths or its canonical
    /// path, component-wise (`Path::starts_with`), so a sibling whose name
    /// merely starts like a watched directory (`sessions-old` vs
    /// `sessions`) never matches, and a file next to a watched file never
    /// does either.
    fn matches(&self, path: &Path) -> bool {
        self.locations.iter().any(|location| {
            path.starts_with(&location.path) || path.starts_with(&location.canonical_path)
        })
    }

    /// Whether a scan of this Source that failed for `reason` must be
    /// reported now: an error that lasts (a v1-only OpenCode database, a
    /// file that is not a database) is reported once, not at every 2 s
    /// rescan. A new reason, or the same one after a scan that succeeded
    /// ([`WatchedSource::scan_succeeded`]), is reported again.
    pub fn should_warn(&mut self, reason: &str) -> bool {
        if self.last_warning.as_deref() == Some(reason) {
            return false;
        }
        self.last_warning = Some(reason.to_string());
        true
    }

    /// The Source's Session store was scanned without error.
    fn scan_succeeded(&mut self) {
        self.last_warning = None;
    }
}

/// Handles one batch of changed file-system paths (ticket #36): every
/// watched Source touched by at least one path is re-indexed once, in the
/// order of `sources` (omp, then claude-code, for `index --watch`'s own
/// list), and the batch's [`SessionChange`]s are returned in that order.
///
/// Re-indexing a touched Source is the same two steps as a full index:
/// [`SourceAdapter::discover`] then [`archive::index_discovered`], so an
/// unchanged session is skipped exactly as `index` skips it (by the
/// fingerprints of its files), with no mapping from a changed path to a
/// session.
/// A scan failure (e.g. the root was deleted, an unreadable database) is
/// a warning on stderr, given once while the same failure lasts
/// ([`WatchedSource::should_warn`]): that Source is skipped for this batch
/// only, the others go on. Only a genuine Archive error (a failed SQL
/// statement) ends the batch early, as `Err`.
pub fn handle_batch(
    conn: &mut Connection,
    sources: &mut [WatchedSource],
    paths: &[PathBuf],
) -> Result<Vec<SessionChange>> {
    let mut changes = Vec::new();
    for source in sources {
        if !paths.iter().any(|path| source.matches(path)) {
            continue;
        }
        let discovered = match source.adapter.discover(&source.root) {
            Ok(discovered) => {
                source.scan_succeeded();
                discovered
            }
            Err(err) => {
                if source.should_warn(&err.to_string()) {
                    eprintln!(
                        "warning: skipping {} until it can be read: {err}",
                        source.adapter.name()
                    );
                }
                continue;
            }
        };
        let (_counts, mut source_changes) =
            archive::index_discovered(conn, source.adapter, &source.root, &discovered)?;
        changes.append(&mut source_changes);
    }
    Ok(changes)
}

/// A real file-system watcher.
type FsDebouncer = Debouncer<RecommendedWatcher, RecommendedCache>;

/// How often every watched Source is re-indexed whatever the file-system
/// watcher reported: FSEvents (macOS) reports no write made through a file
/// held open until it is closed, oh-my-pi keeps its session file open for
/// the whole session, and OpenCode's background service keeps its database
/// open, so for OpenCode this rescan does the real work. A pass over
/// unchanged sessions only `stat`s their files (one fingerprint query for
/// OpenCode) and reads none.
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

/// Starts watching every `adapters` Source: for each, the paths its
/// adapter gives for its default root found from `dirs` ([`SourceAdapter::watched_paths`])
/// that exist, each canonicalized (macOS reports resolved paths for a
/// symlinked root, e.g. `~/.claude`) and watched with the recursion the
/// adapter says. A path that does not exist yet is not registered, but is
/// still named by the rescan: OpenCode's `opencode.db-wal`, for one, only
/// exists while its database is being written. Access events (a file
/// opened or closed without writing, reported by inotify on Linux) are
/// filtered out before a batch is sent, so re-indexing the roots never
/// triggers a new batch every second forever. On top of the file-system
/// events, a batch naming every watched path is sent every
/// [`RESCAN_INTERVAL`].
///
/// Debounced path batches are sent to `requests` as
/// [`WriterRequest::Batch`] (the writer thread's one input channel, see
/// `crate::writer`). Returns the [`Watching`] guard (it must stay alive
/// for the whole watch: dropping it stops watching), and the
/// [`WatchedSource`]s actually watched. A Source whose root and watched
/// paths all do not exist is silently skipped (nothing there); no selected
/// Source having anything there at all is the error `index --watch` gives.
/// Shared by `index --watch` and `serve`.
pub fn start_watching(
    adapters: &[&'static (dyn SourceAdapter + Sync)],
    dirs: &UserDirs,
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
        let source = WatchedSource::resolve(adapter, adapter.default_root(dirs))?;
        if !source.is_present() {
            continue;
        }
        for location in source
            .locations
            .iter()
            .filter(|location| location.path.exists())
        {
            let mode = if location.recursive {
                RecursiveMode::Recursive
            } else {
                RecursiveMode::NonRecursive
            };
            debouncer
                .watch(&location.path, mode)
                .with_context(|| format!("cannot watch {}", location.path.display()))?;
        }
        watched.push(source);
    }
    if watched.is_empty() {
        bail!("no selected Source has a session directory to watch");
    }

    let stop_rescan = Arc::new(AtomicBool::new(false));
    let roots: Vec<PathBuf> = watched.iter().flat_map(WatchedSource::paths).collect();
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
    use vibetrace_core::opencode::OpenCodeAdapter;

    use super::*;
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

    /// A Source watching its root recursively, `canonical_root` being what
    /// the file-system watcher would report it as.
    fn watched_root(
        adapter: &'static (dyn SourceAdapter + Sync),
        root: &Path,
        canonical_root: &Path,
    ) -> WatchedSource {
        WatchedSource {
            adapter,
            root: root.to_path_buf(),
            locations: vec![WatchedLocation {
                path: root.to_path_buf(),
                canonical_path: canonical_root.to_path_buf(),
                recursive: true,
            }],
            last_warning: None,
        }
    }

    impl Setup {
        fn watched_sources(&self) -> [WatchedSource; 2] {
            [
                watched_root(&OmpAdapter, &self.omp_root, &self.omp_root),
                watched_root(&ClaudeCodeAdapter, &self.claude_root, &self.claude_root),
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
        let mut sources = setup.watched_sources();
        let paths = [setup.omp_root.join("some-bucket/some-session.jsonl")];

        let changes = handle_batch(&mut setup.conn, &mut sources, &paths).unwrap();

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
        let mut sources = setup.watched_sources();
        // Deliberately reversed: the batch's own path order must not
        // matter, only `sources`' order (omp, then claude-code).
        let paths = [
            setup.claude_root.join("some-bucket/some-session.jsonl"),
            setup.omp_root.join("some-bucket/some-session.jsonl"),
        ];

        let changes = handle_batch(&mut setup.conn, &mut sources, &paths).unwrap();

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
        let mut sources = [
            watched_root(&OmpAdapter, &setup.omp_root, &resolved),
            watched_root(&ClaudeCodeAdapter, &setup.claude_root, &setup.claude_root),
        ];
        let paths = [resolved.join("some-bucket/some-session.jsonl")];

        let changes = handle_batch(&mut setup.conn, &mut sources, &paths).unwrap();

        assert!(changes.iter().all(|c| c.source == "omp"), "{changes:?}");
        assert_eq!(changes.len(), 2, "{changes:?}");
    }

    #[test]
    fn a_path_under_no_root_or_a_similarly_named_sibling_is_ignored() {
        let mut setup = setup();
        let mut sources = setup.watched_sources();
        let sibling = PathBuf::from(format!("{}-old", setup.omp_root.display()))
            .join("some-bucket/some-session.jsonl");
        let unrelated = setup
            .omp_root
            .parent()
            .unwrap()
            .join("unrelated/some-file.txt");
        let paths = [sibling, unrelated];

        let changes = handle_batch(&mut setup.conn, &mut sources, &paths).unwrap();

        assert!(changes.is_empty(), "{changes:?}");
    }

    #[test]
    fn the_same_batch_run_again_reports_no_change() {
        let mut setup = setup();
        let mut sources = setup.watched_sources();
        let paths = [setup.omp_root.join("some-bucket/some-session.jsonl")];
        handle_batch(&mut setup.conn, &mut sources, &paths).unwrap();

        let changes = handle_batch(&mut setup.conn, &mut sources, &paths).unwrap();

        assert!(changes.is_empty(), "{changes:?}");
    }

    #[test]
    fn a_watched_root_deleted_before_the_batch_runs_warns_and_skips_that_source_only() {
        let mut setup = setup();
        let mut sources = setup.watched_sources();
        std::fs::remove_dir_all(&setup.omp_root).unwrap();
        let paths = [
            setup.omp_root.join("some-bucket/some-session.jsonl"),
            setup.claude_root.join("some-bucket/some-session.jsonl"),
        ];

        let changes = handle_batch(&mut setup.conn, &mut sources, &paths).unwrap();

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
        let root = OmpAdapter.default_root(&UserDirs::at_home(&home));
        // The bucket exists before watching starts: inotify (Linux) arms the
        // watch of a directory created later only after reporting it, so a
        // file written right after its `mkdir` is never reported. That is
        // harmless for `serve` (the batch naming the new directory
        // re-indexes the whole Source), but this test wants the file's own
        // path.
        let bucket = root.join("some-bucket");
        std::fs::create_dir_all(&bucket).unwrap();
        let (requests, batches) = std::sync::mpsc::channel();
        let (_watching, watched) =
            start_watching(&[&OmpAdapter], &UserDirs::at_home(&home), requests).unwrap();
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
        let root = OmpAdapter.default_root(&UserDirs::at_home(&home));
        let session = root.join("some-bucket").join("some-session.jsonl");
        std::fs::create_dir_all(session.parent().unwrap()).unwrap();
        let mut held = std::fs::File::create(&session).unwrap();
        let (requests, batches) = std::sync::mpsc::channel();
        let (_watching, watched) =
            start_watching(&[&OmpAdapter], &UserDirs::at_home(&home), requests).unwrap();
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

    /// A Source whose Session store is one file in its root, next to files
    /// that are none of its business: it asks to watch that file alone, not
    /// recursively.
    struct OneFileStore;

    impl SourceAdapter for OneFileStore {
        fn name(&self) -> &'static str {
            "one-file"
        }

        fn default_root(&self, dirs: &UserDirs) -> PathBuf {
            dirs.home.join("one-file-store")
        }

        fn watched_paths(&self, root: &Path) -> Vec<vibetrace_core::source::WatchedPath> {
            vec![vibetrace_core::source::WatchedPath {
                path: root.join("store.db"),
                recursive: false,
            }]
        }

        fn discover(
            &self,
            _root: &Path,
        ) -> Result<
            Vec<vibetrace_core::source::DiscoveredSession>,
            vibetrace_core::source::SourceError,
        > {
            Ok(Vec::new())
        }

        fn read_session(
            &self,
            _root: &Path,
            reference: &str,
        ) -> Result<vibetrace_core::source::SessionRead, vibetrace_core::source::SourceError>
        {
            Err(vibetrace_core::source::SourceError::NotASession(
                PathBuf::from(reference),
            ))
        }

        fn parse_session(
            &self,
            _files: &[vibetrace_core::source::SessionFile],
        ) -> Result<vibetrace_core::model::Session, vibetrace_core::source::SourceError> {
            Err(vibetrace_core::source::SourceError::NotASession(
                PathBuf::new(),
            ))
        }
    }

    #[test]
    fn watching_registers_the_paths_the_adapter_gives_and_nothing_else_of_the_root() {
        let temp = tempfile::TempDir::new().unwrap();
        let home = std::fs::canonicalize(temp.path()).unwrap();
        let root = OneFileStore.default_root(&UserDirs::at_home(&home));
        std::fs::create_dir_all(&root).unwrap();
        let store = root.join("store.db");
        std::fs::write(&store, "").unwrap();
        let (requests, batches) = std::sync::mpsc::channel();

        let (_watching, watched) =
            start_watching(&[&OneFileStore], &UserDirs::at_home(&home), requests).unwrap();

        assert_eq!(watched.len(), 1);
        assert_eq!(watched[0].root, root);
        assert_eq!(watched[0].paths(), std::slice::from_ref(&store));
        assert!(watched[0].matches(&store));
        assert!(!watched[0].matches(&root.join("churning.log")));

        // The file's own writes are reported; the debounced batch names it.
        std::fs::write(&store, "x").unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        loop {
            let wait = deadline.saturating_duration_since(std::time::Instant::now());
            match batches.recv_timeout(wait) {
                Ok(WriterRequest::Batch(paths)) if paths.contains(&store) => break,
                Ok(_) => {}
                Err(err) => panic!("the watcher never reported {}: {err}", store.display()),
            }
        }
    }

    #[test]
    fn a_source_whose_store_does_not_exist_yet_is_still_watched_for_the_rescan() {
        let temp = tempfile::TempDir::new().unwrap();
        let home = std::fs::canonicalize(temp.path()).unwrap();
        // The root exists, the one file the adapter wants watched does not:
        // nothing is registered with the file-system watcher for it, but the
        // 2 s rescan names it, so a store that appears later is indexed.
        let root = OneFileStore.default_root(&UserDirs::at_home(&home));
        std::fs::create_dir_all(&root).unwrap();
        let (requests, batches) = std::sync::mpsc::channel();

        let (_watching, watched) =
            start_watching(&[&OneFileStore], &UserDirs::at_home(&home), requests).unwrap();

        let store = root.join("store.db");
        assert_eq!(watched.len(), 1);
        assert_eq!(watched[0].paths(), std::slice::from_ref(&store));
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            let wait = deadline.saturating_duration_since(std::time::Instant::now());
            match batches.recv_timeout(wait) {
                Ok(WriterRequest::Batch(paths)) if paths.contains(&store) => break,
                Ok(_) => {}
                Err(err) => panic!("the rescan never named {}: {err}", store.display()),
            }
        }
    }

    #[test]
    fn opencode_watching_names_its_database_and_its_wal_and_nothing_else_of_its_directory() {
        let store = OpenCodeStore::fixture();

        let source = WatchedSource::resolve(&OpenCodeAdapter, store.root().to_path_buf()).unwrap();

        assert_eq!(
            source.paths(),
            [
                store.root().join("opencode.db"),
                store.root().join("opencode.db-wal")
            ]
        );
        assert!(source.locations.iter().all(|location| !location.recursive));
        assert!(source.matches(&store.root().join("opencode.db-wal")));
        assert!(!source.matches(&store.root().join("log/2026-10-13.log")));
        assert!(!source.matches(&store.root().join("snapshot/abc/HEAD")));
    }

    #[test]
    fn the_rescan_reports_a_write_by_another_connection_to_a_wal_database() {
        let store = OpenCodeStore::fixture();
        let mut conn = archive::open(&store.root().join("archive.db")).unwrap();
        let mut source =
            WatchedSource::resolve(&OpenCodeAdapter, store.root().to_path_buf()).unwrap();
        let rescan = source.paths();
        let first = handle_batch(&mut conn, std::slice::from_mut(&mut source), &rescan).unwrap();
        assert_eq!(first.len(), 6);
        // OpenCode's service keeps the database open and writes to it: the
        // WAL grows, `opencode.db` itself does not change. A row it updates
        // gets the time of the update, later than every other row's.
        store
            .writer()
            .execute(
                "UPDATE session_message SET data = replace(data, 'cargo workspace', 'cargo-workspace'), \
                 time_updated = 1790000300000 WHERE id = 'msg_u02'",
                [],
            )
            .unwrap();

        let changes = handle_batch(&mut conn, std::slice::from_mut(&mut source), &rescan).unwrap();

        assert_eq!(
            changes_as_strings(&changes),
            ["opencode ses_root_unpriced: updated"]
        );
        let unchanged =
            handle_batch(&mut conn, std::slice::from_mut(&mut source), &rescan).unwrap();
        assert!(unchanged.is_empty());
    }

    #[test]
    fn a_store_that_appears_after_watching_started_is_indexed_by_the_next_rescan() {
        let temp = tempfile::TempDir::new().unwrap();
        let root = temp.path().join("opencode");
        std::fs::create_dir_all(&root).unwrap();
        let mut conn = archive::open(&temp.path().join("archive.db")).unwrap();
        let mut source = WatchedSource::resolve(&OpenCodeAdapter, root.clone()).unwrap();
        let rescan = source.paths();
        assert!(
            handle_batch(&mut conn, std::slice::from_mut(&mut source), &rescan)
                .unwrap()
                .is_empty()
        );

        let store = OpenCodeStore::fixture();
        std::fs::copy(store.db_path(), root.join("opencode.db")).unwrap();
        let changes = handle_batch(&mut conn, std::slice::from_mut(&mut source), &rescan).unwrap();

        assert_eq!(changes.len(), 6);
    }

    #[test]
    fn an_opencode_store_error_warns_and_the_other_sources_go_on() {
        let mut setup = setup();
        let broken = OpenCodeStore::not_a_database();
        let opencode =
            WatchedSource::resolve(&OpenCodeAdapter, broken.root().to_path_buf()).unwrap();
        let omp = watched_root(&OmpAdapter, &setup.omp_root, &setup.omp_root);
        let paths: Vec<PathBuf> = opencode
            .paths()
            .into_iter()
            .chain([setup.omp_root.join("some-bucket/some-session.jsonl")])
            .collect();

        let changes = handle_batch(&mut setup.conn, &mut [opencode, omp], &paths).unwrap();

        let mut expected: Vec<String> = OMP_SESSION_IDS
            .iter()
            .map(|id| format!("omp {id}: new"))
            .collect();
        expected.sort();
        assert_eq!(changes_as_strings(&changes), expected);
    }

    #[test]
    fn a_store_error_that_lasts_is_warned_once_and_again_after_a_scan_that_succeeded() {
        let temp = tempfile::TempDir::new().unwrap();
        let root = temp.path().join("opencode");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("opencode.db"), "this is not a database").unwrap();
        let reason = OpenCodeAdapter.discover(&root).unwrap_err().to_string();
        let mut conn = archive::open(&temp.path().join("archive.db")).unwrap();
        let mut source = WatchedSource::resolve(&OpenCodeAdapter, root.clone()).unwrap();
        let rescan = source.paths();

        handle_batch(&mut conn, std::slice::from_mut(&mut source), &rescan).unwrap();
        assert!(
            !source.should_warn(&reason),
            "the batch warned already: the next rescans stay quiet"
        );
        assert!(source.should_warn("another reason"), "a new reason warns");

        std::fs::remove_file(root.join("opencode.db")).unwrap();
        let store = OpenCodeStore::fixture();
        std::fs::copy(store.db_path(), root.join("opencode.db")).unwrap();
        handle_batch(&mut conn, std::slice::from_mut(&mut source), &rescan).unwrap();
        assert!(
            source.should_warn(&reason),
            "after a scan that succeeded, the same error warns again"
        );
    }

    #[test]
    fn the_real_watcher_reports_a_write_to_an_opencode_database_within_the_rescan_interval() {
        let store = OpenCodeStore::fixture();
        let temp = tempfile::TempDir::new().unwrap();
        let dirs = UserDirs {
            home: temp.path().to_path_buf(),
            data_home: Some(store.data_home().to_path_buf()),
        };
        let mut conn = archive::open(&temp.path().join("archive.db")).unwrap();
        let (requests, batches) = std::sync::mpsc::channel();
        let (_watching, mut watched) =
            start_watching(&[&OpenCodeAdapter], &dirs, requests).unwrap();
        let rescan = watched[0].paths();
        handle_batch(&mut conn, &mut watched, &rescan).unwrap();
        // Whatever the first index made the watcher report.
        std::thread::sleep(Duration::from_secs(3));
        while batches.try_recv().is_ok() {}

        store
            .writer()
            .execute(
                "UPDATE session_message SET data = replace(data, 'a web app', 'a web-app'), \
                 time_updated = time_updated + 1 WHERE id = 'msg_u03'",
                [],
            )
            .unwrap();

        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let paths = loop {
            let wait = deadline.saturating_duration_since(std::time::Instant::now());
            match batches.recv_timeout(wait) {
                Ok(WriterRequest::Batch(paths)) if paths.iter().any(|p| watched[0].matches(p)) => {
                    break paths;
                }
                Ok(_) => {}
                Err(err) => panic!("the write to the database was never reported: {err}"),
            }
        };
        let changes = handle_batch(&mut conn, &mut watched, &paths).unwrap();
        assert_eq!(
            changes_as_strings(&changes),
            ["opencode ses_root_unpriced: updated"]
        );
    }

    #[test]
    fn watching_when_no_source_has_a_session_directory_is_an_error() {
        let temp = tempfile::TempDir::new().unwrap();
        let (requests, _batches) = std::sync::mpsc::channel();

        let err = match start_watching(
            &[&OmpAdapter, &ClaudeCodeAdapter],
            &UserDirs::at_home(temp.path()),
            requests,
        ) {
            Ok(_) => panic!("nothing to watch must be an error"),
            Err(err) => err,
        };

        assert!(err.to_string().contains("no selected Source"), "{err:#}");
    }
}
