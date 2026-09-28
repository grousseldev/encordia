//! The SQLite **Archive** (ADR 0003): opening the file, its schema and
//! versioning, the pure byte-level line storage the raw layer relies on,
//! and indexing one Source's sessions into it.

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use chrono::{DateTime, Utc};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use vibetrace_core::model::{Session, Usage};
use vibetrace_core::pricing::{CostResolution, PriceTable, resolve_cost, session_total_cost};
use vibetrace_core::source::{SessionFile, SourceAdapter, SourceError, relative_path_str};

/// Splits a session file's raw bytes into its lines (each without its
/// terminating `\n`; a `\r` right before it is kept, never stripped) and
/// the byte offset right after the last complete line.
///
/// The last line is included even when `content` does not end with `\n`
/// (a file caught mid-write): that line's bytes start at the returned
/// offset, which is how a later reader knows it may still grow. A
/// `content` that does end with `\n` has no extra empty last line: the
/// offset then equals `content.len()`.
pub fn split_lines(content: &[u8]) -> (Vec<Vec<u8>>, usize) {
    let mut lines = Vec::new();
    let mut offset = 0;
    let mut start = 0;
    for (i, &byte) in content.iter().enumerate() {
        if byte == b'\n' {
            lines.push(content[start..i].to_vec());
            start = i + 1;
            offset = start;
        }
    }
    if start < content.len() {
        lines.push(content[start..].to_vec());
    }
    (lines, offset)
}

/// Rebuilds a file's original bytes from its lines and offset, the exact
/// inverse of [`split_lines`].
pub fn join_lines(lines: &[Vec<u8>], offset: usize) -> Vec<u8> {
    let mut terminated = Vec::new();
    for line in lines {
        terminated.extend_from_slice(line);
        terminated.push(b'\n');
    }
    if offset == terminated.len() {
        // Every line, including the last, was `\n`-terminated in the
        // original content.
        terminated
    } else {
        // The last line had no terminating `\n` in the original content:
        // drop the one we added for it above.
        terminated.pop();
        terminated
    }
}

/// The Archive's schema version this build of vibetrace understands
/// (`PRAGMA user_version`). Bumped only by a migration, which does not
/// exist yet (no `index --rebuild`, ADR 0003 / spec #26).
const SCHEMA_VERSION: i64 = 1;

/// How long a writer or reader waits for SQLite's lock before giving up,
/// so a concurrent reader and the writer thread never fail outright on a
/// short overlap. Only one write connection exists at a time, owned by
/// the writer thread (`index`, `index --watch` and `serve` all spawn
/// one, never two at once).
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

/// Opens `path` as a vibetrace Archive, creating it and its schema on
/// first use.
///
/// Every open sets WAL mode and [`BUSY_TIMEOUT`]. `PRAGMA user_version`
/// records the schema version: 0 (a brand new, empty file) gets the
/// schema created and the version set to [`SCHEMA_VERSION`]; already at
/// [`SCHEMA_VERSION`] is used as is; any other version is a hard error
/// naming the file and both versions, instead of reading or writing a
/// file this build cannot understand.
pub fn open(path: &Path) -> Result<Connection> {
    let conn =
        Connection::open(path).with_context(|| format!("opening archive {}", path.display()))?;
    conn.pragma_update(None, "journal_mode", "WAL")
        .with_context(|| format!("enabling WAL mode on {}", path.display()))?;
    conn.busy_timeout(BUSY_TIMEOUT)
        .with_context(|| format!("setting the busy timeout on {}", path.display()))?;

    let version: i64 = conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .with_context(|| format!("reading the schema version of {}", path.display()))?;
    match version {
        0 => {
            conn.execute_batch(SCHEMA_SQL)
                .with_context(|| format!("creating the archive schema in {}", path.display()))?;
            conn.pragma_update(None, "user_version", SCHEMA_VERSION)
                .with_context(|| format!("recording the schema version in {}", path.display()))?;
        }
        version if version == SCHEMA_VERSION => {}
        other => bail!(
            "{} was written by an incompatible vibetrace version (schema version {other}, \
             this vibetrace expects version {SCHEMA_VERSION})",
            path.display()
        ),
    }
    Ok(conn)
}

/// The Archive schema (ADR 0003): a raw layer holding every archived
/// session's raw lines byte for byte (the source of truth, never
/// dropped), and a derived layer mirroring today's model (`sessions`,
/// `agents`, `tool_calls`, `parse_issues`), rebuildable from the raw
/// layer alone. Every table is keyed by `source` (`SourceAdapter::name()`)
/// and `session_id`, since a session's identity survives its main file
/// moving. Timestamps are stored as RFC 3339 text; absent values as
/// `NULL`. Foreign keys document the relationships but are not enforced
/// (`PRAGMA foreign_keys` stays off, SQLite's default): the writer
/// thread is the Archive's only writer and writes sequentially, and
/// enforcement is not needed yet.
const SCHEMA_SQL: &str = "
CREATE TABLE raw_sessions (
    source TEXT NOT NULL,
    session_id TEXT NOT NULL,
    main_file_path TEXT NOT NULL,
    PRIMARY KEY (source, session_id)
);

CREATE TABLE raw_files (
    source TEXT NOT NULL,
    session_id TEXT NOT NULL,
    relative_path TEXT NOT NULL,
    size INTEGER NOT NULL,
    mtime_ns INTEGER NOT NULL,
    offset INTEGER NOT NULL,
    PRIMARY KEY (source, session_id, relative_path),
    FOREIGN KEY (source, session_id) REFERENCES raw_sessions (source, session_id)
);

CREATE TABLE raw_lines (
    source TEXT NOT NULL,
    session_id TEXT NOT NULL,
    relative_path TEXT NOT NULL,
    line_number INTEGER NOT NULL,
    content BLOB NOT NULL,
    PRIMARY KEY (source, session_id, relative_path, line_number),
    FOREIGN KEY (source, session_id, relative_path)
        REFERENCES raw_files (source, session_id, relative_path)
);

CREATE TABLE sessions (
    source TEXT NOT NULL,
    session_id TEXT NOT NULL,
    cwd TEXT,
    PRIMARY KEY (source, session_id)
);

CREATE TABLE agents (
    source TEXT NOT NULL,
    session_id TEXT NOT NULL,
    position INTEGER NOT NULL,
    id TEXT NOT NULL,
    parent_id TEXT,
    spawned_by_tool_call TEXT,
    agent_type TEXT,
    description TEXT,
    model TEXT,
    provider TEXT,
    started_at TEXT,
    ended_at TEXT,
    llm_calls INTEGER NOT NULL,
    usage_input INTEGER NOT NULL,
    usage_output INTEGER NOT NULL,
    usage_cache_read INTEGER NOT NULL,
    usage_cache_write INTEGER NOT NULL,
    recorded_cost REAL,
    PRIMARY KEY (source, session_id, id),
    FOREIGN KEY (source, session_id) REFERENCES sessions (source, session_id)
);

CREATE TABLE tool_calls (
    source TEXT NOT NULL,
    session_id TEXT NOT NULL,
    agent_id TEXT NOT NULL,
    position INTEGER NOT NULL,
    tool_call_id TEXT NOT NULL,
    name TEXT NOT NULL,
    is_error INTEGER NOT NULL,
    started_at TEXT,
    PRIMARY KEY (source, session_id, agent_id, position),
    FOREIGN KEY (source, session_id, agent_id) REFERENCES agents (source, session_id, id)
);

CREATE TABLE parse_issues (
    source TEXT NOT NULL,
    session_id TEXT NOT NULL,
    position INTEGER NOT NULL,
    file TEXT NOT NULL,
    line INTEGER NOT NULL,
    message TEXT NOT NULL,
    PRIMARY KEY (source, session_id, position),
    FOREIGN KEY (source, session_id) REFERENCES sessions (source, session_id)
);
";

/// Outcome of indexing every session [`SourceAdapter::discover`] finds
/// under a root: how many were new, updated, unchanged, or skipped.
/// Skipped means: warned on stderr, nothing written for that session, the
/// run went on to the next one (spec #26).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct IndexCounts {
    pub new: u32,
    pub updated: u32,
    pub unchanged: u32,
    pub skipped: u32,
}

/// A two-variant outcome for one session written to the Archive: `New`
/// for a session archived for the first time, `Updated` for one already
/// archived that changed. Unchanged and skipped sessions produce no
/// [`SessionChange`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionChangeKind {
    New,
    Updated,
}

impl fmt::Display for SessionChangeKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SessionChangeKind::New => write!(f, "new"),
            SessionChangeKind::Updated => write!(f, "updated"),
        }
    }
}

/// One session just added to or updated in the Archive: its Source name
/// ([`SourceAdapter::name`]), its full session id, and whether it was
/// new or updated. Returned by [`index_source`] next to [`IndexCounts`];
/// this is what the writer thread (`crate::writer`) sends as it writes,
/// what `index --watch` prints, and what `serve` publishes as a
/// `session-change` SSE event. Displayed as `<source> <session id>: <kind>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionChange {
    pub source: String,
    pub session_id: String,
    pub kind: SessionChangeKind,
}

impl fmt::Display for SessionChange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}: {}", self.source, self.session_id, self.kind)
    }
}

/// A session file's stats, either as recorded in `raw_files` or as freshly
/// `stat`ed on disk: everything [`decide_change`] needs to tell an
/// unchanged file from a changed one.
#[derive(Debug, Clone, PartialEq, Eq)]
struct FileStat {
    relative_path: String,
    size: i64,
    mtime_ns: i64,
}

/// Whether a session must be read and re-parsed, decided by
/// [`decide_change`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Change {
    New,
    Updated,
    Unchanged,
}

/// Pure decision (ticket #29): whether a session is new, updated or
/// unchanged, from the archived file stats (`None` when no `raw_sessions`
/// row matches this main file path yet) and the file stats found on disk
/// right now.
///
/// Not archived → [`Change::New`]. Otherwise: any on-disk file missing
/// from the archive, or archived with a different size or modification
/// time, → [`Change::Updated`]. A file present only in the archive
/// (deleted on disk since) is not by itself a change: it stays archived,
/// untouched. Everything else → [`Change::Unchanged`], and the session is
/// not read.
fn decide_change(archived: Option<&[FileStat]>, on_disk: &[FileStat]) -> Change {
    let Some(archived) = archived else {
        return Change::New;
    };
    let changed = on_disk.iter().any(|file| {
        !archived.iter().any(|a| {
            a.relative_path == file.relative_path
                && a.size == file.size
                && a.mtime_ns == file.mtime_ns
        })
    });
    if changed {
        Change::Updated
    } else {
        Change::Unchanged
    }
}

/// A modification time as nanoseconds since the Unix epoch, `raw_files`'
/// own unit. A `mtime` before the epoch (a clock oddity, or a copied file
/// with a bogus timestamp) still yields a comparable, negative value
/// instead of panicking.
fn mtime_ns(mtime: SystemTime) -> i64 {
    match mtime.duration_since(UNIX_EPOCH) {
        Ok(since_epoch) => since_epoch.as_nanos() as i64,
        Err(before_epoch) => -(before_epoch.duration().as_nanos() as i64),
    }
}

/// `stat`s every file of a session, relative to `base` (the main file's
/// parent directory). Any listing or `stat` failure aborts the whole
/// session (the caller counts it skipped): a half-known set of file stats
/// would make [`decide_change`] unreliable. The error names the file that
/// failed, so the skip warning points at it rather than at the main file.
fn stat_on_disk_files(paths: &[PathBuf], base: &Path) -> Result<Vec<FileStat>, SourceError> {
    paths
        .iter()
        .map(|path| {
            let io_error = |source| SourceError::Io {
                path: path.clone(),
                source,
            };
            let meta = fs::metadata(path).map_err(io_error)?;
            Ok(FileStat {
                relative_path: relative_path_str(path, base),
                size: meta.len() as i64,
                mtime_ns: mtime_ns(meta.modified().map_err(io_error)?),
            })
        })
        .collect()
}

/// The archived files' stats of the session whose `raw_sessions` row has
/// this exact main file path, or `None` when no such session is archived.
/// Looking a session up by its main file path first, before anything is
/// read or parsed, is what lets an unchanged session be skipped without
/// reading it.
fn archived_files_by_main_path(
    conn: &Connection,
    source: &str,
    main_file_path: &str,
) -> Result<Option<Vec<FileStat>>> {
    let session_id: Option<String> = conn
        .query_row(
            "SELECT session_id FROM raw_sessions WHERE source = ?1 AND main_file_path = ?2",
            params![source, main_file_path],
            |row| row.get(0),
        )
        .optional()
        .context("looking up the archived session by its main file path")?;
    let Some(session_id) = session_id else {
        return Ok(None);
    };
    let files = archived_file_stats(conn, source, &session_id)?;
    Ok(Some(files))
}

/// Every archived file's stats for one session, in no particular order
/// (only [`decide_change`] reads this, which does not care about order).
fn archived_file_stats(conn: &Connection, source: &str, session_id: &str) -> Result<Vec<FileStat>> {
    let mut stmt = conn
        .prepare(
            "SELECT relative_path, size, mtime_ns FROM raw_files \
             WHERE source = ?1 AND session_id = ?2",
        )
        .context("preparing the archived file stats query")?;
    stmt.query_map(params![source, session_id], |row| {
        Ok(FileStat {
            relative_path: row.get(0)?,
            size: row.get(1)?,
            mtime_ns: row.get(2)?,
        })
    })
    .context("querying the archived file stats")?
    .collect::<rusqlite::Result<Vec<_>>>()
    .context("reading the archived file stats")
}

/// Whether some session of this Source is already archived under this id,
/// whatever its main file path: tells a session that changed folder
/// (`updated`) apart from a genuinely new one.
fn session_exists(conn: &Connection, source: &str, session_id: &str) -> Result<bool> {
    let found: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM raw_sessions WHERE source = ?1 AND session_id = ?2",
            params![source, session_id],
            |row| row.get(0),
        )
        .optional()
        .context("checking whether the session id is already archived")?;
    Ok(found.is_some())
}

/// Indexes an already-discovered list of session main files
/// ([`SourceAdapter::discover`]) into `conn`: the indexing step of
/// [`index_source`], on its own so a batch during watching can treat a
/// discovery failure (e.g. the root was deleted) as a warning instead of
/// the error [`index_source`] returns for plain `index`.
pub fn index_main_paths(
    conn: &mut Connection,
    adapter: &dyn SourceAdapter,
    main_paths: &[PathBuf],
) -> Result<(IndexCounts, Vec<SessionChange>)> {
    let mut counts = IndexCounts::default();
    let mut changes = Vec::new();
    for main_path in main_paths {
        index_one_session(conn, adapter, main_path, &mut counts, &mut changes)?;
    }
    Ok((counts, changes))
}

/// Indexes every session [`SourceAdapter::discover`] finds under `root`
/// into an already-open Archive: how many were new, updated, unchanged
/// or skipped, and the list of Session changes (one per session
/// written, new or updated).
pub fn index_source(
    conn: &mut Connection,
    adapter: &dyn SourceAdapter,
    root: &Path,
) -> Result<(IndexCounts, Vec<SessionChange>)> {
    let main_paths = adapter.discover(root).with_context(|| {
        format!(
            "scanning {} sessions under {}",
            adapter.name(),
            root.display()
        )
    })?;
    index_main_paths(conn, adapter, &main_paths)
}

/// Indexes one session: `stat`s its files, decides whether it changed,
/// and, if so, reads it, writes its raw lines and rebuilds its derived
/// rows in one transaction. A file that cannot be read, or a main file
/// that is not a session, is skipped: warned on stderr, counted, nothing
/// written, `Ok(())` so the run goes on to the next session. Only a
/// genuine Archive error (a failed SQL statement) is returned as `Err`.
fn index_one_session(
    conn: &mut Connection,
    adapter: &dyn SourceAdapter,
    main_path: &Path,
    counts: &mut IndexCounts,
    changes: &mut Vec<SessionChange>,
) -> Result<()> {
    let source = adapter.name();
    let base = main_path.parent().unwrap_or_else(|| Path::new(""));

    let paths = match adapter.session_files(main_path) {
        Ok(paths) => paths,
        Err(err) => return skip(counts, main_path, &err),
    };
    let on_disk = match stat_on_disk_files(&paths, base) {
        Ok(stats) => stats,
        Err(err) => return skip(counts, main_path, &err),
    };

    let main_file_path = main_path.to_string_lossy().into_owned();
    let archived = archived_files_by_main_path(conn, source, &main_file_path)?;
    let change = decide_change(archived.as_deref(), &on_disk);
    if change == Change::Unchanged {
        counts.unchanged += 1;
        return Ok(());
    }

    // New or updated: read every file once, and parse it to learn the
    // session id (the archive is keyed by id, not by main file path).
    let mut files = Vec::with_capacity(paths.len());
    for path in &paths {
        match fs::read(path) {
            Ok(content) => files.push(SessionFile {
                relative_path: relative_path_str(path, base),
                content,
            }),
            Err(source) => {
                let err = SourceError::Io {
                    path: path.clone(),
                    source,
                };
                return skip(counts, main_path, &err);
            }
        }
    }
    let session = match adapter.parse_session(&files) {
        Ok(session) => session,
        Err(SourceError::NotASession(_)) => return skip(counts, main_path, &"not a session"),
        Err(err) => return skip(counts, main_path, &err),
    };
    let session_id = session.id.clone();
    // New under this main file path, but maybe already archived under
    // another one (the session's folder moved): that counts as updated.
    let is_new = change == Change::New && !session_exists(conn, source, &session_id)?;

    let tx = conn
        .transaction()
        .context("starting the session's transaction")?;
    tx.execute(
        "INSERT INTO raw_sessions (source, session_id, main_file_path) VALUES (?1, ?2, ?3)
         ON CONFLICT (source, session_id) DO UPDATE SET main_file_path = excluded.main_file_path",
        params![source, session_id, main_file_path],
    )
    .context("upserting the raw session")?;
    for (stat, file) in on_disk.iter().zip(&files) {
        write_raw_file(
            &tx,
            source,
            &session_id,
            &stat.relative_path,
            &file.content,
            stat.mtime_ns,
        )?;
    }
    rebuild_derived(&tx, adapter, source, &session_id)?;
    tx.commit()
        .context("committing the session's transaction")?;

    let kind = if is_new {
        counts.new += 1;
        SessionChangeKind::New
    } else {
        counts.updated += 1;
        SessionChangeKind::Updated
    };
    changes.push(SessionChange {
        source: source.to_string(),
        session_id,
        kind,
    });
    Ok(())
}

/// Prints a `warning:` line naming `main_path` and `reason` on stderr
/// (`eprintln!`, not `tracing`, so it always shows: same choice as the
/// price table), counts the session skipped, and returns `Ok(())` so
/// indexing goes on to the next session.
fn skip(counts: &mut IndexCounts, main_path: &Path, reason: &dyn std::fmt::Display) -> Result<()> {
    eprintln!("warning: skipping {}: {reason}", main_path.display());
    counts.skipped += 1;
    Ok(())
}

/// Replaces one file's archived raw lines and its `raw_files` row: the
/// file present on disk always wins over what was archived before.
///
/// An already-archived file first gets a safety check (ticket #35),
/// against `content` as already read from disk (no extra read here): it
/// must be at least `raw_files.offset` bytes long, and, when at least
/// one complete line is archived, the bytes right before `offset` must
/// be exactly that last complete line followed by `\n`. When it holds,
/// only the bytes from `offset` onward are split into lines and
/// appended — the common case of a Source appending to a growing
/// transcript, and the reason re-indexing a long-running session stays
/// cheap. Anything else (not archived yet, shorter, or a mismatch)
/// falls back to [`rewrite_raw_file`].
fn write_raw_file(
    tx: &Transaction,
    source: &str,
    session_id: &str,
    relative_path: &str,
    content: &[u8],
    mtime_ns: i64,
) -> Result<()> {
    if let Some(archived) = archived_file(tx, source, session_id, relative_path)? {
        let last_line = last_complete_archived_line(
            tx,
            source,
            session_id,
            relative_path,
            archived.complete_lines,
        )?;
        if can_append(content, archived.offset as usize, last_line.as_deref()) {
            return append_raw_file(
                tx,
                source,
                session_id,
                relative_path,
                content,
                mtime_ns,
                &archived,
            );
        }
    }

    rewrite_raw_file(tx, source, session_id, relative_path, content, mtime_ns)
}

/// What the Archive already holds for one file, as the append needs it:
/// its `raw_files` size and offset, and how many of its archived lines
/// are complete.
struct ArchivedFile {
    size: i64,
    offset: i64,
    /// Every archived line, minus the last one when it was still partial
    /// (`size > offset`, [`split_lines`]'s own way of flagging a file
    /// caught mid-write).
    complete_lines: i64,
}

/// The file's [`ArchivedFile`], or `None` when it has no `raw_files` row
/// yet (never archived for this session).
fn archived_file(
    tx: &Transaction,
    source: &str,
    session_id: &str,
    relative_path: &str,
) -> Result<Option<ArchivedFile>> {
    let row = tx
        .query_row(
            "SELECT size, offset FROM raw_files \
             WHERE source = ?1 AND session_id = ?2 AND relative_path = ?3",
            params![source, session_id, relative_path],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)),
        )
        .optional()
        .context("looking up the file's previous raw_files row")?;
    let Some((size, offset)) = row else {
        return Ok(None);
    };
    let total: i64 = tx
        .query_row(
            "SELECT COUNT(*) FROM raw_lines \
             WHERE source = ?1 AND session_id = ?2 AND relative_path = ?3",
            params![source, session_id, relative_path],
            |row| row.get(0),
        )
        .context("counting the file's archived lines")?;
    let complete_lines = if size > offset { total - 1 } else { total };
    Ok(Some(ArchivedFile {
        size,
        offset,
        complete_lines,
    }))
}

/// The archived content of one file's last complete line, or `None` when
/// no complete line is archived yet (`complete_lines` is 0).
fn last_complete_archived_line(
    tx: &Transaction,
    source: &str,
    session_id: &str,
    relative_path: &str,
    complete_lines: i64,
) -> Result<Option<Vec<u8>>> {
    if complete_lines < 1 {
        return Ok(None);
    }
    tx.query_row(
        "SELECT content FROM raw_lines \
         WHERE source = ?1 AND session_id = ?2 AND relative_path = ?3 AND line_number = ?4",
        params![source, session_id, relative_path, complete_lines],
        |row| row.get(0),
    )
    .optional()
    .context("reading the last complete archived line")
}

/// Whether `content` (the file's current bytes, already read from disk)
/// can be appended to instead of rewritten whole: at least `offset`
/// bytes long, and, when `last_line` is `Some`, the bytes right before
/// `offset` are exactly that line followed by `\n`.
fn can_append(content: &[u8], offset: usize, last_line: Option<&[u8]>) -> bool {
    if content.len() < offset {
        return false;
    }
    match last_line {
        None => true,
        Some(line) => {
            let needed = line.len() + 1;
            offset >= needed
                && &content[offset - needed..offset - 1] == line
                && content[offset - 1] == b'\n'
        }
    }
}

/// The append-only fast path (ticket #35): drops the stale partial last
/// line (if the file had one, `archived.size > archived.offset`), splits
/// the bytes from `archived.offset` onward into fresh lines numbered
/// right after the last complete one, and updates the file's
/// `raw_files` row (size, modification time, and the new offset:
/// `archived.offset` plus the offset [`split_lines`] found within the
/// appended bytes) in place.
fn append_raw_file(
    tx: &Transaction,
    source: &str,
    session_id: &str,
    relative_path: &str,
    content: &[u8],
    mtime_ns: i64,
    archived: &ArchivedFile,
) -> Result<()> {
    let complete_lines = archived.complete_lines;
    if archived.size > archived.offset {
        tx.execute(
            "DELETE FROM raw_lines \
             WHERE source = ?1 AND session_id = ?2 AND relative_path = ?3 AND line_number = ?4",
            params![source, session_id, relative_path, complete_lines + 1],
        )
        .context("dropping the stale partial last line")?;
    }
    let (new_lines, local_offset) = split_lines(&content[archived.offset as usize..]);
    let new_offset = archived.offset + local_offset as i64;
    for (index, line) in new_lines.iter().enumerate() {
        tx.execute(
            "INSERT INTO raw_lines (source, session_id, relative_path, line_number, content)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                source,
                session_id,
                relative_path,
                complete_lines + 1 + index as i64,
                line
            ],
        )
        .context("inserting an appended raw line")?;
    }
    tx.execute(
        "UPDATE raw_files SET size = ?1, mtime_ns = ?2, offset = ?3 \
         WHERE source = ?4 AND session_id = ?5 AND relative_path = ?6",
        params![
            content.len() as i64,
            mtime_ns,
            new_offset,
            source,
            session_id,
            relative_path
        ],
    )
    .context("updating the raw file's offset")?;
    Ok(())
}

/// Full rewrite fallback: deletes every archived line for this file and
/// reinserts all of `content`'s lines from scratch. Used for a file not
/// archived yet, and for an archived one whose safety check
/// ([`can_append`]) fails.
fn rewrite_raw_file(
    tx: &Transaction,
    source: &str,
    session_id: &str,
    relative_path: &str,
    content: &[u8],
    mtime_ns: i64,
) -> Result<()> {
    let (lines, offset) = split_lines(content);
    tx.execute(
        "DELETE FROM raw_lines WHERE source = ?1 AND session_id = ?2 AND relative_path = ?3",
        params![source, session_id, relative_path],
    )
    .context("clearing the file's previous raw lines")?;
    tx.execute(
        "INSERT INTO raw_files (source, session_id, relative_path, size, mtime_ns, offset)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT (source, session_id, relative_path)
         DO UPDATE SET size = excluded.size, mtime_ns = excluded.mtime_ns, offset = excluded.offset",
        params![
            source,
            session_id,
            relative_path,
            content.len() as i64,
            mtime_ns,
            offset as i64
        ],
    )
    .context("upserting the raw file")?;
    for (index, line) in lines.iter().enumerate() {
        tx.execute(
            "INSERT INTO raw_lines (source, session_id, relative_path, line_number, content)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![source, session_id, relative_path, (index + 1) as i64, line],
        )
        .context("inserting a raw line")?;
    }
    Ok(())
}

/// Reads every file the raw layer holds for one session back into
/// `SessionFile`s, main file first (from `raw_sessions.main_file_path`),
/// exactly [`SourceAdapter::parse_session`]'s contract. This is what makes
/// the ADR 0003 invariant possible: the derived tables are a pure
/// function of the raw layer, never of the files on disk.
fn read_archived_files(
    conn: &Connection,
    source: &str,
    session_id: &str,
) -> Result<Vec<SessionFile>> {
    let main_file_path: String = conn
        .query_row(
            "SELECT main_file_path FROM raw_sessions WHERE source = ?1 AND session_id = ?2",
            params![source, session_id],
            |row| row.get(0),
        )
        .context("reading the session's main file path")?;
    let main_relative = Path::new(&main_file_path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or(main_file_path);

    let mut stmt = conn
        .prepare(
            "SELECT relative_path, offset FROM raw_files WHERE source = ?1 AND session_id = ?2",
        )
        .context("preparing the archived files query")?;
    let mut rows: Vec<(String, i64)> = stmt
        .query_map(params![source, session_id], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .context("querying the archived files")?
        .collect::<rusqlite::Result<_>>()
        .context("reading the archived files")?;
    if let Some(position) = rows
        .iter()
        .position(|(relative_path, _)| *relative_path == main_relative)
    {
        let main_row = rows.remove(position);
        rows.insert(0, main_row);
    }

    let mut files = Vec::with_capacity(rows.len());
    for (relative_path, offset) in rows {
        let mut line_stmt = conn
            .prepare(
                "SELECT content FROM raw_lines
                 WHERE source = ?1 AND session_id = ?2 AND relative_path = ?3
                 ORDER BY line_number",
            )
            .context("preparing the raw lines query")?;
        let lines: Vec<Vec<u8>> = line_stmt
            .query_map(params![source, session_id, relative_path], |row| row.get(0))
            .context("querying the raw lines")?
            .collect::<rusqlite::Result<_>>()
            .context("reading the raw lines")?;
        files.push(SessionFile {
            content: join_lines(&lines, offset as usize),
            relative_path,
        });
    }
    Ok(files)
}

/// Deletes one session's derived rows and rebuilds them from its raw
/// layer alone (never from the files on disk): the ADR 0003 promise that
/// the derived tables can be dropped and rebuilt from the Archive.
fn rebuild_derived(
    tx: &Transaction,
    adapter: &dyn SourceAdapter,
    source: &str,
    session_id: &str,
) -> Result<()> {
    let files = read_archived_files(tx, source, session_id)?;
    let session = adapter
        .parse_session(&files)
        .with_context(|| format!("re-parsing archived session {source}/{session_id}"))?;

    for table in ["parse_issues", "tool_calls", "agents", "sessions"] {
        tx.execute(
            &format!("DELETE FROM {table} WHERE source = ?1 AND session_id = ?2"),
            params![source, session_id],
        )
        .with_context(|| format!("clearing the previous {table} rows"))?;
    }

    tx.execute(
        "INSERT INTO sessions (source, session_id, cwd) VALUES (?1, ?2, ?3)",
        params![source, session_id, session.cwd],
    )
    .context("inserting the derived session row")?;

    for (position, agent) in session.agents.iter().enumerate() {
        tx.execute(
            "INSERT INTO agents (
                 source, session_id, position, id, parent_id, spawned_by_tool_call,
                 agent_type, description, model, provider, started_at, ended_at,
                 llm_calls, usage_input, usage_output, usage_cache_read, usage_cache_write,
                 recorded_cost
             ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18)",
            params![
                source,
                session_id,
                position as i64,
                agent.id,
                agent.parent_id,
                agent.spawned_by_tool_call,
                agent.agent_type,
                agent.description,
                agent.model,
                agent.provider,
                agent.started_at.map(|t| t.to_rfc3339()),
                agent.ended_at.map(|t| t.to_rfc3339()),
                agent.llm_calls,
                agent.usage.input as i64,
                agent.usage.output as i64,
                agent.usage.cache_read as i64,
                agent.usage.cache_write as i64,
                agent.recorded_cost,
            ],
        )
        .context("inserting a derived agent row")?;

        for (position, tool_call) in agent.tool_calls.iter().enumerate() {
            tx.execute(
                "INSERT INTO tool_calls (
                     source, session_id, agent_id, position, tool_call_id, name, is_error, started_at
                 ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
                params![
                    source,
                    session_id,
                    agent.id,
                    position as i64,
                    tool_call.id,
                    tool_call.name,
                    tool_call.is_error,
                    tool_call.started_at.map(|t| t.to_rfc3339()),
                ],
            )
            .context("inserting a derived tool call row")?;
        }
    }

    for (position, issue) in session.issues.iter().enumerate() {
        tx.execute(
            "INSERT INTO parse_issues (source, session_id, position, file, line, message)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                source,
                session_id,
                position as i64,
                issue.file,
                issue.line as i64,
                issue.message
            ],
        )
        .context("inserting a derived parse issue row")?;
    }

    Ok(())
}

/// Read-only entry points on the Archive (spec #39 / ticket #42), usable
/// independently of HTTP: a session list, one archived session, and a
/// read-only counterpart of [`open`]. Called directly by the API router
/// (`crate::api`, ticket #43); `mod tests` below also exercises every
/// one of them.
mod reads {
    use super::*;

    /// Opens `path` as a read-only Archive connection: the same
    /// [`BUSY_TIMEOUT`] as [`open`], but never creates the file and never
    /// writes to it. `path` must already exist (the write connection
    /// creates it and its schema on first use). WAL mode (set by the
    /// writer's [`open`]) lets this connection read alongside it; each
    /// caller opens its own, no pool, no shared connection.
    pub fn open_read_only(path: &Path) -> Result<Connection> {
        let conn = Connection::open_with_flags(
            path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY
                | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX
                | rusqlite::OpenFlags::SQLITE_OPEN_URI,
        )
        .with_context(|| format!("opening archive {} read-only", path.display()))?;
        conn.busy_timeout(BUSY_TIMEOUT)
            .with_context(|| format!("setting the busy timeout on {}", path.display()))?;
        Ok(conn)
    }

    /// One row of [`list_sessions`]: a session summary built from the derived
    /// tables alone (`sessions`, `agents`, `parse_issues`), no full parse.
    #[derive(Debug, Clone, PartialEq)]
    pub struct SessionSummary {
        /// [`SourceAdapter::name`] of the session's Source.
        pub source: String,
        pub session_id: String,
        pub cwd: Option<String>,
        /// Earliest agent `started_at`, `None` when no agent has one.
        pub started_at: Option<DateTime<Utc>>,
        /// Latest agent `ended_at`, `None` when no agent has one.
        pub ended_at: Option<DateTime<Utc>>,
        /// The main agent's model (the agent with no `parent_id`); `None` when
        /// the session has no agent, or its main agent has no model.
        pub main_agent_model: Option<String>,
        pub agent_count: u32,
        /// Sum of every agent's `llm_calls`.
        pub llm_calls: u32,
        /// Sum of every agent's usage.
        pub usage: Usage,
        /// Every agent's cost, resolved from its row and combined by the core
        /// session total rule (ADR 0002).
        pub total_cost: CostResolution,
        pub parse_issue_count: u32,
    }

    /// Every archived session's summary (spec #39), sorted by `started_at`
    /// descending, sessions with no start last, ties broken by Source then
    /// session id (so the order is deterministic). Built from the derived
    /// tables only (`sessions`, `agents`, `parse_issues`): no full parse, and
    /// in one read transaction, so every row comes from the same snapshot
    /// even while the writer thread commits. A session with no agent still
    /// gets a row (nulls, zero counts, an unknown total cost).
    pub fn list_sessions(
        conn: &Connection,
        prices: Option<&PriceTable>,
    ) -> Result<Vec<SessionSummary>> {
        // Several SELECTs below: without a transaction each one would see
        // its own snapshot. Only reads here, so the implicit rollback on
        // drop is harmless.
        let tx = conn
            .unchecked_transaction()
            .context("starting the read transaction")?;
        let mut stmt = tx
            .prepare("SELECT source, session_id, cwd FROM sessions")
            .context("preparing the sessions query")?;
        let sessions: Vec<(String, String, Option<String>)> = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .context("querying the sessions")?
            .collect::<rusqlite::Result<_>>()
            .context("reading the sessions")?;

        let mut summaries = Vec::with_capacity(sessions.len());
        for (source, session_id, cwd) in sessions {
            let agents = summary_agent_rows(&tx, &source, &session_id)?;
            let parse_issue_count = count_parse_issues(&tx, &source, &session_id)?;
            summaries.push(build_session_summary(
                source,
                session_id,
                cwd,
                agents,
                parse_issue_count,
                prices,
            )?);
        }

        summaries.sort_by(|a, b| {
            // `Option<DateTime<Utc>>`'s default order puts `None` before every
            // `Some` and orders two `Some`s oldest first; `.reverse()` flips
            // that at once: newest first, `None` last. Same trick as
            // `Session::children_of` (vibetrace-core).
            a.started_at
                .cmp(&b.started_at)
                .reverse()
                .then_with(|| a.source.cmp(&b.source))
                .then_with(|| a.session_id.cmp(&b.session_id))
        });
        Ok(summaries)
    }

    /// One `agents` row, as [`list_sessions`] needs it: just enough to resolve
    /// the agent's cost and fold it into the session summary, no full `Agent`.
    struct RawAgentRow {
        parent_id: Option<String>,
        model: Option<String>,
        provider: Option<String>,
        started_at: Option<String>,
        ended_at: Option<String>,
        llm_calls: u32,
        usage: Usage,
        recorded_cost: Option<f64>,
    }

    fn summary_agent_rows(
        conn: &Connection,
        source: &str,
        session_id: &str,
    ) -> Result<Vec<RawAgentRow>> {
        let mut stmt = conn
            .prepare(
                "SELECT parent_id, model, provider, started_at, ended_at, llm_calls, \
             usage_input, usage_output, usage_cache_read, usage_cache_write, recorded_cost \
             FROM agents WHERE source = ?1 AND session_id = ?2",
            )
            .context("preparing the agents query")?;
        stmt.query_map(params![source, session_id], |row| {
            Ok(RawAgentRow {
                parent_id: row.get(0)?,
                model: row.get(1)?,
                provider: row.get(2)?,
                started_at: row.get(3)?,
                ended_at: row.get(4)?,
                llm_calls: row.get::<_, i64>(5)? as u32,
                usage: Usage {
                    input: row.get::<_, i64>(6)? as u64,
                    output: row.get::<_, i64>(7)? as u64,
                    cache_read: row.get::<_, i64>(8)? as u64,
                    cache_write: row.get::<_, i64>(9)? as u64,
                },
                recorded_cost: row.get(10)?,
            })
        })
        .context("querying the agents")?
        .collect::<rusqlite::Result<_>>()
        .context("reading the agents")
    }

    fn count_parse_issues(conn: &Connection, source: &str, session_id: &str) -> Result<u32> {
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM parse_issues WHERE source = ?1 AND session_id = ?2",
                params![source, session_id],
                |row| row.get(0),
            )
            .context("counting parse issues")?;
        Ok(count as u32)
    }

    /// Parses one `agents.started_at`/`ended_at` column back into a
    /// `DateTime<Utc>` (stored as RFC 3339 text by [`rebuild_derived`]).
    fn parse_timestamp(value: Option<&str>) -> Result<Option<DateTime<Utc>>> {
        value
            .map(|text| {
                DateTime::parse_from_rfc3339(text)
                    .map(|dt| dt.with_timezone(&Utc))
                    .with_context(|| format!("parsing timestamp {text:?}"))
            })
            .transpose()
    }

    fn build_session_summary(
        source: String,
        session_id: String,
        cwd: Option<String>,
        agents: Vec<RawAgentRow>,
        parse_issue_count: u32,
        prices: Option<&PriceTable>,
    ) -> Result<SessionSummary> {
        let main_agent_model = agents
            .iter()
            .find(|a| a.parent_id.is_none())
            .and_then(|a| a.model.clone());

        let mut started_at: Option<DateTime<Utc>> = None;
        let mut ended_at: Option<DateTime<Utc>> = None;
        let mut llm_calls: u32 = 0;
        let mut usage = Usage::default();
        let mut resolutions = Vec::with_capacity(agents.len());

        for agent in &agents {
            if let Some(ts) = parse_timestamp(agent.started_at.as_deref())? {
                started_at = Some(started_at.map_or(ts, |current| current.min(ts)));
            }
            if let Some(ts) = parse_timestamp(agent.ended_at.as_deref())? {
                ended_at = Some(ended_at.map_or(ts, |current| current.max(ts)));
            }
            llm_calls += agent.llm_calls;
            usage += agent.usage;
            resolutions.push(resolve_cost(
                agent.recorded_cost,
                agent.model.as_deref(),
                agent.provider.as_deref(),
                &agent.usage,
                prices,
            ));
        }

        Ok(SessionSummary {
            source,
            session_id,
            cwd,
            started_at,
            ended_at,
            main_agent_model,
            agent_count: agents.len() as u32,
            llm_calls,
            usage,
            total_cost: session_total_cost(&resolutions),
            parse_issue_count,
        })
    }

    /// Outcome of [`read_session`]: the session rebuilt from the raw layer and
    /// re-parsed, or [`SessionReadOutcome::NotArchived`] when no session with
    /// that Source and id is archived. Not archived is a distinct outcome, not
    /// an error, so a caller (the API router) maps it to `404` instead of
    /// `500`.
    #[derive(Debug, Clone, PartialEq)]
    pub enum SessionReadOutcome {
        Found(Session),
        NotArchived,
    }

    /// Reads one archived session in full: rebuilds its files from the raw
    /// layer (the existing raw read, main file first) and re-parses them with
    /// `adapter`'s [`SourceAdapter::parse_session`]. This is the read-side
    /// counterpart of [`rebuild_derived`], usable on its own: every raw read
    /// runs in one read transaction, so the files come from the same
    /// snapshot even while the writer thread commits.
    pub fn read_session(
        conn: &Connection,
        adapter: &dyn SourceAdapter,
        session_id: &str,
    ) -> Result<SessionReadOutcome> {
        let source = adapter.name();
        // Several SELECTs below (existence, files, each file's lines):
        // one transaction keeps them on one snapshot. Only reads here, so
        // the implicit rollback on drop is harmless.
        let tx = conn
            .unchecked_transaction()
            .context("starting the read transaction")?;
        if !session_exists(&tx, source, session_id)? {
            return Ok(SessionReadOutcome::NotArchived);
        }
        let files = read_archived_files(&tx, source, session_id)?;
        let session = adapter
            .parse_session(&files)
            .with_context(|| format!("re-parsing archived session {source}/{session_id}"))?;
        Ok(SessionReadOutcome::Found(session))
    }
}

pub use reads::{SessionReadOutcome, SessionSummary, list_sessions, open_read_only, read_session};

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use serde_json::json;
    use vibetrace_core::SourceAdapter;
    use vibetrace_core::claude_code::ClaudeCodeAdapter;
    use vibetrace_core::omp::OmpAdapter;
    use vibetrace_core::pricing::{CostResolution, PriceTable, resolve_cost, session_total_cost};
    use vibetrace_core::{Session, Usage};

    use super::*;

    #[test]
    fn empty_content_round_trips_to_no_lines() {
        let (lines, offset) = split_lines(b"");
        assert_eq!(lines, Vec::<Vec<u8>>::new());
        assert_eq!(offset, 0);
        assert_eq!(join_lines(&lines, offset), b"");
    }

    #[test]
    fn content_ending_with_newline_round_trips() {
        let content = b"first\nsecond\n";
        let (lines, offset) = split_lines(content);
        assert_eq!(lines, vec![b"first".to_vec(), b"second".to_vec()]);
        assert_eq!(offset, content.len());
        assert_eq!(join_lines(&lines, offset), content);
    }

    #[test]
    fn unterminated_last_line_round_trips() {
        let content = b"first\nsecond";
        let (lines, offset) = split_lines(content);
        assert_eq!(lines, vec![b"first".to_vec(), b"second".to_vec()]);
        assert_eq!(offset, 6); // right after "first\n", before "second"
        assert_eq!(join_lines(&lines, offset), content);
    }

    #[test]
    fn blank_lines_round_trip() {
        let content = b"\n\n";
        let (lines, offset) = split_lines(content);
        assert_eq!(lines, vec![Vec::<u8>::new(), Vec::<u8>::new()]);
        assert_eq!(offset, content.len());
        assert_eq!(join_lines(&lines, offset), content);
    }

    #[test]
    fn carriage_return_is_kept_verbatim() {
        let content = b"one\r\ntwo\r\n";
        let (lines, offset) = split_lines(content);
        assert_eq!(lines, vec![b"one\r".to_vec(), b"two\r".to_vec()]);
        assert_eq!(offset, content.len());
        assert_eq!(join_lines(&lines, offset), content);
    }

    #[test]
    fn invalid_utf8_line_round_trips_byte_for_byte() {
        let content: &[u8] = &[0xFF, 0xFE, b'\n', b'o', b'k'];
        let (lines, offset) = split_lines(content);
        assert_eq!(lines, vec![vec![0xFF, 0xFE], b"ok".to_vec()]);
        assert_eq!(offset, 3);
        assert_eq!(join_lines(&lines, offset), content);
    }

    // --- open(): a real file in a fresh `TempDir`, deleted with its WAL
    // companion files (-wal/-shm) when the test ends.

    fn table_names(conn: &Connection) -> Vec<String> {
        let mut stmt = conn
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
            .unwrap();
        stmt.query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }

    #[test]
    fn opening_a_fresh_archive_creates_the_schema_and_sets_the_version() {
        let temp = tempfile::TempDir::new().unwrap();
        let path = temp.path().join("archive.db");

        let conn = open(&path).unwrap();

        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        assert_eq!(
            table_names(&conn),
            vec![
                "agents",
                "parse_issues",
                "raw_files",
                "raw_lines",
                "raw_sessions",
                "sessions",
                "tool_calls",
            ]
        );
    }

    #[test]
    fn reopening_an_archive_at_the_current_version_leaves_it_as_is() {
        let temp = tempfile::TempDir::new().unwrap();
        let path = temp.path().join("archive.db");
        {
            let conn = open(&path).unwrap();
            conn.execute(
                "INSERT INTO raw_sessions (source, session_id, main_file_path) \
                 VALUES (?1, ?2, ?3)",
                rusqlite::params!["omp", "abc", "/sessions/abc.jsonl"],
            )
            .unwrap();
        }

        let conn = open(&path).unwrap();

        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        let main_file_path: String = conn
            .query_row(
                "SELECT main_file_path FROM raw_sessions WHERE source = ?1 AND session_id = ?2",
                rusqlite::params!["omp", "abc"],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(main_file_path, "/sessions/abc.jsonl");
    }

    #[test]
    fn opening_an_archive_at_an_incompatible_version_fails_naming_the_file_and_both_versions() {
        let temp = tempfile::TempDir::new().unwrap();
        let path = temp.path().join("archive.db");
        {
            let conn = Connection::open(&path).unwrap();
            conn.pragma_update(None, "user_version", 2).unwrap();
        }

        let error = open(&path).unwrap_err().to_string();
        assert!(error.contains(&path.display().to_string()), "{error}");
        assert!(error.contains('2'), "{error}");
        assert!(error.contains(&SCHEMA_VERSION.to_string()), "{error}");
    }

    #[test]
    fn opens_in_wal_mode_with_the_busy_timeout() {
        let temp = tempfile::TempDir::new().unwrap();
        let path = temp.path().join("archive.db");

        let conn = open(&path).unwrap();

        let journal_mode: String = conn
            .query_row("PRAGMA journal_mode", [], |row| row.get(0))
            .unwrap();
        assert_eq!(journal_mode.to_lowercase(), "wal");
        let busy_timeout_ms: i64 = conn
            .query_row("PRAGMA busy_timeout", [], |row| row.get(0))
            .unwrap();
        assert_eq!(busy_timeout_ms, BUSY_TIMEOUT.as_millis() as i64);
    }

    #[test]
    fn a_read_only_connection_reads_alongside_an_open_write_connection() {
        let temp = tempfile::TempDir::new().unwrap();
        let path = temp.path().join("archive.db");
        let write_conn = open(&path).unwrap();
        write_conn
            .execute(
                "INSERT INTO raw_sessions (source, session_id, main_file_path) \
                 VALUES (?1, ?2, ?3)",
                rusqlite::params!["omp", "abc", "/sessions/abc.jsonl"],
            )
            .unwrap();

        let read_conn = open_read_only(&path).unwrap();

        let main_file_path: String = read_conn
            .query_row(
                "SELECT main_file_path FROM raw_sessions WHERE source = ?1 AND session_id = ?2",
                rusqlite::params!["omp", "abc"],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(main_file_path, "/sessions/abc.jsonl");
        assert!(read_conn.execute("DELETE FROM raw_sessions", []).is_err());

        let busy_timeout_ms: i64 = read_conn
            .query_row("PRAGMA busy_timeout", [], |row| row.get(0))
            .unwrap();
        assert_eq!(busy_timeout_ms, BUSY_TIMEOUT.as_millis() as i64);
        drop(write_conn);
    }

    // --- decide_change: pure, no disk, no SQLite.

    fn file_stat(relative_path: &str, size: i64, mtime_ns: i64) -> FileStat {
        FileStat {
            relative_path: relative_path.to_string(),
            size,
            mtime_ns,
        }
    }

    #[test]
    fn a_session_not_archived_yet_is_new() {
        let on_disk = vec![file_stat("main.jsonl", 10, 100)];
        assert_eq!(decide_change(None, &on_disk), Change::New);
    }

    #[test]
    fn identical_files_and_stats_are_unchanged() {
        let files = vec![
            file_stat("main.jsonl", 10, 100),
            file_stat("sub.jsonl", 5, 200),
        ];
        assert_eq!(decide_change(Some(&files), &files), Change::Unchanged);
    }

    #[test]
    fn a_differing_size_is_updated() {
        let archived = vec![file_stat("main.jsonl", 10, 100)];
        let on_disk = vec![file_stat("main.jsonl", 11, 100)];
        assert_eq!(decide_change(Some(&archived), &on_disk), Change::Updated);
    }

    #[test]
    fn a_differing_modification_time_is_updated() {
        let archived = vec![file_stat("main.jsonl", 10, 100)];
        let on_disk = vec![file_stat("main.jsonl", 10, 200)];
        assert_eq!(decide_change(Some(&archived), &on_disk), Change::Updated);
    }

    #[test]
    fn a_new_file_on_disk_is_updated() {
        let archived = vec![file_stat("main.jsonl", 10, 100)];
        let on_disk = vec![
            file_stat("main.jsonl", 10, 100),
            file_stat("sub.jsonl", 5, 200),
        ];
        assert_eq!(decide_change(Some(&archived), &on_disk), Change::Updated);
    }

    #[test]
    fn a_file_only_in_the_archive_is_unchanged() {
        let archived = vec![
            file_stat("main.jsonl", 10, 100),
            file_stat("sub.jsonl", 5, 200),
        ];
        let on_disk = vec![file_stat("main.jsonl", 10, 100)];
        assert_eq!(decide_change(Some(&archived), &on_disk), Change::Unchanged);
    }

    // --- index_source: the 4 fixture sessions, in an in-memory Archive.

    fn fixture_root(sub: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("../../fixtures/{sub}"))
    }

    fn in_memory_archive() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(SCHEMA_SQL).unwrap();
        conn.pragma_update(None, "user_version", SCHEMA_VERSION)
            .unwrap();
        conn
    }

    fn index_fixtures(
        conn: &mut Connection,
    ) -> (
        (IndexCounts, Vec<SessionChange>),
        (IndexCounts, Vec<SessionChange>),
    ) {
        let omp = index_source(conn, &OmpAdapter, &fixture_root("omp/sessions")).unwrap();
        let claude_code = index_source(
            conn,
            &ClaudeCodeAdapter,
            &fixture_root("claude-code/projects"),
        )
        .unwrap();
        (omp, claude_code)
    }

    #[test]
    fn indexing_the_fixtures_reports_two_new_sessions_per_source() {
        let mut conn = in_memory_archive();

        let ((omp, omp_changes), (claude_code, claude_code_changes)) = index_fixtures(&mut conn);

        assert_eq!(
            omp,
            IndexCounts {
                new: 2,
                ..IndexCounts::default()
            }
        );
        assert_eq!(
            claude_code,
            IndexCounts {
                new: 2,
                ..IndexCounts::default()
            }
        );

        let mut changes: Vec<String> = omp_changes
            .iter()
            .chain(&claude_code_changes)
            .map(|change| change.to_string())
            .collect();
        changes.sort();
        let mut expected = vec![
            format!("claude-code {}: new", SYNTHETIC_SESSION_IDS[0]),
            format!("claude-code {}: new", REAL_ANONYMIZED_SESSION_IDS[0]),
            format!("omp {}: new", SYNTHETIC_SESSION_IDS[1]),
            format!("omp {}: new", REAL_ANONYMIZED_SESSION_IDS[1]),
        ];
        expected.sort();
        assert_eq!(changes, expected);
    }

    #[test]
    fn indexing_the_fixtures_a_second_time_reports_everything_unchanged() {
        let mut conn = in_memory_archive();
        index_fixtures(&mut conn);

        let ((omp, omp_changes), (claude_code, claude_code_changes)) = index_fixtures(&mut conn);

        assert_eq!(
            omp,
            IndexCounts {
                unchanged: 2,
                ..IndexCounts::default()
            }
        );
        assert_eq!(
            claude_code,
            IndexCounts {
                unchanged: 2,
                ..IndexCounts::default()
            }
        );
        assert!(omp_changes.is_empty());
        assert!(claude_code_changes.is_empty());
    }

    fn query_rows(
        conn: &Connection,
        sql: &str,
        params: impl rusqlite::Params,
        row_to_json: impl Fn(&rusqlite::Row) -> rusqlite::Result<serde_json::Value>,
    ) -> Vec<serde_json::Value> {
        let mut stmt = conn.prepare(sql).unwrap();
        stmt.query_map(params, row_to_json)
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap()
    }

    /// The two synthetic fixture sessions (small, hand-written): safe to
    /// snapshot their `tool_calls` rows in full.
    const SYNTHETIC_SESSION_IDS: [&str; 2] = [
        "0f6c2a4e-1111-4c2b-9d3e-5a6b7c8d9e0f", // claude-code demo-app
        "01a0d900-1a2b-7000-8000-0a0b0c0d0e0f", // omp omp-app
    ];

    /// The two real, anonymized fixture sessions: hundreds of tool calls
    /// each, so the snapshot only counts them per agent instead of
    /// listing every row (`tool_call_counts` below).
    const REAL_ANONYMIZED_SESSION_IDS: [&str; 2] = [
        "91dd56c7-56fb-47d4-a6d2-90c6871099f8", // claude-code real-session
        "01a0d931-8e47-76b9-bc48-30070a3bd400", // omp real-omp-session
    ];

    fn dump_derived_tables(conn: &Connection) -> serde_json::Value {
        let sessions = query_rows(
            conn,
            "SELECT source, session_id, cwd FROM sessions ORDER BY source, session_id",
            [],
            |row| {
                Ok(json!({
                    "source": row.get::<_, String>(0)?,
                    "session_id": row.get::<_, String>(1)?,
                    "cwd": row.get::<_, Option<String>>(2)?,
                }))
            },
        );
        let agents = query_rows(
            conn,
            "SELECT source, session_id, position, id, parent_id, spawned_by_tool_call, \
             agent_type, description, model, provider, started_at, ended_at, llm_calls, \
             usage_input, usage_output, usage_cache_read, usage_cache_write, recorded_cost \
             FROM agents ORDER BY source, session_id, position",
            [],
            |row| {
                Ok(json!({
                    "source": row.get::<_, String>(0)?,
                    "session_id": row.get::<_, String>(1)?,
                    "position": row.get::<_, i64>(2)?,
                    "id": row.get::<_, String>(3)?,
                    "parent_id": row.get::<_, Option<String>>(4)?,
                    "spawned_by_tool_call": row.get::<_, Option<String>>(5)?,
                    "agent_type": row.get::<_, Option<String>>(6)?,
                    "description": row.get::<_, Option<String>>(7)?,
                    "model": row.get::<_, Option<String>>(8)?,
                    "provider": row.get::<_, Option<String>>(9)?,
                    "started_at": row.get::<_, Option<String>>(10)?,
                    "ended_at": row.get::<_, Option<String>>(11)?,
                    "llm_calls": row.get::<_, i64>(12)?,
                    "usage_input": row.get::<_, i64>(13)?,
                    "usage_output": row.get::<_, i64>(14)?,
                    "usage_cache_read": row.get::<_, i64>(15)?,
                    "usage_cache_write": row.get::<_, i64>(16)?,
                    "recorded_cost": row.get::<_, Option<f64>>(17)?,
                }))
            },
        );
        let tool_calls = query_rows(
            conn,
            "SELECT source, session_id, agent_id, position, tool_call_id, name, is_error, \
             started_at FROM tool_calls WHERE session_id IN (?1, ?2) \
             ORDER BY source, session_id, agent_id, position",
            rusqlite::params![SYNTHETIC_SESSION_IDS[0], SYNTHETIC_SESSION_IDS[1]],
            |row| {
                Ok(json!({
                    "source": row.get::<_, String>(0)?,
                    "session_id": row.get::<_, String>(1)?,
                    "agent_id": row.get::<_, String>(2)?,
                    "position": row.get::<_, i64>(3)?,
                    "tool_call_id": row.get::<_, String>(4)?,
                    "name": row.get::<_, String>(5)?,
                    "is_error": row.get::<_, bool>(6)?,
                    "started_at": row.get::<_, Option<String>>(7)?,
                }))
            },
        );
        let tool_call_counts = query_rows(
            conn,
            "SELECT source, session_id, agent_id, COUNT(*) FROM tool_calls \
             WHERE session_id IN (?1, ?2) GROUP BY source, session_id, agent_id \
             ORDER BY source, session_id, agent_id",
            rusqlite::params![
                REAL_ANONYMIZED_SESSION_IDS[0],
                REAL_ANONYMIZED_SESSION_IDS[1]
            ],
            |row| {
                Ok(json!({
                    "source": row.get::<_, String>(0)?,
                    "session_id": row.get::<_, String>(1)?,
                    "agent_id": row.get::<_, String>(2)?,
                    "tool_calls": row.get::<_, i64>(3)?,
                }))
            },
        );
        let parse_issues = query_rows(
            conn,
            "SELECT source, session_id, position, file, line, message \
             FROM parse_issues ORDER BY source, session_id, position",
            [],
            |row| {
                Ok(json!({
                    "source": row.get::<_, String>(0)?,
                    "session_id": row.get::<_, String>(1)?,
                    "position": row.get::<_, i64>(2)?,
                    "file": row.get::<_, String>(3)?,
                    "line": row.get::<_, i64>(4)?,
                    "message": row.get::<_, String>(5)?,
                }))
            },
        );
        json!({
            "sessions": sessions,
            "agents": agents,
            "tool_calls": tool_calls,
            "tool_call_counts": tool_call_counts,
            "parse_issues": parse_issues,
        })
    }

    #[test]
    fn indexed_derived_tables_match_the_approved_snapshot() {
        let mut conn = in_memory_archive();
        index_fixtures(&mut conn);

        insta::assert_yaml_snapshot!(dump_derived_tables(&conn));
    }

    // --- The ADR 0003 round-trip invariant.

    #[test]
    fn rebuilding_each_fixture_session_from_the_archive_matches_loading_it_from_disk() {
        let mut conn = in_memory_archive();
        index_fixtures(&mut conn);

        let cases: [(&dyn SourceAdapter, PathBuf); 4] = [
            (
                &OmpAdapter,
                fixture_root("omp/sessions").join(
                    "-Users-demo-code-omp-app/2026-09-20T10-00-00-000Z_01a0d900-1a2b-7000-8000-0a0b0c0d0e0f.jsonl",
                ),
            ),
            (
                &OmpAdapter,
                fixture_root("omp/sessions").join(
                    "-Users-demo-code-real-omp-session/2026-09-25T15-31-38-695Z_01a0d931-8e47-76b9-bc48-30070a3bd400.jsonl",
                ),
            ),
            (
                &ClaudeCodeAdapter,
                fixture_root("claude-code/projects")
                    .join("-Users-demo-code-demo-app/0f6c2a4e-1111-4c2b-9d3e-5a6b7c8d9e0f.jsonl"),
            ),
            (
                &ClaudeCodeAdapter,
                fixture_root("claude-code/projects")
                    .join("-Users-demo-code-real-session/91dd56c7-56fb-47d4-a6d2-90c6871099f8.jsonl"),
            ),
        ];

        for (adapter, path) in cases {
            let expected = adapter.load_session(&path).unwrap();
            let rebuilt_files = read_archived_files(&conn, adapter.name(), &expected.id).unwrap();
            let actual = adapter.parse_session(&rebuilt_files).unwrap();
            assert_eq!(actual, expected, "{path:?}");
        }
    }

    #[test]
    fn read_session_reproduces_the_same_session_as_loading_it_from_disk() {
        let mut conn = in_memory_archive();
        index_fixtures(&mut conn);

        let cases: [(&dyn SourceAdapter, PathBuf); 4] = [
            (
                &OmpAdapter,
                fixture_root("omp/sessions").join(
                    "-Users-demo-code-omp-app/2026-09-20T10-00-00-000Z_01a0d900-1a2b-7000-8000-0a0b0c0d0e0f.jsonl",
                ),
            ),
            (
                &OmpAdapter,
                fixture_root("omp/sessions").join(
                    "-Users-demo-code-real-omp-session/2026-09-25T15-31-38-695Z_01a0d931-8e47-76b9-bc48-30070a3bd400.jsonl",
                ),
            ),
            (
                &ClaudeCodeAdapter,
                fixture_root("claude-code/projects")
                    .join("-Users-demo-code-demo-app/0f6c2a4e-1111-4c2b-9d3e-5a6b7c8d9e0f.jsonl"),
            ),
            (
                &ClaudeCodeAdapter,
                fixture_root("claude-code/projects")
                    .join("-Users-demo-code-real-session/91dd56c7-56fb-47d4-a6d2-90c6871099f8.jsonl"),
            ),
        ];

        for (adapter, path) in cases {
            let expected = adapter.load_session(&path).unwrap();
            let outcome = read_session(&conn, adapter, &expected.id).unwrap();
            assert_eq!(outcome, SessionReadOutcome::Found(expected), "{path:?}");
        }
    }

    #[test]
    fn read_session_of_an_unknown_id_is_not_archived_not_an_error() {
        let mut conn = in_memory_archive();
        index_fixtures(&mut conn);

        let outcome = read_session(&conn, &OmpAdapter, "no-such-session").unwrap();

        assert_eq!(outcome, SessionReadOutcome::NotArchived);
    }

    // --- A session that cannot be parsed is skipped, nothing written.

    #[test]
    fn a_main_file_that_is_not_a_session_is_skipped_and_writes_nothing() {
        let temp = tempfile::TempDir::new().unwrap();
        let dir = temp.path();
        let bucket = dir.join("-Users-demo-code-bogus-app");
        std::fs::create_dir_all(&bucket).unwrap();
        std::fs::write(
            bucket.join("not-a-session.jsonl"),
            b"just some text, not a real session\n",
        )
        .unwrap();

        let mut conn = in_memory_archive();
        let (counts, changes) = index_source(&mut conn, &OmpAdapter, dir).unwrap();

        assert_eq!(
            counts,
            IndexCounts {
                skipped: 1,
                ..IndexCounts::default()
            }
        );
        assert!(changes.is_empty());
        let session_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM sessions", [], |row| row.get(0))
            .unwrap();
        assert_eq!(session_count, 0);
    }

    // --- Re-indexing against a mutated, real filesystem (ticket #30):
    // a copied fixture session, then a modified file, a deleted subagent
    // (transcript + meta), re-indexed.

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

    fn agent_row(
        conn: &Connection,
        source: &str,
        session_id: &str,
        id: &str,
    ) -> Option<(i64, i64, i64, Option<String>)> {
        conn.query_row(
            "SELECT llm_calls, usage_input, usage_output, ended_at FROM agents \
             WHERE source = ?1 AND session_id = ?2 AND id = ?3",
            rusqlite::params![source, session_id, id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()
        .unwrap()
    }

    #[test]
    fn reindexing_a_temp_dir_reflects_a_modified_file_and_keeps_a_deleted_ones_content() {
        const SOURCE: &str = "claude-code";
        const SESSION_ID: &str = "0f6c2a4e-1111-4c2b-9d3e-5a6b7c8d9e0f";

        let temp = tempfile::TempDir::new().unwrap();
        let projects_root = temp.path().join("projects");
        copy_dir_recursive(
            &fixture_root("claude-code/projects/-Users-demo-code-demo-app"),
            &projects_root.join("-Users-demo-code-demo-app"),
        );
        let session_dir = projects_root
            .join("-Users-demo-code-demo-app")
            .join(SESSION_ID);
        let modified_transcript = session_dir.join("subagents/agent-a1b2c3d4.jsonl");
        let deleted_transcript = session_dir.join("subagents/agent-e5f6a7b8.jsonl");
        let deleted_meta = session_dir.join("subagents/agent-e5f6a7b8.meta.json");

        let mut conn = in_memory_archive();
        let (first, first_changes) =
            index_source(&mut conn, &ClaudeCodeAdapter, &projects_root).unwrap();
        assert_eq!(
            first,
            IndexCounts {
                new: 1,
                ..IndexCounts::default()
            }
        );
        assert_eq!(
            first_changes,
            vec![SessionChange {
                source: SOURCE.to_string(),
                session_id: SESSION_ID.to_string(),
                kind: SessionChangeKind::New,
            }]
        );

        let (second, second_changes) =
            index_source(&mut conn, &ClaudeCodeAdapter, &projects_root).unwrap();
        assert_eq!(
            second,
            IndexCounts {
                unchanged: 1,
                ..IndexCounts::default()
            }
        );
        assert!(second_changes.is_empty());

        let appended_line = json!({
            "type": "assistant",
            "uuid": "s7",
            "parentUuid": "s6",
            "sessionId": SESSION_ID,
            "agentId": "a1b2c3d4",
            "timestamp": "2026-09-20T10:01:15.000Z",
            "cwd": "/Users/demo/code/demo-app",
            "isSidechain": true,
            "requestId": "req_s4",
            "message": {
                "id": "msg_s4",
                "role": "assistant",
                "model": "claude-haiku-4-5-20251001",
                "content": [{"type": "text", "text": "Done."}],
                "usage": {
                    "input_tokens": 100,
                    "output_tokens": 10,
                    "cache_creation_input_tokens": 0,
                    "cache_read_input_tokens": 0
                }
            }
        });
        let mut content = std::fs::read(&modified_transcript).unwrap();
        content.extend_from_slice(appended_line.to_string().as_bytes());
        content.push(b'\n');
        std::fs::write(&modified_transcript, content).unwrap();
        let deleted_files = [
            (
                format!("{SESSION_ID}/subagents/agent-e5f6a7b8.jsonl"),
                std::fs::read(&deleted_transcript).unwrap(),
            ),
            (
                format!("{SESSION_ID}/subagents/agent-e5f6a7b8.meta.json"),
                std::fs::read(&deleted_meta).unwrap(),
            ),
        ];
        std::fs::remove_file(&deleted_transcript).unwrap();
        std::fs::remove_file(&deleted_meta).unwrap();

        let (third, third_changes) =
            index_source(&mut conn, &ClaudeCodeAdapter, &projects_root).unwrap();
        assert_eq!(
            third,
            IndexCounts {
                updated: 1,
                ..IndexCounts::default()
            }
        );
        assert_eq!(
            third_changes,
            vec![SessionChange {
                source: SOURCE.to_string(),
                session_id: SESSION_ID.to_string(),
                kind: SessionChangeKind::Updated,
            }]
        );

        // The deleted subagent's raw lines are still archived: its files,
        // rebuilt from `raw_lines`, are byte for byte what was on disk.
        let archived_files = read_archived_files(&conn, SOURCE, SESSION_ID).unwrap();
        for (relative_path, content) in &deleted_files {
            let archived = archived_files
                .iter()
                .find(|file| &file.relative_path == relative_path)
                .unwrap_or_else(|| panic!("{relative_path} is no longer archived"));
            assert_eq!(&archived.content, content, "{relative_path}");
        }

        // The derived tables still list the deleted subagent, unchanged.
        let (llm_calls, usage_input, usage_output, ended_at) =
            agent_row(&conn, SOURCE, SESSION_ID, "e5f6a7b8").unwrap();
        assert_eq!(llm_calls, 1);
        assert_eq!(usage_input, 800);
        assert_eq!(usage_output, 40);
        assert_eq!(ended_at.as_deref(), Some("2026-09-20T10:00:50+00:00"));

        // The derived tables also reflect the appended line.
        let (llm_calls, usage_input, usage_output, ended_at) =
            agent_row(&conn, SOURCE, SESSION_ID, "a1b2c3d4").unwrap();
        assert_eq!(llm_calls, 5);
        assert_eq!(usage_input, 5800);
        assert_eq!(usage_output, 305);
        assert_eq!(ended_at.as_deref(), Some("2026-09-20T10:01:15+00:00"));
    }

    // --- Append-only raw write with rewrite fallback (ticket #35): the
    // Archive after an incremental re-index must be indistinguishable
    // from indexing the same final files from scratch into a fresh one,
    // whichever path (append or rewrite) the safety check took.

    fn assistant_line(
        uuid: &str,
        parent_uuid: &str,
        timestamp: &str,
        text: &str,
    ) -> serde_json::Value {
        json!({
            "type": "assistant",
            "uuid": uuid,
            "parentUuid": parent_uuid,
            "sessionId": "0f6c2a4e-1111-4c2b-9d3e-5a6b7c8d9e0f",
            "timestamp": timestamp,
            "cwd": "/Users/demo/code/demo-app",
            "isSidechain": false,
            "requestId": "req_x",
            "message": {
                "id": "msg_x",
                "role": "assistant",
                "model": "claude-sonnet-4-5-20250929",
                "content": [{"type": "text", "text": text}],
                "usage": {
                    "input_tokens": 5,
                    "output_tokens": 5,
                    "cache_creation_input_tokens": 0,
                    "cache_read_input_tokens": 0
                }
            }
        })
    }

    /// Every raw and derived row belonging to one session: the same
    /// invariant `dump_derived_tables` checks, but scoped to a single
    /// (source, session_id) and including the raw layer, so two Archives
    /// indexing the same final files can be compared regardless of how
    /// each one got there.
    fn dump_session_archive(
        conn: &Connection,
        source: &str,
        session_id: &str,
    ) -> serde_json::Value {
        let raw_sessions = query_rows(
            conn,
            "SELECT main_file_path FROM raw_sessions WHERE source = ?1 AND session_id = ?2",
            rusqlite::params![source, session_id],
            |row| Ok(json!({ "main_file_path": row.get::<_, String>(0)? })),
        );
        let raw_files = query_rows(
            conn,
            "SELECT relative_path, size, mtime_ns, offset FROM raw_files \
             WHERE source = ?1 AND session_id = ?2 ORDER BY relative_path",
            rusqlite::params![source, session_id],
            |row| {
                Ok(json!({
                    "relative_path": row.get::<_, String>(0)?,
                    "size": row.get::<_, i64>(1)?,
                    "mtime_ns": row.get::<_, i64>(2)?,
                    "offset": row.get::<_, i64>(3)?,
                }))
            },
        );
        let raw_lines = query_rows(
            conn,
            "SELECT relative_path, line_number, content FROM raw_lines \
             WHERE source = ?1 AND session_id = ?2 ORDER BY relative_path, line_number",
            rusqlite::params![source, session_id],
            |row| {
                Ok(json!({
                    "relative_path": row.get::<_, String>(0)?,
                    "line_number": row.get::<_, i64>(1)?,
                    "content": row.get::<_, Vec<u8>>(2)?,
                }))
            },
        );
        let sessions = query_rows(
            conn,
            "SELECT cwd FROM sessions WHERE source = ?1 AND session_id = ?2",
            rusqlite::params![source, session_id],
            |row| Ok(json!({ "cwd": row.get::<_, Option<String>>(0)? })),
        );
        let agents = query_rows(
            conn,
            "SELECT position, id, parent_id, spawned_by_tool_call, agent_type, description, \
             model, provider, started_at, ended_at, llm_calls, usage_input, usage_output, \
             usage_cache_read, usage_cache_write, recorded_cost \
             FROM agents WHERE source = ?1 AND session_id = ?2 ORDER BY position",
            rusqlite::params![source, session_id],
            |row| {
                Ok(json!({
                    "position": row.get::<_, i64>(0)?,
                    "id": row.get::<_, String>(1)?,
                    "parent_id": row.get::<_, Option<String>>(2)?,
                    "spawned_by_tool_call": row.get::<_, Option<String>>(3)?,
                    "agent_type": row.get::<_, Option<String>>(4)?,
                    "description": row.get::<_, Option<String>>(5)?,
                    "model": row.get::<_, Option<String>>(6)?,
                    "provider": row.get::<_, Option<String>>(7)?,
                    "started_at": row.get::<_, Option<String>>(8)?,
                    "ended_at": row.get::<_, Option<String>>(9)?,
                    "llm_calls": row.get::<_, i64>(10)?,
                    "usage_input": row.get::<_, i64>(11)?,
                    "usage_output": row.get::<_, i64>(12)?,
                    "usage_cache_read": row.get::<_, i64>(13)?,
                    "usage_cache_write": row.get::<_, i64>(14)?,
                    "recorded_cost": row.get::<_, Option<f64>>(15)?,
                }))
            },
        );
        let tool_calls = query_rows(
            conn,
            "SELECT agent_id, position, tool_call_id, name, is_error, started_at \
             FROM tool_calls WHERE source = ?1 AND session_id = ?2 ORDER BY agent_id, position",
            rusqlite::params![source, session_id],
            |row| {
                Ok(json!({
                    "agent_id": row.get::<_, String>(0)?,
                    "position": row.get::<_, i64>(1)?,
                    "tool_call_id": row.get::<_, String>(2)?,
                    "name": row.get::<_, String>(3)?,
                    "is_error": row.get::<_, bool>(4)?,
                    "started_at": row.get::<_, Option<String>>(5)?,
                }))
            },
        );
        let parse_issues = query_rows(
            conn,
            "SELECT position, file, line, message FROM parse_issues \
             WHERE source = ?1 AND session_id = ?2 ORDER BY position",
            rusqlite::params![source, session_id],
            |row| {
                Ok(json!({
                    "position": row.get::<_, i64>(0)?,
                    "file": row.get::<_, String>(1)?,
                    "line": row.get::<_, i64>(2)?,
                    "message": row.get::<_, String>(3)?,
                }))
            },
        );
        json!({
            "raw_sessions": raw_sessions,
            "raw_files": raw_files,
            "raw_lines": raw_lines,
            "sessions": sessions,
            "agents": agents,
            "tool_calls": tool_calls,
            "parse_issues": parse_issues,
        })
    }

    const APPEND_TEST_SOURCE: &str = "claude-code";
    const APPEND_TEST_SESSION_ID: &str = "0f6c2a4e-1111-4c2b-9d3e-5a6b7c8d9e0f";

    /// Copies the `demo-app` fixture session into a fresh temp dir, indexes
    /// it once, applies `mutate` to its main transcript, and indexes it a
    /// second time (exercising the append-only fast path or its rewrite
    /// fallback, whichever `mutate` calls for). Asserts the result equals
    /// indexing the same final files from scratch into a brand new
    /// Archive: the key property of ticket #35.
    fn assert_incremental_matches_fresh_index(mutate: impl FnOnce(&Path)) {
        let temp = tempfile::TempDir::new().unwrap();
        let projects_root = temp.path().join("projects");
        copy_dir_recursive(
            &fixture_root("claude-code/projects/-Users-demo-code-demo-app"),
            &projects_root.join("-Users-demo-code-demo-app"),
        );
        let main_path = projects_root
            .join("-Users-demo-code-demo-app")
            .join(format!("{APPEND_TEST_SESSION_ID}.jsonl"));

        let mut incremental = in_memory_archive();
        index_source(&mut incremental, &ClaudeCodeAdapter, &projects_root).unwrap();

        mutate(&main_path);

        index_source(&mut incremental, &ClaudeCodeAdapter, &projects_root).unwrap();

        let mut fresh = in_memory_archive();
        index_source(&mut fresh, &ClaudeCodeAdapter, &projects_root).unwrap();

        assert_eq!(
            dump_session_archive(&incremental, APPEND_TEST_SOURCE, APPEND_TEST_SESSION_ID),
            dump_session_archive(&fresh, APPEND_TEST_SOURCE, APPEND_TEST_SESSION_ID),
        );
    }

    #[test]
    fn appending_complete_lines_matches_a_fresh_index() {
        assert_incremental_matches_fresh_index(|main_path| {
            let mut content = std::fs::read(main_path).unwrap();
            for (uuid, parent, text) in [("a5", "a4", "More."), ("a6", "a5", "Even more.")] {
                content.extend_from_slice(
                    assistant_line(uuid, parent, "2026-09-20T10:01:25.000Z", text)
                        .to_string()
                        .as_bytes(),
                );
                content.push(b'\n');
            }
            std::fs::write(main_path, content).unwrap();
        });
    }

    #[test]
    fn a_completed_partial_line_followed_by_more_lines_matches_a_fresh_index() {
        let temp = tempfile::TempDir::new().unwrap();
        let projects_root = temp.path().join("projects");
        copy_dir_recursive(
            &fixture_root("claude-code/projects/-Users-demo-code-demo-app"),
            &projects_root.join("-Users-demo-code-demo-app"),
        );
        let main_path = projects_root
            .join("-Users-demo-code-demo-app")
            .join(format!("{APPEND_TEST_SESSION_ID}.jsonl"));

        // The intended next line, but caught mid-write: only its first half
        // has reached disk, unterminated.
        let full_line = assistant_line("a5", "a4", "2026-09-20T10:01:25.000Z", "Completed.")
            .to_string()
            .into_bytes();
        let partial = &full_line[..full_line.len() / 2];
        let mut content = std::fs::read(&main_path).unwrap();
        content.extend_from_slice(partial);
        std::fs::write(&main_path, &content).unwrap();

        let mut incremental = in_memory_archive();
        index_source(&mut incremental, &ClaudeCodeAdapter, &projects_root).unwrap();

        // The write finishes: the line completes, and one more follows.
        let mut content = std::fs::read(&main_path).unwrap();
        content.truncate(content.len() - partial.len());
        content.extend_from_slice(&full_line);
        content.push(b'\n');
        content.extend_from_slice(
            assistant_line("a6", "a5", "2026-09-20T10:01:30.000Z", "More after.")
                .to_string()
                .as_bytes(),
        );
        content.push(b'\n');
        std::fs::write(&main_path, content).unwrap();

        index_source(&mut incremental, &ClaudeCodeAdapter, &projects_root).unwrap();

        let mut fresh = in_memory_archive();
        index_source(&mut fresh, &ClaudeCodeAdapter, &projects_root).unwrap();

        assert_eq!(
            dump_session_archive(&incremental, APPEND_TEST_SOURCE, APPEND_TEST_SESSION_ID),
            dump_session_archive(&fresh, APPEND_TEST_SOURCE, APPEND_TEST_SESSION_ID),
        );
    }

    #[test]
    fn a_full_rewrite_with_a_different_line_before_the_old_offset_matches_a_fresh_index() {
        assert_incremental_matches_fresh_index(|main_path| {
            let content = std::fs::read_to_string(main_path).unwrap();
            let mut rewritten = content.replace(
                "Done: added a --verbose flag in src/config.rs.",
                "Done: added a --trace flag in src/config.rs instead.",
            );
            rewritten.push_str(
                &assistant_line("a5", "a4", "2026-09-20T10:01:25.000Z", "Anything else?")
                    .to_string(),
            );
            rewritten.push('\n');
            std::fs::write(main_path, rewritten).unwrap();
        });
    }

    #[test]
    fn a_file_truncated_below_the_archived_offset_matches_a_fresh_index() {
        assert_incremental_matches_fresh_index(|main_path| {
            let content = std::fs::read_to_string(main_path).unwrap();
            let mut lines = content.lines();
            let truncated = format!("{}\n{}\n", lines.next().unwrap(), lines.next().unwrap());
            std::fs::write(main_path, truncated).unwrap();
        });
    }

    /// Counts the `raw_lines` rows inserted and deleted from now on, per
    /// file, with TEMP triggers: they live only on this connection and
    /// never touch the Archive's schema.
    fn count_raw_line_writes(conn: &Connection) {
        conn.execute_batch(
            "CREATE TEMP TABLE raw_line_writes (relative_path TEXT, op TEXT);
             CREATE TEMP TRIGGER raw_line_inserted AFTER INSERT ON raw_lines
             BEGIN INSERT INTO raw_line_writes VALUES (new.relative_path, 'insert'); END;
             CREATE TEMP TRIGGER raw_line_deleted AFTER DELETE ON raw_lines
             BEGIN INSERT INTO raw_line_writes VALUES (old.relative_path, 'delete'); END;",
        )
        .unwrap();
    }

    /// `(inserted, deleted)` `raw_lines` rows for one file since
    /// [`count_raw_line_writes`].
    fn raw_line_writes(conn: &Connection, relative_path: &str) -> (i64, i64) {
        conn.query_row(
            "SELECT COUNT(*) FILTER (WHERE op = 'insert'), COUNT(*) FILTER (WHERE op = 'delete') \
             FROM raw_line_writes WHERE relative_path = ?1",
            [relative_path],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap()
    }

    #[test]
    fn re_indexing_a_grown_file_writes_only_its_new_lines() {
        let temp = tempfile::TempDir::new().unwrap();
        let projects_root = temp.path().join("projects");
        copy_dir_recursive(
            &fixture_root("claude-code/projects/-Users-demo-code-demo-app"),
            &projects_root.join("-Users-demo-code-demo-app"),
        );
        let main_file = format!("{APPEND_TEST_SESSION_ID}.jsonl");
        let main_path = projects_root
            .join("-Users-demo-code-demo-app")
            .join(&main_file);
        let mut conn = in_memory_archive();
        index_source(&mut conn, &ClaudeCodeAdapter, &projects_root).unwrap();

        let mut content = std::fs::read(&main_path).unwrap();
        for (uuid, parent) in [("a5", "a4"), ("a6", "a5")] {
            content.extend_from_slice(
                assistant_line(uuid, parent, "2026-09-20T10:01:25.000Z", "More.")
                    .to_string()
                    .as_bytes(),
            );
            content.push(b'\n');
        }
        std::fs::write(&main_path, content).unwrap();
        count_raw_line_writes(&conn);
        index_source(&mut conn, &ClaudeCodeAdapter, &projects_root).unwrap();

        assert_eq!(raw_line_writes(&conn, &main_file), (2, 0));
    }

    // --- list_sessions: derived-tables-only session summaries.

    #[test]
    fn listing_an_empty_archive_returns_an_empty_list() {
        let conn = in_memory_archive();

        let summaries = list_sessions(&conn, None).unwrap();

        assert_eq!(summaries, Vec::new());
    }

    #[test]
    fn sessions_with_no_start_sort_last_and_ties_break_by_source_then_session_id() {
        let conn = in_memory_archive();
        for (source, session_id) in [("c", "s0"), ("a", "s1"), ("b", "s1"), ("a", "s2")] {
            conn.execute(
                "INSERT INTO sessions (source, session_id, cwd) VALUES (?1, ?2, NULL)",
                rusqlite::params![source, session_id],
            )
            .unwrap();
        }
        for (source, session_id, started_at) in [
            ("c", "s0", "2026-02-01T00:00:00+00:00"),
            ("a", "s1", "2026-01-01T00:00:00+00:00"),
            ("b", "s1", "2026-01-01T00:00:00+00:00"),
        ] {
            conn.execute(
                "INSERT INTO agents (
                     source, session_id, position, id, llm_calls,
                     usage_input, usage_output, usage_cache_read, usage_cache_write, started_at
                 ) VALUES (?1, ?2, 0, 'a1', 0, 0, 0, 0, 0, ?3)",
                rusqlite::params![source, session_id, started_at],
            )
            .unwrap();
        }
        // ("a", "s2") has no agents row at all: no start.

        let summaries = list_sessions(&conn, None).unwrap();

        let order: Vec<(&str, &str)> = summaries
            .iter()
            .map(|s| (s.source.as_str(), s.session_id.as_str()))
            .collect();
        assert_eq!(
            order,
            vec![("c", "s0"), ("a", "s1"), ("b", "s1"), ("a", "s2")]
        );
        let no_agent = summaries
            .iter()
            .find(|s| s.source == "a" && s.session_id == "s2")
            .unwrap();
        assert_eq!(
            *no_agent,
            SessionSummary {
                source: "a".to_string(),
                session_id: "s2".to_string(),
                cwd: None,
                started_at: None,
                ended_at: None,
                main_agent_model: None,
                agent_count: 0,
                llm_calls: 0,
                usage: Usage::default(),
                total_cost: CostResolution::Unknown,
                parse_issue_count: 0,
            }
        );
    }

    /// What [`expected_summary_from_full_parse`] computes, field-named so
    /// clippy doesn't complain about a giant tuple.
    struct ExpectedSummary {
        cwd: Option<String>,
        started_at: Option<DateTime<Utc>>,
        ended_at: Option<DateTime<Utc>>,
        main_agent_model: Option<String>,
        agent_count: u32,
        llm_calls: u32,
        usage: Usage,
        total_cost: CostResolution,
    }

    /// Independently recomputes what a fixture session's summary should be
    /// from a full parse (`SourceAdapter::load_session`), the same cost
    /// rule `render::tree` uses. `list_sessions` builds the same numbers
    /// from the derived tables alone (no full parse): the two must agree.
    fn expected_summary_from_full_parse(
        session: &Session,
        prices: Option<&PriceTable>,
    ) -> ExpectedSummary {
        let resolutions: Vec<CostResolution> = session
            .agents
            .iter()
            .map(|a| {
                resolve_cost(
                    a.recorded_cost,
                    a.model.as_deref(),
                    a.provider.as_deref(),
                    &a.usage,
                    prices,
                )
            })
            .collect();
        ExpectedSummary {
            cwd: session.cwd.clone(),
            started_at: session.agents.iter().filter_map(|a| a.started_at).min(),
            ended_at: session.agents.iter().filter_map(|a| a.ended_at).max(),
            main_agent_model: session.main_agent().and_then(|a| a.model.clone()),
            agent_count: session.agents.len() as u32,
            llm_calls: session.agents.iter().map(|a| a.llm_calls).sum(),
            usage: session.total_usage(),
            total_cost: session_total_cost(&resolutions),
        }
    }

    #[test]
    fn listing_the_fixtures_matches_a_full_parse_of_each_session() {
        let mut conn = in_memory_archive();
        index_fixtures(&mut conn);
        // Made-up prices (only two of the fixtures' models), so the
        // fixtures exercise all three cost kinds: recorded (omp, whose
        // agents carry a recorded cost), estimated (a claude-code model
        // found here) and unknown (every other model).
        let table = PriceTable::from_litellm_json(
            r#"{"anthropic/claude-sonnet-4-5-20250929": {"input_cost_per_token": 0.000003},
                "anthropic/claude-opus-5-5": {"input_cost_per_token": 0.000005}}"#,
        )
        .unwrap();

        let cases: [(&dyn SourceAdapter, PathBuf); 4] = [
            (
                &OmpAdapter,
                fixture_root("omp/sessions").join(
                    "-Users-demo-code-omp-app/2026-09-20T10-00-00-000Z_01a0d900-1a2b-7000-8000-0a0b0c0d0e0f.jsonl",
                ),
            ),
            (
                &OmpAdapter,
                fixture_root("omp/sessions").join(
                    "-Users-demo-code-real-omp-session/2026-09-25T15-31-38-695Z_01a0d931-8e47-76b9-bc48-30070a3bd400.jsonl",
                ),
            ),
            (
                &ClaudeCodeAdapter,
                fixture_root("claude-code/projects")
                    .join("-Users-demo-code-demo-app/0f6c2a4e-1111-4c2b-9d3e-5a6b7c8d9e0f.jsonl"),
            ),
            (
                &ClaudeCodeAdapter,
                fixture_root("claude-code/projects")
                    .join("-Users-demo-code-real-session/91dd56c7-56fb-47d4-a6d2-90c6871099f8.jsonl"),
            ),
        ];

        let summaries = list_sessions(&conn, Some(&table)).unwrap();
        assert_eq!(summaries.len(), 4);

        for (adapter, path) in cases {
            let session = adapter.load_session(&path).unwrap();
            let expected = expected_summary_from_full_parse(&session, Some(&table));
            let row = summaries
                .iter()
                .find(|s| s.source == adapter.name() && s.session_id == session.id)
                .unwrap_or_else(|| panic!("no row for {} {}", adapter.name(), session.id));
            assert_eq!(row.cwd, expected.cwd, "{path:?} cwd");
            assert_eq!(row.started_at, expected.started_at, "{path:?} started_at");
            assert_eq!(row.ended_at, expected.ended_at, "{path:?} ended_at");
            assert_eq!(
                row.main_agent_model, expected.main_agent_model,
                "{path:?} main_agent_model"
            );
            assert_eq!(
                row.agent_count, expected.agent_count,
                "{path:?} agent_count"
            );
            assert_eq!(row.llm_calls, expected.llm_calls, "{path:?} llm_calls");
            assert_eq!(row.usage, expected.usage, "{path:?} usage");
            assert_eq!(row.total_cost, expected.total_cost, "{path:?} total_cost");
        }
    }
}
