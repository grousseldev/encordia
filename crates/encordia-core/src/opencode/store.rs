//! Reading OpenCode's database, read only (ADR 0022, ADR 0023).
//!
//! Only the v2 tables are read: `session_v2` and `session_message`, never
//! OpenCode's v1 tables nor the rollups of `session_v2`. Each read runs in
//! one read transaction, so what it gives is one consistent snapshot.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::types::ValueRef;
use rusqlite::{Connection, OpenFlags, Row};

use crate::source::{Fingerprint, SourceError};

/// The database's file name, in the data directory.
pub(super) const DB_FILE: &str = "opencode.db";

/// How long a read waits for OpenCode to release a lock, under the 2 s
/// rescan of watching.
const BUSY_TIMEOUT: Duration = Duration::from_secs(1);

/// What a session's tree is made of, read from `session_v2`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SessionRow {
    pub id: String,
    pub parent_id: Option<String>,
    pub time_created: i64,
    pub time_updated: i64,
}

/// A read-only connection to `<root>/opencode.db`, inside one read
/// transaction (rolled back, never committed, when dropped).
pub(super) struct Snapshot {
    path: PathBuf,
    conn: Connection,
}

impl Snapshot {
    /// `Ok(None)` when there is no database file: OpenCode is not used, which
    /// is neither a session nor a warning. A database that cannot be opened,
    /// is busy past its timeout or has no `session_v2` table is the store's
    /// error.
    pub fn open(root: &Path) -> Result<Option<Self>, SourceError> {
        let path = root.join(DB_FILE);
        if !path.exists() {
            return Ok(None);
        }
        let snapshot = Self::open_at(&path).map_err(|err| store_error(&path, err))?;
        Ok(Some(snapshot))
    }

    fn open_at(path: &Path) -> Result<Self, String> {
        let conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(|err| err.to_string())?;
        conn.busy_timeout(BUSY_TIMEOUT)
            .map_err(|err| err.to_string())?;
        conn.pragma_update(None, "query_only", true)
            .map_err(|err| err.to_string())?;
        // A deferred transaction takes its snapshot at the first read.
        conn.execute_batch("BEGIN").map_err(|err| err.to_string())?;
        let snapshot = Self {
            path: path.to_path_buf(),
            conn,
        };
        if !snapshot.has_table("session_v2")? {
            return Err(
                "no session_v2 table: not an OpenCode v2 database (v1 tables are never read)"
                    .to_string(),
            );
        }
        Ok(snapshot)
    }

    fn has_table(&self, name: &str) -> Result<bool, String> {
        self.conn
            .query_row(
                "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1",
                [name],
                |_| Ok(()),
            )
            .map(|()| true)
            .or_else(|err| match err {
                rusqlite::Error::QueryReturnedNoRows => Ok(false),
                other => Err(other.to_string()),
            })
    }

    pub fn error(&self, reason: impl ToString) -> SourceError {
        store_error(&self.path, reason.to_string())
    }

    /// Every session row, oldest first (ties by id): the order roots and
    /// children are listed in.
    pub fn session_rows(&self) -> Result<Vec<SessionRow>, SourceError> {
        self.session_rows_where("", [])
    }

    /// The rows of the session `root` and of every descendant by
    /// `parent_id`, in the order of [`Snapshot::session_rows`], through the
    /// parent index: reading one Session never reads the whole table.
    /// [`session_trees`] over them gives `root`'s tree as over every row
    /// (a descendant's parent is always among them; a parent cycle stops,
    /// `UNION` keeping each row once).
    pub fn tree_rows(&self, root: &str) -> Result<Vec<SessionRow>, SourceError> {
        self.session_rows_where(
            "WHERE id IN (
                 WITH RECURSIVE tree(id) AS (
                     SELECT ?1
                     UNION
                     SELECT session_v2.id FROM session_v2 JOIN tree ON session_v2.parent_id = tree.id
                 )
                 SELECT id FROM tree
             )",
            [root],
        )
    }

    fn session_rows_where<P: rusqlite::Params>(
        &self,
        filter: &str,
        params: P,
    ) -> Result<Vec<SessionRow>, SourceError> {
        self.query(|conn| {
            let mut stmt = conn.prepare(&format!(
                "SELECT id, parent_id, time_created, time_updated FROM session_v2 {filter}
                 ORDER BY time_created, id"
            ))?;
            stmt.query_map(params, |row| {
                Ok(SessionRow {
                    id: row.get(0)?,
                    parent_id: row.get(1)?,
                    time_created: row.get(2)?,
                    time_updated: row.get(3)?,
                })
            })?
            .collect()
        })
    }

    /// Per session id, the fingerprint of its Session file
    /// ([`fingerprint`]), from one `GROUP BY` query over `session_message`
    /// and the `rows` already read from `session_v2`. Reads no message.
    pub fn fingerprints(
        &self,
        rows: &[SessionRow],
    ) -> Result<HashMap<String, Fingerprint>, SourceError> {
        let messages: HashMap<String, (i64, i64)> = self.query(|conn| {
            let mut stmt = conn.prepare(
                "SELECT session_id, COUNT(*), MAX(time_updated) FROM session_message
                 GROUP BY session_id",
            )?;
            stmt.query_map([], |row| Ok((row.get(0)?, (row.get(1)?, row.get(2)?))))?
                .collect()
        })?;
        Ok(rows
            .iter()
            .map(|row| {
                let (count, latest) = messages.get(&row.id).copied().unwrap_or((0, 0));
                (row.id.clone(), fingerprint(count, latest, row.time_updated))
            })
            .collect())
    }

    /// The session's rows as records, one JSON line each: its `session_v2`
    /// row, then its `session_message` rows in `seq` order. With the
    /// fingerprint of those rows ([`fingerprint`]).
    pub fn records(&self, session_id: &str) -> Result<SessionRecords, SourceError> {
        self.query(|conn| {
            let mut content = String::new();
            let mut session_updated = 0;
            let mut count = 0;
            let mut latest = 0;

            let mut stmt = conn.prepare("SELECT * FROM session_v2 WHERE id = ?1")?;
            let names = column_names(&stmt);
            let mut rows = stmt.query([session_id])?;
            while let Some(row) = rows.next()? {
                content.push_str(&record("session_v2", &names, row)?);
                session_updated = row.get::<_, i64>("time_updated")?;
            }

            let mut stmt =
                conn.prepare("SELECT * FROM session_message WHERE session_id = ?1 ORDER BY seq")?;
            let names = column_names(&stmt);
            let mut rows = stmt.query([session_id])?;
            while let Some(row) = rows.next()? {
                content.push_str(&record("session_message", &names, row)?);
                count += 1;
                latest = latest.max(row.get::<_, i64>("time_updated")?);
            }

            Ok(SessionRecords {
                content,
                fingerprint: fingerprint(count, latest, session_updated),
            })
        })
    }

    fn query<T>(
        &self,
        run: impl FnOnce(&Connection) -> rusqlite::Result<T>,
    ) -> Result<T, SourceError> {
        run(&self.conn).map_err(|err| self.error(err))
    }
}

impl Drop for Snapshot {
    fn drop(&mut self) {
        // Ends the read transaction; nothing was written.
        let _ = self.conn.execute_batch("ROLLBACK");
    }
}

/// One session's rows as the text of its Session file.
pub(super) struct SessionRecords {
    pub content: String,
    pub fingerprint: Fingerprint,
}

/// The one fingerprint rule of a session's Session file, shared by
/// discovery and reading so the two always agree (else every rescan would
/// re-read the session): its size is its number of `session_message` rows,
/// its version the latest `time_updated` among those rows and its own
/// `session_v2` row. `session_v2.time_updated` alone is not enough: OpenCode
/// pins it on some internal updates.
fn fingerprint(message_count: i64, latest_message: i64, session_updated: i64) -> Fingerprint {
    Fingerprint {
        size: message_count,
        version: latest_message.max(session_updated),
    }
}

fn store_error(path: &Path, reason: impl ToString) -> SourceError {
    SourceError::Store {
        path: path.to_path_buf(),
        reason: reason.to_string(),
    }
}

fn column_names(stmt: &rusqlite::Statement) -> Vec<String> {
    stmt.column_names().iter().map(|n| n.to_string()).collect()
}

/// A row as one JSON line: its table's name, then each column in table
/// order with the value as stored. Written by hand rather than through a
/// map, so the order is the table's and the same row always gives the same
/// bytes.
fn record(table: &str, names: &[String], row: &Row) -> rusqlite::Result<String> {
    let mut line = format!("{{\"table\":{}", json_text(table));
    for (index, name) in names.iter().enumerate() {
        let value = match row.get_ref(index)? {
            ValueRef::Null => serde_json::Value::Null,
            ValueRef::Integer(n) => n.into(),
            ValueRef::Real(f) => {
                serde_json::Number::from_f64(f).map_or(serde_json::Value::Null, Into::into)
            }
            ValueRef::Text(bytes) | ValueRef::Blob(bytes) => {
                String::from_utf8_lossy(bytes).into_owned().into()
            }
        };
        line.push(',');
        line.push_str(&json_text(name));
        line.push(':');
        line.push_str(&value.to_string());
    }
    line.push_str("}\n");
    Ok(line)
}

fn json_text(text: &str) -> String {
    serde_json::Value::from(text).to_string()
}

/// The Sessions of the store: each root's tree, the root first then its
/// descendants (a depth-first walk, children oldest first). A row whose
/// parent does not exist is a root, so no session is lost; so is a row
/// caught in a parent cycle that no root reaches. `rows` must already be in
/// the order [`Snapshot::session_rows`] gives.
pub(super) fn session_trees(rows: &[SessionRow]) -> Vec<Vec<&SessionRow>> {
    let known: HashSet<&str> = rows.iter().map(|row| row.id.as_str()).collect();
    let mut children: HashMap<&str, Vec<&SessionRow>> = HashMap::new();
    for row in rows {
        if let Some(parent) = row.parent_id.as_deref() {
            children.entry(parent).or_default().push(row);
        }
    }
    let is_root = |row: &SessionRow| {
        row.parent_id
            .as_deref()
            .is_none_or(|parent| !known.contains(parent))
    };

    let mut visited: HashSet<&str> = HashSet::new();
    let mut trees = Vec::new();
    for row in rows.iter().filter(|row| is_root(row)) {
        trees.push(walk(row, &children, &mut visited));
    }
    for row in rows {
        if !visited.contains(row.id.as_str()) {
            trees.push(walk(row, &children, &mut visited));
        }
    }
    trees
}

fn walk<'a>(
    root: &'a SessionRow,
    children: &HashMap<&str, Vec<&'a SessionRow>>,
    visited: &mut HashSet<&'a str>,
) -> Vec<&'a SessionRow> {
    let mut tree = Vec::new();
    let mut stack = vec![root];
    while let Some(row) = stack.pop() {
        if !visited.insert(row.id.as_str()) {
            continue;
        }
        tree.push(row);
        if let Some(kids) = children.get(row.id.as_str()) {
            stack.extend(kids.iter().rev());
        }
    }
    tree
}
