//! The SQLite **Archive** (ADR 0003): opening the file, its schema and
//! versioning, and the pure byte-level line storage the raw layer relies on.
//!
//! Not wired into `main` yet (indexing a Source into the Archive and the
//! `vibetrace index` command land in later tickets), so nothing here is
//! called outside this module's own tests yet.
#![allow(dead_code)]

use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use rusqlite::Connection;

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
/// so milestone 2's concurrent reader and writer never fail outright on a
/// short overlap. Today only one process writes, from the main thread.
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
/// (`PRAGMA foreign_keys` stays off, SQLite's default): milestone 1 writes
/// sequentially from one thread, and enforcement is not needed yet.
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

#[cfg(test)]
mod tests {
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

    // --- open(): a real file in a unique temp subdirectory, cleared first
    // in case a previous run was interrupted (WAL mode leaves -wal/-shm
    // companion files behind).

    fn test_archive_path(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join("vibetrace-archive-tests");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("{name}.db"));
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(dir.join(format!("{name}.db-wal")));
        let _ = std::fs::remove_file(dir.join(format!("{name}.db-shm")));
        path
    }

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
        let path = test_archive_path("fresh");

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
        let path = test_archive_path("reopen");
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
        let path = test_archive_path("incompatible");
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
        let path = test_archive_path("wal");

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
}
