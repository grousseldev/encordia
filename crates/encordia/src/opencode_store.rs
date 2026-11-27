//! Test support: a temporary data home whose OpenCode data directory,
//! `<data home>/opencode`, holds an `opencode.db` (WAL mode, as OpenCode's)
//! loaded from the SQL fixture under `fixtures/opencode/`, plus a writer
//! connection to change it between two passes the way OpenCode does. No
//! binary database is committed.

use std::path::{Path, PathBuf};

use rusqlite::Connection;
use tempfile::TempDir;

/// The sessions of `session-tree.sql`: six roots (`ses_root_priced`, which
/// has the descendant `ses_child`, `ses_root_unpriced`, `ses_orphan`,
/// `ses_root_tools`, `ses_root_agents`, which has the nested subagents
/// `ses_agent_explore`, `ses_agent_reader` and `ses_agent_loose`, and
/// `ses_fork`, a fork of `ses_root_priced`).
pub const FIXTURE_SESSION_IDS: [&str; 6] = [
    "ses_root_priced",
    "ses_root_unpriced",
    "ses_orphan",
    "ses_root_tools",
    "ses_root_agents",
    "ses_fork",
];

/// The roots of `turns/opencode/turns.sql`, one per end or continuation fact
/// of the Agent turn (ADR 0048).
pub const TURN_FIXTURE_SESSION_IDS: [&str; 6] = [
    "ses_turn_ended",
    "ses_turn_in_progress",
    "ses_turn_mid_text",
    "ses_turn_error",
    "ses_turn_interrupted",
    "ses_turn_prompt",
];

/// The one root session of `real-session.sql`, which has one subagent.
pub const REAL_FIXTURE_SESSION_ID: &str = "ses_eca9d340dffeYAQbLGdj5EybWf";

pub struct OpenCodeStore {
    /// The data home.
    dir: TempDir,
    /// `<data home>/opencode`.
    root: PathBuf,
}

impl OpenCodeStore {
    pub fn from_sql(sql: &str) -> Self {
        let store = Self::empty();
        let conn = Connection::open(store.db_path()).unwrap();
        conn.pragma_update(None, "journal_mode", "wal").unwrap();
        conn.execute_batch(sql).unwrap();
        drop(conn);
        store
    }

    /// An OpenCode data directory with nothing in it yet.
    fn empty() -> Self {
        let dir = TempDir::new().unwrap();
        let root = dir.path().join("opencode");
        std::fs::create_dir(&root).unwrap();
        Self { dir, root }
    }

    pub fn fixture() -> Self {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/opencode/session-tree.sql");
        Self::from_sql(&std::fs::read_to_string(path).unwrap())
    }

    /// The anonymized real session of `real-session.sql`: one root with one
    /// subagent, kept apart from the synthetic store so the tests that count
    /// its sessions keep their counts.
    pub fn real_fixture() -> Self {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/opencode/real-session.sql");
        Self::from_sql(&std::fs::read_to_string(path).unwrap())
    }

    /// `real-session.sql` with a Cache rewrite after a long tool (spec
    /// #504): the same root session id, in a store of its own.
    pub fn rewrite_fixture() -> Self {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/opencode/rewrite-session.sql");
        Self::from_sql(&std::fs::read_to_string(path).unwrap())
    }

    /// The synthetic sessions of the Agent turn, kept apart from the other
    /// synthetic store so the tests that count its sessions keep their
    /// counts.
    pub fn turns_fixture() -> Self {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/turns/opencode/turns.sql");
        Self::from_sql(&std::fs::read_to_string(path).unwrap())
    }

    /// A data directory with an empty file where the database would be: not
    /// an SQLite database at all.
    pub fn not_a_database() -> Self {
        let store = Self::empty();
        std::fs::write(store.db_path(), "this is not a database").unwrap();
        store
    }

    /// The `$XDG_DATA_HOME` this data directory is found from.
    pub fn data_home(&self) -> &Path {
        self.dir.path()
    }

    /// OpenCode's data directory: its Session store's root.
    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn db_path(&self) -> PathBuf {
        self.root().join("opencode.db")
    }

    /// A writer, as OpenCode's service is to its own database.
    pub fn writer(&self) -> Connection {
        Connection::open(self.db_path()).unwrap()
    }
}
