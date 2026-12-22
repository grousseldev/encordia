//! The SQLite **Archive** (ADR 0003): opening the file, its schema and
//! versioning, the pure byte-level line storage the raw layer relies on,
//! and indexing one Source's sessions into it.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::fs;
use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use chrono::{DateTime, SecondsFormat, Utc};
use encordia_core::execution::{StepStatus, StopReason, StoppedFrom, UnitState};
use encordia_core::model::{AgentTurn, LlmCallUsage, RecordedCost, Session, TokenKindCosts, Usage};
use encordia_core::pricing::{CostSum, ModelPrice, PriceHistory, PriceTable, calls_cost};
use encordia_core::source::{
    DiscoveredSession, FileFingerprint, FileKind, Fingerprint, SessionFile, SourceAdapter,
    SourceError,
};
use encordia_core::stats::{AgentKind, PeriodProject, PeriodSession, SessionCalls, ToolSpan};
use encordia_core::stats::{DatedSpan, Interval, StateInterval, activity_intervals};
use encordia_core::workflow::Item;
use rusqlite::{Connection, OptionalExtension, Transaction, params};

use crate::project;
use crate::trigger_store;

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

/// The migrations, in order: entry `i` takes an Archive from version `i`
/// to `i + 1` (so a brand new file, at version 0, runs them all). The
/// first entry is the whole v1 schema; later ones only add to it.
const MIGRATIONS: [&str; 24] = [
    SCHEMA_V1_SQL,
    MIGRATION_V2_SQL,
    MIGRATION_V3_SQL,
    MIGRATION_V4_SQL,
    MIGRATION_V5_SQL,
    MIGRATION_V6_SQL,
    MIGRATION_V7_SQL,
    MIGRATION_V8_SQL,
    MIGRATION_V9_SQL,
    MIGRATION_V10_SQL,
    MIGRATION_V11_SQL,
    MIGRATION_V12_SQL,
    MIGRATION_V13_SQL,
    MIGRATION_V14_SQL,
    MIGRATION_V15_SQL,
    MIGRATION_V16_SQL,
    MIGRATION_V17_SQL,
    MIGRATION_V18_SQL,
    MIGRATION_V19_SQL,
    MIGRATION_V20_SQL,
    MIGRATION_V21_SQL,
    MIGRATION_V22_SQL,
    MIGRATION_V23_SQL,
    MIGRATION_V24_SQL,
];

/// The schema version that last added derived data (`llm_calls` in v11,
/// `tool_calls.ended_at` in v12): an Archive opened from an older one has
/// the derived rows of every archived session rebuilt from its raw layer
/// in the same transaction.
const DERIVED_REBUILD_VERSION: i64 = 12;

/// The Archive's schema version this build of encordia understands
/// (`PRAGMA user_version`): the number of [`MIGRATIONS`].
const SCHEMA_VERSION: i64 = MIGRATIONS.len() as i64;

/// How long a writer or reader waits for SQLite's lock before giving up,
/// so a concurrent reader and the writer thread never fail outright on a
/// short overlap. Only one write connection exists at a time, owned by
/// the writer thread (`index`, `index --watch` and `serve` all spawn
/// one, never two at once).
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

/// Opens `path` as an Encordia Archive, creating it and its schema on
/// first use, or migrating an older one in place.
///
/// Every open sets WAL mode and [`BUSY_TIMEOUT`]. `PRAGMA user_version`
/// records the schema version: any version below [`SCHEMA_VERSION`]
/// (0 is a brand new, empty file) runs the missing [`MIGRATIONS`] in
/// order, in one transaction, keeping every existing row; already at
/// [`SCHEMA_VERSION`] is used as is; any other version (a newer encordia
/// wrote it) is a hard error naming the file and both versions, instead
/// of reading or writing a file this build cannot understand.
pub fn open(path: &Path) -> Result<Connection> {
    // The Archive holds raw session lines: owner-only from its creation on,
    // so the `-wal` and `-shm` files SQLite derives from it are too.
    crate::private_fs::create_private_file(path)
        .with_context(|| format!("creating archive {}", path.display()))?;
    let mut conn =
        Connection::open(path).with_context(|| format!("opening archive {}", path.display()))?;
    conn.pragma_update(None, "journal_mode", "WAL")
        .with_context(|| format!("enabling WAL mode on {}", path.display()))?;
    restrict_archive_files(path)
        .with_context(|| format!("restricting the permissions of {}", path.display()))?;
    conn.busy_timeout(BUSY_TIMEOUT)
        .with_context(|| format!("setting the busy timeout on {}", path.display()))?;

    let version: i64 = conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .with_context(|| format!("reading the schema version of {}", path.display()))?;
    if (0..SCHEMA_VERSION).contains(&version) {
        migrate(&mut conn, version).with_context(|| {
            format!(
                "migrating the archive {} from schema version {version} to {SCHEMA_VERSION}",
                path.display()
            )
        })?;
    } else if version != SCHEMA_VERSION {
        bail!(
            "{} was written by an incompatible encordia version (schema version {version}, \
             this encordia expects version {SCHEMA_VERSION})",
            path.display()
        );
    }
    Ok(conn)
}

/// Makes the Archive and its WAL side files `0600` (Unix), also those of an
/// Archive an earlier version created with the user's umask.
fn restrict_archive_files(path: &Path) -> std::io::Result<()> {
    for suffix in ["", "-wal", "-shm"] {
        let mut file = path.as_os_str().to_owned();
        file.push(suffix);
        crate::private_fs::restrict_file(Path::new(&file))?;
    }
    Ok(())
}

/// Runs every migration from `from_version` up to [`SCHEMA_VERSION`] and
/// records the new version, all in one transaction: a failed step leaves
/// the Archive at `from_version`, untouched.
fn migrate(conn: &mut Connection, from_version: i64) -> Result<()> {
    let tx = conn
        .transaction()
        .context("starting the migration transaction")?;
    for sql in &MIGRATIONS[from_version as usize..] {
        tx.execute_batch(sql).context("running a migration step")?;
    }
    if from_version < DERIVED_REBUILD_VERSION {
        rebuild_all_derived(&tx).context("rebuilding the derived rows")?;
    }
    tx.pragma_update(None, "user_version", SCHEMA_VERSION)
        .context("recording the schema version")?;
    tx.commit().context("committing the migration")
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
const SCHEMA_V1_SQL: &str = "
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

/// The v1 -> v2 step (spec #63, ADR 0004): user data and the session ->
/// project attachment. Neither is derived from raw lines, so both live
/// outside ADR 0003's derived tables and a rebuild never touches them.
/// `projects` rows are never deleted, so an id is stable for the life of
/// the Archive; `declared` and `hidden` are written only by the declare
/// and hide operations. `session_projects` holds one row per session
/// attached to a project, frozen once written.
const MIGRATION_V2_SQL: &str = "
CREATE TABLE projects (
    id INTEGER PRIMARY KEY,
    root TEXT NOT NULL UNIQUE,
    declared INTEGER NOT NULL DEFAULT 0,
    hidden INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE session_projects (
    source TEXT NOT NULL,
    session_id TEXT NOT NULL,
    project_id INTEGER NOT NULL,
    worktree TEXT,
    PRIMARY KEY (source, session_id),
    FOREIGN KEY (project_id) REFERENCES projects (id)
);
";

/// The v2 -> v3 step (spec #72, ADR 0004): Launched sessions, the sessions
/// that ran in one of encordia's Terminals. User data like `projects`:
/// indexing never writes it, a rebuild of the derived tables never touches
/// it, and a row is not tied to the session being in the Archive yet (nor
/// still on disk). `requested_model` is stored but not exposed by the API.
const MIGRATION_V3_SQL: &str = "
CREATE TABLE launched_sessions (
    source TEXT NOT NULL,
    session_id TEXT NOT NULL,
    requested_model TEXT,
    name TEXT,
    launched_at TEXT NOT NULL,
    PRIMARY KEY (source, session_id)
);
";

/// The v3 -> v4 step (spec #97, ADR 0008): Workflows, the executions of a
/// Template. User data like `projects` and `launched_sessions`: indexing
/// never reads, rebuilds or deletes them, and a row is not tied to its
/// session being in the Archive (nor still on disk). `workflows` holds the
/// template's text as it was at launch; `workflow_steps` one row per step
/// of that text (its order is the text's), created `pending`. `status` is
/// a step status and `stop_reason` a stop reason as `encordia_core::execution`
/// spells them. `source` is a session source name (`claude-code` | `omp`),
/// so `(source, session_id)` joins a step to its session.
const MIGRATION_V4_SQL: &str = "
CREATE TABLE workflows (
    id INTEGER PRIMARY KEY,
    project_id INTEGER NOT NULL,
    template_name TEXT NOT NULL,
    template_text TEXT NOT NULL,
    name TEXT NOT NULL,
    cwd TEXT NOT NULL,
    started_at TEXT NOT NULL,
    ended_at TEXT,
    stop_reason TEXT,
    FOREIGN KEY (project_id) REFERENCES projects (id)
);

CREATE INDEX workflows_by_project ON workflows (project_id);

CREATE TABLE workflow_steps (
    workflow_id INTEGER NOT NULL,
    step_id TEXT NOT NULL,
    source TEXT NOT NULL,
    session_id TEXT,
    status TEXT NOT NULL,
    deliverable TEXT,
    failure TEXT,
    started_at TEXT,
    ended_at TEXT,
    PRIMARY KEY (workflow_id, step_id),
    FOREIGN KEY (workflow_id) REFERENCES workflows (id)
);

CREATE INDEX workflow_steps_by_session ON workflow_steps (source, session_id);
";

/// The v4 -> v5 step (spec #109, ADR 0009): when a step was taken over,
/// the user's Takeover of an autonomous step. `NULL` for every migrated
/// row and every step not taken over. User data like the rest of
/// `workflow_steps`: indexing never reads, rebuilds or deletes it.
const MIGRATION_V5_SQL: &str = "
ALTER TABLE workflow_steps ADD COLUMN taken_over_at TEXT;
";

/// The v5 -> v6 step (spec #123, ADR 0010): repeated steps, Retry and
/// Resume. User data like the rest of the Workflow tables: indexing never
/// reads, rebuilds or deletes it (ADR 0003, 0004).
///
/// `workflow_items` holds one row per frozen item of a repeated step, in
/// its `position` in the items block; `needs` is a JSON array of item ids;
/// `status` is a step status and `stopped_from` what the item was doing
/// when its Workflow was stopped (`running` | `waiting`).
///
/// `workflow_sessions` holds one row per session a step (`item_id` NULL) or
/// an item ran. A step's or item's current session is its row with no
/// `replaced_at`; an earlier one has `replaced_at`, `replaced_by`
/// (`retry` | `resume`) and, for a Retry, the `failure` it replaced. The
/// `(source, session_id)` index serves the session -> Workflow lookup.
///
/// `workflow_steps.session_id` and its index move into `workflow_sessions`
/// (a step's session starts when its step did, else when its Workflow
/// did); `workflow_steps` gains `stopped_from`, NULL for every migrated
/// step (a stop recorded before v6 did not say what the step was doing).
const MIGRATION_V6_SQL: &str = "
CREATE TABLE workflow_items (
    workflow_id INTEGER NOT NULL,
    step_id TEXT NOT NULL,
    item_id TEXT NOT NULL,
    position INTEGER NOT NULL,
    needs TEXT NOT NULL,
    prompt TEXT NOT NULL,
    status TEXT NOT NULL,
    deliverable TEXT,
    failure TEXT,
    started_at TEXT,
    ended_at TEXT,
    taken_over_at TEXT,
    stopped_from TEXT,
    PRIMARY KEY (workflow_id, step_id, item_id),
    FOREIGN KEY (workflow_id, step_id) REFERENCES workflow_steps (workflow_id, step_id)
);

CREATE TABLE workflow_sessions (
    id INTEGER PRIMARY KEY,
    workflow_id INTEGER NOT NULL,
    step_id TEXT NOT NULL,
    item_id TEXT,
    source TEXT NOT NULL,
    session_id TEXT NOT NULL,
    started_at TEXT NOT NULL,
    replaced_at TEXT,
    replaced_by TEXT,
    failure TEXT,
    FOREIGN KEY (workflow_id, step_id) REFERENCES workflow_steps (workflow_id, step_id)
);

CREATE INDEX workflow_sessions_by_session ON workflow_sessions (source, session_id);

CREATE UNIQUE INDEX workflow_sessions_current
    ON workflow_sessions (workflow_id, step_id, COALESCE(item_id, ''))
    WHERE replaced_at IS NULL;

INSERT INTO workflow_sessions (workflow_id, step_id, item_id, source, session_id, started_at)
SELECT ws.workflow_id, ws.step_id, NULL, ws.source, ws.session_id,
       COALESCE(ws.started_at, w.started_at)
FROM workflow_steps ws
JOIN workflows w ON w.id = ws.workflow_id
WHERE ws.session_id IS NOT NULL
ORDER BY ws.rowid;

DROP INDEX workflow_steps_by_session;
ALTER TABLE workflow_steps DROP COLUMN session_id;
ALTER TABLE workflow_steps ADD COLUMN stopped_from TEXT;
";

/// The v6 -> v7 step (spec #141, ADR 0011): the text the user gave a step
/// when launching its Workflow. NULL for a step that asks for no input and
/// for every migrated step. User data like the rest of `workflow_steps`:
/// written once, with the Workflow; indexing never reads, rebuilds or
/// deletes it.
const MIGRATION_V7_SQL: &str = "
ALTER TABLE workflow_steps ADD COLUMN input TEXT;
";

/// The v7 -> v8 step (spec #138, ADR 0013): where an item of a parallel step
/// works, its Item worktree (an absolute path) and its branch. NULL for an
/// item of a step that is not parallel and for every migrated item. Set when
/// the item's worktree is created, kept once the item is done. User data
/// like the rest of `workflow_items`: indexing never reads, rebuilds or
/// deletes it.
const MIGRATION_V8_SQL: &str = "
ALTER TABLE workflow_items ADD COLUMN worktree TEXT;
ALTER TABLE workflow_items ADD COLUMN branch TEXT;
";

/// The v8 -> v9 step (spec #138, ADR 0013): how the done item of a parallel
/// step was merged into the Workflow's directory. `merge_result` is
/// `merged` (`merge_commit` is then the sha of its merge commit) or
/// `nothing` (its branch had no commit); both NULL for any other item and
/// for every migrated item. Written in the same write as the item's
/// `done`. User data like the rest of `workflow_items`: indexing never
/// reads, rebuilds or deletes it.
const MIGRATION_V9_SQL: &str = "
ALTER TABLE workflow_items ADD COLUMN merge_result TEXT;
ALTER TABLE workflow_items ADD COLUMN merge_commit TEXT;
";

/// The v9 -> v10 step (spec #177, ADR 0014): a step's or item's Step diff.
/// `diff_base` is the sha of the git tree of its directory recorded when it
/// first started; `diff` the raw `git diff` text between that tree and the
/// directory when it stopped working (NULL while it still works, so its
/// diff is live); `diff_unavailable` the reason no diff can be given. All
/// three are NULL until the unit starts and for every migrated row. User
/// data like the rest of `workflow_steps` and `workflow_items`: indexing
/// never reads, rebuilds or deletes them, and a frozen diff has no size cap.
const MIGRATION_V10_SQL: &str = "
ALTER TABLE workflow_steps ADD COLUMN diff_base TEXT;
ALTER TABLE workflow_steps ADD COLUMN diff TEXT;
ALTER TABLE workflow_steps ADD COLUMN diff_unavailable TEXT;
ALTER TABLE workflow_items ADD COLUMN diff_base TEXT;
ALTER TABLE workflow_items ADD COLUMN diff TEXT;
ALTER TABLE workflow_items ADD COLUMN diff_unavailable TEXT;
";

/// The v10 -> v11 step (spec #214, ADR 0017 and 0018). `llm_calls` is
/// derived (ADR 0003, written by `rebuild_derived` and rebuilt for every
/// archived session by this very migration): one row per LLM call of an
/// agent, `position` being its place in the agent's calls, with its start
/// and end, model and provider, its four usage counters and what the Source
/// recorded for it (`recorded_cost`, and the Source's own split by token
/// kind when it writes one; NULL otherwise). `model_prices` is user data
/// (the Price history): one row per LiteLLM key and `valid_from`, with the
/// four per-token prices and the Context window (`max_input_tokens`, NULL
/// when the entry has none), added only when a model's price or window
/// changes. Indexing never reads, rebuilds or deletes it.
const MIGRATION_V11_SQL: &str = "
CREATE TABLE llm_calls (
    source TEXT NOT NULL,
    session_id TEXT NOT NULL,
    agent_id TEXT NOT NULL,
    position INTEGER NOT NULL,
    started_at TEXT,
    ended_at TEXT,
    model TEXT,
    provider TEXT,
    usage_input INTEGER NOT NULL,
    usage_output INTEGER NOT NULL,
    usage_cache_read INTEGER NOT NULL,
    usage_cache_write INTEGER NOT NULL,
    recorded_cost REAL,
    recorded_cost_input REAL,
    recorded_cost_output REAL,
    recorded_cost_cache_read REAL,
    recorded_cost_cache_write REAL,
    PRIMARY KEY (source, session_id, agent_id, position),
    FOREIGN KEY (source, session_id, agent_id) REFERENCES agents (source, session_id, id)
);

CREATE TABLE model_prices (
    model TEXT NOT NULL,
    valid_from TEXT NOT NULL,
    input_cost REAL NOT NULL,
    output_cost REAL NOT NULL,
    cache_read_cost REAL NOT NULL,
    cache_write_cost REAL NOT NULL,
    max_input_tokens INTEGER,
    PRIMARY KEY (model, valid_from)
);
";

/// The v11 -> v12 step (spec #214, ADR 0019): `tool_calls` gains `ended_at`, the
/// timestamp of the call's Tool result (derived, filled by the rebuild the
/// migration runs, see [`rebuild_all_derived`]), and `workflow_unit_states`,
/// the Status history of the steps and items, is created empty: one row per
/// dated interval a unit spent in a state (`running`, `gate`, `user`,
/// `queue` or `stopped`, `item_id` NULL for a step that does not repeat,
/// `ended_at` NULL while the interval is open). User data: indexing never
/// reads, rebuilds or deletes it, and a migrated Workflow has no row.
const MIGRATION_V12_SQL: &str = "
ALTER TABLE tool_calls ADD COLUMN ended_at TEXT;

CREATE TABLE workflow_unit_states (
    workflow_id INTEGER NOT NULL,
    step_id TEXT NOT NULL,
    item_id TEXT,
    state TEXT NOT NULL,
    started_at TEXT NOT NULL,
    ended_at TEXT,
    FOREIGN KEY (workflow_id) REFERENCES workflows (id)
);

CREATE INDEX workflow_unit_states_by_workflow ON workflow_unit_states (workflow_id);
";

/// The v12 -> v13 step (spec #238, ADR 0021): `workflows` gains
/// `cancelled_at`, the date of the user's Cancel (RFC 3339 text like the
/// other dates), NULL for a Workflow that was not cancelled and for every
/// migrated one. The `cancelled` status is derived from it and wins over
/// every other. User data: indexing never reads, rebuilds or deletes it.
const MIGRATION_V13_SQL: &str = "
ALTER TABLE workflows ADD COLUMN cancelled_at TEXT;
";

/// The v13 -> v14 step (spec #270, ticket #272, ADR 0027): `workflow_steps`
/// and `workflow_items` gain `warning`, the Step warning of the unit (text,
/// NULL for a unit that has none and for every migrated row). User data:
/// indexing never reads, rebuilds or deletes it.
const MIGRATION_V14_SQL: &str = "
ALTER TABLE workflow_steps ADD COLUMN warning TEXT;
ALTER TABLE workflow_items ADD COLUMN warning TEXT;
";

/// The v14 -> v15 step (spec #285, ticket #287, ADR 0028): `workflow_items`
/// gains the Conflict resolution an item recorded, `conflict_commit` (the
/// sha its resolution merges) and `conflict_files` (a JSON list of the
/// conflicting paths), nullable text, NULL for an item with no conflict and
/// for every migrated row. User data: indexing never reads, rebuilds or
/// deletes them.
const MIGRATION_V15_SQL: &str = "
ALTER TABLE workflow_items ADD COLUMN conflict_commit TEXT;
ALTER TABLE workflow_items ADD COLUMN conflict_files TEXT;
";

/// The v15 -> v16 step (spec #314, ticket #320, ADR 0031): `workflows`
/// gains `inputs`, the texts of the Workflow inputs the user gave at launch
/// (a JSON object from input id to text, nullable text, NULL for a Workflow
/// whose template declares none and for every migrated one). User data:
/// indexing and `rebuild_derived` never read, rebuild or delete it.
const MIGRATION_V16_SQL: &str = "
ALTER TABLE workflows ADD COLUMN inputs TEXT;
";

/// The v16 -> v17 step (spec #328, ticket #331, ADR 0032): `workflows` gains
/// `start_ref` and `start_commit`, where a Workflow launched in a Workflow
/// worktree started (the Start point's ref and the commit checked out;
/// nullable text, NULL for any other Workflow and for every migrated one).
/// User data: indexing and `rebuild_derived` never read, rebuild or delete
/// them.
const MIGRATION_V17_SQL: &str = "
ALTER TABLE workflows ADD COLUMN start_ref TEXT;
ALTER TABLE workflows ADD COLUMN start_commit TEXT;
";

/// The v17 -> v18 step (spec #353, ticket #356, ADR 0037): the Tracked
/// Sources, one row per Source the user chose a tracking for. `source` is a
/// session source name, `tracked` a boolean and `tracked_at` the RFC 3339
/// instant of the last choice. No row means the Source is not tracked. User
/// data like `projects` and `launched_sessions`: indexing and
/// `rebuild_derived` never read, rebuild or delete it. No measurement is
/// ever stored.
const MIGRATION_V18_SQL: &str = "
CREATE TABLE subscription_sources (
    source TEXT PRIMARY KEY,
    tracked INTEGER NOT NULL,
    tracked_at TEXT NOT NULL
);
";

/// The v18 -> v19 step (spec #387, ticket #389, ADR 0042 and 0043): the user
/// data of Triggers. Nothing here is derived from a Source's files: indexing
/// and `rebuild_derived` never read, rebuild or delete it. A trigger is
/// identified by (`project_id`, `name`).
///
/// - `trigger_armings`: one row per Arming, the current one only (re-arming
///   replaces it). `place_cwd` or `place_from` (exactly one is set) is the
///   local choice: a directory, or the ref a new Workflow worktree starts
///   from. `baseline_pending` is 1 until a check has consumed the
///   Occurrences present at Arming; `edge_result` is the edge mode's last
///   result (`success` | `failure`), reset at each Arming; `last_refusal` the
///   reason of the last recorded refusal, reset by a launch and by an
///   Arming; `removed` is 1 when the trigger's file is gone.
/// - `trigger_texts`: the texts the Arming accepted, in order (`position`),
///   each with its role and path.
/// - `trigger_consumed_keys`: the Occurrence keys that never launch again,
///   kept forever, with the Firing that consumed them (NULL for a Baseline
///   check).
/// - `trigger_pending`: the Occurrences deferred, to retry, with their
///   `values` as a JSON object.
/// - `trigger_firings`: what encordia decided for each Occurrence
///   (`outcome` `launched` | `deferred` | `refused`), `lapsed` when a cron
///   due time lapsed or a refused one is lost, `consumed_keys` as a JSON
///   array.
/// - `trigger_check_failures`: the Trigger check failures.
/// - `trigger_missed`: the Workflow ends a trigger did not fire for because
///   the Trigger pause was on or the trigger needed review (`cause`
///   `paused` | `needs_review`), once per Workflow.
/// - `trigger_pause`: the Trigger pause, at most one row (`id` 1); no row
///   means not paused.
/// - `trigger_check_sessions`: the link from an agent check's session to its
///   trigger.
///
/// `workflows.firing_id` links a Workflow to the Firing that launched it;
/// NULL for every migrated Workflow and every Run box launch.
const MIGRATION_V19_SQL: &str = "
CREATE TABLE trigger_armings (
    project_id INTEGER NOT NULL,
    name TEXT NOT NULL,
    kind TEXT NOT NULL,
    armed_at TEXT NOT NULL,
    place_cwd TEXT,
    place_from TEXT,
    baseline_pending INTEGER NOT NULL,
    edge_result TEXT,
    last_refusal TEXT,
    removed INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (project_id, name),
    FOREIGN KEY (project_id) REFERENCES projects (id)
);

CREATE TABLE trigger_texts (
    project_id INTEGER NOT NULL,
    name TEXT NOT NULL,
    position INTEGER NOT NULL,
    role TEXT NOT NULL,
    path TEXT NOT NULL,
    text TEXT NOT NULL,
    PRIMARY KEY (project_id, name, position),
    FOREIGN KEY (project_id, name) REFERENCES trigger_armings (project_id, name)
);

CREATE TABLE trigger_consumed_keys (
    project_id INTEGER NOT NULL,
    name TEXT NOT NULL,
    key TEXT NOT NULL,
    consumed_at TEXT NOT NULL,
    firing_id INTEGER,
    PRIMARY KEY (project_id, name, key)
);

CREATE TABLE trigger_pending (
    project_id INTEGER NOT NULL,
    name TEXT NOT NULL,
    key TEXT NOT NULL,
    subject TEXT,
    found_values TEXT NOT NULL,
    found_at TEXT NOT NULL,
    PRIMARY KEY (project_id, name, key)
);

CREATE TABLE trigger_firings (
    id INTEGER PRIMARY KEY,
    project_id INTEGER NOT NULL,
    name TEXT NOT NULL,
    fired_at TEXT NOT NULL,
    key TEXT NOT NULL,
    subject TEXT,
    found_values TEXT NOT NULL,
    outcome TEXT NOT NULL,
    reason TEXT,
    workflow_id INTEGER,
    lapsed INTEGER NOT NULL,
    consumed_keys TEXT NOT NULL
);

CREATE INDEX trigger_firings_by_trigger ON trigger_firings (project_id, name);

CREATE TABLE trigger_check_failures (
    id INTEGER PRIMARY KEY,
    project_id INTEGER NOT NULL,
    name TEXT NOT NULL,
    failed_at TEXT NOT NULL,
    reason TEXT NOT NULL
);

CREATE INDEX trigger_check_failures_by_trigger ON trigger_check_failures (project_id, name);

CREATE TABLE trigger_missed (
    project_id INTEGER NOT NULL,
    name TEXT NOT NULL,
    workflow_id INTEGER NOT NULL,
    cause TEXT NOT NULL,
    missed_at TEXT NOT NULL,
    PRIMARY KEY (project_id, name, workflow_id)
);

CREATE TABLE trigger_pause (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    since TEXT NOT NULL
);

CREATE TABLE trigger_check_sessions (
    source TEXT NOT NULL,
    session_id TEXT NOT NULL,
    project_id INTEGER NOT NULL,
    name TEXT NOT NULL,
    checked_at TEXT NOT NULL,
    PRIMARY KEY (source, session_id)
);

ALTER TABLE workflows ADD COLUMN firing_id INTEGER;
";

/// The v19 -> v20 step (spec #407, ticket #414, ADR 0047): a trigger's Last
/// check is kept with its Arming. `trigger_armings` gains nullable columns,
/// all NULL for every migrated row and reset to NULL at each Arming. User
/// data: indexing and `rebuild_derived` never read, rebuild or delete them.
///
/// - `check_started_at`: the start of the latest `command` or `agent` check,
///   the base of `every`;
/// - `check_in_progress`: 1 from the start of such a check to its end;
/// - `last_check_started_at` and `last_check_ended_at`: the latest finished
///   check;
/// - `last_check_outcome` (`found` | `failed`), `last_check_found` (the number
///   of Occurrences, NULL when failed) and `last_check_baseline` (1 for the
///   Baseline check);
/// - `last_check_workflow_id`: the Workflow whose end a `workflow_end` check
///   looked at.
const MIGRATION_V20_SQL: &str = "
ALTER TABLE trigger_armings ADD COLUMN check_started_at TEXT;
ALTER TABLE trigger_armings ADD COLUMN check_in_progress INTEGER;
ALTER TABLE trigger_armings ADD COLUMN last_check_started_at TEXT;
ALTER TABLE trigger_armings ADD COLUMN last_check_ended_at TEXT;
ALTER TABLE trigger_armings ADD COLUMN last_check_outcome TEXT;
ALTER TABLE trigger_armings ADD COLUMN last_check_found INTEGER;
ALTER TABLE trigger_armings ADD COLUMN last_check_baseline INTEGER;
ALTER TABLE trigger_armings ADD COLUMN last_check_workflow_id INTEGER;
";

/// The v20 -> v21 step (spec #449, ticket #450, ADR 0049): the Last check and
/// each Firing say whether they came from a Manual check. Both columns are
/// nullable: every migrated row keeps NULL, read as false, and an Arming
/// resets `last_check_manual` with the other Last check columns. User data:
/// `rebuild_derived` never rebuilds them.
const MIGRATION_V21_SQL: &str = "
ALTER TABLE trigger_armings ADD COLUMN last_check_manual INTEGER;
ALTER TABLE trigger_firings ADD COLUMN manual INTEGER;
";

/// The v21 -> v22 step (spec #636, ticket #637, ADR 0061): `workflows` gains
/// `worktree_cleanup`, what the Worktree cleanup of the Workflow's Workflow
/// worktree did: `removed` or `kept: <reason>`; NULL when no cleanup was
/// made (no Workflow worktree, a Workflow not `done` nor `cancelled`, every
/// migrated one). User data: indexing and `rebuild_derived` never read,
/// rebuild or delete it.
const MIGRATION_V22_SQL: &str = "
ALTER TABLE workflows ADD COLUMN worktree_cleanup TEXT;
";

/// The v22 -> v23 step (spec #651, ticket #655, ADR 0066): `workflows` gains
/// `includes`, the Include commits frozen with the Workflow: a JSON object,
/// alias -> `{repository, ref, commit}`; NULL for a Workflow that uses no
/// Shared skill and for every migrated one. User data: indexing and
/// `rebuild_derived` never read, rebuild or delete it.
const MIGRATION_V23_SQL: &str = "
ALTER TABLE workflows ADD COLUMN includes TEXT;
";

/// The v23 -> v24 step (spec #651, ticket #658, ADR 0068):
/// `trigger_armings` gains `includes`, the Include commit an Arming froze: a
/// JSON object, alias -> `{repository, ref, commit}`; NULL for an Arming of a
/// trigger that uses no Include and for every migrated one. User data:
/// indexing and `rebuild_derived` never read, rebuild or delete it.
const MIGRATION_V24_SQL: &str = "
ALTER TABLE trigger_armings ADD COLUMN includes TEXT;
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
///
/// It also carries the [`AgentTurn`] of the session's Main agent as the
/// Source just wrote it (ADR 0048), for the Workflow engine only: in memory,
/// never archived and never part of the SSE payload. `main_agent_turn_facts`
/// is how many turn facts the Main agent holds (0 when there is none).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionChange {
    pub source: String,
    pub session_id: String,
    pub kind: SessionChangeKind,
    pub main_agent_turn: Option<AgentTurn>,
    pub main_agent_turn_facts: usize,
}

impl fmt::Display for SessionChange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}: {}", self.source, self.session_id, self.kind)
    }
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
/// unchanged, from the archived files' fingerprints (`None` when no
/// `raw_sessions` row matches this Session reference yet) and the
/// fingerprints its Source gives right now.
///
/// Not archived → [`Change::New`]. Otherwise: any file the Source gives
/// that is missing from the archive, or archived with a different
/// fingerprint, → [`Change::Updated`]. A file present only in the archive
/// (gone from the Source since) is not by itself a change: it stays
/// archived, untouched. Everything else → [`Change::Unchanged`], and the
/// session is not read.
fn decide_change(archived: Option<&[FileFingerprint]>, found: &[FileFingerprint]) -> Change {
    let Some(archived) = archived else {
        return Change::New;
    };
    if found.iter().any(|file| !archived.contains(file)) {
        Change::Updated
    } else {
        Change::Unchanged
    }
}

/// The archived files' fingerprints of the session whose `raw_sessions`
/// row has this exact Session reference, or `None` when no such session is
/// archived. Looking a session up by its reference first, before anything
/// is read or parsed, is what lets an unchanged session be skipped without
/// reading it.
fn archived_files_by_reference(
    conn: &Connection,
    source: &str,
    reference: &str,
) -> Result<Option<Vec<FileFingerprint>>> {
    let session_id: Option<String> = conn
        .query_row(
            "SELECT session_id FROM raw_sessions WHERE source = ?1 AND main_file_path = ?2",
            params![source, reference],
            |row| row.get(0),
        )
        .optional()
        .context("looking up the archived session by its reference")?;
    let Some(session_id) = session_id else {
        return Ok(None);
    };
    let files = archived_fingerprints(conn, source, &session_id)?;
    Ok(Some(files))
}

/// Every archived file's fingerprint for one session, in no particular
/// order (only [`decide_change`] reads this, which does not care about
/// order).
fn archived_fingerprints(
    conn: &Connection,
    source: &str,
    session_id: &str,
) -> Result<Vec<FileFingerprint>> {
    let mut stmt = conn
        .prepare(
            "SELECT relative_path, size, mtime_ns FROM raw_files \
             WHERE source = ?1 AND session_id = ?2",
        )
        .context("preparing the archived fingerprints query")?;
    stmt.query_map(params![source, session_id], |row| {
        Ok(FileFingerprint {
            relative_path: row.get(0)?,
            fingerprint: Fingerprint {
                size: row.get(1)?,
                version: row.get(2)?,
            },
        })
    })
    .context("querying the archived fingerprints")?
    .collect::<rusqlite::Result<Vec<_>>>()
    .context("reading the archived fingerprints")
}

/// Whether some session of this Source is already archived under this id,
/// whatever its Session reference: tells a session that changed folder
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

/// Indexes sessions already found in a Source's Session store at `root`
/// ([`SourceAdapter::discover`]) into `conn`: the indexing step of
/// [`index_source`], on its own so a batch during watching can treat a
/// discovery failure (e.g. the root was deleted) as a warning instead of
/// the error [`index_source`] returns for plain `index`.
pub fn index_discovered(
    conn: &mut Connection,
    adapter: &dyn SourceAdapter,
    root: &Path,
    discovered: &[DiscoveredSession],
) -> Result<(IndexCounts, Vec<SessionChange>)> {
    let mut counts = IndexCounts::default();
    let mut changes = Vec::new();
    for session in discovered {
        index_one_session(conn, adapter, root, session, &mut counts, &mut changes)?;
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
    let discovered = adapter.discover(root).with_context(|| {
        format!(
            "scanning {} sessions under {}",
            adapter.name(),
            root.display()
        )
    })?;
    index_discovered(conn, adapter, root, &discovered)
}

/// Indexes one session: compares the fingerprints its Source gave with the
/// archived ones, and, if it changed, reads it, writes its raw lines and
/// rebuilds its derived rows in one transaction. A session whose files
/// cannot be fingerprinted or read, or whose main file is not a session, is
/// skipped: warned on stderr, counted, nothing written, `Ok(())` so the run
/// goes on to the next session. Only a genuine Archive error (a failed SQL
/// statement) is returned as `Err`.
fn index_one_session(
    conn: &mut Connection,
    adapter: &dyn SourceAdapter,
    root: &Path,
    discovered: &DiscoveredSession,
    counts: &mut IndexCounts,
    changes: &mut Vec<SessionChange>,
) -> Result<()> {
    let source = adapter.name();
    let reference = discovered.reference.as_str();
    let found = match &discovered.files {
        Ok(found) => found,
        Err(err) => return skip(counts, reference, err),
    };

    let archived = archived_files_by_reference(conn, source, reference)?;
    let change = decide_change(archived.as_deref(), found);
    if change == Change::Unchanged {
        counts.unchanged += 1;
        return Ok(());
    }

    // New or updated: read every file once, and parse it to learn the
    // session id (the archive is keyed by id, not by reference).
    let read = match adapter.read_session(root, reference) {
        Ok(read) => read,
        Err(err) => return skip(counts, reference, &err),
    };
    // A file that failed to read would make the stored fingerprints
    // describe a session this pass did not archive whole.
    if let Some(issue) = read.issues.first() {
        return skip(
            counts,
            reference,
            &format!("cannot read {}: {}", issue.file, issue.message),
        );
    }
    let files = read.files;
    let session = match adapter.parse_session(&files) {
        Ok(session) => session,
        Err(SourceError::NotASession(_)) => return skip(counts, reference, &"not a session"),
        Err(err) => return skip(counts, reference, &err),
    };
    let session_id = session.id.clone();
    let main_agent_turn = session.main_agent().and_then(|agent| agent.turn);
    let main_agent_turn_facts = session
        .main_agent()
        .map_or(0, |agent| agent.turn_fact_count);
    // New under this reference, but maybe already archived under another
    // one (the session's folder moved): that counts as updated.
    let is_new = change == Change::New && !session_exists(conn, source, &session_id)?;

    let tx = conn
        .transaction()
        .context("starting the session's transaction")?;
    tx.execute(
        "INSERT INTO raw_sessions (source, session_id, main_file_path) VALUES (?1, ?2, ?3)
         ON CONFLICT (source, session_id) DO UPDATE SET main_file_path = excluded.main_file_path",
        params![source, session_id, reference],
    )
    .context("upserting the raw session")?;
    for file in &files {
        write_raw_file(
            &tx,
            source,
            &session_id,
            &file.relative_path,
            &file.content,
            file.fingerprint,
            file.kind,
        )?;
    }
    rebuild_derived(&tx, adapter, source, &session_id)?;
    attach_session(&tx, source, &session_id)?;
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
        main_agent_turn,
        main_agent_turn_facts,
    });
    Ok(())
}

/// Prints a `warning:` line naming the session's `reference` and `reason`
/// on stderr (`eprintln!`, not `tracing`, so it always shows: same choice
/// as the price table), counts the session skipped, and returns `Ok(())` so
/// indexing goes on to the next session.
fn skip(counts: &mut IndexCounts, reference: &str, reason: &dyn std::fmt::Display) -> Result<()> {
    eprintln!("warning: skipping {reference}: {reason}");
    counts.skipped += 1;
    Ok(())
}

/// Replaces one file's archived raw lines and its `raw_files` row: the
/// file the Source gives always wins over what was archived before.
///
/// A [`FileKind::Rewritten`] file (rows the Source updates in place, ADR
/// 0022) is not touched when its fingerprint is the archived one, and is
/// otherwise always rewritten whole: an earlier row can change without the
/// content's length changing, which the append check below cannot see, and
/// its fingerprint's size (a row count) is no byte length.
///
/// An already-archived [`FileKind::Appended`] file first gets a safety check
/// (ticket #35),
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
    fingerprint: Fingerprint,
    kind: FileKind,
) -> Result<()> {
    if let Some(archived) = archived_file(tx, source, session_id, relative_path)? {
        if kind == FileKind::Rewritten {
            if archived.fingerprint == fingerprint {
                return Ok(());
            }
        } else {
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
                    fingerprint,
                    &archived,
                );
            }
        }
    }

    rewrite_raw_file(tx, source, session_id, relative_path, content, fingerprint)
}

/// What the Archive already holds for one file, as the append needs it:
/// its `raw_files` fingerprint and offset, and how many of its archived lines
/// are complete.
struct ArchivedFile {
    /// What is stored with the file (`size` and `mtime_ns`).
    fingerprint: Fingerprint,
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
            "SELECT size, mtime_ns, offset FROM raw_files \
             WHERE source = ?1 AND session_id = ?2 AND relative_path = ?3",
            params![source, session_id, relative_path],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            },
        )
        .optional()
        .context("looking up the file's previous raw_files row")?;
    let Some((size, version, offset)) = row else {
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
        fingerprint: Fingerprint { size, version },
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
/// line (if the file had one, `archived.fingerprint.size > archived.offset`), splits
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
    fingerprint: Fingerprint,
    archived: &ArchivedFile,
) -> Result<()> {
    let complete_lines = archived.complete_lines;
    if archived.fingerprint.size > archived.offset {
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
            fingerprint.size,
            fingerprint.version,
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
    fingerprint: Fingerprint,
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
            fingerprint.size,
            fingerprint.version,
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
            // A fingerprint is what a Source's own read gives, stored in
            // `raw_files`; `parse_session` never reads it.
            fingerprint: Fingerprint::default(),
            // Nor the kind: it only decides how a write follows a change.
            kind: FileKind::default(),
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
    write_derived(tx, source, session_id, &session)
}

/// Rebuilds the derived rows of every archived session from its raw layer,
/// in the caller's transaction: what a migration that adds derived data
/// runs. A session this build cannot re-parse (a Source it does not know,
/// raw lines that are no session any more) is warned about on stderr and
/// keeps the derived rows it has: opening an Archive never fails on it.
fn rebuild_all_derived(tx: &Transaction) -> Result<()> {
    let sessions: Vec<(String, String)> = {
        let mut stmt = tx
            .prepare("SELECT source, session_id FROM raw_sessions")
            .context("preparing the archived sessions query")?;
        stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .context("querying the archived sessions")?
            .collect::<rusqlite::Result<_>>()
            .context("reading the archived sessions")?
    };
    for (source, session_id) in sessions {
        let Some(adapter) = crate::adapter_named(&source) else {
            eprintln!("warning: not rebuilding {source}/{session_id}: unknown source");
            continue;
        };
        let files = read_archived_files(tx, &source, &session_id)?;
        match adapter.parse_session(&files) {
            Ok(session) => write_derived(tx, &source, &session_id, &session)?,
            Err(err) => {
                eprintln!("warning: not rebuilding {source}/{session_id}: {err}");
            }
        }
    }
    Ok(())
}

/// Replaces one session's derived rows with those of `session`.
fn write_derived(
    tx: &Transaction,
    source: &str,
    session_id: &str,
    session: &Session,
) -> Result<()> {
    for table in [
        "parse_issues",
        "llm_calls",
        "tool_calls",
        "agents",
        "sessions",
    ] {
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
                     source, session_id, agent_id, position, tool_call_id, name, is_error,
                     started_at, ended_at
                 ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)",
                params![
                    source,
                    session_id,
                    agent.id,
                    position as i64,
                    tool_call.id,
                    tool_call.name,
                    tool_call.is_error,
                    tool_call.started_at.map(|t| t.to_rfc3339()),
                    tool_call.ended_at.map(|t| t.to_rfc3339()),
                ],
            )
            .context("inserting a derived tool call row")?;
        }

        for (position, call) in agent.calls.iter().enumerate() {
            let by_kind = call.recorded_cost.and_then(|cost| cost.by_kind);
            tx.execute(
                "INSERT INTO llm_calls (
                     source, session_id, agent_id, position, started_at, ended_at, model, provider,
                     usage_input, usage_output, usage_cache_read, usage_cache_write,
                     recorded_cost, recorded_cost_input, recorded_cost_output,
                     recorded_cost_cache_read, recorded_cost_cache_write
                 ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17)",
                params![
                    source,
                    session_id,
                    agent.id,
                    position as i64,
                    call.started_at.map(|t| t.to_rfc3339()),
                    call.ended_at.map(|t| t.to_rfc3339()),
                    call.model,
                    call.provider,
                    call.usage.input as i64,
                    call.usage.output as i64,
                    call.usage.cache_read as i64,
                    call.usage.cache_write as i64,
                    call.recorded_cost.map(|cost| cost.total),
                    by_kind.map(|kinds| kinds.input),
                    by_kind.map(|kinds| kinds.output),
                    by_kind.map(|kinds| kinds.cache_read),
                    by_kind.map(|kinds| kinds.cache_write),
                ],
            )
            .context("inserting a derived LLM call row")?;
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

/// The id of the `projects` row for `root`, created when this root is
/// new. An existing row is left untouched: its `declared` and `hidden`
/// flags are user data (ADR 0004), written only by the declare and hide
/// operations.
fn project_id_for_root(tx: &Transaction, root: &str) -> Result<i64> {
    tx.execute(
        "INSERT INTO projects (root) VALUES (?1) ON CONFLICT (root) DO NOTHING",
        params![root],
    )
    .context("creating the project")?;
    tx.query_row(
        "SELECT id FROM projects WHERE root = ?1",
        params![root],
        |row| row.get(0),
    )
    .context("reading the project id")
}

/// Attaches one archived session to its project (spec #63), from the
/// `cwd` of its derived `sessions` row: resolves it with
/// [`project::resolve`] and writes the `session_projects` row. Does
/// nothing when the session is already attached (the attachment is
/// frozen: a changed `cwd` or a directory that disappeared never
/// recomputes it) or has no `cwd` (it then belongs to the virtual "No
/// project" and nothing is stored). Returns whether it attached the
/// session. Runs in the caller's transaction.
fn attach_session(tx: &Transaction, source: &str, session_id: &str) -> Result<bool> {
    let attached: Option<i64> = tx
        .query_row(
            "SELECT 1 FROM session_projects WHERE source = ?1 AND session_id = ?2",
            params![source, session_id],
            |row| row.get(0),
        )
        .optional()
        .context("checking whether the session is attached to a project")?;
    if attached.is_some() {
        return Ok(false);
    }
    let cwd: Option<Option<String>> = tx
        .query_row(
            "SELECT cwd FROM sessions WHERE source = ?1 AND session_id = ?2",
            params![source, session_id],
            |row| row.get(0),
        )
        .optional()
        .context("reading the session's working directory")?;
    let Some(cwd) = cwd.flatten().filter(|cwd| !cwd.is_empty()) else {
        return Ok(false);
    };

    let resolution = project::resolve(Path::new(&cwd));
    let project_id = project_id_for_root(tx, &resolution.root.to_string_lossy())?;
    tx.execute(
        "INSERT INTO session_projects (source, session_id, project_id, worktree)
         VALUES (?1, ?2, ?3, ?4)",
        params![source, session_id, project_id, resolution.worktree],
    )
    .context("attaching the session to its project")?;
    Ok(true)
}

/// Attaches every archived session that has a `cwd` but no project yet,
/// in one transaction, and returns how many it attached: the sessions of
/// an Archive created before projects existed, or first indexed before
/// their `cwd` appeared. Works from the derived `sessions` rows alone, so
/// a session whose files the Source already deleted is attached too.
/// Run at the start of every full index, before any Source is scanned.
pub fn backfill_projects(conn: &mut Connection) -> Result<u32> {
    let tx = conn
        .transaction()
        .context("starting the project backfill transaction")?;
    let pending: Vec<(String, String)> = {
        let mut stmt = tx
            .prepare(
                "SELECT s.source, s.session_id FROM sessions s
                 WHERE s.cwd IS NOT NULL AND s.cwd <> ''
                   AND NOT EXISTS (
                       SELECT 1 FROM session_projects sp
                       WHERE sp.source = s.source AND sp.session_id = s.session_id
                   )",
            )
            .context("preparing the unattached sessions query")?;
        stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .context("querying the unattached sessions")?
            .collect::<rusqlite::Result<_>>()
            .context("reading the unattached sessions")?
    };
    let mut attached = 0;
    for (source, session_id) in pending {
        if attach_session(&tx, &source, &session_id)? {
            attached += 1;
        }
    }
    tx.commit()
        .context("committing the project backfill transaction")?;
    Ok(attached)
}

/// What [`declare_project`] did: the project's id, and whether its root
/// was new (a `projects` row was created) rather than already known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeclaredProject {
    pub id: i64,
    pub created: bool,
}

/// Why [`declare_project`] failed: `Invalid` carries the message to show
/// the user (the typed path is not usable), `Archive` a failure of the
/// Archive itself.
#[derive(Debug)]
pub enum DeclareError {
    Invalid(String),
    Archive(anyhow::Error),
}

/// Declares the project of the directory `path` (spec #63). `path` must
/// be absolute and an existing directory, else
/// [`DeclareError::Invalid`] with a message for the user. Its symlinks
/// are resolved first (`fs::canonicalize`): a Source records a session's
/// working directory the same way (`getcwd`), so a path typed through a
/// symlink declares the project its sessions are attached to. It is then
/// resolved with [`project::resolve`] (so a subdirectory or a worktree
/// declares its repository, as indexing would attach it); the `projects` row is
/// created when the root is new, `declared` is set and `hidden` cleared,
/// in one transaction. An already known project keeps its id and its
/// sessions. One of the only two writers of the user data flags (with
/// [`set_project_hidden`]): indexing and rebuilds never touch them
/// (ADR 0004).
pub fn declare_project(
    conn: &mut Connection,
    path: &Path,
) -> std::result::Result<DeclaredProject, DeclareError> {
    if !path.is_absolute() {
        return Err(DeclareError::Invalid("path must be absolute".to_string()));
    }
    match fs::metadata(path) {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => {
            return Err(DeclareError::Invalid("path is not a directory".to_string()));
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(DeclareError::Invalid("path does not exist".to_string()));
        }
        Err(err) => {
            return Err(DeclareError::Invalid(format!("cannot read path: {err}")));
        }
    }
    let path = fs::canonicalize(path)
        .map_err(|err| DeclareError::Invalid(format!("cannot read path: {err}")))?;
    let root = project::resolve(&path).root.to_string_lossy().into_owned();
    let tx = conn
        .transaction()
        .context("starting the declare transaction")
        .map_err(DeclareError::Archive)?;
    let existed: bool = tx
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM projects WHERE root = ?1)",
            params![root],
            |row| row.get(0),
        )
        .context("checking whether the project is known")
        .map_err(DeclareError::Archive)?;
    let id = project_id_for_root(&tx, &root).map_err(DeclareError::Archive)?;
    tx.execute(
        "UPDATE projects SET declared = 1, hidden = 0 WHERE id = ?1",
        params![id],
    )
    .context("declaring the project")
    .map_err(DeclareError::Archive)?;
    tx.commit()
        .context("committing the declare transaction")
        .map_err(DeclareError::Archive)?;
    Ok(DeclaredProject {
        id,
        created: !existed,
    })
}

/// Sets the `hidden` flag of project `id` and nothing else (spec #63),
/// so hiding never changes `declared`, the id or the project's sessions.
/// Returns whether a project has this id. With [`declare_project`], the
/// only writer of the user data flags (ADR 0004).
pub fn set_project_hidden(conn: &Connection, id: i64, hidden: bool) -> Result<bool> {
    let changed = conn
        .execute(
            "UPDATE projects SET hidden = ?2 WHERE id = ?1",
            params![id, hidden],
        )
        .context("setting the project's hidden flag")?;
    Ok(changed > 0)
}

/// Records the user's choice to track `source`'s Subscription, or not
/// (spec #353, ADR 0037), at `at`. One row per Source: a second choice
/// replaces the first, the same value included, which then only moves
/// `tracked_at`. Returns whether the Source's tracking changed: a Source
/// with no row was not tracked. User data like the project flags: indexing
/// never touches it. The writer thread, the Archive's only writer, is its
/// only caller, so the read and the write do not race.
pub fn set_source_tracked(
    conn: &Connection,
    source: &str,
    tracked: bool,
    at: DateTime<Utc>,
) -> Result<bool> {
    let was_tracked: Option<bool> = conn
        .query_row(
            "SELECT tracked FROM subscription_sources WHERE source = ?1",
            params![source],
            |row| row.get(0),
        )
        .optional()
        .context("reading the Source's tracking")?;
    conn.execute(
        "INSERT INTO subscription_sources (source, tracked, tracked_at) VALUES (?1, ?2, ?3)
         ON CONFLICT (source) DO UPDATE SET tracked = ?2, tracked_at = ?3",
        params![
            source,
            tracked,
            at.to_rfc3339_opts(SecondsFormat::Millis, true)
        ],
    )
    .context("setting the Source's tracking")?;
    Ok(was_tracked.unwrap_or(false) != tracked)
}

/// The names of the Sources the user tracks (spec #353).
pub fn read_tracked_sources(conn: &Connection) -> Result<BTreeSet<String>> {
    let mut stmt = conn
        .prepare("SELECT source FROM subscription_sources WHERE tracked = 1")
        .context("preparing the read of the tracked Sources")?;
    let sources = stmt
        .query_map([], |row| row.get(0))
        .context("reading the tracked Sources")?
        .collect::<rusqlite::Result<BTreeSet<String>>>()
        .context("reading a tracked Source")?;
    Ok(sources)
}

/// Records a price table in the Price history (spec #214, ADR 0018), in one
/// transaction, and returns how many rows it added. A LiteLLM key gets a
/// row stamped `valid_from` when it has none, or when its prices or Context
/// window differ from its newest row's and `valid_from` is later than that
/// row's. A key the table no longer holds keeps its last row. Written by
/// `serve` at startup, on its write connection before the writer thread
/// exists; user data like the project flags: indexing and rebuilds never
/// touch it. `valid_from` is stored as fixed-width UTC text, so the
/// comparison of two stored dates is the comparison of their text.
pub fn record_model_prices(
    conn: &mut Connection,
    table: &PriceTable,
    valid_from: DateTime<Utc>,
) -> Result<usize> {
    let valid_from = valid_from.to_rfc3339_opts(SecondsFormat::Millis, true);
    let tx = conn
        .transaction()
        .context("starting the price recording transaction")?;
    let newest: HashMap<String, (String, ModelPrice)> = {
        let mut stmt = tx
            .prepare(
                "SELECT model, valid_from, input_cost, output_cost, cache_read_cost,
                        cache_write_cost, max_input_tokens
                 FROM model_prices p
                 WHERE valid_from = (SELECT MAX(valid_from) FROM model_prices WHERE model = p.model)",
            )
            .context("preparing the newest prices query")?;
        stmt.query_map([], |row| {
            Ok((row.get(0)?, (row.get(1)?, model_price_row(row)?)))
        })
        .context("querying the newest prices")?
        .collect::<rusqlite::Result<_>>()
        .context("reading the newest prices")?
    };

    let mut added = 0;
    {
        let mut insert = tx
            .prepare(
                "INSERT INTO model_prices (
                     model, valid_from, input_cost, output_cost, cache_read_cost,
                     cache_write_cost, max_input_tokens
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            )
            .context("preparing the price insert")?;
        for (model, price) in table.iter() {
            if let Some((newest_from, newest_price)) = newest.get(model)
                && (newest_price == price || valid_from <= *newest_from)
            {
                continue;
            }
            insert
                .execute(params![
                    model,
                    valid_from,
                    price.input,
                    price.output,
                    price.cache_read,
                    price.cache_write,
                    price.max_input_tokens.map(|tokens| tokens as i64),
                ])
                .context("inserting a price")?;
            added += 1;
        }
    }
    tx.commit()
        .context("committing the price recording transaction")?;
    Ok(added)
}

/// The price of one `model_prices` row whose columns 2 to 6 are
/// `input_cost`, `output_cost`, `cache_read_cost`, `cache_write_cost` and
/// `max_input_tokens`.
fn model_price_row(row: &rusqlite::Row) -> rusqlite::Result<ModelPrice> {
    let max_input_tokens: Option<i64> = row.get(6)?;
    Ok(ModelPrice {
        input: row.get(2)?,
        output: row.get(3)?,
        cache_read: row.get(4)?,
        cache_write: row.get(5)?,
        max_input_tokens: max_input_tokens.map(|tokens| tokens as u64),
    })
}

/// One date the Archive stores as RFC 3339 text, back into UTC: the one
/// parser of its date columns.
pub(crate) fn parse_utc(text: &str) -> std::result::Result<DateTime<Utc>, chrono::ParseError> {
    DateTime::parse_from_rfc3339(text).map(|date| date.with_timezone(&Utc))
}

/// The Price history the Archive holds (ADR 0018): every `model_prices` row
/// as a version of its LiteLLM key. What `serve` prices with, so that an
/// Archive alone, with no Price table to load, still prices every call. A
/// row whose `valid_from` cannot be read is an error: this build writes the
/// column, nothing else does.
pub fn load_price_history(conn: &Connection) -> Result<PriceHistory> {
    let mut stmt = conn
        .prepare(
            "SELECT model, valid_from, input_cost, output_cost, cache_read_cost,
                    cache_write_cost, max_input_tokens
             FROM model_prices",
        )
        .context("preparing the price history query")?;
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                model_price_row(row)?,
            ))
        })
        .context("querying the price history")?;
    let mut versions = Vec::new();
    for row in rows {
        let (model, valid_from, price) = row.context("reading the price history")?;
        let valid_from = parse_utc(&valid_from).with_context(|| {
            format!("price of {model} has an invalid valid_from {valid_from:?}")
        })?;
        versions.push((model, valid_from, price));
    }
    Ok(PriceHistory::from_versions(versions))
}

/// Records that a session ran in one of encordia's Terminals (spec #72,
/// ADR 0004): a Launched session, written by the writer thread only.
/// No row for `(source, session_id)`: inserted with `launched_at`. A row
/// exists: `launched_at` is kept, a non-empty `requested_model` / `name`
/// replaces the stored one and an empty or absent one keeps it. The row
/// does not need the session to be archived yet, or ever. User data, like
/// the project flags: indexing and rebuilds never touch it.
pub fn record_launched_session(
    conn: &Connection,
    source: &str,
    session_id: &str,
    requested_model: Option<&str>,
    name: Option<&str>,
    launched_at: DateTime<Utc>,
) -> Result<()> {
    conn.execute(
        "INSERT INTO launched_sessions (source, session_id, requested_model, name, launched_at)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT (source, session_id) DO UPDATE SET
             requested_model = COALESCE(excluded.requested_model, requested_model),
             name = COALESCE(excluded.name, name)",
        params![
            source,
            session_id,
            requested_model.filter(|model| !model.is_empty()),
            name.filter(|name| !name.is_empty()),
            launched_at.to_rfc3339()
        ],
    )
    .context("recording the launched session")?;
    Ok(())
}

/// A Workflow to record (spec #97, ADR 0008): its template frozen as text
/// and one step per step of that text, in template order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewWorkflow {
    pub project_id: i64,
    pub template_name: String,
    pub template_text: String,
    pub name: String,
    pub cwd: String,
    /// The texts of the Workflow inputs the template asks for, by input
    /// id, written with the Workflow and never again; empty when the
    /// template declares none (the column stays NULL).
    pub workflow_inputs: BTreeMap<String, String>,
    /// Where the Workflow started when it runs in a Workflow worktree,
    /// written with the Workflow and never again; `None` otherwise (both
    /// columns stay NULL).
    pub start: Option<WorkflowStart>,
    /// The Include commits the Workflow runs with, by alias, written with
    /// the Workflow and never again; empty when it uses no Shared skill (the
    /// column stays NULL).
    pub includes: BTreeMap<String, FrozenInclude>,
    pub steps: Vec<NewWorkflowStep>,
}

/// An Include as a Workflow froze it (schema v23): its Shared repository,
/// the ref it named and the Include commit that ref resolved to at launch.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FrozenInclude {
    pub repository: String,
    #[serde(rename = "ref")]
    pub reference: String,
    pub commit: String,
    /// What the Workflow or the Arming takes from this Include besides Shared
    /// skills, in this order when both; left out of the JSON when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub uses: Vec<IncludeUse>,
}

/// What a frozen Include brings, besides the Shared skills of a step.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IncludeUse {
    /// The Workflow's template comes from this Include (an Included
    /// template, spec #651, ticket #657): its skills are those of the Shared
    /// repository, read in the extraction.
    Template,
    /// The Trigger of the Arming is an Included trigger of this Include (spec
    /// #651, ticket #658): its `run` script is read in the extraction.
    Trigger,
}

impl FrozenInclude {
    /// `include` frozen at `commit`, for these `uses`.
    pub fn new(
        include: &encordia_core::includes::Include,
        commit: String,
        uses: Vec<IncludeUse>,
    ) -> FrozenInclude {
        FrozenInclude {
            repository: include.repository.clone(),
            reference: include.reference.clone(),
            commit,
            uses,
        }
    }

    pub fn is_used_as(&self, usage: IncludeUse) -> bool {
        self.uses.contains(&usage)
    }
}

/// The Start point a Workflow worktree was created at (milestone 6j, ADR
/// 0032): its ref as the Start points route names it and the commit that
/// was checked out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowStart {
    pub reference: String,
    pub commit: String,
}

impl From<&encordia_core::repository::StartPoint> for WorkflowStart {
    fn from(point: &encordia_core::repository::StartPoint) -> Self {
        WorkflowStart {
            reference: point.reference.clone(),
            commit: point.commit.clone(),
        }
    }
}

/// One step of a [`NewWorkflow`]: its id in the template, the name of the
/// Source it runs on (`claude-code` | `omp`) and, for a step that declares
/// an `input`, the text the user gave at launch, verbatim.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewWorkflowStep {
    pub step_id: String,
    pub source: String,
    pub input: Option<String>,
}

/// Records a Workflow and its steps, every step `pending` with nothing
/// else known yet, in one transaction; returns its id. Written by the
/// writer thread only. User data, like the project flags: indexing and
/// rebuilds never touch it (ADR 0003, 0004).
pub fn create_workflow(
    conn: &mut Connection,
    workflow: &NewWorkflow,
    started_at: DateTime<Utc>,
) -> Result<i64> {
    let tx = conn
        .transaction()
        .context("starting the workflow transaction")?;
    let id = insert_workflow(&tx, workflow, started_at)?;
    tx.commit().context("committing the workflow")?;
    Ok(id)
}

/// [`create_workflow`] for a Workflow a Trigger launches (milestone 10, spec
/// #387): the Workflow, its Firing (recorded as `launched` with the
/// Workflow's id), the keys the Firing consumes and the pending Occurrences
/// it drops are written in one transaction, and the Workflow links to its
/// Firing (`workflows.firing_id`). Returns the Workflow's id.
pub fn create_triggered_workflow(
    conn: &mut Connection,
    workflow: &NewWorkflow,
    firing: &trigger_store::NewFiring,
    started_at: DateTime<Utc>,
) -> Result<i64> {
    let tx = conn
        .transaction()
        .context("starting the workflow transaction")?;
    let id = insert_workflow(&tx, workflow, started_at)?;
    let firing = trigger_store::NewFiring {
        workflow_id: Some(id),
        ..firing.clone()
    };
    let firing_id = trigger_store::record_firing_in(&tx, &firing, started_at)?;
    tx.execute(
        "UPDATE workflows SET firing_id = ?2 WHERE id = ?1",
        params![id, firing_id],
    )
    .context("linking the workflow to its Firing")?;
    tx.commit().context("committing the workflow")?;
    Ok(id)
}

fn insert_workflow(
    tx: &rusqlite::Transaction,
    workflow: &NewWorkflow,
    started_at: DateTime<Utc>,
) -> Result<i64> {
    let inputs = if workflow.workflow_inputs.is_empty() {
        None
    } else {
        Some(
            serde_json::to_string(&workflow.workflow_inputs)
                .context("encoding the workflow inputs")?,
        )
    };
    let includes = if workflow.includes.is_empty() {
        None
    } else {
        Some(serde_json::to_string(&workflow.includes).context("encoding the includes")?)
    };
    tx.execute(
        "INSERT INTO workflows (project_id, template_name, template_text, name, cwd, started_at, inputs, start_ref, start_commit, includes)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            workflow.project_id,
            workflow.template_name,
            workflow.template_text,
            workflow.name,
            workflow.cwd,
            started_at.to_rfc3339(),
            inputs,
            workflow.start.as_ref().map(|start| &start.reference),
            workflow.start.as_ref().map(|start| &start.commit),
            includes
        ],
    )
    .context("recording the workflow")?;
    let id = tx.last_insert_rowid();
    for step in &workflow.steps {
        tx.execute(
            "INSERT INTO workflow_steps (workflow_id, step_id, source, status, input)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                id,
                step.step_id,
                step.source,
                StepStatus::Pending.as_str(),
                step.input
            ],
        )
        .context("recording a workflow step")?;
    }
    Ok(id)
}

/// What a step learned when it moved to `status` (spec #97): each of
/// `session_id`, `deliverable` and `failure` replaces the stored value
/// when given and keeps it when `None`. `workflow_ends` is set when this
/// change leaves the Workflow done, or failed with nothing left that can
/// start: its end date is written in the same transaction. `taken_over` is
/// set when this change is the user's Takeover of the step (spec #109): its
/// `taken_over_at` is set (kept if it already is), its own end date is
/// cleared (it is waiting for the user, it has not ended) and so is the
/// Workflow's, which a failed Workflow gets back to `waiting`, in the same
/// transaction. `retried` is set when this change starts a `failed` step
/// again after the user's Retry (spec #123): the step's current session
/// becomes an earlier one (`replaced_by` `retry`, the step's failure kept
/// with it, see [`replace_current_session`]), the step is cleared of its
/// failure, deliverable, end date and Takeover, and the Workflow's end date
/// is cleared, or set to `now` when the step failed again at once (a
/// program gone), all in the same transaction.
///
/// For a repeated step (spec #123), `status` is the step's derived status
/// and `item` is the change of the item that caused it, written in the same
/// transaction; `session_id`, `failure` and `taken_over` then stay `None`
/// and `false` (they are the item's), `deliverable` is the concatenation
/// once every item is done. `freeze` lists the items to freeze for the
/// steps that repeat over this one, all `pending`, in the same transaction
/// as this step's `done`. A Retry of an item (`item.retried`) does the same
/// for the item and clears the step's end date.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepUpdate {
    pub workflow_id: i64,
    pub step_id: String,
    pub status: StepStatus,
    pub session_id: Option<String>,
    pub deliverable: Option<String>,
    pub failure: Option<String>,
    pub workflow_ends: bool,
    pub taken_over: bool,
    pub retried: bool,
    pub item: Option<ItemUpdate>,
    /// What the Step diff of the step learned with this change.
    pub diff: DiffUpdate,
    pub freeze: Vec<ItemsToFreeze>,
    /// The state the unit this change is about (the item when `item` is
    /// set, else the step) enters, recorded in its Status history in the
    /// same transaction ([`record_unit_state`]); `None` for a change that
    /// only closes the open interval (`done`, `failed`, `pending`).
    pub state: Option<UnitState>,
    /// The change starts a new autonomous run of the unit's Source (a start,
    /// a refused gate, a Retry): the unit's Step warning, which described
    /// the previous run, is cleared in the same transaction. The unit is the
    /// item when `item` is set (a repeated step's own row never has one),
    /// else the step. A change that opens an interactive launch, or only
    /// records what a run learned (its session), keeps it.
    pub clears_warning: bool,
}

/// What an item of a repeated step learned when it moved to `status`, as
/// [`StepUpdate`] says of a step: `session_id`, `deliverable`, `failure`,
/// `worktree` and `merge` are kept when `None`; `taken_over` is the user's
/// Takeover of the item and `retried` the user's Retry of it
/// ([`StepUpdate::retried`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemUpdate {
    pub item_id: String,
    pub status: StepStatus,
    pub session_id: Option<String>,
    pub deliverable: Option<String>,
    pub failure: Option<String>,
    pub taken_over: bool,
    pub retried: bool,
    /// The item's worktree and branch, written in the same transaction as
    /// the change that starts the item there.
    pub worktree: Option<ItemWorktree>,
    /// How the item was merged, written in the same transaction as its
    /// `done`.
    pub merge: Option<ItemMerge>,
    /// The Conflict resolution the item starts with this change; the
    /// recorded one is kept when `None` (after `done`, `failed` and
    /// `stopped` too), replaced by a new one and cleared by a Retry.
    pub conflict: Option<ItemConflict>,
    /// What the Step diff of the item learned with this change.
    pub diff: DiffUpdate,
}

/// What the Step diff of a step or item learned with a change (spec #177,
/// ADR 0014); each field replaces the stored column when given and keeps it
/// when `None`. `base` is written with the unit's start, `diff` (the raw
/// `git diff` text) with the change that freezes it, `unavailable` with
/// whichever of the two could not be computed. `clear` makes the diff live
/// again on the same base: the stored text and reason are dropped first,
/// so the two fields above then replace them outright (a text or a reason
/// given with `clear` is the new one, none leaves the column null).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DiffUpdate {
    pub base: Option<String>,
    pub diff: Option<String>,
    pub unavailable: Option<String>,
    pub clear: bool,
}

/// The three diff columns of a step or item, as stored.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UnitDiff {
    pub base: Option<String>,
    pub diff: Option<String>,
    pub unavailable: Option<String>,
}

/// Where an item of a parallel step works (ADR 0013): its Item worktree,
/// an absolute path, and the branch checked out there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemWorktree {
    pub path: String,
    pub branch: String,
}

/// How the done item of a parallel step was merged into the Workflow's
/// directory (ADR 0013).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ItemMerge {
    /// By this merge commit (its sha).
    Merged { commit: String },
    /// Its branch held no commit: there was nothing to merge.
    Nothing,
}

/// The merge conflict an item recorded when its Conflict resolution began
/// (ADR 0028): the sha of the commit its branch must merge, and the files
/// that conflicted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemConflict {
    pub commit: String,
    pub files: Vec<String>,
}

impl ItemConflict {
    /// `conflict_commit` and `conflict_files` (a JSON list).
    fn columns(&self) -> (&str, String) {
        let files = serde_json::to_string(&self.files).expect("a list of strings is JSON");
        (&self.commit, files)
    }

    /// From `conflict_commit` and `conflict_files`; `None` for an item with
    /// no recorded conflict.
    fn parse(commit: Option<String>, files: Option<String>) -> Result<Option<ItemConflict>> {
        let Some(commit) = commit else {
            return Ok(None);
        };
        let files = files.context("a conflict commit with no conflict files")?;
        let files = serde_json::from_str(&files)
            .with_context(|| format!("conflict files {files:?} are not a JSON list of paths"))?;
        Ok(Some(ItemConflict { commit, files }))
    }
}

impl ItemMerge {
    /// `merge_result` and `merge_commit`.
    fn columns(&self) -> (&'static str, Option<&str>) {
        match self {
            ItemMerge::Merged { commit } => ("merged", Some(commit)),
            ItemMerge::Nothing => ("nothing", None),
        }
    }

    /// From `merge_result` and `merge_commit`; `None` for an item not
    /// merged.
    fn parse(result: Option<&str>, commit: Option<String>) -> Result<Option<ItemMerge>> {
        match (result, commit) {
            (None, _) => Ok(None),
            (Some("merged"), Some(commit)) => Ok(Some(ItemMerge::Merged { commit })),
            (Some("nothing"), _) => Ok(Some(ItemMerge::Nothing)),
            (Some(other), _) => anyhow::bail!("unknown merge result {other:?}"),
        }
    }
}

/// The items a repeated step runs, in the order of their block, to freeze
/// with the Workflow when the step they come from is done.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemsToFreeze {
    /// The repeated step.
    pub step_id: String,
    pub items: Vec<Item>,
}

/// Records a change of a step of a Workflow at `now`, in one transaction.
/// `started_at` is set the first time the step leaves `pending`;
/// `ended_at` whenever the step becomes `done`, `failed` or `stopped`.
/// An error when the Workflow has no such step. Written by the writer
/// thread only; user data, like [`create_workflow`].
pub fn update_workflow_step(
    conn: &mut Connection,
    update: &StepUpdate,
    now: DateTime<Utc>,
) -> Result<()> {
    let now = now.to_rfc3339();
    let tx = conn
        .transaction()
        .context("starting the workflow step transaction")?;
    let ended = matches!(
        update.status,
        StepStatus::Done | StepStatus::Failed | StepStatus::Stopped
    );
    let item_retried = update.item.as_ref().is_some_and(|item| item.retried);
    let clears_end = update.taken_over
        || update.retried
        || update
            .item
            .as_ref()
            .is_some_and(|item| item.taken_over || item.retried);
    if update.retried {
        replace_current_session(
            &tx,
            update.workflow_id,
            &update.step_id,
            None,
            REPLACED_BY_RETRY,
            &now,
        )?;
    }
    let changed = tx
        .execute(
            "UPDATE workflow_steps SET
                 status = ?3,
                 deliverable = CASE WHEN ?9 THEN ?4 ELSE COALESCE(?4, deliverable) END,
                 failure = CASE WHEN ?9 THEN ?5 ELSE COALESCE(?5, failure) END,
                 started_at = COALESCE(started_at, ?6),
                 ended_at = CASE WHEN ?7 THEN ?6 WHEN ?10 THEN NULL ELSE ended_at END,
                 taken_over_at = CASE WHEN ?9 THEN NULL
                                      WHEN ?8 THEN COALESCE(taken_over_at, ?6)
                                      ELSE taken_over_at END,
                 diff_base = COALESCE(?11, diff_base),
                 diff = CASE WHEN ?14 THEN ?12 ELSE COALESCE(?12, diff) END,
                 diff_unavailable = CASE WHEN ?14 THEN ?13
                                         ELSE COALESCE(?13, diff_unavailable) END,
                 warning = CASE WHEN ?15 THEN NULL ELSE warning END
             WHERE workflow_id = ?1 AND step_id = ?2",
            params![
                update.workflow_id,
                update.step_id,
                update.status.as_str(),
                update.deliverable,
                update.failure,
                now,
                ended,
                update.taken_over,
                update.retried,
                clears_end,
                update.diff.base,
                update.diff.diff,
                update.diff.unavailable,
                update.diff.clear,
                update.clears_warning && update.item.is_none()
            ],
        )
        .context("recording the workflow step")?;
    if changed == 0 {
        anyhow::bail!(
            "workflow {} has no step {}",
            update.workflow_id,
            update.step_id
        );
    }
    if let Some(session_id) = &update.session_id {
        set_current_session(
            &tx,
            update.workflow_id,
            &update.step_id,
            None,
            session_id,
            &now,
        )?;
    }
    let mut revives = update.taken_over;
    if let Some(item) = &update.item {
        update_item(&tx, update, item, &now)?;
        revives |= item.taken_over;
    }
    record_unit_state(
        &tx,
        update.workflow_id,
        &update.step_id,
        update.item.as_ref().map(|item| item.item_id.as_str()),
        update.state,
        &now,
    )?;
    for frozen in &update.freeze {
        freeze_items(&tx, update.workflow_id, frozen)?;
    }
    if update.retried || item_retried {
        tx.execute(
            "UPDATE workflows SET ended_at = CASE WHEN ?2 THEN ?3 ELSE NULL END WHERE id = ?1",
            params![update.workflow_id, update.workflow_ends, now],
        )
        .context("restarting the workflow")?;
    } else if revives {
        tx.execute(
            "UPDATE workflows SET ended_at = NULL WHERE id = ?1",
            params![update.workflow_id],
        )
        .context("reviving the workflow")?;
    } else if update.workflow_ends {
        tx.execute(
            "UPDATE workflows SET ended_at = COALESCE(ended_at, ?2) WHERE id = ?1",
            params![update.workflow_id, now],
        )
        .context("ending the workflow")?;
    }
    tx.commit().context("committing the workflow step")?;
    Ok(())
}

/// The write of an item's change inside the transaction of its step's.
fn update_item(tx: &Transaction, update: &StepUpdate, item: &ItemUpdate, now: &str) -> Result<()> {
    let ended = matches!(
        item.status,
        StepStatus::Done | StepStatus::Failed | StepStatus::Stopped
    );
    if item.retried {
        replace_current_session(
            tx,
            update.workflow_id,
            &update.step_id,
            Some(&item.item_id),
            REPLACED_BY_RETRY,
            now,
        )?;
    }
    let changed = tx
        .execute(
            "UPDATE workflow_items SET
                 status = ?4,
                 deliverable = CASE WHEN ?10 THEN ?5 ELSE COALESCE(?5, deliverable) END,
                 failure = CASE WHEN ?10 THEN ?6 ELSE COALESCE(?6, failure) END,
                 started_at = COALESCE(started_at, ?7),
                 ended_at = CASE WHEN ?8 THEN ?7 WHEN ?9 OR ?10 THEN NULL ELSE ended_at END,
                 taken_over_at = CASE WHEN ?10 THEN NULL
                                      WHEN ?9 THEN COALESCE(taken_over_at, ?7)
                                      ELSE taken_over_at END,
                 worktree = COALESCE(?11, worktree),
                 branch = COALESCE(?12, branch),
                 merge_result = COALESCE(?13, merge_result),
                 merge_commit = COALESCE(?14, merge_commit),
                 diff_base = COALESCE(?15, diff_base),
                 diff = CASE WHEN ?18 THEN ?16 ELSE COALESCE(?16, diff) END,
                 diff_unavailable = CASE WHEN ?18 THEN ?17
                                         ELSE COALESCE(?17, diff_unavailable) END,
                 warning = CASE WHEN ?19 THEN NULL ELSE warning END,
                 conflict_commit = CASE WHEN ?10 THEN ?20
                                        ELSE COALESCE(?20, conflict_commit) END,
                 conflict_files = CASE WHEN ?10 THEN ?21
                                       ELSE COALESCE(?21, conflict_files) END
             WHERE workflow_id = ?1 AND step_id = ?2 AND item_id = ?3",
            params![
                update.workflow_id,
                update.step_id,
                item.item_id,
                item.status.as_str(),
                item.deliverable,
                item.failure,
                now,
                ended,
                item.taken_over,
                item.retried,
                item.worktree.as_ref().map(|worktree| &worktree.path),
                item.worktree.as_ref().map(|worktree| &worktree.branch),
                item.merge.as_ref().map(|merge| merge.columns().0),
                item.merge.as_ref().and_then(|merge| merge.columns().1),
                item.diff.base,
                item.diff.diff,
                item.diff.unavailable,
                item.diff.clear,
                update.clears_warning,
                item.conflict.as_ref().map(|conflict| conflict.columns().0),
                item.conflict.as_ref().map(|conflict| conflict.columns().1),
            ],
        )
        .context("recording the workflow item")?;
    if changed == 0 {
        anyhow::bail!(
            "step {} of workflow {} has no item {}",
            update.step_id,
            update.workflow_id,
            item.item_id
        );
    }
    if let Some(session_id) = &item.session_id {
        set_current_session(
            tx,
            update.workflow_id,
            &update.step_id,
            Some(&item.item_id),
            session_id,
            now,
        )?;
    }
    Ok(())
}

/// Writes the Status history of one unit (a step that does not repeat, or an
/// item; `item_id` `None` for the step) for a change at `now`, inside the
/// transaction of that change (ADR 0019): the unit's open interval, if any,
/// ends at `now` and `state`, if any, starts one. A unit already in `state`
/// keeps its interval (Reopen terminal and a `/clear` change no state, so
/// they add no row). Never read by indexing.
fn record_unit_state(
    tx: &Transaction,
    workflow_id: i64,
    step_id: &str,
    item_id: Option<&str>,
    state: Option<UnitState>,
    now: &str,
) -> Result<()> {
    let open: Option<String> = tx
        .query_row(
            "SELECT state FROM workflow_unit_states
             WHERE workflow_id = ?1 AND step_id = ?2 AND item_id IS ?3 AND ended_at IS NULL",
            params![workflow_id, step_id, item_id],
            |row| row.get(0),
        )
        .optional()
        .context("reading the open interval of a unit")?;
    let wanted = state.map(UnitState::as_str);
    if open.as_deref() == wanted {
        return Ok(());
    }
    tx.execute(
        "UPDATE workflow_unit_states SET ended_at = ?4
         WHERE workflow_id = ?1 AND step_id = ?2 AND item_id IS ?3 AND ended_at IS NULL",
        params![workflow_id, step_id, item_id, now],
    )
    .context("closing the open interval of a unit")?;
    if let Some(wanted) = wanted {
        tx.execute(
            "INSERT INTO workflow_unit_states (workflow_id, step_id, item_id, state, started_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![workflow_id, step_id, item_id, wanted, now],
        )
        .context("opening an interval of a unit")?;
    }
    Ok(())
}

/// Writes the Step warning of a step (`item_id` `None`) or of an item of a
/// repeated step (spec #270, ticket #272, ADR 0027), `None` clearing it, in
/// a write of its own: the change it records is no status change (the
/// fallback of an Effort OpenCode does not know runs the same unit again
/// while it stays `running`). An error when the Workflow has no such step
/// or item. Written by the writer thread only; user data, like
/// [`create_workflow`].
pub fn set_unit_warning(
    conn: &mut Connection,
    workflow_id: i64,
    step_id: &str,
    item_id: Option<&str>,
    warning: Option<&str>,
) -> Result<()> {
    let changed = match item_id {
        None => conn.execute(
            "UPDATE workflow_steps SET warning = ?3 WHERE workflow_id = ?1 AND step_id = ?2",
            params![workflow_id, step_id, warning],
        ),
        Some(item_id) => conn.execute(
            "UPDATE workflow_items SET warning = ?4
             WHERE workflow_id = ?1 AND step_id = ?2 AND item_id = ?3",
            params![workflow_id, step_id, item_id, warning],
        ),
    }
    .context("recording the warning of a workflow step")?;
    if changed == 0 {
        anyhow::bail!("workflow {workflow_id} has no step {step_id} or item to warn");
    }
    Ok(())
}

/// Records that the item `item_id` of the repeated step `step_id` waits in the
/// queue for a place, from `now` (ADR 0019). A ready item stays `pending`:
/// this is no status change, so it is a write of its own; the item's
/// start, a Stop or its failure closes the interval. Written by the writer
/// thread only; user data, like [`create_workflow`].
pub fn queue_unit(
    conn: &mut Connection,
    workflow_id: i64,
    step_id: &str,
    item_id: &str,
    now: DateTime<Utc>,
) -> Result<()> {
    let tx = conn
        .transaction()
        .context("starting the queue transaction")?;
    record_unit_state(
        &tx,
        workflow_id,
        step_id,
        Some(item_id),
        Some(UnitState::Queue),
        &now.to_rfc3339(),
    )?;
    tx.commit().context("committing the queue interval")
}

/// Records the items of a repeated step, `pending`, in their block order.
fn freeze_items(tx: &Transaction, workflow_id: i64, frozen: &ItemsToFreeze) -> Result<()> {
    for (position, item) in frozen.items.iter().enumerate() {
        let needs = serde_json::to_string(&item.needs).context("encoding the item's needs")?;
        tx.execute(
            "INSERT INTO workflow_items (workflow_id, step_id, item_id, position, needs, prompt, status)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                workflow_id,
                frozen.step_id,
                item.id,
                position as i64,
                needs,
                item.prompt,
                StepStatus::Pending.as_str()
            ],
        )
        .context("freezing a workflow item")?;
    }
    Ok(())
}

/// Why a session was replaced by the user's Retry, as `replaced_by` stores it.
pub const REPLACED_BY_RETRY: &str = "retry";

/// Why a session was replaced by the user's Resume, as `replaced_by` stores it.
const REPLACED_BY_RESUME: &str = "resume";

/// Turns the current session of a step (`item_id` `None`) or of one of its
/// items into an earlier one, at `now`, replaced by `replaced_by`. A Retry
/// keeps the failure the step or item holds then (read before the Retry
/// clears it); a Resume replaces a session that was killed, with no
/// failure. Nothing happens when it has no session (it failed before its
/// Source named one).
fn replace_current_session(
    tx: &Transaction,
    workflow_id: i64,
    step_id: &str,
    item_id: Option<&str>,
    replaced_by: &str,
    now: &str,
) -> Result<()> {
    tx.execute(
        "UPDATE workflow_sessions SET
             replaced_at = ?4,
             replaced_by = ?5,
             failure = CASE
                 WHEN ?5 <> 'retry' THEN NULL
                 WHEN ?3 IS NULL
                 THEN (SELECT failure FROM workflow_steps
                       WHERE workflow_id = ?1 AND step_id = ?2)
                 ELSE (SELECT failure FROM workflow_items
                       WHERE workflow_id = ?1 AND step_id = ?2 AND item_id = ?3)
             END
         WHERE workflow_id = ?1 AND step_id = ?2 AND item_id IS ?3
           AND replaced_at IS NULL",
        params![workflow_id, step_id, item_id, now, replaced_by],
    )
    .context("keeping the replaced session")?;
    Ok(())
}

/// Makes `session_id` the current session of a step (`item_id` `None`) or
/// of one of its items (`workflow_sessions`, a row with no `replaced_at`):
/// inserted when there is none, replaced in place when it has another (a
/// `/clear`: the Terminal now runs a new session, the old one is not
/// kept), left as it is when it already is that one.
fn set_current_session(
    tx: &Transaction,
    workflow_id: i64,
    step_id: &str,
    item_id: Option<&str>,
    session_id: &str,
    now: &str,
) -> Result<()> {
    let replaced = tx
        .execute(
            "UPDATE workflow_sessions SET session_id = ?4, started_at = ?5
             WHERE workflow_id = ?1 AND step_id = ?2 AND item_id IS ?3
               AND replaced_at IS NULL AND session_id <> ?4",
            params![workflow_id, step_id, item_id, session_id, now],
        )
        .context("replacing the current session")?;
    if replaced == 0 {
        tx.execute(
            "INSERT INTO workflow_sessions (workflow_id, step_id, item_id, source, session_id, started_at)
             SELECT workflow_id, step_id, ?3, source, ?4, ?5 FROM workflow_steps
             WHERE workflow_id = ?1 AND step_id = ?2
               AND NOT EXISTS (
                   SELECT 1 FROM workflow_sessions
                   WHERE workflow_id = ?1 AND step_id = ?2 AND item_id IS ?3
                     AND replaced_at IS NULL
               )",
            params![workflow_id, step_id, item_id, session_id, now],
        )
        .context("recording the session")?;
    }
    Ok(())
}

/// The Step diff a Stop freezes for a step or item that works (spec #177,
/// ADR 0014): the engine computed it from the git trees of its directory
/// before the stop, and it is written in the same transaction as the
/// status change. A unit that is no longer `running` or `waiting` when the
/// transaction runs keeps what it has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrozenDiff {
    pub workflow_id: i64,
    pub step_id: String,
    pub item_id: Option<String>,
    /// The `git diff` text, or why there is none ([`DiffUpdate::diff`] and
    /// [`DiffUpdate::unavailable`]).
    pub diff: DiffUpdate,
}

/// A Workflow [`stop_workflows_in_progress`] stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StoppedWorkflow {
    pub workflow_id: i64,
    pub project_id: i64,
}

/// The ids of the Workflows the Archive holds as in progress: no stop
/// reason and no end date.
pub fn workflows_in_progress(conn: &Connection) -> Result<Vec<i64>> {
    let mut statement = conn
        .prepare(
            "SELECT id FROM workflows
             WHERE stop_reason IS NULL AND ended_at IS NULL ORDER BY id",
        )
        .context("preparing the read of the workflows in progress")?;
    statement
        .query_map([], |row| row.get(0))
        .context("reading the workflows in progress")?
        .collect::<rusqlite::Result<Vec<_>>>()
        .context("reading a workflow in progress")
}

/// Records the stop of Workflow `workflow_id` at `now`, in one
/// transaction: its `running` and `waiting` steps become `stopped` (their
/// end date is `now`), `pending` and finished ones stay as they are, and
/// the Workflow gets `reason` and its end date, each only when it has none
/// yet. `frozen` is the Step diff of the units that were working, written
/// in the same transaction ([`FrozenDiff`]). An error when there is no such
/// Workflow. Written by the writer thread only; user data, like
/// [`create_workflow`].
pub fn stop_workflow(
    conn: &mut Connection,
    workflow_id: i64,
    reason: StopReason,
    now: DateTime<Utc>,
    frozen: &[FrozenDiff],
) -> Result<()> {
    let tx = conn
        .transaction()
        .context("starting the workflow stop transaction")?;
    if !stop_in(&tx, workflow_id, reason, &now.to_rfc3339(), frozen, true)? {
        anyhow::bail!("there is no workflow {workflow_id}");
    }
    tx.commit().context("committing the workflow stop")
}

/// Stops, as [`stop_workflow`] does with reason `serve`, every Workflow
/// that is still in progress: no stop reason and no end date, so one a
/// previous `serve` left behind (a crash included), whether it had a
/// running step, only a waiting gate, or nothing started yet. `frozen` is
/// the Step diff of the units of any of them that were working. Returns
/// the Workflows it stopped.
pub fn stop_workflows_in_progress(
    conn: &mut Connection,
    now: DateTime<Utc>,
    frozen: &[FrozenDiff],
) -> Result<Vec<StoppedWorkflow>> {
    let now = now.to_rfc3339();
    let tx = conn
        .transaction()
        .context("starting the workflow stop transaction")?;
    let stopped = {
        let mut statement = tx
            .prepare(
                "SELECT id, project_id FROM workflows
                 WHERE stop_reason IS NULL AND ended_at IS NULL ORDER BY id",
            )
            .context("preparing the read of the workflows in progress")?;
        statement
            .query_map([], |row| {
                Ok(StoppedWorkflow {
                    workflow_id: row.get(0)?,
                    project_id: row.get(1)?,
                })
            })
            .context("reading the workflows in progress")?
            .collect::<rusqlite::Result<Vec<_>>>()
            .context("reading a workflow in progress")?
    };
    for workflow in &stopped {
        stop_in(
            &tx,
            workflow.workflow_id,
            StopReason::Serve,
            &now,
            frozen,
            true,
        )?;
    }
    tx.commit().context("committing the workflow stops")?;
    Ok(stopped)
}

/// Records what the Worktree cleanup of the Workflow `workflow_id` did
/// (`removed` or `kept: <reason>`, schema v22). Written by the writer thread
/// only; user data, like [`create_workflow`].
pub fn record_worktree_cleanup(conn: &Connection, workflow_id: i64, result: &str) -> Result<()> {
    conn.execute(
        "UPDATE workflows SET worktree_cleanup = ?2 WHERE id = ?1",
        params![workflow_id, result],
    )
    .context("recording the worktree cleanup")?;
    Ok(())
}

/// Records the Cancel of the Workflow `workflow_id` at `now`, in one
/// transaction (spec #238, ADR 0021). A Workflow that has not ended (it is
/// running or waiting) is stopped first, as [`stop_workflow`] does with
/// reason `user` (`frozen` is the Step diff of its units that were working),
/// except that no `stopped` interval of the Status history is opened for
/// its units. Then `cancelled_at` is set, so for a Workflow that had ended
/// (`stopped` or `failed`) the stop reason, the failures, the steps and the
/// end date stay as they were; a Workflow that has just been stopped has
/// its end date and `cancelled_at` at the same instant. Every interval of
/// the Status history still open is closed at `now`, none being opened (the
/// Workflow's window ends at its end date, which clips what the closed
/// intervals add). An error, with nothing written, when there is no such
/// Workflow or when it is already cancelled. Written by the writer thread
/// only; user data, like [`create_workflow`].
pub fn cancel_workflow(
    conn: &mut Connection,
    workflow_id: i64,
    now: DateTime<Utc>,
    frozen: &[FrozenDiff],
) -> Result<()> {
    let now = now.to_rfc3339();
    let tx = conn
        .transaction()
        .context("starting the workflow cancel transaction")?;
    let state: Option<(Option<String>, Option<String>)> = tx
        .query_row(
            "SELECT ended_at, cancelled_at FROM workflows WHERE id = ?1",
            params![workflow_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .context("reading the workflow to cancel")?;
    match state {
        None => anyhow::bail!("there is no workflow {workflow_id}"),
        Some((_, Some(_))) => anyhow::bail!("workflow {workflow_id} is already cancelled"),
        Some((None, None)) => {
            stop_in(&tx, workflow_id, StopReason::User, &now, frozen, false)?;
        }
        Some((Some(_), None)) => {}
    }
    tx.execute(
        "UPDATE workflows SET cancelled_at = ?2 WHERE id = ?1",
        params![workflow_id, now],
    )
    .context("cancelling the workflow")?;
    tx.execute(
        "UPDATE workflow_unit_states SET ended_at = ?2
         WHERE workflow_id = ?1 AND ended_at IS NULL",
        params![workflow_id, now],
    )
    .context("closing the intervals of the workflow")?;
    tx.commit().context("committing the workflow cancel")
}

/// The writes of a stop inside `tx`; `false` when the Workflow is unknown.
/// The Step diff of the `frozen` units of the Workflow that are still
/// `running` or `waiting` is written first, then each of those steps and
/// items becomes `stopped` and records which of the two it was in
/// `stopped_from`. `open_stopped` opens a `stopped` interval of the Status
/// history for each of them (a Cancel opens none).
fn stop_in(
    tx: &Transaction,
    workflow_id: i64,
    reason: StopReason,
    now: &str,
    frozen: &[FrozenDiff],
    open_stopped: bool,
) -> Result<bool> {
    for unit in frozen.iter().filter(|unit| unit.workflow_id == workflow_id) {
        let sql = match unit.item_id {
            None => {
                "UPDATE workflow_steps SET
                     diff = COALESCE(?4, diff),
                     diff_unavailable = COALESCE(?5, diff_unavailable)
                 WHERE workflow_id = ?1 AND step_id = ?2 AND ?3 IS NULL
                   AND status IN ('running', 'waiting')"
            }
            Some(_) => {
                "UPDATE workflow_items SET
                     diff = COALESCE(?4, diff),
                     diff_unavailable = COALESCE(?5, diff_unavailable)
                 WHERE workflow_id = ?1 AND step_id = ?2 AND item_id = ?3
                   AND status IN ('running', 'waiting')"
            }
        };
        tx.execute(
            sql,
            params![
                workflow_id,
                unit.step_id,
                unit.item_id,
                unit.diff.diff,
                unit.diff.unavailable
            ],
        )
        .context("freezing the diff of a unit")?;
    }
    // The Status history, before the statuses change: every open interval
    // but a `stopped` one ends (a unit already stopped keeps its own), and
    // the units about to be stopped open one. A repeated step has no row of
    // its own: its items do.
    tx.execute(
        "UPDATE workflow_unit_states SET ended_at = ?2
         WHERE workflow_id = ?1 AND ended_at IS NULL AND state <> ?3",
        params![workflow_id, now, UnitState::Stopped.as_str()],
    )
    .context("closing the intervals of the workflow")?;
    if open_stopped {
        tx.execute(
            "INSERT INTO workflow_unit_states (workflow_id, step_id, item_id, state, started_at)
             SELECT workflow_id, step_id, item_id, ?3, ?2 FROM workflow_items
             WHERE workflow_id = ?1 AND status IN ('running', 'waiting')",
            params![workflow_id, now, UnitState::Stopped.as_str()],
        )
        .context("opening the stopped intervals of the items")?;
        tx.execute(
            "INSERT INTO workflow_unit_states (workflow_id, step_id, item_id, state, started_at)
             SELECT workflow_id, step_id, NULL, ?3, ?2 FROM workflow_steps AS step
             WHERE workflow_id = ?1 AND status IN ('running', 'waiting')
               AND NOT EXISTS (SELECT 1 FROM workflow_items AS item
                               WHERE item.workflow_id = step.workflow_id
                                 AND item.step_id = step.step_id)",
            params![workflow_id, now, UnitState::Stopped.as_str()],
        )
        .context("opening the stopped intervals of the steps")?;
    }
    for (status, stopped_from) in [
        (StepStatus::Running, StoppedFrom::Running),
        (StepStatus::Waiting, StoppedFrom::Waiting),
    ] {
        for table in ["workflow_steps", "workflow_items"] {
            tx.execute(
                &format!(
                    "UPDATE {table} SET status = ?2, ended_at = ?3, stopped_from = ?4
                     WHERE workflow_id = ?1 AND status = ?5"
                ),
                params![
                    workflow_id,
                    StepStatus::Stopped.as_str(),
                    now,
                    stopped_from.as_str(),
                    status.as_str()
                ],
            )
            .with_context(|| format!("stopping the {table} of the workflow"))?;
        }
    }
    let changed = tx
        .execute(
            "UPDATE workflows
             SET stop_reason = COALESCE(stop_reason, ?2), ended_at = COALESCE(ended_at, ?3)
             WHERE id = ?1",
            params![workflow_id, reason.as_str(), now],
        )
        .context("stopping the workflow")?;
    Ok(changed > 0)
}

/// What the user's Resume of a stopped Workflow writes (spec #123), in one
/// transaction ([`resume_workflow`]): the stop reason and end date are
/// cleared, each `stopped` step or item takes the state its
/// [`ResumedUnit`] says, each repeated step that was `stopped` takes its
/// derived status. `workflow_ends` is set when nothing is left that can go
/// on (every unit failed again at once, nothing else can start): the
/// Workflow then keeps an end date, `now`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResumeUpdate {
    pub workflow_id: i64,
    pub units: Vec<ResumedUnit>,
    /// `(step id, status)` of every repeated step whose row was `stopped`.
    pub repeated: Vec<(String, StepStatus)>,
    pub workflow_ends: bool,
}

/// A `stopped` step (`item_id` `None`) or item put back by a Resume. Its
/// `status` is `waiting` (for its gate, or for the user in a Terminal that
/// was opened), `running` (it runs again) or `failed` (its process or
/// Terminal could not start: `failure` says why). `run_again` is set for a
/// step or item that runs again in a new session: its deliverable is
/// cleared and its current session becomes an earlier one (`replaced_by`
/// `resume`); `session_id` is the new session when encordia chose it
/// (Claude Code), else its Source names it later. `live_diff` is set for a
/// unit that is back to `running`, or waiting for the user: its Step diff
/// is live again on the same base, so the frozen text and the reason a
/// freeze left are cleared (the reason of a base that was never recorded
/// stays). A unit back waiting for its gate, or `failed`, keeps them.
/// `new_base` is set for an item of a parallel step that runs again in a
/// renewed worktree: its work was thrown away, so the stored base is
/// replaced by `new_base.base` (null when it could not be written), the
/// frozen text by `new_base.diff` (a unit that failed to start freezes
/// what the new worktree holds) and the reason by `new_base.unavailable`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResumedUnit {
    pub step_id: String,
    pub item_id: Option<String>,
    pub status: StepStatus,
    pub run_again: bool,
    pub session_id: Option<String>,
    pub failure: Option<String>,
    pub live_diff: bool,
    pub new_base: Option<DiffUpdate>,
    /// The state the unit enters (`None` for `failed`): its `stopped`
    /// interval ends and this one starts, in the same transaction.
    pub state: Option<UnitState>,
}

/// Puts the stopped Workflow `update.workflow_id` back in progress at
/// `now`, in one transaction. An error when it is not stopped, or when a
/// unit is not `stopped`. Written by the writer thread only; user data,
/// like [`create_workflow`].
pub fn resume_workflow(
    conn: &mut Connection,
    update: &ResumeUpdate,
    now: DateTime<Utc>,
) -> Result<()> {
    let now = now.to_rfc3339();
    let tx = conn
        .transaction()
        .context("starting the workflow resume transaction")?;
    let revived = tx
        .execute(
            "UPDATE workflows
             SET stop_reason = NULL, ended_at = CASE WHEN ?2 THEN ?3 ELSE NULL END
             WHERE id = ?1 AND stop_reason IS NOT NULL",
            params![update.workflow_id, update.workflow_ends, now],
        )
        .context("resuming the workflow")?;
    if revived == 0 {
        anyhow::bail!("workflow {} is not stopped", update.workflow_id);
    }
    for unit in &update.units {
        resume_unit(&tx, update.workflow_id, unit, &now)?;
    }
    for (step_id, status) in &update.repeated {
        tx.execute(
            "UPDATE workflow_steps SET
                 status = ?3,
                 stopped_from = NULL,
                 ended_at = CASE WHEN ?3 = 'failed' THEN ?4 ELSE NULL END
             WHERE workflow_id = ?1 AND step_id = ?2 AND status = 'stopped'",
            params![update.workflow_id, step_id, status.as_str(), now],
        )
        .context("resuming a repeated step")?;
    }
    tx.commit().context("committing the workflow resume")
}

/// The write of one [`ResumedUnit`] inside the transaction of its Resume.
fn resume_unit(tx: &Transaction, workflow_id: i64, unit: &ResumedUnit, now: &str) -> Result<()> {
    if unit.run_again {
        replace_current_session(
            tx,
            workflow_id,
            &unit.step_id,
            unit.item_id.as_deref(),
            REPLACED_BY_RESUME,
            now,
        )?;
    }
    let failed = unit.status == StepStatus::Failed;
    let renewed = unit.new_base.is_some();
    let new_base = unit.new_base.clone().unwrap_or_default();
    let changed = match &unit.item_id {
        None => tx.execute(
            "UPDATE workflow_steps SET
                 status = ?3,
                 stopped_from = NULL,
                 ended_at = CASE WHEN ?4 THEN ?5 ELSE NULL END,
                 deliverable = CASE WHEN ?6 THEN NULL ELSE deliverable END,
                 failure = COALESCE(?7, failure),
                 diff_base = CASE WHEN ?9 THEN ?10 ELSE diff_base END,
                 diff = CASE WHEN ?9 THEN ?11 WHEN ?8 THEN NULL ELSE diff END,
                 diff_unavailable = CASE WHEN ?9 THEN ?12
                                         WHEN ?8 AND diff_base IS NOT NULL THEN NULL
                                         ELSE diff_unavailable END,
                 warning = CASE WHEN ?6 THEN NULL ELSE warning END
             WHERE workflow_id = ?1 AND step_id = ?2 AND status = 'stopped'",
            params![
                workflow_id,
                unit.step_id,
                unit.status.as_str(),
                failed,
                now,
                unit.run_again,
                unit.failure,
                unit.live_diff,
                renewed,
                new_base.base,
                new_base.diff,
                new_base.unavailable
            ],
        ),
        Some(item_id) => tx.execute(
            "UPDATE workflow_items SET
                 status = ?3,
                 stopped_from = NULL,
                 ended_at = CASE WHEN ?4 THEN ?5 ELSE NULL END,
                 deliverable = CASE WHEN ?6 THEN NULL ELSE deliverable END,
                 failure = COALESCE(?7, failure),
                 diff_base = CASE WHEN ?10 THEN ?11 ELSE diff_base END,
                 diff = CASE WHEN ?10 THEN ?12 WHEN ?9 THEN NULL ELSE diff END,
                 diff_unavailable = CASE WHEN ?10 THEN ?13
                                         WHEN ?9 AND diff_base IS NOT NULL THEN NULL
                                         ELSE diff_unavailable END,
                 warning = CASE WHEN ?6 THEN NULL ELSE warning END
             WHERE workflow_id = ?1 AND step_id = ?2 AND item_id = ?8 AND status = 'stopped'",
            params![
                workflow_id,
                unit.step_id,
                unit.status.as_str(),
                failed,
                now,
                unit.run_again,
                unit.failure,
                item_id,
                unit.live_diff,
                renewed,
                new_base.base,
                new_base.diff,
                new_base.unavailable
            ],
        ),
    }
    .context("resuming a workflow step")?;
    if changed == 0 {
        anyhow::bail!(
            "step {} of workflow {workflow_id} is not stopped",
            unit.step_id
        );
    }
    if let Some(session_id) = &unit.session_id {
        set_current_session(
            tx,
            workflow_id,
            &unit.step_id,
            unit.item_id.as_deref(),
            session_id,
            now,
        )?;
    }
    record_unit_state(
        tx,
        workflow_id,
        &unit.step_id,
        unit.item_id.as_deref(),
        unit.state,
        now,
    )
}

/// Test helper: [`record_launched_session`] at a fixed `launched_at`.
#[cfg(test)]
pub(crate) fn insert_launched_session(
    conn: &Connection,
    source: &str,
    session_id: &str,
    requested_model: Option<&str>,
    name: Option<&str>,
) {
    let launched_at = "2026-09-20T09:00:00Z".parse().unwrap();
    record_launched_session(conn, source, session_id, requested_model, name, launched_at).unwrap();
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
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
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
        /// The main agent's provider, next to its model; `None` when the
        /// session has no agent, or its main agent names no provider.
        pub main_agent_provider: Option<String>,
        pub agent_count: u32,
        /// Sum of every agent's `llm_calls`.
        pub llm_calls: u32,
        /// Sum of every agent's usage.
        pub usage: Usage,
        /// Every agent's calls priced with the price history and summed by
        /// the core cost rule (ADR 0002, ADR 0017).
        pub total_cost: CostSum,
        pub parse_issue_count: u32,
        /// The project the session was attached to when first indexed with a
        /// working directory; `None` for "No project".
        pub project: Option<SessionProject>,
        /// A Launched session row exists for the session (it ran in one of
        /// encordia's Terminals; ADR 0004).
        pub launched: bool,
        /// The Session name given at launch or resume; `None` when the
        /// session is not launched or was launched with no name.
        pub name: Option<String>,
        /// The step of a Workflow this session ran (spec #97); `None` for
        /// every other session.
        pub workflow: Option<SessionWorkflow>,
        /// The trigger this session is an agent check of (milestone 10,
        /// ADR 0046); `None` for every other session.
        pub trigger_check: Option<SessionTriggerCheck>,
    }

    /// A session's project as its summary carries it: the `projects` row's
    /// id and root, and the worktree name when the session ran in a git
    /// worktree.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct SessionProject {
        pub id: i64,
        pub root: String,
        pub worktree: Option<String>,
    }

    /// The Workflow step (and, for a repeated step, the item) a session
    /// served: what its badge shows.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct SessionWorkflow {
        pub id: i64,
        pub name: String,
        pub step_id: String,
        /// The item of the repeated step that ran the session; `None` for
        /// a step that does not repeat.
        pub item_id: Option<String>,
    }

    /// The trigger an agent check's session belongs to: what its "trigger
    /// check" badge links to.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct SessionTriggerCheck {
        pub project_id: i64,
        pub name: String,
    }

    /// The trigger `(source, session_id)` is an agent check of, whether or
    /// not the session is archived; `None` for every other session.
    pub fn session_trigger_check(
        conn: &Connection,
        source: &str,
        session_id: &str,
    ) -> Result<Option<SessionTriggerCheck>> {
        Ok(
            crate::trigger_store::read_check_session(conn, source, session_id)?.map(|link| {
                SessionTriggerCheck {
                    project_id: link.project_id,
                    name: link.name,
                }
            }),
        )
    }

    /// The Workflow step (or item) that ran `(source, session_id)`, through
    /// the `workflow_sessions_by_session` index; `None` for a session no
    /// step ran. Whether or not the session is archived. Should several
    /// steps name the same session, the latest Workflow wins.
    pub fn session_workflow(
        conn: &Connection,
        source: &str,
        session_id: &str,
    ) -> Result<Option<SessionWorkflow>> {
        conn.query_row(
            "SELECT w.id, w.name, wse.step_id, wse.item_id FROM workflow_sessions wse
             JOIN workflows w ON w.id = wse.workflow_id
             WHERE wse.source = ?1 AND wse.session_id = ?2
             ORDER BY w.id DESC, wse.step_id, wse.id DESC LIMIT 1",
            params![source, session_id],
            |row| {
                Ok(SessionWorkflow {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    step_id: row.get(2)?,
                    item_id: row.get(3)?,
                })
            },
        )
        .optional()
        .context("reading the session's workflow step")
    }

    /// One project's summary (spec #63), computed at read time from the
    /// derived tables. `id` and `root` are `None` only for the virtual
    /// "No project".
    #[derive(Debug, Clone, PartialEq)]
    pub struct ProjectSummary {
        pub id: Option<i64>,
        pub root: Option<String>,
        pub session_count: u32,
        /// The latest, over the project's sessions, of each session's
        /// `ended_at` (falling back to its `started_at`); `None` with no
        /// session or no time.
        pub last_activity: Option<DateTime<Utc>>,
        /// The core cost rule over every call of every session of the
        /// project (ADR 0002, ADR 0017).
        pub cost: CostSum,
        pub declared: bool,
        pub hidden: bool,
    }

    /// A session's project attachment as stored in `session_projects`
    /// joined to `projects`; `None` when the session has none (it then
    /// belongs to the virtual "No project").
    pub fn session_project(
        conn: &Connection,
        source: &str,
        session_id: &str,
    ) -> Result<Option<SessionProject>> {
        conn.query_row(
            "SELECT p.id, p.root, sp.worktree FROM session_projects sp
             JOIN projects p ON p.id = sp.project_id
             WHERE sp.source = ?1 AND sp.session_id = ?2",
            params![source, session_id],
            |row| {
                Ok(SessionProject {
                    id: row.get(0)?,
                    root: row.get(1)?,
                    worktree: row.get(2)?,
                })
            },
        )
        .optional()
        .context("reading the session's project")
    }

    /// What a session's `launched_sessions` row exposes: the Session name.
    /// `requested_model` is stored but not read (not exposed by the API).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct LaunchedSession {
        pub name: Option<String>,
    }

    /// A session's Launched session row; `None` when it never ran in one
    /// of encordia's Terminals. Matches on Source and session id whether
    /// or not the session is archived (a row may come first).
    pub fn session_launch(
        conn: &Connection,
        source: &str,
        session_id: &str,
    ) -> Result<Option<LaunchedSession>> {
        conn.query_row(
            "SELECT name FROM launched_sessions WHERE source = ?1 AND session_id = ?2",
            params![source, session_id],
            |row| Ok(LaunchedSession { name: row.get(0)? }),
        )
        .optional()
        .context("reading the session's launched row")
    }

    /// What resuming an archived session needs: the working directory it
    /// recorded and the project it is attached to (either may be missing).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct ResumeTarget {
        pub cwd: Option<String>,
        pub project_id: Option<i64>,
    }

    /// The [`ResumeTarget`] of an archived session, from its derived
    /// `sessions` row alone (no re-parse); `None` when no session with
    /// that Source and id is archived.
    pub fn session_resume_target(
        conn: &Connection,
        source: &str,
        session_id: &str,
    ) -> Result<Option<ResumeTarget>> {
        conn.query_row(
            "SELECT s.cwd, sp.project_id FROM sessions s
             LEFT JOIN session_projects sp
               ON sp.source = s.source AND sp.session_id = s.session_id
             WHERE s.source = ?1 AND s.session_id = ?2",
            params![source, session_id],
            |row| {
                Ok(ResumeTarget {
                    cwd: row.get(0)?,
                    project_id: row.get(1)?,
                })
            },
        )
        .optional()
        .context("reading the session's resume target")
    }

    /// A session summary next to its cost: what a project's total cost is
    /// summed from (the cost of every call of every agent of the session).
    struct LoadedSession {
        summary: SessionSummary,
        cost: CostSum,
    }

    /// Loads every archived session, unsorted, from the derived tables and
    /// `session_projects`. `conn` must already be inside a read
    /// transaction, so every row comes from the same snapshot.
    fn load_sessions(conn: &Connection, prices: &PriceHistory) -> Result<Vec<LoadedSession>> {
        let mut stmt = conn
            .prepare("SELECT source, session_id, cwd FROM sessions")
            .context("preparing the sessions query")?;
        let sessions: Vec<(String, String, Option<String>)> = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .context("querying the sessions")?
            .collect::<rusqlite::Result<_>>()
            .context("reading the sessions")?;

        let mut loaded = Vec::with_capacity(sessions.len());
        for (source, session_id, cwd) in sessions {
            let project = session_project(conn, &source, &session_id)?;
            let launch = session_launch(conn, &source, &session_id)?;
            let workflow = session_workflow(conn, &source, &session_id)?;
            let trigger_check = session_trigger_check(conn, &source, &session_id)?;
            let agents = summary_agent_rows(conn, &source, &session_id)?;
            let parse_issue_count = count_parse_issues(conn, &source, &session_id)?;
            let mut session = build_session_summary(
                source,
                session_id,
                cwd,
                project,
                agents,
                parse_issue_count,
                prices,
            )?;
            // Joined here rather than passed to `build_session_summary`,
            // which already takes as many arguments as clippy allows.
            session.summary.workflow = workflow;
            session.summary.trigger_check = trigger_check;
            if let Some(launch) = launch {
                session.summary.launched = true;
                session.summary.name = launch.name;
            }
            loaded.push(session);
        }
        Ok(loaded)
    }

    /// Sorts session summaries by `started_at` descending, sessions with no
    /// start last, ties broken by Source then session id (so the order is
    /// deterministic).
    fn sort_sessions(summaries: &mut [SessionSummary]) {
        summaries.sort_by(|a, b| {
            // `Option<DateTime<Utc>>`'s default order puts `None` before every
            // `Some` and orders two `Some`s oldest first; `.reverse()` flips
            // that at once: newest first, `None` last. Same trick as
            // `Session::children_of` (encordia-core).
            a.started_at
                .cmp(&b.started_at)
                .reverse()
                .then_with(|| a.source.cmp(&b.source))
                .then_with(|| a.session_id.cmp(&b.session_id))
        });
    }

    /// Every archived session's summary (spec #39), sorted by `started_at`
    /// descending, sessions with no start last, ties broken by Source then
    /// session id (so the order is deterministic). Built from the derived
    /// tables only (`sessions`, `agents`, `parse_issues`) and
    /// `session_projects`: no full parse, and in one read transaction, so
    /// every row comes from the same snapshot even while the writer thread
    /// commits. A session with no agent still gets a row (nulls, zero
    /// counts, an unknown total cost).
    pub fn list_sessions(conn: &Connection, prices: &PriceHistory) -> Result<Vec<SessionSummary>> {
        // Several SELECTs below: without a transaction each one would see
        // its own snapshot. Only reads here, so the implicit rollback on
        // drop is harmless.
        let tx = conn
            .unchecked_transaction()
            .context("starting the read transaction")?;
        let mut summaries: Vec<SessionSummary> = load_sessions(&tx, prices)?
            .into_iter()
            .map(|loaded| loaded.summary)
            .collect();
        sort_sessions(&mut summaries);
        Ok(summaries)
    }

    /// One stored `projects` row (the API's own `ProjectRow` is a
    /// [`ProjectSummary`] shaped for JSON).
    struct StoredProject {
        id: i64,
        root: String,
        declared: bool,
        hidden: bool,
    }

    fn stored_projects(conn: &Connection) -> Result<Vec<StoredProject>> {
        let mut stmt = conn
            .prepare("SELECT id, root, declared, hidden FROM projects")
            .context("preparing the projects query")?;
        stmt.query_map([], |row| {
            Ok(StoredProject {
                id: row.get(0)?,
                root: row.get(1)?,
                declared: row.get(2)?,
                hidden: row.get(3)?,
            })
        })
        .context("querying the projects")?
        .collect::<rusqlite::Result<_>>()
        .context("reading the projects")
    }

    /// The summary of one project (`row` is `None` for "No project") over
    /// its sessions: their count, the latest of their `ended_at` (falling
    /// back to `started_at`), and the sum of their costs.
    fn summarize_project(
        row: Option<&StoredProject>,
        sessions: &[&LoadedSession],
    ) -> ProjectSummary {
        let last_activity = sessions
            .iter()
            .filter_map(|s| s.summary.ended_at.or(s.summary.started_at))
            .max();
        ProjectSummary {
            id: row.map(|r| r.id),
            root: row.map(|r| r.root.clone()),
            session_count: sessions.len() as u32,
            last_activity,
            cost: sessions.iter().map(|s| s.cost).sum(),
            declared: row.is_some_and(|r| r.declared),
            hidden: row.is_some_and(|r| r.hidden),
        }
    }

    /// The sessions attached to project `id`, or with no project when `id`
    /// is `None`.
    fn sessions_of(loaded: &[LoadedSession], id: Option<i64>) -> Vec<&LoadedSession> {
        loaded
            .iter()
            .filter(|s| s.summary.project.as_ref().map(|p| p.id) == id)
            .collect()
    }

    /// Every project's summary, hidden ones included (spec #63): every
    /// `projects` row (a declared project with no session too), plus "No
    /// project" whenever at least one session has none. Sorted by
    /// `last_activity` descending, projects with no activity last, ties
    /// broken by root. Computed at read time from the derived tables, in
    /// one read transaction, like [`list_sessions`].
    pub fn list_projects(conn: &Connection, prices: &PriceHistory) -> Result<Vec<ProjectSummary>> {
        let tx = conn
            .unchecked_transaction()
            .context("starting the read transaction")?;
        let loaded = load_sessions(&tx, prices)?;
        let rows = stored_projects(&tx)?;

        let mut projects: Vec<ProjectSummary> = rows
            .iter()
            .map(|row| summarize_project(Some(row), &sessions_of(&loaded, Some(row.id))))
            .collect();
        let without_project = sessions_of(&loaded, None);
        if !without_project.is_empty() {
            projects.push(summarize_project(None, &without_project));
        }

        projects.sort_by(|a, b| {
            // Newest first, no activity last: same trick as `sort_sessions`.
            a.last_activity
                .cmp(&b.last_activity)
                .reverse()
                .then_with(|| a.root.cmp(&b.root))
        });
        Ok(projects)
    }

    /// Which project [`read_project`] reads: a stored one by id, or the
    /// virtual "No project".
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum ProjectKey {
        Id(i64),
        NoProject,
    }

    /// Outcome of [`read_project`]: the project's summary and its sessions'
    /// summaries (in [`list_sessions`]' order), or
    /// [`ProjectReadOutcome::NotFound`] for an id no `projects` row has.
    /// Not found is a distinct outcome, not an error, like
    /// [`SessionReadOutcome::NotArchived`].
    #[derive(Debug, Clone, PartialEq)]
    pub enum ProjectReadOutcome {
        Found {
            project: ProjectSummary,
            sessions: Vec<SessionSummary>,
        },
        NotFound,
    }

    /// Reads one project with its sessions, in one read transaction. "No
    /// project" is always found (an empty project when every session has
    /// one).
    pub fn read_project(
        conn: &Connection,
        key: ProjectKey,
        prices: &PriceHistory,
    ) -> Result<ProjectReadOutcome> {
        let tx = conn
            .unchecked_transaction()
            .context("starting the read transaction")?;
        let row = match key {
            ProjectKey::Id(id) => {
                match stored_projects(&tx)?.into_iter().find(|row| row.id == id) {
                    Some(row) => Some(row),
                    None => return Ok(ProjectReadOutcome::NotFound),
                }
            }
            ProjectKey::NoProject => None,
        };
        let loaded = load_sessions(&tx, prices)?;
        let mine = sessions_of(&loaded, row.as_ref().map(|row| row.id));
        let project = summarize_project(row.as_ref(), &mine);
        let mut sessions: Vec<SessionSummary> = mine.iter().map(|s| s.summary.clone()).collect();
        sort_sessions(&mut sessions);
        Ok(ProjectReadOutcome::Found { project, sessions })
    }

    /// One `agents` row with its LLM calls, as [`list_sessions`] needs it:
    /// just enough to price the agent and fold it into the session summary,
    /// no full `Agent`.
    struct RawAgentRow {
        parent_id: Option<String>,
        model: Option<String>,
        provider: Option<String>,
        started_at: Option<String>,
        ended_at: Option<String>,
        llm_calls: u32,
        usage: Usage,
        /// The agent's rows of `llm_calls`, in file order.
        calls: Vec<LlmCallUsage>,
    }

    fn summary_agent_rows(
        conn: &Connection,
        source: &str,
        session_id: &str,
    ) -> Result<Vec<RawAgentRow>> {
        let mut calls = session_llm_calls(conn, source, session_id)?;
        let mut stmt = conn
            .prepare(
                "SELECT id, parent_id, model, started_at, ended_at, llm_calls, \
             usage_input, usage_output, usage_cache_read, usage_cache_write, provider \
             FROM agents WHERE source = ?1 AND session_id = ?2 ORDER BY position",
            )
            .context("preparing the agents query")?;
        stmt.query_map(params![source, session_id], |row| {
            let id: String = row.get(0)?;
            Ok(RawAgentRow {
                parent_id: row.get(1)?,
                model: row.get(2)?,
                provider: row.get(10)?,
                started_at: row.get(3)?,
                ended_at: row.get(4)?,
                llm_calls: row.get::<_, i64>(5)? as u32,
                usage: Usage {
                    input: row.get::<_, i64>(6)? as u64,
                    output: row.get::<_, i64>(7)? as u64,
                    cache_read: row.get::<_, i64>(8)? as u64,
                    cache_write: row.get::<_, i64>(9)? as u64,
                },
                calls: calls.remove(&id).unwrap_or_default(),
            })
        })
        .context("querying the agents")?
        .collect::<rusqlite::Result<_>>()
        .context("reading the agents")
    }

    /// One column of RFC 3339 text (as [`rebuild_derived`] writes it) back
    /// into a date.
    fn timestamp_column(
        row: &rusqlite::Row,
        index: usize,
    ) -> rusqlite::Result<Option<DateTime<Utc>>> {
        let text: Option<String> = row.get(index)?;
        text.map(|text| {
            parse_utc(&text).map_err(|err| {
                rusqlite::Error::FromSqlConversionFailure(
                    index,
                    rusqlite::types::Type::Text,
                    Box::new(err),
                )
            })
        })
        .transpose()
    }

    /// The LLM calls of each agent of an archived session, read from
    /// `llm_calls` with no re-parse: one list per agent, in the order the
    /// agents were archived (the main agent first), each in file order.
    /// What a Workflow unit's Step cost sums (spec #214). A session that is
    /// not archived, or has no calls, gives no list.
    pub fn read_session_agent_calls(
        conn: &Connection,
        source: &str,
        session_id: &str,
    ) -> Result<Vec<Vec<LlmCallUsage>>> {
        Ok(summary_agent_rows(conn, source, session_id)?
            .into_iter()
            .map(|agent| agent.calls)
            .collect())
    }

    /// The calls of every archived session of project `project_id`, from
    /// `llm_calls` with no re-parse, in one read transaction: what the
    /// project's cost points sum (spec #214, 7c). A session is "in a
    /// Workflow" when `workflow_sessions` names it. `None` for an id no
    /// `projects` row has.
    pub fn read_project_session_calls(
        conn: &Connection,
        project_id: i64,
    ) -> Result<Option<Vec<SessionCalls>>> {
        let tx = conn
            .unchecked_transaction()
            .context("starting the read transaction")?;
        if !stored_projects(&tx)?.iter().any(|row| row.id == project_id) {
            return Ok(None);
        }
        let mut stmt = tx
            .prepare(
                "SELECT s.source, s.session_id FROM sessions s
                 JOIN session_projects sp
                   ON sp.source = s.source AND sp.session_id = s.session_id
                 WHERE sp.project_id = ?1
                 ORDER BY s.source, s.session_id",
            )
            .context("preparing the project's sessions query")?;
        let sessions: Vec<(String, String)> = stmt
            .query_map(params![project_id], |row| Ok((row.get(0)?, row.get(1)?)))
            .context("querying the project's sessions")?
            .collect::<rusqlite::Result<_>>()
            .context("reading the project's sessions")?;
        let mut project_calls = Vec::with_capacity(sessions.len());
        for (source, session_id) in sessions {
            project_calls.push(SessionCalls {
                in_workflow: session_workflow(&tx, &source, &session_id)?.is_some(),
                agents: read_session_agent_calls(&tx, &source, &session_id)?,
            });
        }
        Ok(Some(project_calls))
    }

    /// Every archived session with the calls of each of its agents, from
    /// `llm_calls` with no re-parse, in one read transaction: what the
    /// Home's Activity sums (ADR 0034), every project's sessions, hidden
    /// ones and "No project" included, each with its project (`None` for
    /// "No project") and whether that is hidden. A session is "in a Workflow" when
    /// `workflow_sessions` names it and launched when a `launched_sessions`
    /// row does.
    pub fn read_period_sessions(conn: &Connection) -> Result<Vec<PeriodSession>> {
        let tx = conn
            .unchecked_transaction()
            .context("starting the read transaction")?;
        let mut stmt = tx
            .prepare("SELECT source, session_id FROM sessions ORDER BY source, session_id")
            .context("preparing the sessions query")?;
        let sessions: Vec<(String, String)> = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .context("querying the sessions")?
            .collect::<rusqlite::Result<_>>()
            .context("reading the sessions")?;
        let projects = stored_projects(&tx)?;
        let mut period_sessions = Vec::with_capacity(sessions.len());
        for (source, session_id) in sessions {
            let project = session_project(&tx, &source, &session_id)?.and_then(|attached| {
                projects
                    .iter()
                    .find(|row| row.id == attached.id)
                    .map(|row| PeriodProject {
                        id: row.id,
                        root: row.root.clone(),
                        hidden: row.hidden,
                    })
            });
            period_sessions.push(PeriodSession {
                project,
                in_workflow: session_workflow(&tx, &source, &session_id)?.is_some(),
                launched: session_launch(&tx, &source, &session_id)?.is_some(),
                agents: read_session_agent_calls(&tx, &source, &session_id)?,
                source,
            });
        }
        Ok(period_sessions)
    }

    /// The activity intervals of every agent of an archived session, read
    /// from `llm_calls` and `tool_calls` with no re-parse, by the rule of
    /// [`encordia_core::stats::activity_intervals`]. What a Workflow
    /// unit's Active time unites (ADR 0019); a session that is not
    /// archived gives none.
    pub fn read_session_activity(
        conn: &Connection,
        source: &str,
        session_id: &str,
    ) -> Result<Vec<Interval>> {
        let dates = |row: &rusqlite::Row, from: usize| -> rusqlite::Result<DatedSpan> {
            Ok((
                timestamp_column(row, from)?,
                timestamp_column(row, from + 1)?,
            ))
        };
        let calls: Vec<DatedSpan> = conn
            .prepare(
                "SELECT started_at, ended_at FROM llm_calls \
                 WHERE source = ?1 AND session_id = ?2",
            )
            .context("preparing the activity calls query")?
            .query_map(params![source, session_id], |row| dates(row, 0))
            .context("querying the calls' dates")?
            .collect::<rusqlite::Result<_>>()
            .context("reading the calls' dates")?;
        let mut intervals = activity_intervals(&calls, &[], None);

        let mut stmt = conn
            .prepare(
                "SELECT t.started_at, t.ended_at, a.ended_at FROM tool_calls t \
                 JOIN agents a ON a.source = t.source AND a.session_id = t.session_id \
                              AND a.id = t.agent_id \
                 WHERE t.source = ?1 AND t.session_id = ?2",
            )
            .context("preparing the activity tools query")?;
        let tools = stmt
            .query_map(params![source, session_id], |row| {
                Ok((dates(row, 0)?, timestamp_column(row, 2)?))
            })
            .context("querying the tools' dates")?;
        for tool in tools {
            let (span, agent_ended_at) = tool.context("reading a tool's dates")?;
            intervals.extend(activity_intervals(&[], &[span], agent_ended_at));
        }
        Ok(intervals)
    }

    /// The Tool calls of every agent of an archived session, read from
    /// `tool_calls` with no re-parse: name and dates, what the Cache
    /// rewrite causes (spec #504) look the longest tool of a gap up in. A
    /// session that is not archived gives none.
    pub fn read_session_tool_spans(
        conn: &Connection,
        source: &str,
        session_id: &str,
    ) -> Result<Vec<ToolSpan>> {
        let mut stmt = conn
            .prepare(
                "SELECT name, started_at, ended_at FROM tool_calls \
                 WHERE source = ?1 AND session_id = ?2 \
                 ORDER BY agent_id, position",
            )
            .context("preparing the tool spans query")?;
        stmt.query_map(params![source, session_id], |row| {
            Ok(ToolSpan {
                name: row.get(0)?,
                started_at: timestamp_column(row, 1)?,
                ended_at: timestamp_column(row, 2)?,
            })
        })
        .context("querying the tool spans")?
        .collect::<rusqlite::Result<_>>()
        .context("reading the tool spans")
    }

    /// The Agent kind of each agent of an archived session, in the order of
    /// [`read_session_agent_calls`], read from `agents` with no re-parse
    /// (spec #504).
    pub fn read_session_agent_kinds(
        conn: &Connection,
        source: &str,
        session_id: &str,
    ) -> Result<Vec<AgentKind>> {
        let mut stmt = conn
            .prepare(
                "SELECT parent_id, agent_type FROM agents \
                 WHERE source = ?1 AND session_id = ?2 ORDER BY position",
            )
            .context("preparing the agent kinds query")?;
        stmt.query_map(params![source, session_id], |row| {
            let parent_id: Option<String> = row.get(0)?;
            let agent_type: Option<String> = row.get(1)?;
            Ok(AgentKind::of(parent_id.as_deref(), agent_type.as_deref()))
        })
        .context("querying the agent kinds")?
        .collect::<rusqlite::Result<_>>()
        .context("reading the agent kinds")
    }

    /// One row of `workflow_unit_states`: the Status history of a unit
    /// (ADR 0019).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct StoredUnitState {
        pub step_id: String,
        /// `None` for a step that does not repeat.
        pub item_id: Option<String>,
        pub interval: StateInterval,
    }

    /// The Status history of the Workflow `workflow_id`, every unit's
    /// intervals in the order they were written; empty for a Workflow
    /// launched before schema v12.
    pub fn read_unit_states(conn: &Connection, workflow_id: i64) -> Result<Vec<StoredUnitState>> {
        let mut stmt = conn
            .prepare(
                "SELECT step_id, item_id, state, started_at, ended_at \
                 FROM workflow_unit_states WHERE workflow_id = ?1 ORDER BY rowid",
            )
            .context("preparing the status history read")?;
        let rows = stmt
            .query_map(params![workflow_id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, Option<String>>(4)?,
                ))
            })
            .context("reading the status history")?
            .collect::<rusqlite::Result<Vec<_>>>()
            .context("reading a status history row")?;
        rows.into_iter()
            .map(|(step_id, item_id, state, started, ended)| {
                let state = UnitState::parse(&state).with_context(|| {
                    format!("workflow {workflow_id} has the unit state {state:?}")
                })?;
                let started_at = parse_timestamp(Some(&started))?.expect("a start was given");
                Ok(StoredUnitState {
                    step_id,
                    item_id,
                    interval: StateInterval {
                        state,
                        started_at,
                        ended_at: parse_timestamp(ended.as_deref())?,
                    },
                })
            })
            .collect()
    }

    /// The rows of `llm_calls` of one session, as the calls the common
    /// model carries, per agent id, each agent's in file order. What the
    /// session list prices: the same calls the detail re-parses.
    fn session_llm_calls(
        conn: &Connection,
        source: &str,
        session_id: &str,
    ) -> Result<HashMap<String, Vec<LlmCallUsage>>> {
        let mut stmt = conn
            .prepare(
                "SELECT agent_id, started_at, ended_at, model, provider, \
                 usage_input, usage_output, usage_cache_read, usage_cache_write, \
                 recorded_cost, recorded_cost_input, recorded_cost_output, \
                 recorded_cost_cache_read, recorded_cost_cache_write \
                 FROM llm_calls WHERE source = ?1 AND session_id = ?2 \
                 ORDER BY agent_id, position",
            )
            .context("preparing the llm_calls query")?;
        let rows = stmt
            .query_map(params![source, session_id], |row| {
                let by_kind = TokenKindCosts::from_parts(
                    row.get(10)?,
                    row.get(11)?,
                    row.get(12)?,
                    row.get(13)?,
                );
                let recorded_cost = row
                    .get::<_, Option<f64>>(9)?
                    .map(|total| RecordedCost { total, by_kind });
                Ok((
                    row.get::<_, String>(0)?,
                    LlmCallUsage {
                        started_at: timestamp_column(row, 1)?,
                        ended_at: timestamp_column(row, 2)?,
                        model: row.get(3)?,
                        provider: row.get(4)?,
                        usage: Usage {
                            input: row.get::<_, i64>(5)? as u64,
                            output: row.get::<_, i64>(6)? as u64,
                            cache_read: row.get::<_, i64>(7)? as u64,
                            cache_write: row.get::<_, i64>(8)? as u64,
                        },
                        recorded_cost,
                    },
                ))
            })
            .context("querying the llm_calls")?;
        let mut calls: HashMap<String, Vec<LlmCallUsage>> = HashMap::new();
        for row in rows {
            let (agent_id, call) = row.context("reading the llm_calls")?;
            calls.entry(agent_id).or_default().push(call);
        }
        Ok(calls)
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
            .map(|text| parse_utc(text).with_context(|| format!("parsing timestamp {text:?}")))
            .transpose()
    }

    fn build_session_summary(
        source: String,
        session_id: String,
        cwd: Option<String>,
        project: Option<SessionProject>,
        agents: Vec<RawAgentRow>,
        parse_issue_count: u32,
        prices: &PriceHistory,
    ) -> Result<LoadedSession> {
        let main_agent = agents.iter().find(|a| a.parent_id.is_none());
        let main_agent_model = main_agent.and_then(|a| a.model.clone());
        let main_agent_provider = main_agent.and_then(|a| a.provider.clone());

        let mut started_at: Option<DateTime<Utc>> = None;
        let mut ended_at: Option<DateTime<Utc>> = None;
        let mut llm_calls: u32 = 0;
        let mut usage = Usage::default();
        let mut cost = CostSum::default();

        for agent in &agents {
            if let Some(ts) = parse_timestamp(agent.started_at.as_deref())? {
                started_at = Some(started_at.map_or(ts, |current| current.min(ts)));
            }
            if let Some(ts) = parse_timestamp(agent.ended_at.as_deref())? {
                ended_at = Some(ended_at.map_or(ts, |current| current.max(ts)));
            }
            llm_calls += agent.llm_calls;
            usage += agent.usage;
            cost += calls_cost(&agent.calls, prices);
        }

        Ok(LoadedSession {
            summary: SessionSummary {
                source,
                session_id,
                cwd,
                project,
                launched: false,
                name: None,
                workflow: None,
                trigger_check: None,
                started_at,
                ended_at,
                main_agent_model,
                main_agent_provider,
                agent_count: agents.len() as u32,
                llm_calls,
                usage,
                total_cost: cost,
                parse_issue_count,
            },
            cost,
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

    /// A Workflow as the Archive holds it. Its status is not stored: it is
    /// derived from `steps` and `stop_reason` by the core's rules, with the
    /// steps of `template_text` (the template as it was at launch).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct StoredWorkflow {
        pub id: i64,
        pub project_id: i64,
        pub template_name: String,
        pub template_text: String,
        pub name: String,
        pub cwd: String,
        pub started_at: DateTime<Utc>,
        pub ended_at: Option<DateTime<Utc>>,
        pub stop_reason: Option<StopReason>,
        /// When the user cancelled the Workflow; `None` for one that was
        /// not.
        pub cancelled_at: Option<DateTime<Utc>>,
        /// The texts of the Workflow inputs the user gave at launch, by
        /// input id, frozen with the Workflow (milestone 6i, ADR 0031);
        /// empty for a template that declares none and for a Workflow
        /// recorded before schema v16.
        pub workflow_inputs: BTreeMap<String, String>,
        /// Where the Workflow started when it runs in a Workflow worktree
        /// (schema v17); `None` for any other Workflow and for one
        /// recorded before.
        pub start: Option<WorkflowStart>,
        /// What the Worktree cleanup did (schema v22): `removed` or
        /// `kept: <reason>`; `None` when none was made.
        pub worktree_cleanup: Option<String>,
        /// The Include commits frozen with the Workflow, by alias (schema
        /// v23); empty for a Workflow that uses no Shared skill and for one
        /// recorded before.
        pub includes: BTreeMap<String, super::FrozenInclude>,
        /// The Firing that launched the Workflow (schema v19); `None` for a
        /// Workflow of the Run box and for one recorded before.
        pub trigger: Option<StoredTriggerLink>,
        /// One per step of the template, in the order they were recorded.
        pub steps: Vec<StoredWorkflowStep>,
    }

    /// The Firing a Workflow was launched by: its trigger, the Occurrence
    /// key and Subject, and the Firing's id.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct StoredTriggerLink {
        pub name: String,
        pub key: String,
        pub subject: Option<String>,
        pub firing_id: i64,
    }

    /// One row of `workflow_steps`. For a step that repeats over another
    /// (`items` not empty), `status` is the derived status of its items and
    /// `deliverable` the concatenation of theirs once all are done; the
    /// session, failure and takeover of the step are none: they are its items'.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct StoredWorkflowStep {
        pub step_id: String,
        /// `claude-code` | `omp`.
        pub source: String,
        /// The text the user gave the step when launching its Workflow,
        /// frozen with it; `None` for a step that asks for no input and
        /// for one recorded before schema v7.
        pub input: Option<String>,
        /// The git tree recorded when the step first started: its Diff base;
        /// `None` until it starts and for a step from before schema v10.
        pub diff_base: Option<String>,
        /// The Step warning (ticket #272): what encordia reports on the step
        /// without failing it; `None` for a step with none, a repeated
        /// step (its items carry theirs) and a step from before schema v14.
        pub warning: Option<String>,
        /// The step's current session (`workflow_sessions`, not replaced).
        pub session_id: Option<String>,
        pub status: StepStatus,
        pub deliverable: Option<String>,
        pub failure: Option<String>,
        pub started_at: Option<DateTime<Utc>>,
        pub ended_at: Option<DateTime<Utc>>,
        /// When the user took the step over; `None` for a step not taken
        /// over.
        pub taken_over_at: Option<DateTime<Utc>>,
        /// What the step was doing when its Workflow was stopped; `None`
        /// for a step that was not stopped, and for one stopped before
        /// schema v6, which did not say.
        pub stopped_from: Option<StoppedFrom>,
        /// The sessions the step ran before its current one, oldest first.
        pub earlier_sessions: Vec<StoredEarlierSession>,
        /// The frozen items of a repeated step, in the order of their
        /// block; empty for a step that does not repeat and until its items
        /// are frozen.
        pub items: Vec<StoredWorkflowItem>,
    }

    /// One row of `workflow_items`.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct StoredWorkflowItem {
        pub item_id: String,
        /// Ids of the items of the same step that run before this one.
        pub needs: Vec<String>,
        pub prompt: String,
        /// The item's current session (`workflow_sessions`, not replaced).
        pub session_id: Option<String>,
        pub status: StepStatus,
        pub deliverable: Option<String>,
        pub failure: Option<String>,
        pub started_at: Option<DateTime<Utc>>,
        pub ended_at: Option<DateTime<Utc>>,
        pub taken_over_at: Option<DateTime<Utc>>,
        /// As [`StoredWorkflowStep::stopped_from`].
        pub stopped_from: Option<StoppedFrom>,
        /// Where the item of a parallel step works or worked; `None` for an
        /// item of a step that is not parallel.
        pub worktree: Option<super::ItemWorktree>,
        /// How the done item of a parallel step was merged; `None` for any
        /// other item.
        pub merge: Option<super::ItemMerge>,
        /// The Conflict resolution the item recorded, kept after it ended;
        /// `None` for an item with no conflict and for one from before
        /// schema v15.
        pub conflict: Option<super::ItemConflict>,
        pub earlier_sessions: Vec<StoredEarlierSession>,
        /// As [`StoredWorkflowStep::diff_base`].
        pub diff_base: Option<String>,
        /// As [`StoredWorkflowStep::warning`].
        pub warning: Option<String>,
    }

    /// A session a step or item ran before its current one: a row of
    /// `workflow_sessions` with a `replaced_at`.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct StoredEarlierSession {
        pub session_id: String,
        pub started_at: DateTime<Utc>,
        pub replaced_at: DateTime<Utc>,
        /// `retry` | `resume`.
        pub replaced_by: String,
        /// The failure a Retry replaced; `None` for a Resume.
        pub failure: Option<String>,
    }

    /// The Workflow `id`; `None` when there is none.
    pub fn read_workflow(conn: &Connection, id: i64) -> Result<Option<StoredWorkflow>> {
        let mut workflows = read_workflows_where(conn, "id = ?1", &[&id])?;
        Ok(workflows.pop())
    }

    /// The three diff columns of a step (`item_id` `None`) or of one of its
    /// items; `None` when there is no such row. Kept apart from
    /// [`read_workflow`] because a frozen diff is large text only the diff
    /// route reads.
    pub fn read_unit_diff(
        conn: &Connection,
        workflow_id: i64,
        step_id: &str,
        item_id: Option<&str>,
    ) -> Result<Option<UnitDiff>> {
        let sql = match item_id {
            None => {
                "SELECT diff_base, diff, diff_unavailable FROM workflow_steps
                 WHERE workflow_id = ?1 AND step_id = ?2 AND ?3 IS NULL"
            }
            Some(_) => {
                "SELECT diff_base, diff, diff_unavailable FROM workflow_items
                 WHERE workflow_id = ?1 AND step_id = ?2 AND item_id = ?3"
            }
        };
        conn.query_row(sql, params![workflow_id, step_id, item_id], |row| {
            Ok(UnitDiff {
                base: row.get(0)?,
                diff: row.get(1)?,
                unavailable: row.get(2)?,
            })
        })
        .optional()
        .context("reading the diff of a workflow step")
    }

    /// The root of project `id`; `None` when there is no such project.
    pub fn project_root(conn: &Connection, id: i64) -> Result<Option<String>> {
        conn.query_row(
            "SELECT root FROM projects WHERE id = ?1",
            params![id],
            |row| row.get(0),
        )
        .optional()
        .context("reading the project's root")
    }

    /// The Workflows of project `project_id`, newest first (ids grow with
    /// every launch); empty when it has none.
    pub fn list_workflows(conn: &Connection, project_id: i64) -> Result<Vec<StoredWorkflow>> {
        read_workflows_where(conn, "project_id = ?1", &[&project_id])
    }

    /// The Workflows of every project that is not hidden, newest first (ids
    /// grow with every launch), each with the root of its project. Read in
    /// one transaction, like [`list_workflows`].
    pub fn list_visible_workflows(conn: &Connection) -> Result<Vec<(StoredWorkflow, String)>> {
        let snapshot = conn
            .unchecked_transaction()
            .context("starting the workflows read")?;
        let mut stmt = snapshot
            .prepare("SELECT id, root FROM projects WHERE hidden = 0")
            .context("preparing the visible projects read")?;
        let roots: HashMap<i64, String> = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .context("reading the visible projects")?
            .collect::<rusqlite::Result<_>>()
            .context("reading a visible project")?;
        let workflows = read_workflows_in(
            &snapshot,
            "project_id IN (SELECT id FROM projects WHERE hidden = 0)",
            &[],
        )?;
        Ok(workflows
            .into_iter()
            .filter_map(|workflow| {
                let root = roots.get(&workflow.project_id)?.clone();
                Some((workflow, root))
            })
            .collect())
    }

    /// Every Workflow of every project, hidden ones included, newest first,
    /// from one snapshot: what the Home's Activity counts (ADR 0034, 0035).
    pub fn list_every_workflow(conn: &Connection) -> Result<Vec<StoredWorkflow>> {
        read_workflows_where(conn, "1 = 1", &[])
    }

    /// The Workflows of project `project_id` recorded under
    /// `template_name` (whatever their directory), oldest first: the
    /// template's series in launch order (ids grow with every launch).
    pub fn list_template_workflows(
        conn: &Connection,
        project_id: i64,
        template_name: &str,
    ) -> Result<Vec<StoredWorkflow>> {
        let mut series = read_workflows_where(
            conn,
            "project_id = ?1 AND template_name = ?2",
            &[&project_id, &template_name],
        )?;
        series.reverse();
        Ok(series)
    }

    /// The template text the newest Workflow of project `project_id` froze
    /// under `template_name` (any directory); `None` when it has none.
    pub fn newest_frozen_template(
        conn: &Connection,
        project_id: i64,
        template_name: &str,
    ) -> Result<Option<String>> {
        conn.query_row(
            "SELECT template_text FROM workflows
             WHERE project_id = ?1 AND template_name = ?2 ORDER BY id DESC LIMIT 1",
            params![project_id, template_name],
            |row| row.get(0),
        )
        .optional()
        .context("reading the newest frozen template")
    }

    /// The Workflows matching `condition` (its `?1`, `?2`… bound to
    /// `parameters`), newest first, with their steps. Read in one
    /// transaction: the steps, items and sessions of a Workflow come from
    /// one snapshot, never a mix of before and after a write of the engine.
    fn read_workflows_where(
        conn: &Connection,
        condition: &str,
        parameters: &[&dyn rusqlite::ToSql],
    ) -> Result<Vec<StoredWorkflow>> {
        let snapshot = conn
            .unchecked_transaction()
            .context("starting the workflows read")?;
        read_workflows_in(&snapshot, condition, parameters)
    }

    fn read_workflows_in(
        conn: &Connection,
        condition: &str,
        parameters: &[&dyn rusqlite::ToSql],
    ) -> Result<Vec<StoredWorkflow>> {
        let mut stmt = conn
            .prepare(&format!(
                "SELECT id, project_id, template_name, template_text, name, cwd,
                        started_at, ended_at, stop_reason, cancelled_at, inputs,
                        start_ref, start_commit, firing_id, worktree_cleanup,
                        (SELECT name FROM trigger_firings WHERE id = workflows.firing_id),
                        (SELECT key FROM trigger_firings WHERE id = workflows.firing_id),
                        (SELECT subject FROM trigger_firings WHERE id = workflows.firing_id),
                        includes
                 FROM workflows WHERE {condition} ORDER BY id DESC"
            ))
            .context("preparing the workflows read")?;
        let rows = stmt
            .query_map(parameters, |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, String>(6)?,
                    row.get::<_, Option<String>>(7)?,
                    row.get::<_, Option<String>>(8)?,
                    row.get::<_, Option<String>>(9)?,
                    row.get::<_, Option<String>>(10)?,
                    row.get::<_, Option<String>>(11)?,
                    row.get::<_, Option<String>>(12)?,
                    row.get::<_, Option<i64>>(13)?,
                    row.get::<_, Option<String>>(14)?,
                    row.get::<_, Option<String>>(15)?,
                    row.get::<_, Option<String>>(16)?,
                    row.get::<_, Option<String>>(17)?,
                    row.get::<_, Option<String>>(18)?,
                ))
            })
            .context("reading the workflows")?
            .collect::<rusqlite::Result<Vec<_>>>()
            .context("reading a workflow row")?;

        let mut workflows = Vec::new();
        for (
            id,
            project_id,
            template_name,
            template_text,
            name,
            cwd,
            started,
            ended,
            reason,
            cancelled,
            inputs,
            start_ref,
            start_commit,
            firing_id,
            worktree_cleanup,
            firing_name,
            firing_key,
            firing_subject,
            includes,
        ) in rows
        {
            let stop_reason = match reason {
                None => None,
                Some(text) => Some(
                    StopReason::parse(&text)
                        .with_context(|| format!("workflow {id} has the stop reason {text:?}"))?,
                ),
            };
            workflows.push(StoredWorkflow {
                id,
                project_id,
                template_name,
                template_text,
                name,
                cwd,
                started_at: parse_timestamp(Some(&started))?.expect("a start date was given"),
                ended_at: parse_timestamp(ended.as_deref())?,
                stop_reason,
                cancelled_at: parse_timestamp(cancelled.as_deref())?,
                workflow_inputs: match inputs {
                    None => BTreeMap::new(),
                    Some(text) => serde_json::from_str(&text).with_context(|| {
                        format!("workflow {id} has the workflow inputs {text:?}")
                    })?,
                },
                start: start_ref
                    .zip(start_commit)
                    .map(|(reference, commit)| WorkflowStart { reference, commit }),
                worktree_cleanup,
                includes: match includes {
                    None => BTreeMap::new(),
                    Some(text) => serde_json::from_str(&text)
                        .with_context(|| format!("workflow {id} has the includes {text:?}"))?,
                },
                trigger: match (firing_id, firing_name, firing_key) {
                    (Some(firing_id), Some(name), Some(key)) => Some(StoredTriggerLink {
                        name,
                        key,
                        subject: firing_subject,
                        firing_id,
                    }),
                    _ => None,
                },
                steps: read_workflow_steps(conn, id)?,
            });
        }
        Ok(workflows)
    }

    fn read_workflow_steps(conn: &Connection, workflow_id: i64) -> Result<Vec<StoredWorkflowStep>> {
        let mut stmt = conn
            .prepare(
                "SELECT ws.step_id, ws.source,
                        (SELECT wse.session_id FROM workflow_sessions wse
                         WHERE wse.workflow_id = ws.workflow_id AND wse.step_id = ws.step_id
                           AND wse.item_id IS NULL AND wse.replaced_at IS NULL),
                        ws.status, ws.deliverable, ws.failure,
                        ws.started_at, ws.ended_at, ws.taken_over_at, ws.stopped_from,
                        ws.input, ws.diff_base, ws.warning
                 FROM workflow_steps ws WHERE ws.workflow_id = ?1 ORDER BY ws.rowid",
            )
            .context("preparing the workflow steps read")?;
        let rows = stmt
            .query_map(params![workflow_id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, Option<String>>(4)?,
                    row.get::<_, Option<String>>(5)?,
                    row.get::<_, Option<String>>(6)?,
                    row.get::<_, Option<String>>(7)?,
                    row.get::<_, Option<String>>(8)?,
                    row.get::<_, Option<String>>(9)?,
                    row.get::<_, Option<String>>(10)?,
                    row.get::<_, Option<String>>(11)?,
                    row.get::<_, Option<String>>(12)?,
                ))
            })
            .context("reading the workflow steps")?
            .collect::<rusqlite::Result<Vec<_>>>()
            .context("reading a workflow step row")?;

        let mut steps = Vec::new();
        for (
            step_id,
            source,
            session_id,
            status,
            deliverable,
            failure,
            started,
            ended,
            taken,
            stopped_from,
            input,
            diff_base,
            warning,
        ) in rows
        {
            steps.push(StoredWorkflowStep {
                status: StepStatus::parse(&status).with_context(|| {
                    format!("step {step_id} of workflow {workflow_id} has the status {status:?}")
                })?,
                step_id,
                source,
                session_id,
                deliverable,
                failure,
                started_at: parse_timestamp(started.as_deref())?,
                ended_at: parse_timestamp(ended.as_deref())?,
                taken_over_at: parse_timestamp(taken.as_deref())?,
                stopped_from: parse_stopped_from(stopped_from.as_deref())?,
                input,
                diff_base,
                warning,
                earlier_sessions: Vec::new(),
                items: Vec::new(),
            });
        }
        for step in &mut steps {
            step.items = read_workflow_items(conn, workflow_id, &step.step_id)?;
            step.earlier_sessions = read_earlier_sessions(conn, workflow_id, &step.step_id, None)?;
        }
        Ok(steps)
    }

    /// The frozen items of step `step_id`, in the order of their block;
    /// empty for a step that does not repeat or whose items are not frozen
    /// yet (a frozen list is never empty).
    fn read_workflow_items(
        conn: &Connection,
        workflow_id: i64,
        step_id: &str,
    ) -> Result<Vec<StoredWorkflowItem>> {
        let mut stmt = conn
            .prepare(
                "SELECT wi.item_id, wi.needs, wi.prompt,
                        (SELECT wse.session_id FROM workflow_sessions wse
                         WHERE wse.workflow_id = wi.workflow_id AND wse.step_id = wi.step_id
                           AND wse.item_id = wi.item_id AND wse.replaced_at IS NULL),
                        wi.status, wi.deliverable, wi.failure,
                        wi.started_at, wi.ended_at, wi.taken_over_at, wi.stopped_from,
                        wi.worktree, wi.branch, wi.merge_result, wi.merge_commit, wi.diff_base,
                        wi.warning, wi.conflict_commit, wi.conflict_files
                 FROM workflow_items wi WHERE wi.workflow_id = ?1 AND wi.step_id = ?2
                 ORDER BY wi.position",
            )
            .context("preparing the workflow items read")?;
        let rows = stmt
            .query_map(params![workflow_id, step_id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, Option<String>>(5)?,
                    row.get::<_, Option<String>>(6)?,
                    row.get::<_, Option<String>>(7)?,
                    row.get::<_, Option<String>>(8)?,
                    row.get::<_, Option<String>>(9)?,
                    row.get::<_, Option<String>>(10)?,
                    row.get::<_, Option<String>>(11)?,
                    row.get::<_, Option<String>>(12)?,
                    row.get::<_, Option<String>>(13)?,
                    row.get::<_, Option<String>>(14)?,
                    row.get::<_, Option<String>>(15)?,
                    row.get::<_, Option<String>>(16)?,
                    row.get::<_, Option<String>>(17)?,
                    row.get::<_, Option<String>>(18)?,
                ))
            })
            .context("reading the workflow items")?
            .collect::<rusqlite::Result<Vec<_>>>()
            .context("reading a workflow item row")?;

        let mut items = Vec::new();
        for (
            item_id,
            needs,
            prompt,
            session_id,
            status,
            deliverable,
            failure,
            started,
            ended,
            taken,
            stopped_from,
            worktree,
            branch,
            merge_result,
            merge_commit,
            diff_base,
            warning,
            conflict_commit,
            conflict_files,
        ) in rows
        {
            let merge = super::ItemMerge::parse(merge_result.as_deref(), merge_commit)
                .with_context(|| {
                    format!("item {item_id} of step {step_id} of workflow {workflow_id}")
                })?;
            let conflict = super::ItemConflict::parse(conflict_commit, conflict_files)
                .with_context(|| {
                    format!("item {item_id} of step {step_id} of workflow {workflow_id}")
                })?;
            items.push(StoredWorkflowItem {
                status: StepStatus::parse(&status).with_context(|| {
                    format!(
                        "item {item_id} of step {step_id} of workflow {workflow_id} has the status {status:?}"
                    )
                })?,
                needs: serde_json::from_str(&needs).with_context(|| {
                    format!("item {item_id} of step {step_id} of workflow {workflow_id} has the needs {needs:?}")
                })?,
                earlier_sessions: read_earlier_sessions(
                    conn,
                    workflow_id,
                    step_id,
                    Some(&item_id),
                )?,
                item_id,
                prompt,
                session_id,
                deliverable,
                failure,
                started_at: parse_timestamp(started.as_deref())?,
                ended_at: parse_timestamp(ended.as_deref())?,
                taken_over_at: parse_timestamp(taken.as_deref())?,
                stopped_from: parse_stopped_from(stopped_from.as_deref())?,
                merge,
                conflict,
                diff_base,
                warning,
                worktree: worktree
                    .zip(branch)
                    .map(|(path, branch)| super::ItemWorktree { path, branch }),
            });
        }
        Ok(items)
    }

    /// What a step or item was doing when its Workflow was stopped, as
    /// the Archive stores it.
    fn parse_stopped_from(text: Option<&str>) -> Result<Option<StoppedFrom>> {
        text.map(|text| {
            StoppedFrom::parse(text).with_context(|| format!("unknown stopped_from {text:?}"))
        })
        .transpose()
    }

    /// The sessions a step (`item_id` `None`) or an item ran before its
    /// current one, the oldest first.
    fn read_earlier_sessions(
        conn: &Connection,
        workflow_id: i64,
        step_id: &str,
        item_id: Option<&str>,
    ) -> Result<Vec<StoredEarlierSession>> {
        let mut stmt = conn
            .prepare(
                "SELECT session_id, started_at, replaced_at, replaced_by, failure
                 FROM workflow_sessions
                 WHERE workflow_id = ?1 AND step_id = ?2 AND item_id IS ?3
                   AND replaced_at IS NOT NULL
                 ORDER BY id",
            )
            .context("preparing the earlier sessions read")?;
        let rows = stmt
            .query_map(params![workflow_id, step_id, item_id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, Option<String>>(4)?,
                ))
            })
            .context("reading the earlier sessions")?
            .collect::<rusqlite::Result<Vec<_>>>()
            .context("reading an earlier session row")?;

        let mut sessions = Vec::new();
        for (session_id, started, replaced, replaced_by, failure) in rows {
            sessions.push(StoredEarlierSession {
                started_at: parse_timestamp(Some(&started))?.expect("a start date was given"),
                replaced_at: parse_timestamp(Some(&replaced))?.expect("a date was given"),
                replaced_by: replaced_by.with_context(|| {
                    format!("session {session_id} of step {step_id} was replaced by nothing")
                })?,
                session_id,
                failure,
            });
        }
        Ok(sessions)
    }
}

pub use reads::{
    LaunchedSession, ProjectKey, ProjectReadOutcome, ProjectSummary, SessionProject,
    SessionReadOutcome, SessionSummary, SessionTriggerCheck, SessionWorkflow, StoredEarlierSession,
    StoredTriggerLink, StoredUnitState, StoredWorkflow, StoredWorkflowItem, StoredWorkflowStep,
    list_every_workflow, list_projects, list_sessions, list_template_workflows,
    list_visible_workflows, list_workflows, newest_frozen_template, open_read_only, project_root,
    read_period_sessions, read_project, read_project_session_calls, read_session,
    read_session_activity, read_session_agent_calls, read_session_agent_kinds,
    read_session_tool_spans, read_unit_diff, read_unit_states, read_workflow, session_launch,
    session_project, session_resume_target, session_trigger_check, session_workflow,
};

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use encordia_core::SourceAdapter;
    use encordia_core::claude_code::ClaudeCodeAdapter;
    use encordia_core::omp::OmpAdapter;
    use encordia_core::opencode::OpenCodeAdapter;
    use encordia_core::pricing::{CostKind, CostSum, PriceHistory, PriceTable, calls_cost};
    use encordia_core::{Session, Usage};
    use serde_json::json;

    use crate::opencode_store::{FIXTURE_SESSION_IDS, OpenCodeStore};

    use super::*;

    #[cfg(unix)]
    #[test]
    fn the_archive_and_its_wal_files_are_owner_only_whatever_the_umask() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::TempDir::new().unwrap();
        let path = temp.path().join("encordia.db");
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;

        let conn = open(&path).unwrap();
        conn.execute_batch("CREATE TABLE IF NOT EXISTS probe (x); INSERT INTO probe VALUES (1);")
            .unwrap();
        assert_eq!(mode(&path), 0o600);
        assert_eq!(mode(&temp.path().join("encordia.db-wal")), 0o600);
        drop(conn);

        // An Archive an earlier version created with a wider mode is tightened.
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        drop(open(&path).unwrap());
        assert_eq!(mode(&path), 0o600);
    }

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
                "launched_sessions",
                "llm_calls",
                "model_prices",
                "parse_issues",
                "projects",
                "raw_files",
                "raw_lines",
                "raw_sessions",
                "session_projects",
                "sessions",
                "subscription_sources",
                "tool_calls",
                "trigger_armings",
                "trigger_check_failures",
                "trigger_check_sessions",
                "trigger_consumed_keys",
                "trigger_firings",
                "trigger_missed",
                "trigger_pause",
                "trigger_pending",
                "trigger_texts",
                "workflow_items",
                "workflow_sessions",
                "workflow_steps",
                "workflow_unit_states",
                "workflows",
            ]
        );
    }

    #[test]
    fn opening_a_v1_archive_migrates_it_in_place_and_keeps_every_row() {
        let temp = tempfile::TempDir::new().unwrap();
        let path = temp.path().join("archive.db");
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(SCHEMA_V1_SQL).unwrap();
            conn.execute(
                "INSERT INTO raw_sessions (source, session_id, main_file_path) \
                 VALUES ('omp', 'abc', '/sessions/abc.jsonl')",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO sessions (source, session_id, cwd) VALUES ('omp', 'abc', '/work/app')",
                [],
            )
            .unwrap();
            conn.pragma_update(None, "user_version", 1).unwrap();
        }

        let conn = open(&path).unwrap();

        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        let tables = table_names(&conn);
        assert!(tables.contains(&"projects".to_string()), "{tables:?}");
        assert!(
            tables.contains(&"session_projects".to_string()),
            "{tables:?}"
        );
        let cwd: String = conn
            .query_row(
                "SELECT cwd FROM sessions WHERE source = 'omp' AND session_id = 'abc'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(cwd, "/work/app");
        let main_file_path: String = conn
            .query_row(
                "SELECT main_file_path FROM raw_sessions WHERE session_id = 'abc'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(main_file_path, "/sessions/abc.jsonl");
    }

    #[test]
    fn opening_a_v2_archive_migrates_it_in_place_and_keeps_every_row() {
        let temp = tempfile::TempDir::new().unwrap();
        let path = temp.path().join("archive.db");
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(SCHEMA_V1_SQL).unwrap();
            conn.execute_batch(MIGRATION_V2_SQL).unwrap();
            conn.execute(
                "INSERT INTO sessions (source, session_id, cwd) VALUES ('omp', 'abc', '/work/app')",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO projects (root, declared, hidden) VALUES ('/work/app', 1, 0)",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO session_projects (source, session_id, project_id, worktree)
                 VALUES ('omp', 'abc', 1, NULL)",
                [],
            )
            .unwrap();
            conn.pragma_update(None, "user_version", 2).unwrap();
        }

        let conn = open(&path).unwrap();

        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        let count = |table: &str| -> i64 {
            conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                row.get(0)
            })
            .unwrap()
        };
        assert_eq!(count("sessions"), 1);
        assert_eq!(count("projects"), 1);
        assert_eq!(count("session_projects"), 1);
        assert_eq!(count("launched_sessions"), 0);
    }

    #[test]
    fn opening_a_v3_archive_migrates_it_in_place_and_keeps_every_row() {
        let temp = tempfile::TempDir::new().unwrap();
        let path = temp.path().join("archive.db");
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(SCHEMA_V1_SQL).unwrap();
            conn.execute_batch(MIGRATION_V2_SQL).unwrap();
            conn.execute_batch(MIGRATION_V3_SQL).unwrap();
            conn.execute(
                "INSERT INTO sessions (source, session_id, cwd) VALUES ('omp', 'abc', '/work/app')",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO projects (root, declared, hidden) VALUES ('/work/app', 1, 0)",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO launched_sessions (source, session_id, requested_model, name, launched_at)
                 VALUES ('omp', 'abc', 'opus', 'my run', '2026-09-20T09:00:00Z')",
                [],
            )
            .unwrap();
            conn.pragma_update(None, "user_version", 3).unwrap();
        }

        let conn = open(&path).unwrap();

        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        let count = |table: &str| -> i64 {
            conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                row.get(0)
            })
            .unwrap()
        };
        assert_eq!(count("sessions"), 1);
        assert_eq!(count("projects"), 1);
        assert_eq!(count("launched_sessions"), 1);
        assert_eq!(count("workflows"), 0);
        assert_eq!(count("workflow_steps"), 0);
    }

    #[test]
    fn opening_a_v4_archive_migrates_it_in_place_and_keeps_its_workflows_not_taken_over() {
        let temp = tempfile::TempDir::new().unwrap();
        let path = temp.path().join("archive.db");
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(SCHEMA_V1_SQL).unwrap();
            conn.execute_batch(MIGRATION_V2_SQL).unwrap();
            conn.execute_batch(MIGRATION_V3_SQL).unwrap();
            conn.execute_batch(MIGRATION_V4_SQL).unwrap();
            conn.execute(
                "INSERT INTO projects (root, declared, hidden) VALUES ('/work/app', 1, 0)",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO workflows (id, project_id, template_name, template_text, name, cwd, started_at)
                 VALUES (1, 1, 'feature', 'version: 1\nsteps: []\n', 'my run', '/work/app', '2026-09-20T09:00:00Z')",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO workflow_steps (workflow_id, step_id, source, session_id, status, deliverable, failure, started_at, ended_at)
                 VALUES (1, 'spec', 'omp', 'abc', 'failed', 'text', 'boom', '2026-09-20T09:00:01Z', '2026-09-20T09:00:02Z')",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO workflow_steps (workflow_id, step_id, source, status)
                 VALUES (1, 'tickets', 'claude-code', 'pending')",
                [],
            )
            .unwrap();
            conn.pragma_update(None, "user_version", 4).unwrap();
        }

        let conn = open(&path).unwrap();

        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        let workflow = read_workflow(&conn, 1).unwrap().unwrap();
        assert_eq!(workflow.name, "my run");
        assert_eq!(workflow.steps.len(), 2);
        let spec = &workflow.steps[0];
        assert_eq!(spec.step_id, "spec");
        assert_eq!(spec.status, StepStatus::Failed);
        assert_eq!(spec.session_id.as_deref(), Some("abc"));
        assert_eq!(spec.deliverable.as_deref(), Some("text"));
        assert_eq!(spec.failure.as_deref(), Some("boom"));
        for step in &workflow.steps {
            assert_eq!(step.taken_over_at, None, "{}", step.step_id);
        }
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
            conn.pragma_update(None, "user_version", SCHEMA_VERSION + 1)
                .unwrap();
        }

        let error = open(&path).unwrap_err().to_string();
        assert!(error.contains(&path.display().to_string()), "{error}");
        assert!(error.contains(&(SCHEMA_VERSION + 1).to_string()), "{error}");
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

    fn file_stat(relative_path: &str, size: i64, version: i64) -> FileFingerprint {
        FileFingerprint {
            relative_path: relative_path.to_string(),
            fingerprint: Fingerprint { size, version },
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

    /// The session whose main file is `main`: read from disk, then parsed.
    fn load(
        adapter: &dyn SourceAdapter,
        main: &Path,
    ) -> Result<Session, encordia_core::source::SourceError> {
        adapter
            .read_session(main.parent().unwrap(), &main.to_string_lossy())?
            .parse(adapter)
    }

    fn in_memory_archive() -> Connection {
        let mut conn = Connection::open_in_memory().unwrap();
        migrate(&mut conn, 0).unwrap();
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

    /// A Source whose Session store is in memory: no directory, no file,
    /// no `stat`, a Session reference that is no path. What the Archive
    /// sees of any Source that does not keep Session files on disk.
    struct MemoryStore {
        sessions: std::cell::RefCell<Vec<MemorySession>>,
        reads: std::cell::Cell<usize>,
    }

    #[derive(Clone)]
    struct MemorySession {
        reference: String,
        content: String,
        fingerprint: encordia_core::source::Fingerprint,
    }

    impl MemoryStore {
        fn holding(sessions: Vec<MemorySession>) -> Self {
            MemoryStore {
                sessions: std::cell::RefCell::new(sessions),
                reads: std::cell::Cell::new(0),
            }
        }

        fn reads(&self) -> usize {
            self.reads.get()
        }

        fn replace(&self, session: MemorySession) {
            let mut sessions = self.sessions.borrow_mut();
            sessions.retain(|s| s.reference != session.reference);
            sessions.push(session);
        }
    }

    impl SourceAdapter for MemoryStore {
        fn name(&self) -> &'static str {
            "memory"
        }

        fn default_root(&self, dirs: &encordia_core::source::UserDirs) -> PathBuf {
            dirs.home.join("memory")
        }

        fn watched_paths(&self, _root: &Path) -> Vec<encordia_core::source::WatchedPath> {
            Vec::new()
        }

        fn discover(
            &self,
            _root: &Path,
        ) -> Result<Vec<encordia_core::source::DiscoveredSession>, SourceError> {
            Ok(self
                .sessions
                .borrow()
                .iter()
                .map(|s| encordia_core::source::DiscoveredSession {
                    reference: s.reference.clone(),
                    files: Ok(vec![encordia_core::source::FileFingerprint {
                        relative_path: s.reference.clone(),
                        fingerprint: s.fingerprint,
                    }]),
                })
                .collect())
        }

        fn read_session(
            &self,
            _root: &Path,
            reference: &str,
        ) -> Result<encordia_core::source::SessionRead, SourceError> {
            self.reads.set(self.reads.get() + 1);
            let sessions = self.sessions.borrow();
            let session = sessions
                .iter()
                .find(|s| s.reference == reference)
                .expect("a discovered session");
            Ok(encordia_core::source::SessionRead {
                reference: reference.to_string(),
                files: vec![SessionFile {
                    relative_path: session.reference.clone(),
                    content: session.content.clone().into_bytes(),
                    fingerprint: session.fingerprint,
                    kind: encordia_core::source::FileKind::Appended,
                }],
                issues: Vec::new(),
            })
        }

        /// The session's id is the first line of its only file.
        fn parse_session(&self, files: &[SessionFile]) -> Result<Session, SourceError> {
            let text = String::from_utf8_lossy(&files[0].content).into_owned();
            let id = text.lines().next().unwrap_or_default().to_string();
            Ok(Session {
                id: id.clone(),
                source: encordia_core::SourceKind::OhMyPi,
                cwd: Some("/work/memory".to_string()),
                agents: vec![encordia_core::Agent {
                    id,
                    parent_id: None,
                    spawned_by_tool_call: None,
                    agent_type: None,
                    description: None,
                    model: None,
                    provider: None,
                    started_at: None,
                    ended_at: None,
                    llm_calls: 0,
                    usage: Usage::default(),
                    recorded_cost: None,
                    context: None,
                    turn: None,
                    turn_fact_count: 0,
                    calls: Vec::new(),
                    tool_calls: Vec::new(),
                    timeline: Vec::new(),
                }],
                issues: Vec::new(),
            })
        }
    }

    fn memory_session(id: &str, content: &str, size: i64, version: i64) -> MemorySession {
        MemorySession {
            reference: id.to_string(),
            content: content.to_string(),
            fingerprint: encordia_core::source::Fingerprint { size, version },
        }
    }

    #[test]
    fn a_session_of_a_store_that_is_no_directory_is_indexed_and_followed_by_its_fingerprint() {
        // The size (5) is deliberately not the content's length (6): the
        // Archive stores what the Source says, it never measures anything.
        let store = MemoryStore::holding(vec![memory_session("ses_a", "ses_a\n", 5, 7)]);
        let root = Path::new("/no/such/store");
        let mut conn = in_memory_archive();

        let (counts, changes) = index_source(&mut conn, &store, root).unwrap();

        assert_eq!(
            counts,
            IndexCounts {
                new: 1,
                ..IndexCounts::default()
            }
        );
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].to_string(), "memory ses_a: new");
        let (reference, size, version): (String, i64, i64) = conn
            .query_row(
                "SELECT s.main_file_path, f.size, f.mtime_ns FROM raw_sessions s \
                 JOIN raw_files f USING (source, session_id)",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!((reference.as_str(), size, version), ("ses_a", 5, 7));
        assert_eq!(store.reads(), 1);

        // Same fingerprint: nothing is read, nothing is reported.
        let (counts, changes) = index_source(&mut conn, &store, root).unwrap();
        assert_eq!(
            counts,
            IndexCounts {
                unchanged: 1,
                ..IndexCounts::default()
            }
        );
        assert!(changes.is_empty());
        assert_eq!(store.reads(), 1);

        // A new version of the file: the session is read again.
        store.replace(memory_session("ses_a", "ses_a\nmore\n", 11, 8));
        let (counts, changes) = index_source(&mut conn, &store, root).unwrap();
        assert_eq!(
            counts,
            IndexCounts {
                updated: 1,
                ..IndexCounts::default()
            }
        );
        assert_eq!(changes[0].to_string(), "memory ses_a: updated");
        assert_eq!(store.reads(), 2);
    }

    /// A Source whose Session store is rows: every file of a session is
    /// **rewritten** (what a database Source gives the Archive, ADR 0022),
    /// and a session has several files (its descendants). The agents of a
    /// session are its files' first lines, main file first, so a derived
    /// row shows which files the Archive held when it rebuilt them.
    struct RowStore {
        sessions: std::cell::RefCell<Vec<RowSession>>,
    }

    #[derive(Clone)]
    struct RowSession {
        reference: String,
        files: Vec<RowFile>,
    }

    #[derive(Clone)]
    struct RowFile {
        relative_path: String,
        content: String,
        fingerprint: encordia_core::source::Fingerprint,
    }

    fn row_file(relative_path: &str, content: &str, size: i64, version: i64) -> RowFile {
        RowFile {
            relative_path: relative_path.to_string(),
            content: content.to_string(),
            fingerprint: encordia_core::source::Fingerprint { size, version },
        }
    }

    impl RowStore {
        fn holding(reference: &str, files: Vec<RowFile>) -> Self {
            RowStore {
                sessions: std::cell::RefCell::new(vec![RowSession {
                    reference: reference.to_string(),
                    files,
                }]),
            }
        }

        fn set_files(&self, files: Vec<RowFile>) {
            self.sessions.borrow_mut()[0].files = files;
        }
    }

    impl SourceAdapter for RowStore {
        fn name(&self) -> &'static str {
            "rows"
        }

        fn default_root(&self, dirs: &encordia_core::source::UserDirs) -> PathBuf {
            dirs.home.join("rows")
        }

        fn watched_paths(&self, _root: &Path) -> Vec<encordia_core::source::WatchedPath> {
            Vec::new()
        }

        fn discover(
            &self,
            _root: &Path,
        ) -> Result<Vec<encordia_core::source::DiscoveredSession>, SourceError> {
            Ok(self
                .sessions
                .borrow()
                .iter()
                .map(|s| encordia_core::source::DiscoveredSession {
                    reference: s.reference.clone(),
                    files: Ok(s
                        .files
                        .iter()
                        .map(|f| encordia_core::source::FileFingerprint {
                            relative_path: f.relative_path.clone(),
                            fingerprint: f.fingerprint,
                        })
                        .collect()),
                })
                .collect())
        }

        fn read_session(
            &self,
            _root: &Path,
            reference: &str,
        ) -> Result<encordia_core::source::SessionRead, SourceError> {
            let sessions = self.sessions.borrow();
            let session = sessions
                .iter()
                .find(|s| s.reference == reference)
                .expect("a discovered session");
            Ok(encordia_core::source::SessionRead {
                reference: reference.to_string(),
                files: session
                    .files
                    .iter()
                    .map(|f| SessionFile {
                        relative_path: f.relative_path.clone(),
                        content: f.content.clone().into_bytes(),
                        fingerprint: f.fingerprint,
                        kind: encordia_core::source::FileKind::Rewritten,
                    })
                    .collect(),
                issues: Vec::new(),
            })
        }

        /// The session's id is the first line of its main file; there is
        /// one agent per file, the others in the order of their paths.
        fn parse_session(&self, files: &[SessionFile]) -> Result<Session, SourceError> {
            let first_line = |file: &SessionFile| {
                String::from_utf8_lossy(&file.content)
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .to_string()
            };
            let mut others: Vec<&SessionFile> = files[1..].iter().collect();
            others.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
            let agents = std::iter::once(&files[0])
                .chain(others)
                .map(|file| encordia_core::Agent {
                    id: first_line(file),
                    parent_id: None,
                    spawned_by_tool_call: None,
                    agent_type: None,
                    description: None,
                    model: None,
                    provider: None,
                    started_at: None,
                    ended_at: None,
                    llm_calls: 0,
                    usage: Usage::default(),
                    recorded_cost: None,
                    context: None,
                    turn: None,
                    turn_fact_count: 0,
                    calls: Vec::new(),
                    tool_calls: Vec::new(),
                    timeline: Vec::new(),
                })
                .collect();
            Ok(Session {
                id: first_line(&files[0]),
                source: encordia_core::SourceKind::OhMyPi,
                cwd: Some("/work/rows".to_string()),
                agents,
                issues: Vec::new(),
            })
        }
    }

    /// What the Archive holds of one file of a session, as the raw layer
    /// gives it back.
    fn archived_content(conn: &Connection, session_id: &str, relative_path: &str) -> String {
        let files = read_archived_files(conn, "rows", session_id).unwrap();
        let file = files
            .iter()
            .find(|f| f.relative_path == relative_path)
            .unwrap_or_else(|| panic!("{relative_path} is not archived"));
        String::from_utf8(file.content.clone()).unwrap()
    }

    fn archived_agent_ids(conn: &Connection, session_id: &str) -> Vec<String> {
        let mut stmt = conn
            .prepare(
                "SELECT id FROM agents WHERE source = 'rows' AND session_id = ?1 \
                 ORDER BY position",
            )
            .unwrap();
        stmt.query_map([session_id], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }

    #[test]
    fn a_rewritten_file_whose_fingerprint_changed_is_rewritten_whole_even_at_the_same_length() {
        // The fingerprint's size is a row count: it never takes part in the
        // append path's byte arithmetic.
        let store = RowStore::holding(
            "ses_a",
            vec![row_file("ses_a", "ses_a\nrow one\nrow two\n", 3, 10)],
        );
        let root = Path::new("/no/such/store");
        let mut conn = in_memory_archive();
        index_source(&mut conn, &store, root).unwrap();

        // An earlier row is updated in place: the last line, and the
        // content's length, are the same.
        store.set_files(vec![row_file("ses_a", "ses_a\nrow ONE\nrow two\n", 3, 11)]);
        let (counts, changes) = index_source(&mut conn, &store, root).unwrap();

        assert_eq!(
            counts,
            IndexCounts {
                updated: 1,
                ..IndexCounts::default()
            }
        );
        assert_eq!(changes[0].to_string(), "rows ses_a: updated");
        assert_eq!(
            archived_content(&conn, "ses_a", "ses_a"),
            "ses_a\nrow ONE\nrow two\n"
        );
    }

    #[test]
    fn a_rewritten_file_that_shrinks_or_grows_is_rewritten_whole() {
        let store = RowStore::holding(
            "ses_a",
            vec![row_file("ses_a", "ses_a\nrow one\nrow two\n", 3, 10)],
        );
        let root = Path::new("/no/such/store");
        let mut conn = in_memory_archive();
        index_source(&mut conn, &store, root).unwrap();

        store.set_files(vec![row_file(
            "ses_a",
            "ses_a\nrow ONE\nrow two\nrow 3\n",
            4,
            11,
        )]);
        index_source(&mut conn, &store, root).unwrap();
        assert_eq!(
            archived_content(&conn, "ses_a", "ses_a"),
            "ses_a\nrow ONE\nrow two\nrow 3\n"
        );

        store.set_files(vec![row_file("ses_a", "ses_a\nrow x\n", 2, 12)]);
        index_source(&mut conn, &store, root).unwrap();
        assert_eq!(archived_content(&conn, "ses_a", "ses_a"), "ses_a\nrow x\n");
    }

    #[test]
    fn a_rewritten_file_whose_fingerprint_did_not_change_is_not_touched_when_a_sibling_changed() {
        let store = RowStore::holding(
            "ses_a",
            vec![
                row_file("ses_a", "ses_a\nroot row\n", 2, 10),
                row_file("ses_b", "ses_b\nchild row\n", 2, 10),
            ],
        );
        let root = Path::new("/no/such/store");
        let mut conn = in_memory_archive();
        index_source(&mut conn, &store, root).unwrap();

        // The child keeps its fingerprint but the store now answers other
        // content for it: only a file the Archive touched would show it.
        store.set_files(vec![
            row_file("ses_a", "ses_a\nroot row\nnew row\n", 3, 11),
            row_file("ses_b", "ses_b\nanother row\n", 2, 10),
        ]);
        let (counts, changes) = index_source(&mut conn, &store, root).unwrap();

        assert_eq!(
            counts,
            IndexCounts {
                updated: 1,
                ..IndexCounts::default()
            }
        );
        assert_eq!(changes[0].to_string(), "rows ses_a: updated");
        assert_eq!(
            archived_content(&conn, "ses_a", "ses_a"),
            "ses_a\nroot row\nnew row\n"
        );
        assert_eq!(
            archived_content(&conn, "ses_a", "ses_b"),
            "ses_b\nchild row\n"
        );
    }

    #[test]
    fn a_new_file_of_a_session_is_added_and_the_derived_rows_cover_the_whole_session() {
        let store = RowStore::holding(
            "ses_a",
            vec![
                row_file("ses_a", "ses_a\nroot row\n", 2, 10),
                row_file("ses_b", "ses_b\nchild row\n", 2, 10),
            ],
        );
        let root = Path::new("/no/such/store");
        let mut conn = in_memory_archive();
        index_source(&mut conn, &store, root).unwrap();
        assert_eq!(archived_agent_ids(&conn, "ses_a"), ["ses_a", "ses_b"]);

        // A new descendant joins the session; the others keep their
        // fingerprints (and the store answers other content for them).
        store.set_files(vec![
            row_file("ses_a", "ses_a\nroot row\nchanged\n", 2, 10),
            row_file("ses_b", "ses_b\nchild row\n", 2, 10),
            row_file("ses_c", "ses_c\ngrandchild row\n", 2, 11),
        ]);
        let (counts, changes) = index_source(&mut conn, &store, root).unwrap();

        assert_eq!(
            counts,
            IndexCounts {
                updated: 1,
                ..IndexCounts::default()
            }
        );
        assert_eq!(changes[0].to_string(), "rows ses_a: updated");
        assert_eq!(
            archived_content(&conn, "ses_a", "ses_c"),
            "ses_c\ngrandchild row\n"
        );
        assert_eq!(
            archived_content(&conn, "ses_a", "ses_a"),
            "ses_a\nroot row\n"
        );
        assert_eq!(
            archived_content(&conn, "ses_a", "ses_b"),
            "ses_b\nchild row\n"
        );
        assert_eq!(
            archived_agent_ids(&conn, "ses_a"),
            ["ses_a", "ses_b", "ses_c"]
        );
    }

    #[test]
    fn a_directory_session_keeps_its_file_size_and_modification_time_in_raw_files() {
        // What an Archive indexed before the storage-agnostic trait holds:
        // the file's length and its modification time in nanoseconds.
        let mut conn = in_memory_archive();
        index_fixtures(&mut conn);

        let mut stmt = conn
            .prepare(
                "SELECT s.main_file_path, f.relative_path, f.size, f.mtime_ns \
                 FROM raw_sessions s JOIN raw_files f USING (source, session_id)",
            )
            .unwrap();
        let rows: Vec<(String, String, i64, i64)> = stmt
            .query_map([], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert!(rows.len() > 4, "{rows:?}");
        for (main, relative_path, size, mtime) in rows {
            let file = Path::new(&main).parent().unwrap().join(&relative_path);
            let stat = fs::metadata(&file).unwrap();
            let modified = stat
                .modified()
                .unwrap()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap();
            assert_eq!(size, stat.len() as i64, "{}", file.display());
            assert_eq!(mtime, modified.as_nanos() as i64, "{}", file.display());
        }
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
             started_at, ended_at FROM tool_calls WHERE session_id IN (?1, ?2) \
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
                    "ended_at": row.get::<_, Option<String>>(8)?,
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
            let expected = load(adapter, &path).unwrap();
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
            let expected = load(adapter, &path).unwrap();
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

    // --- OpenCode in the Archive (milestone 9a, ADR 0022): sessions of a
    // database Session store, found by the real adapter.

    fn opencode_counts(new: u32, updated: u32, unchanged: u32) -> IndexCounts {
        IndexCounts {
            new,
            updated,
            unchanged,
            skipped: 0,
        }
    }

    fn archived_text(conn: &Connection, session_id: &str, relative_path: &str) -> String {
        let files = read_archived_files(conn, "opencode", session_id).unwrap();
        let file = files
            .iter()
            .find(|file| file.relative_path == relative_path)
            .unwrap_or_else(|| panic!("{relative_path} is not archived"));
        String::from_utf8(file.content.clone()).unwrap()
    }

    #[test]
    fn an_opencode_store_indexed_once_reports_every_root_as_a_new_session() {
        let store = OpenCodeStore::fixture();
        let mut conn = in_memory_archive();

        let (counts, changes) = index_source(&mut conn, &OpenCodeAdapter, store.root()).unwrap();

        assert_eq!(counts, opencode_counts(6, 0, 0));
        let mut ids: Vec<&str> = changes.iter().map(|c| c.session_id.as_str()).collect();
        ids.sort();
        let mut expected = FIXTURE_SESSION_IDS.to_vec();
        expected.sort();
        assert_eq!(ids, expected);
        assert!(changes.iter().all(|c| c.source == "opencode"));
        assert!(
            changes
                .iter()
                .all(|c| matches!(c.kind, SessionChangeKind::New))
        );
        // The descendant is a file of its root's session, never a session.
        let files = read_archived_files(&conn, "opencode", "ses_root_priced").unwrap();
        let paths: Vec<&str> = files.iter().map(|f| f.relative_path.as_str()).collect();
        assert_eq!(paths, ["ses_root_priced", "ses_child"]);
    }

    #[test]
    fn a_second_pass_over_an_unchanged_opencode_store_reads_and_writes_nothing() {
        let store = OpenCodeStore::fixture();
        let mut conn = in_memory_archive();
        index_source(&mut conn, &OpenCodeAdapter, store.root()).unwrap();
        let written = conn.total_changes();

        let (counts, changes) = index_source(&mut conn, &OpenCodeAdapter, store.root()).unwrap();

        assert_eq!(counts, opencode_counts(0, 0, 6));
        assert!(changes.is_empty());
        assert_eq!(conn.total_changes(), written, "the pass wrote a row");
    }

    #[test]
    fn an_assistant_row_updated_in_place_at_the_same_length_rewrites_that_sessions_file() {
        let store = OpenCodeStore::fixture();
        let mut conn = in_memory_archive();
        index_source(&mut conn, &OpenCodeAdapter, store.root()).unwrap();
        // `0.0004` becomes `0.0005`: the message's text keeps its length, as
        // the fingerprint's size (a row count) does; OpenCode bumps the row's
        // `time_updated`.
        let updated = store
            .writer()
            .execute(
                "UPDATE session_message SET data = replace(data, '\"cost\":0.0004', '\"cost\":0.0005'), \
                 time_updated = time_updated + 1 WHERE id = 'msg_u03'",
                [],
            )
            .unwrap();
        assert_eq!(updated, 1);

        let (counts, changes) = index_source(&mut conn, &OpenCodeAdapter, store.root()).unwrap();

        assert_eq!(counts, opencode_counts(0, 1, 5));
        assert_eq!(
            changes,
            vec![SessionChange {
                source: "opencode".to_string(),
                session_id: "ses_root_unpriced".to_string(),
                kind: SessionChangeKind::Updated,
                main_agent_turn: Some(AgentTurn::Ended),
                main_agent_turn_facts: 3,
            }]
        );
        let text = archived_text(&conn, "ses_root_unpriced", "ses_root_unpriced");
        // `data` is a JSON string inside the record: its quotes are escaped.
        assert!(text.contains(r#"cost\":0.0005"#), "{text}");
        assert!(!text.contains(r#"cost\":0.0004"#), "{text}");
        // The derived rows follow the rewritten raw lines.
        let recorded: Option<f64> = conn
            .query_row(
                "SELECT recorded_cost FROM agents WHERE source = 'opencode' \
                 AND session_id = 'ses_root_unpriced'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            recorded, None,
            "an agent with an unpriced call stays estimated"
        );
        let call_cost: f64 = conn
            .query_row(
                "SELECT recorded_cost FROM llm_calls WHERE source = 'opencode' \
                 AND session_id = 'ses_root_unpriced' AND recorded_cost IS NOT NULL",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(call_cost, 0.0005);
    }

    #[test]
    fn a_new_descendant_adds_a_file_to_its_session() {
        let store = OpenCodeStore::fixture();
        let mut conn = in_memory_archive();
        index_source(&mut conn, &OpenCodeAdapter, store.root()).unwrap();
        store
            .writer()
            .execute(
                "INSERT INTO session_v2 (id, project_id, parent_id, slug, directory, version, \
                 time_created, time_updated) VALUES ('ses_late', 'prj_demo', 'ses_orphan', \
                 'late-sea', '/Users/demo/code/other-app', '2.0.28', 1790000300000, 1790000300000)",
                [],
            )
            .unwrap();

        let (counts, changes) = index_source(&mut conn, &OpenCodeAdapter, store.root()).unwrap();

        assert_eq!(counts, opencode_counts(0, 1, 5));
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].session_id, "ses_orphan");
        assert!(matches!(changes[0].kind, SessionChangeKind::Updated));
        let files = read_archived_files(&conn, "opencode", "ses_orphan").unwrap();
        let paths: Vec<&str> = files.iter().map(|f| f.relative_path.as_str()).collect();
        assert_eq!(paths, ["ses_orphan", "ses_late"]);
    }

    #[test]
    fn indexing_opencode_leaves_the_claude_code_and_oh_my_pi_sessions_as_they_were() {
        let mut conn = in_memory_archive();
        index_fixtures(&mut conn);
        let ids = [
            ("omp", "01a0d900-1a2b-7000-8000-0a0b0c0d0e0f"),
            ("claude-code", "0f6c2a4e-1111-4c2b-9d3e-5a6b7c8d9e0f"),
        ];
        let before: Vec<_> = ids
            .iter()
            .map(|(source, id)| dump_session_archive(&conn, source, id))
            .collect();
        let store = OpenCodeStore::fixture();

        index_source(&mut conn, &OpenCodeAdapter, store.root()).unwrap();

        let after: Vec<_> = ids
            .iter()
            .map(|(source, id)| dump_session_archive(&conn, source, id))
            .collect();
        assert_eq!(before, after);
    }

    #[test]
    fn an_opencode_session_is_rebuilt_from_the_archive_alone() {
        let store = OpenCodeStore::fixture();
        let mut conn = in_memory_archive();
        index_source(&mut conn, &OpenCodeAdapter, store.root()).unwrap();
        let calls_before = row_count(&conn, "llm_calls");
        assert!(calls_before > 0);
        for table in [
            "parse_issues",
            "llm_calls",
            "tool_calls",
            "agents",
            "sessions",
        ] {
            conn.execute(&format!("DELETE FROM {table}"), []).unwrap();
        }

        let tx = conn.transaction().unwrap();
        rebuild_all_derived(&tx).unwrap();
        tx.commit().unwrap();

        assert_eq!(row_count(&conn, "llm_calls"), calls_before);
        assert_eq!(row_count(&conn, "sessions"), 6);
    }

    #[test]
    fn a_session_change_carries_the_number_of_turn_facts_of_its_main_agent() {
        let mut conn = in_memory_archive();

        let (_, changes) = index_source(
            &mut conn,
            &ClaudeCodeAdapter,
            &fixture_root("turns/claude-code/projects"),
        )
        .unwrap();

        let mut counts: Vec<(String, usize)> = changes
            .into_iter()
            .map(|change| (change.session_id, change.main_agent_turn_facts))
            .collect();
        counts.sort();
        // Counted by hand on the fixtures: Prompt + `end_turn` + `turn_duration`;
        // Prompt + `tool_use` (a reply without `stop_reason` is no fact);
        // Prompt + `tool_use`; Prompt + `tool_use` + interruption; Prompt +
        // error reply; Prompt + `end_turn` + second Prompt.
        let expected = [3, 2, 2, 3, 2, 3];
        for (i, (id, count)) in counts.iter().enumerate() {
            assert!(id.starts_with(&format!("7e000{}", i + 1)), "{id}");
            assert_eq!(*count, expected[i], "{id}");
        }
    }

    #[test]
    fn a_session_change_carries_the_agent_turn_its_main_agent_ended_or_is_in_progress() {
        let mut conn = in_memory_archive();

        let (_, changes) = index_source(
            &mut conn,
            &ClaudeCodeAdapter,
            &fixture_root("turns/claude-code/projects"),
        )
        .unwrap();

        // The six synthetic sessions of the turns fixtures: an `end_turn`, a
        // tool call with no result, text in the middle of a turn, an
        // interruption, an error and a Prompt after an `end_turn`.
        let mut turns: Vec<(String, Option<AgentTurn>)> = changes
            .into_iter()
            .map(|change| (change.session_id, change.main_agent_turn))
            .collect();
        turns.sort_by(|a, b| a.0.cmp(&b.0));
        let ended = Some(AgentTurn::Ended);
        let in_progress = Some(AgentTurn::InProgress);
        assert_eq!(
            turns,
            [
                ("7e000100-0000-4000-8000-000000000001".to_string(), ended),
                (
                    "7e000200-0000-4000-8000-000000000002".to_string(),
                    in_progress
                ),
                (
                    "7e000300-0000-4000-8000-000000000003".to_string(),
                    in_progress
                ),
                ("7e000400-0000-4000-8000-000000000004".to_string(), ended),
                ("7e000500-0000-4000-8000-000000000005".to_string(), ended),
                (
                    "7e000600-0000-4000-8000-000000000006".to_string(),
                    in_progress
                ),
            ]
        );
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
                main_agent_turn: Some(AgentTurn::InProgress),
                main_agent_turn_facts: 3,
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
                main_agent_turn: Some(AgentTurn::InProgress),
                main_agent_turn_facts: 3,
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

        let summaries = list_sessions(&conn, &PriceHistory::default()).unwrap();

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

        let summaries = list_sessions(&conn, &PriceHistory::default()).unwrap();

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
                launched: false,
                name: None,
                workflow: None,
                trigger_check: None,
                started_at: None,
                ended_at: None,
                main_agent_model: None,
                main_agent_provider: None,
                agent_count: 0,
                llm_calls: 0,
                usage: Usage::default(),
                total_cost: CostSum::default(),
                parse_issue_count: 0,
                project: None,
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
        main_agent_provider: Option<String>,
        agent_count: u32,
        llm_calls: u32,
        usage: Usage,
        total_cost: CostSum,
    }

    /// Independently recomputes what a fixture session's summary should be
    /// from a full parse (`SourceAdapter::parse_session`). `list_sessions`
    /// builds the same numbers from the derived tables alone (no full
    /// parse): the two must agree.
    fn expected_summary_from_full_parse(
        session: &Session,
        prices: &PriceHistory,
    ) -> ExpectedSummary {
        ExpectedSummary {
            cwd: session.cwd.clone(),
            started_at: session.agents.iter().filter_map(|a| a.started_at).min(),
            ended_at: session.agents.iter().filter_map(|a| a.ended_at).max(),
            main_agent_model: session.main_agent().and_then(|a| a.model.clone()),
            main_agent_provider: session.main_agent().and_then(|a| a.provider.clone()),
            agent_count: session.agents.len() as u32,
            llm_calls: session.agents.iter().map(|a| a.llm_calls).sum(),
            usage: session.total_usage(),
            total_cost: session
                .agents
                .iter()
                .map(|a| calls_cost(&a.calls, prices))
                .sum(),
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
        let prices = PriceHistory::single(
            PriceTable::from_litellm_json(
                r#"{"anthropic/claude-sonnet-4-5-20250929": {"input_cost_per_token": 0.000003},
                    "anthropic/claude-opus-5-5": {"input_cost_per_token": 0.000005}}"#,
            )
            .unwrap(),
        );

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

        let summaries = list_sessions(&conn, &prices).unwrap();
        assert_eq!(summaries.len(), 4);

        for (adapter, path) in cases {
            let session = load(adapter, &path).unwrap();
            let expected = expected_summary_from_full_parse(&session, &prices);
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
                row.main_agent_provider, expected.main_agent_provider,
                "{path:?} main_agent_provider"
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

    // --- Project attachment (ticket #66): a session is attached to its
    // project the first time it is indexed with a `cwd`, and frozen.

    const CLAUDE_CODE: &str = "claude-code";

    /// A real directory tree holding a git repository: just its `.git`
    /// directory, all `project::resolve` looks at.
    fn make_repo(path: &Path) {
        std::fs::create_dir_all(path.join(".git")).unwrap();
    }

    /// A git worktree of `repo` named `name`, checked out at `worktree_dir`:
    /// the layout `git worktree add` writes (a `.git` file pointing at
    /// `.git/worktrees/<name>`, which holds a `commondir` file).
    fn make_worktree(repo: &Path, worktree_dir: &Path, name: &str) {
        let git_dir = repo.join(".git/worktrees").join(name);
        std::fs::create_dir_all(&git_dir).unwrap();
        std::fs::write(git_dir.join("commondir"), "../..\n").unwrap();
        std::fs::create_dir_all(worktree_dir).unwrap();
        std::fs::write(
            worktree_dir.join(".git"),
            format!("gitdir: {}\n", git_dir.display()),
        )
        .unwrap();
    }

    /// One line of a synthetic Claude Code session file; `cwd` is left out
    /// when `None` (a Source that recorded no working directory).
    fn claude_line(
        kind: &str,
        session_id: &str,
        uuid: &str,
        timestamp: &str,
        cwd: Option<&str>,
    ) -> String {
        let mut line = json!({
            "type": kind,
            "uuid": uuid,
            "parentUuid": null,
            "sessionId": session_id,
            "timestamp": timestamp,
            "isSidechain": false,
            "requestId": "req_1",
            "message": {
                "id": "msg_1",
                "role": kind,
                "model": "claude-sonnet-4-5-20250929",
                "content": [{"type": "text", "text": "hi"}],
                "usage": {
                    "input_tokens": 10,
                    "output_tokens": 5,
                    "cache_creation_input_tokens": 0,
                    "cache_read_input_tokens": 0
                }
            }
        });
        if let Some(cwd) = cwd {
            line["cwd"] = json!(cwd);
        }
        format!("{line}\n")
    }

    /// Writes a synthetic Claude Code session (one user line, one assistant
    /// line, both stamped `started`) under `projects_root` and returns its
    /// main file path.
    fn write_claude_session(
        projects_root: &Path,
        session_id: &str,
        cwd: Option<&Path>,
        started: &str,
    ) -> PathBuf {
        let dir = projects_root.join("-synthetic");
        std::fs::create_dir_all(&dir).unwrap();
        let cwd = cwd.map(|path| path.to_string_lossy().into_owned());
        let content = claude_line("user", session_id, "u1", started, cwd.as_deref())
            + &claude_line("assistant", session_id, "a1", started, cwd.as_deref());
        let path = dir.join(format!("{session_id}.jsonl"));
        std::fs::write(&path, content).unwrap();
        path
    }

    fn summary_of(conn: &Connection, session_id: &str) -> SessionSummary {
        list_sessions(conn, &PriceHistory::default())
            .unwrap()
            .into_iter()
            .find(|s| s.source == CLAUDE_CODE && s.session_id == session_id)
            .unwrap_or_else(|| panic!("no summary for {session_id}"))
    }

    fn path_string(path: &Path) -> String {
        path.to_string_lossy().into_owned()
    }

    #[test]
    fn a_session_in_a_repository_subdirectory_is_attached_to_the_repository() {
        let temp = tempfile::TempDir::new().unwrap();
        let repo = temp.path().join("repo");
        make_repo(&repo);
        let subdirectory = repo.join("web/src");
        std::fs::create_dir_all(&subdirectory).unwrap();
        let sessions = temp.path().join("sessions");
        write_claude_session(&sessions, "s1", Some(&subdirectory), "2026-09-20T10:00:00Z");

        let mut conn = in_memory_archive();
        index_source(&mut conn, &ClaudeCodeAdapter, &sessions).unwrap();

        let summary = summary_of(&conn, "s1");
        assert_eq!(
            summary.project,
            Some(SessionProject {
                id: 1,
                root: path_string(&repo),
                worktree: None,
            })
        );
        // The session keeps its own working directory.
        assert_eq!(summary.cwd, Some(path_string(&subdirectory)));
    }

    #[test]
    fn a_session_in_a_worktree_is_attached_to_the_main_repository_with_the_worktree_name() {
        let temp = tempfile::TempDir::new().unwrap();
        let repo = temp.path().join("repo");
        make_repo(&repo);
        let worktree = temp.path().join("repo-feat-42");
        make_worktree(&repo, &worktree, "feat-42");
        let sessions = temp.path().join("sessions");
        write_claude_session(&sessions, "s1", Some(&worktree), "2026-09-20T10:00:00Z");

        let mut conn = in_memory_archive();
        index_source(&mut conn, &ClaudeCodeAdapter, &sessions).unwrap();

        assert_eq!(
            summary_of(&conn, "s1").project,
            Some(SessionProject {
                id: 1,
                root: path_string(&repo),
                worktree: Some("feat-42".to_string()),
            })
        );
    }

    #[test]
    fn a_session_with_no_cwd_is_never_attached_to_a_project() {
        let temp = tempfile::TempDir::new().unwrap();
        let sessions = temp.path().join("sessions");
        write_claude_session(&sessions, "s1", None, "2026-09-20T10:00:00Z");

        let mut conn = in_memory_archive();
        index_source(&mut conn, &ClaudeCodeAdapter, &sessions).unwrap();

        assert_eq!(summary_of(&conn, "s1").project, None);
        let attachments: i64 = conn
            .query_row("SELECT COUNT(*) FROM session_projects", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(attachments, 0);
    }

    #[test]
    fn an_attached_session_keeps_its_project_when_the_directory_disappears_the_cwd_changes_or_the_derived_rows_are_rebuilt()
     {
        let temp = tempfile::TempDir::new().unwrap();
        let repo = temp.path().join("repo");
        make_repo(&repo);
        let sessions = temp.path().join("sessions");
        let session_file =
            write_claude_session(&sessions, "s1", Some(&repo), "2026-09-20T10:00:00Z");
        let mut conn = in_memory_archive();
        index_source(&mut conn, &ClaudeCodeAdapter, &sessions).unwrap();
        let attached = summary_of(&conn, "s1").project;
        assert_eq!(
            attached.as_ref().map(|p| p.root.clone()),
            Some(path_string(&repo))
        );

        // The repository is deleted, then the session grows with lines
        // recorded in another directory.
        std::fs::remove_dir_all(&repo).unwrap();
        let mut content = std::fs::read_to_string(&session_file).unwrap();
        content += &claude_line(
            "assistant",
            "s1",
            "a2",
            "2026-09-20T10:05:00Z",
            Some("/elsewhere/other"),
        );
        std::fs::write(&session_file, content).unwrap();
        let (counts, _) = index_source(&mut conn, &ClaudeCodeAdapter, &sessions).unwrap();
        assert_eq!(counts.updated, 1);
        assert_eq!(summary_of(&conn, "s1").project, attached);

        // Rebuilding the derived rows deletes and rewrites `sessions`, but
        // not the attachment.
        let tx = conn.transaction().unwrap();
        rebuild_derived(&tx, &ClaudeCodeAdapter, CLAUDE_CODE, "s1").unwrap();
        tx.commit().unwrap();
        assert_eq!(summary_of(&conn, "s1").project, attached);
    }

    // --- Launched sessions (spec #72, ADR 0004): user data joined at read
    // time. Most tests insert rows with `insert_launched_session`, the
    // fixed-time wrapper of the writer thread's `record_launched_session`.

    fn launched_row(
        conn: &Connection,
        source: &str,
        session_id: &str,
    ) -> (Option<String>, Option<String>, String) {
        conn.query_row(
            "SELECT requested_model, name, launched_at FROM launched_sessions
             WHERE source = ?1 AND session_id = ?2",
            params![source, session_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap()
    }

    #[test]
    fn recording_a_launched_session_inserts_a_row_with_the_time_it_was_launched() {
        let conn = in_memory_archive();

        record_launched_session(
            &conn,
            CLAUDE_CODE,
            "s1",
            Some("opus"),
            Some("refactor"),
            at("2026-09-30T08:00:00Z"),
        )
        .unwrap();

        let (model, name, launched_at) = launched_row(&conn, CLAUDE_CODE, "s1");
        assert_eq!(model.as_deref(), Some("opus"));
        assert_eq!(name.as_deref(), Some("refactor"));
        assert_eq!(at(&launched_at), at("2026-09-30T08:00:00Z"));
        assert_eq!(launched_session_count(&conn), 1);
    }

    #[test]
    fn recording_an_empty_model_or_name_stores_none() {
        let conn = in_memory_archive();

        record_launched_session(
            &conn,
            CLAUDE_CODE,
            "s1",
            Some(""),
            None,
            at("2026-09-30T08:00:00Z"),
        )
        .unwrap();

        let (model, name, _) = launched_row(&conn, CLAUDE_CODE, "s1");
        assert_eq!((model, name), (None, None));
    }

    #[test]
    fn recording_again_keeps_launched_at_and_replaces_only_with_a_non_empty_value() {
        let conn = in_memory_archive();
        record_launched_session(
            &conn,
            CLAUDE_CODE,
            "s1",
            Some("opus"),
            Some("first"),
            at("2026-09-30T08:00:00Z"),
        )
        .unwrap();

        // Non-empty values replace the stored ones, `launched_at` stays.
        record_launched_session(
            &conn,
            CLAUDE_CODE,
            "s1",
            Some("sonnet"),
            Some("second"),
            at("2026-09-30T09:00:00Z"),
        )
        .unwrap();
        let (model, name, launched_at) = launched_row(&conn, CLAUDE_CODE, "s1");
        assert_eq!(model.as_deref(), Some("sonnet"));
        assert_eq!(name.as_deref(), Some("second"));
        assert_eq!(at(&launched_at), at("2026-09-30T08:00:00Z"));

        // Empty or absent values keep them.
        record_launched_session(
            &conn,
            CLAUDE_CODE,
            "s1",
            Some(""),
            None,
            at("2026-09-30T10:00:00Z"),
        )
        .unwrap();
        let (model, name, launched_at) = launched_row(&conn, CLAUDE_CODE, "s1");
        assert_eq!(model.as_deref(), Some("sonnet"));
        assert_eq!(name.as_deref(), Some("second"));
        assert_eq!(at(&launched_at), at("2026-09-30T08:00:00Z"));
        assert_eq!(launched_session_count(&conn), 1);
    }

    #[test]
    fn recording_keeps_one_row_per_source_and_session() {
        let conn = in_memory_archive();
        let time = at("2026-09-30T08:00:00Z");
        record_launched_session(&conn, CLAUDE_CODE, "s1", None, Some("a"), time).unwrap();
        record_launched_session(&conn, "omp", "s1", None, Some("b"), time).unwrap();

        assert_eq!(launched_session_count(&conn), 2);
        assert_eq!(launched_row(&conn, "omp", "s1").1.as_deref(), Some("b"));
    }

    fn launched_session_count(conn: &Connection) -> i64 {
        conn.query_row("SELECT COUNT(*) FROM launched_sessions", [], |row| {
            row.get(0)
        })
        .unwrap()
    }

    #[test]
    fn a_session_with_a_launched_row_is_listed_launched_with_its_name_and_the_others_are_not() {
        let temp = tempfile::TempDir::new().unwrap();
        let sessions = temp.path().join("sessions");
        write_claude_session(&sessions, "s1", None, "2026-09-20T10:00:00Z");
        write_claude_session(&sessions, "s2", None, "2026-09-20T11:00:00Z");
        write_claude_session(&sessions, "s3", None, "2026-09-20T12:00:00Z");
        let mut conn = in_memory_archive();
        index_source(&mut conn, &ClaudeCodeAdapter, &sessions).unwrap();
        insert_launched_session(&conn, CLAUDE_CODE, "s1", Some("opus"), Some("refactor"));
        insert_launched_session(&conn, CLAUDE_CODE, "s2", None, None);

        let named = summary_of(&conn, "s1");
        assert!(named.launched);
        assert_eq!(named.name.as_deref(), Some("refactor"));
        let unnamed = summary_of(&conn, "s2");
        assert!(unnamed.launched);
        assert_eq!(unnamed.name, None);
        let found_on_disk = summary_of(&conn, "s3");
        assert!(!found_on_disk.launched);
        assert_eq!(found_on_disk.name, None);
    }

    #[test]
    fn a_launched_row_is_matched_on_the_source_too() {
        let temp = tempfile::TempDir::new().unwrap();
        let sessions = temp.path().join("sessions");
        write_claude_session(&sessions, "s1", None, "2026-09-20T10:00:00Z");
        let mut conn = in_memory_archive();
        index_source(&mut conn, &ClaudeCodeAdapter, &sessions).unwrap();
        insert_launched_session(&conn, "omp", "s1", None, Some("other source"));

        let summary = summary_of(&conn, "s1");

        assert!(!summary.launched);
        assert_eq!(summary.name, None);
    }

    #[test]
    fn a_launched_row_for_a_session_not_archived_yet_is_not_listed_until_it_is_indexed() {
        let temp = tempfile::TempDir::new().unwrap();
        let sessions = temp.path().join("sessions");
        let mut conn = in_memory_archive();
        insert_launched_session(&conn, CLAUDE_CODE, "s1", None, Some("early"));
        assert_eq!(
            list_sessions(&conn, &PriceHistory::default()).unwrap(),
            Vec::new()
        );

        write_claude_session(&sessions, "s1", None, "2026-09-20T10:00:00Z");
        index_source(&mut conn, &ClaudeCodeAdapter, &sessions).unwrap();

        let summary = summary_of(&conn, "s1");
        assert!(summary.launched);
        assert_eq!(summary.name.as_deref(), Some("early"));
    }

    #[test]
    fn a_project_page_lists_its_launched_sessions_marked() {
        let temp = tempfile::TempDir::new().unwrap();
        let repo = temp.path().join("repo");
        make_repo(&repo);
        let sessions = temp.path().join("sessions");
        write_claude_session(&sessions, "s1", Some(&repo), "2026-09-20T10:00:00Z");
        let mut conn = in_memory_archive();
        index_source(&mut conn, &ClaudeCodeAdapter, &sessions).unwrap();
        insert_launched_session(&conn, CLAUDE_CODE, "s1", None, Some("feature x"));
        let project_id = summary_of(&conn, "s1").project.unwrap().id;

        let outcome =
            read_project(&conn, ProjectKey::Id(project_id), &PriceHistory::default()).unwrap();

        let ProjectReadOutcome::Found { sessions, .. } = outcome else {
            panic!("project not found");
        };
        assert_eq!(sessions.len(), 1);
        assert!(sessions[0].launched);
        assert_eq!(sessions[0].name.as_deref(), Some("feature x"));
    }

    #[test]
    fn launched_rows_survive_reindexing_a_rebuild_of_the_derived_rows_and_the_file_disappearing() {
        let temp = tempfile::TempDir::new().unwrap();
        let sessions = temp.path().join("sessions");
        let session_file = write_claude_session(&sessions, "s1", None, "2026-09-20T10:00:00Z");
        let mut conn = in_memory_archive();
        index_source(&mut conn, &ClaudeCodeAdapter, &sessions).unwrap();
        insert_launched_session(&conn, CLAUDE_CODE, "s1", Some("opus"), Some("refactor"));

        // Indexing writes nothing to the table, whether the session is
        // unchanged, grown, or another one is new.
        index_source(&mut conn, &ClaudeCodeAdapter, &sessions).unwrap();
        let mut content = std::fs::read_to_string(&session_file).unwrap();
        content += &claude_line("assistant", "s1", "a2", "2026-09-20T10:05:00Z", None);
        std::fs::write(&session_file, content).unwrap();
        let (counts, _) = index_source(&mut conn, &ClaudeCodeAdapter, &sessions).unwrap();
        assert_eq!(counts.updated, 1);
        write_claude_session(&sessions, "s2", None, "2026-09-20T11:00:00Z");
        index_source(&mut conn, &ClaudeCodeAdapter, &sessions).unwrap();
        assert_eq!(launched_session_count(&conn), 1);
        let after_reindex = summary_of(&conn, "s1");
        assert!(after_reindex.launched);
        assert_eq!(after_reindex.name.as_deref(), Some("refactor"));

        // Rebuilding the derived rows deletes and rewrites `sessions`.
        let tx = conn.transaction().unwrap();
        rebuild_derived(&tx, &ClaudeCodeAdapter, CLAUDE_CODE, "s1").unwrap();
        tx.commit().unwrap();
        assert_eq!(launched_session_count(&conn), 1);
        let after_rebuild = summary_of(&conn, "s1");
        assert!(after_rebuild.launched);
        assert_eq!(after_rebuild.name.as_deref(), Some("refactor"));

        // The Source deletes the session file: the archived copy, and the
        // mark, stay.
        std::fs::remove_file(&session_file).unwrap();
        index_source(&mut conn, &ClaudeCodeAdapter, &sessions).unwrap();
        assert_eq!(launched_session_count(&conn), 1);
        let after_delete = summary_of(&conn, "s1");
        assert!(after_delete.launched);
        assert_eq!(after_delete.name.as_deref(), Some("refactor"));
    }

    // --- list_projects / read_project: summaries computed at read time
    // from the derived tables. Rows are inserted directly (like the
    // `list_sessions` ordering test) to control times and costs exactly.

    fn at(timestamp: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(timestamp)
            .unwrap()
            .with_timezone(&Utc)
    }

    fn insert_project(conn: &Connection, root: &str, declared: bool, hidden: bool) -> i64 {
        conn.execute(
            "INSERT INTO projects (root, declared, hidden) VALUES (?1, ?2, ?3)",
            rusqlite::params![root, declared, hidden],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    /// The one agent of a session inserted by [`insert_session`].
    #[derive(Default)]
    struct AgentSpec {
        started_at: Option<&'static str>,
        ended_at: Option<&'static str>,
        model: Option<&'static str>,
        provider: Option<&'static str>,
        recorded_cost: Option<f64>,
        usage_input: i64,
    }

    fn insert_session(
        conn: &Connection,
        source: &str,
        session_id: &str,
        project_id: Option<i64>,
        agent: Option<AgentSpec>,
    ) {
        conn.execute(
            "INSERT INTO sessions (source, session_id, cwd) VALUES (?1, ?2, NULL)",
            rusqlite::params![source, session_id],
        )
        .unwrap();
        if let Some(project_id) = project_id {
            conn.execute(
                "INSERT INTO session_projects (source, session_id, project_id, worktree)
                 VALUES (?1, ?2, ?3, NULL)",
                rusqlite::params![source, session_id, project_id],
            )
            .unwrap();
        }
        if let Some(agent) = agent {
            conn.execute(
                "INSERT INTO agents (
                     source, session_id, position, id, model, provider, started_at, ended_at,
                     llm_calls, usage_input, usage_output, usage_cache_read, usage_cache_write,
                     recorded_cost
                 ) VALUES (?1, ?2, 0, 'a1', ?3, ?4, ?5, ?6, 1, ?7, 0, 0, 0, ?8)",
                rusqlite::params![
                    source,
                    session_id,
                    agent.model,
                    agent.provider,
                    agent.started_at,
                    agent.ended_at,
                    agent.usage_input,
                    agent.recorded_cost,
                ],
            )
            .unwrap();
            // The agent's one LLM call, which is what the readers price.
            conn.execute(
                "INSERT INTO llm_calls (
                     source, session_id, agent_id, position, started_at, ended_at, model, provider,
                     usage_input, usage_output, usage_cache_read, usage_cache_write, recorded_cost
                 ) VALUES (?1, ?2, 'a1', 0, ?3, ?4, ?5, ?6, ?7, 0, 0, 0, ?8)",
                rusqlite::params![
                    source,
                    session_id,
                    agent.started_at,
                    agent.ended_at,
                    agent.model,
                    agent.provider,
                    agent.usage_input,
                    agent.recorded_cost,
                ],
            )
            .unwrap();
        }
    }

    fn project_by_root<'a>(projects: &'a [ProjectSummary], root: &str) -> &'a ProjectSummary {
        projects
            .iter()
            .find(|p| p.root.as_deref() == Some(root))
            .unwrap_or_else(|| panic!("no project {root}"))
    }

    #[test]
    fn listing_projects_of_an_empty_archive_returns_an_empty_list() {
        let conn = in_memory_archive();

        assert_eq!(
            list_projects(&conn, &PriceHistory::default()).unwrap(),
            Vec::new()
        );
    }

    #[test]
    fn a_projects_cost_adds_recorded_and_estimated_agents_and_is_estimated_as_soon_as_one_is() {
        let conn = in_memory_archive();
        let project = insert_project(&conn, "/work/mixed", false, false);
        // An oh-my-pi style agent with a recorded cost...
        insert_session(
            &conn,
            "omp",
            "o1",
            Some(project),
            Some(AgentSpec {
                started_at: Some("2026-03-01T00:00:00+00:00"),
                ended_at: Some("2026-03-02T00:00:00+00:00"),
                recorded_cost: Some(0.5),
                ..AgentSpec::default()
            }),
        );
        // ...and a Claude Code style agent priced from the table: 1M input
        // tokens at $3 per million.
        insert_session(
            &conn,
            "claude-code",
            "c1",
            Some(project),
            Some(AgentSpec {
                started_at: Some("2026-03-05T00:00:00+00:00"),
                model: Some("claude-sonnet-4-5-20250929"),
                provider: Some("anthropic"),
                usage_input: 1_000_000,
                ..AgentSpec::default()
            }),
        );
        let prices = PriceHistory::single(
            PriceTable::from_litellm_json(
                r#"{"anthropic/claude-sonnet-4-5-20250929": {"input_cost_per_token": 0.000003}}"#,
            )
            .unwrap(),
        );

        let projects = list_projects(&conn, &prices).unwrap();

        assert_eq!(
            projects.len(),
            1,
            "no 'No project' row: every session has one"
        );
        let summary = &projects[0];
        assert_eq!(summary.id, Some(project));
        assert_eq!(summary.session_count, 2);
        // The estimated session has no `ended_at`: its `started_at` counts.
        assert_eq!(summary.last_activity, Some(at("2026-03-05T00:00:00+00:00")));
        assert_eq!(summary.cost.kind(), CostKind::Estimated);
        assert!((summary.cost.usd().unwrap() - 3.5).abs() < 1e-9);
        assert_eq!(summary.cost.unknown_calls, 0);
    }

    #[test]
    fn a_projects_cost_is_recorded_when_every_known_cost_is_and_unknown_when_none_is() {
        let conn = in_memory_archive();
        let recorded = insert_project(&conn, "/work/recorded", false, false);
        insert_session(
            &conn,
            "omp",
            "o1",
            Some(recorded),
            Some(AgentSpec {
                recorded_cost: Some(0.25),
                ..AgentSpec::default()
            }),
        );
        let unknown = insert_project(&conn, "/work/unknown", false, false);
        // A call of a model nobody prices: its cost is missing, and counted.
        insert_session(
            &conn,
            "omp",
            "o2",
            Some(unknown),
            Some(AgentSpec {
                model: Some("mystery-model"),
                usage_input: 10,
                ..AgentSpec::default()
            }),
        );
        insert_project(&conn, "/work/declared", true, false);

        let projects = list_projects(&conn, &PriceHistory::default()).unwrap();

        assert_eq!(
            project_by_root(&projects, "/work/recorded").cost,
            CostSum::recorded(0.25)
        );
        let unknown = project_by_root(&projects, "/work/unknown");
        assert_eq!(unknown.cost.kind(), CostKind::Unknown);
        assert_eq!(unknown.cost.unknown_calls, 1);
        assert_eq!(unknown.session_count, 1);
        // No time anywhere: no last activity.
        assert_eq!(unknown.last_activity, None);
        // A declared project with no session is listed, empty.
        assert_eq!(
            *project_by_root(&projects, "/work/declared"),
            ProjectSummary {
                id: Some(3),
                root: Some("/work/declared".to_string()),
                session_count: 0,
                last_activity: None,
                cost: CostSum::default(),
                declared: true,
                hidden: false,
            }
        );
    }

    #[test]
    fn projects_sort_by_last_activity_newest_first_with_no_activity_last_and_no_project_among_them()
    {
        let conn = in_memory_archive();
        let a = insert_project(&conn, "/work/a", false, false);
        let b = insert_project(&conn, "/work/b", false, true);
        insert_project(&conn, "/work/d", true, false);
        insert_project(&conn, "/work/c", true, false);
        let active = |day: &'static str| AgentSpec {
            started_at: Some(day),
            ..AgentSpec::default()
        };
        insert_session(
            &conn,
            "omp",
            "sa",
            Some(a),
            Some(active("2026-03-01T00:00:00+00:00")),
        );
        insert_session(
            &conn,
            "omp",
            "sb",
            Some(b),
            Some(active("2026-03-02T00:00:00+00:00")),
        );
        insert_session(
            &conn,
            "omp",
            "sn",
            None,
            Some(active("2026-03-03T00:00:00+00:00")),
        );

        let projects = list_projects(&conn, &PriceHistory::default()).unwrap();

        let order: Vec<Option<&str>> = projects.iter().map(|p| p.root.as_deref()).collect();
        assert_eq!(
            order,
            vec![
                None,
                Some("/work/b"),
                Some("/work/a"),
                Some("/work/c"),
                Some("/work/d"),
            ]
        );
        // Hidden projects are listed too, flagged.
        assert!(project_by_root(&projects, "/work/b").hidden);
        // "No project" is virtual: no id, no root, never declared or hidden.
        let virtual_project = &projects[0];
        assert_eq!(virtual_project.id, None);
        assert_eq!(virtual_project.session_count, 1);
        assert!(!virtual_project.declared && !virtual_project.hidden);
    }

    #[test]
    fn reading_a_project_returns_its_summary_and_only_its_sessions_in_the_session_list_order() {
        let conn = in_memory_archive();
        let project = insert_project(&conn, "/work/p", false, false);
        let other = insert_project(&conn, "/work/other", false, false);
        let started = |day: &'static str| AgentSpec {
            started_at: Some(day),
            ..AgentSpec::default()
        };
        insert_session(
            &conn,
            "omp",
            "old",
            Some(project),
            Some(started("2026-03-01T00:00:00+00:00")),
        );
        insert_session(
            &conn,
            "omp",
            "new",
            Some(project),
            Some(started("2026-03-03T00:00:00+00:00")),
        );
        insert_session(
            &conn,
            "omp",
            "elsewhere",
            Some(other),
            Some(started("2026-03-02T00:00:00+00:00")),
        );
        insert_session(
            &conn,
            "omp",
            "orphan",
            None,
            Some(started("2026-03-04T00:00:00+00:00")),
        );

        let ProjectReadOutcome::Found {
            project: summary,
            sessions,
        } = read_project(&conn, ProjectKey::Id(project), &PriceHistory::default()).unwrap()
        else {
            panic!("project not found");
        };
        assert_eq!(summary.session_count, 2);
        assert_eq!(summary.root.as_deref(), Some("/work/p"));
        let ids: Vec<&str> = sessions.iter().map(|s| s.session_id.as_str()).collect();
        assert_eq!(ids, vec!["new", "old"]);
        assert!(
            sessions
                .iter()
                .all(|s| s.project.as_ref().map(|p| p.id) == Some(project))
        );

        let ProjectReadOutcome::Found {
            project: summary,
            sessions,
        } = read_project(&conn, ProjectKey::NoProject, &PriceHistory::default()).unwrap()
        else {
            panic!("'No project' not found");
        };
        assert_eq!((summary.id, summary.root), (None, None));
        let ids: Vec<&str> = sessions.iter().map(|s| s.session_id.as_str()).collect();
        assert_eq!(ids, vec!["orphan"]);
    }

    #[test]
    fn reading_an_unknown_project_is_not_found_and_no_project_is_found_even_when_empty() {
        let conn = in_memory_archive();
        let project = insert_project(&conn, "/work/p", false, false);
        insert_session(
            &conn,
            "omp",
            "s1",
            Some(project),
            Some(AgentSpec::default()),
        );

        assert_eq!(
            read_project(&conn, ProjectKey::Id(999), &PriceHistory::default()).unwrap(),
            ProjectReadOutcome::NotFound
        );
        let ProjectReadOutcome::Found {
            project: summary,
            sessions,
        } = read_project(&conn, ProjectKey::NoProject, &PriceHistory::default()).unwrap()
        else {
            panic!("'No project' not found");
        };
        assert_eq!(summary.session_count, 0);
        assert_eq!(summary.last_activity, None);
        assert_eq!(summary.cost, CostSum::default());
        assert_eq!(sessions, Vec::new());
    }

    #[test]
    fn declared_and_hidden_flags_and_project_ids_survive_re_indexing_and_a_rebuild_of_the_derived_rows()
     {
        let temp = tempfile::TempDir::new().unwrap();
        let repo = temp.path().join("repo");
        make_repo(&repo);
        let sessions = temp.path().join("sessions");
        let session_file =
            write_claude_session(&sessions, "s1", Some(&repo), "2026-09-20T10:00:00Z");
        let mut conn = in_memory_archive();
        index_source(&mut conn, &ClaudeCodeAdapter, &sessions).unwrap();
        // What the declare and hide operations write.
        conn.execute("UPDATE projects SET declared = 1, hidden = 1", [])
            .unwrap();
        let before = list_projects(&conn, &PriceHistory::default()).unwrap();

        // The session grows, then a second session arrives in the same
        // repository, then the derived rows are rebuilt.
        let mut content = std::fs::read_to_string(&session_file).unwrap();
        content += &claude_line("assistant", "s1", "a2", "2026-09-20T10:05:00Z", None);
        std::fs::write(&session_file, content).unwrap();
        write_claude_session(&sessions, "s2", Some(&repo), "2026-09-21T10:00:00Z");
        index_source(&mut conn, &ClaudeCodeAdapter, &sessions).unwrap();
        let tx = conn.transaction().unwrap();
        rebuild_derived(&tx, &ClaudeCodeAdapter, CLAUDE_CODE, "s1").unwrap();
        tx.commit().unwrap();

        let after = list_projects(&conn, &PriceHistory::default()).unwrap();
        assert_eq!(after.len(), 1);
        assert_eq!(after[0].id, before[0].id);
        assert_eq!(after[0].root, before[0].root);
        assert!(after[0].declared && after[0].hidden);
        assert_eq!(after[0].session_count, 2);
    }

    // --- backfill_projects: sessions archived before projects existed.

    #[test]
    fn backfill_attaches_sessions_with_a_cwd_and_leaves_attached_ones_and_sessions_without_cwd_alone()
     {
        let temp = tempfile::TempDir::new().unwrap();
        let repo = temp.path().join("repo");
        make_repo(&repo);
        std::fs::create_dir_all(repo.join("src")).unwrap();
        let mut conn = in_memory_archive();
        for (session_id, cwd) in [
            ("in-repo", Some(path_string(&repo.join("src")))),
            ("attached", Some(path_string(&repo))),
            ("no-cwd", None),
        ] {
            conn.execute(
                "INSERT INTO sessions (source, session_id, cwd) VALUES ('omp', ?1, ?2)",
                rusqlite::params![session_id, cwd],
            )
            .unwrap();
        }
        let earlier = insert_project(&conn, "/earlier/project", false, false);
        conn.execute(
            "INSERT INTO session_projects (source, session_id, project_id, worktree)
             VALUES ('omp', 'attached', ?1, NULL)",
            rusqlite::params![earlier],
        )
        .unwrap();

        let attached = backfill_projects(&mut conn).unwrap();

        assert_eq!(attached, 1);
        let by_id = |id: &str| {
            list_sessions(&conn, &PriceHistory::default())
                .unwrap()
                .into_iter()
                .find(|s| s.session_id == id)
                .unwrap()
                .project
        };
        assert_eq!(by_id("in-repo").map(|p| p.root), Some(path_string(&repo)));
        // Already attached: the frozen attachment wins over the current cwd.
        assert_eq!(by_id("attached").map(|p| p.id), Some(earlier));
        assert_eq!(by_id("no-cwd"), None);
        // A second run has nothing left to do.
        assert_eq!(backfill_projects(&mut conn).unwrap(), 0);
    }

    #[test]
    fn a_v1_archive_keeps_its_sessions_and_backfill_attaches_one_whose_file_is_gone_from_disk() {
        let temp = tempfile::TempDir::new().unwrap();
        let repo = temp.path().join("repo");
        make_repo(&repo);
        let sessions = temp.path().join("sessions");
        let session_file =
            write_claude_session(&sessions, "s1", Some(&repo), "2026-09-20T10:00:00Z");
        let db_path = temp.path().join("archive.db");
        {
            let mut conn = open(&db_path).unwrap();
            index_source(&mut conn, &ClaudeCodeAdapter, &sessions).unwrap();
            // Turn it into what a v1 Archive holds: no project, launched
            // session or workflow tables.
            conn.execute_batch(
                "ALTER TABLE workflows DROP COLUMN firing_id; \
                 DROP TABLE llm_calls; DROP TABLE model_prices; \
                 DROP TABLE workflow_items; DROP TABLE workflow_sessions; \
                 DROP TABLE workflow_steps; DROP TABLE workflows; \
                 DROP TABLE workflow_unit_states; ALTER TABLE tool_calls DROP COLUMN ended_at; \
                 DROP TABLE launched_sessions; DROP TABLE session_projects; DROP TABLE projects; \
                 DROP TABLE subscription_sources; \
                 DROP TABLE trigger_armings; DROP TABLE trigger_texts; \
                 DROP TABLE trigger_consumed_keys; DROP TABLE trigger_pending; \
                 DROP TABLE trigger_firings; DROP TABLE trigger_check_failures; \
                 DROP TABLE trigger_pause; DROP TABLE trigger_check_sessions; \
                 DROP TABLE trigger_missed;",
            )
            .unwrap();
            conn.pragma_update(None, "user_version", 1).unwrap();
        }
        // The Source deleted the session file long ago.
        std::fs::remove_file(&session_file).unwrap();

        let mut conn = open(&db_path).unwrap();
        assert_eq!(summary_of(&conn, "s1").project, None);
        assert_eq!(backfill_projects(&mut conn).unwrap(), 1);

        let summary = summary_of(&conn, "s1");
        assert_eq!(summary.project.map(|p| p.root), Some(path_string(&repo)));
        assert_eq!(summary.agent_count, 1);
    }

    /// A Source records its working directory with every symlink resolved
    /// (`getcwd`, e.g. `/private/tmp/...` on macOS for `/tmp/...`), while a
    /// user may type a path through one: declaring must land on the
    /// project the sessions run there are attached to.
    #[cfg(unix)]
    #[test]
    fn declaring_a_path_through_a_symlink_gives_the_project_of_the_sessions_run_there() {
        let temp = tempfile::TempDir::new().unwrap();
        let repo = temp.path().join("repo");
        make_repo(&repo);
        let physical_repo = std::fs::canonicalize(&repo).unwrap();
        let sessions = temp.path().join("sessions");
        write_claude_session(
            &sessions,
            "s1",
            Some(&physical_repo),
            "2026-09-20T10:00:00Z",
        );
        let link = temp.path().join("link-to-repo");
        std::os::unix::fs::symlink(&repo, &link).unwrap();
        let mut conn = in_memory_archive();
        index_source(&mut conn, &ClaudeCodeAdapter, &sessions).unwrap();
        let attached = summary_of(&conn, "s1").project.unwrap();

        let declared = declare_project(&mut conn, &link).unwrap();

        assert_eq!(declared.id, attached.id);
        assert!(!declared.created);
    }

    // --- Workflows (ticket #100): user data, written by the writer thread.

    fn new_workflow(project_id: i64, name: &str, step_ids: &[&str]) -> NewWorkflow {
        NewWorkflow {
            project_id,
            template_name: "feature".to_string(),
            template_text: "version: 1\nsteps: []\n".to_string(),
            name: name.to_string(),
            cwd: "/work/app".to_string(),
            workflow_inputs: Default::default(),
            start: None,
            includes: Default::default(),
            steps: step_ids
                .iter()
                .map(|id| NewWorkflowStep {
                    step_id: id.to_string(),
                    source: if *id == "spec" { "omp" } else { "claude-code" }.to_string(),
                    input: None,
                })
                .collect(),
        }
    }

    /// A `projects` row (the Archive enforces the foreign key): its id.
    fn add_project(conn: &Connection, root: &str) -> i64 {
        conn.execute("INSERT INTO projects (root) VALUES (?1)", params![root])
            .unwrap();
        conn.last_insert_rowid()
    }

    #[test]
    fn a_created_workflow_is_read_back_with_every_step_pending_and_nothing_else_known() {
        let mut conn = in_memory_archive();
        let project = add_project(&conn, "/work/app");
        let started_at = "2026-09-20T09:00:00Z".parse().unwrap();

        let id = create_workflow(
            &mut conn,
            &new_workflow(project, "my run", &["spec", "tickets"]),
            started_at,
        )
        .unwrap();

        let workflow = read_workflow(&conn, id).unwrap().unwrap();
        assert_eq!(workflow.project_id, project);
        assert_eq!(workflow.template_name, "feature");
        assert_eq!(workflow.template_text, "version: 1\nsteps: []\n");
        assert_eq!(workflow.name, "my run");
        assert_eq!(workflow.cwd, "/work/app");
        assert_eq!(workflow.started_at, started_at);
        assert_eq!(workflow.ended_at, None);
        assert_eq!(workflow.stop_reason, None);
        let steps: Vec<(&str, &str, StepStatus)> = workflow
            .steps
            .iter()
            .map(|step| (step.step_id.as_str(), step.source.as_str(), step.status))
            .collect();
        assert_eq!(
            steps,
            vec![
                ("spec", "omp", StepStatus::Pending),
                ("tickets", "claude-code", StepStatus::Pending),
            ]
        );
        for step in &workflow.steps {
            assert_eq!(step.session_id, None);
            assert_eq!(step.deliverable, None);
            assert_eq!(step.failure, None);
            assert_eq!(step.started_at, None);
            assert_eq!(step.ended_at, None);
        }
        assert_eq!(read_workflow(&conn, id + 1).unwrap(), None);
    }

    #[test]
    fn a_project_lists_its_own_workflows_newest_first_even_when_two_share_a_name() {
        let mut conn = in_memory_archive();
        let (one, two) = (add_project(&conn, "/one"), add_project(&conn, "/two"));
        let at = |text: &str| text.parse().unwrap();
        let first = create_workflow(
            &mut conn,
            &new_workflow(one, "same", &["spec"]),
            at("2026-09-20T09:00:00Z"),
        )
        .unwrap();
        let other_project = create_workflow(
            &mut conn,
            &new_workflow(two, "elsewhere", &["spec"]),
            at("2026-09-20T09:30:00Z"),
        )
        .unwrap();
        let second = create_workflow(
            &mut conn,
            &new_workflow(one, "same", &["spec"]),
            at("2026-09-20T10:00:00Z"),
        )
        .unwrap();

        let ids = |project_id: i64| -> Vec<i64> {
            list_workflows(&conn, project_id)
                .unwrap()
                .iter()
                .map(|workflow| workflow.id)
                .collect()
        };

        assert_eq!(ids(one), vec![second, first]);
        assert_eq!(ids(two), vec![other_project]);
        assert_eq!(ids(two + 1), Vec::<i64>::new());
    }

    #[test]
    fn reindexing_leaves_the_workflow_tables_untouched() {
        let mut conn = in_memory_archive();
        let project = add_project(&conn, "/work/app");
        let id = create_workflow(
            &mut conn,
            &new_workflow(project, "run", &["spec", "tickets"]),
            "2026-09-20T09:00:00Z".parse().unwrap(),
        )
        .unwrap();
        conn.execute(
            "UPDATE workflow_steps SET taken_over_at = '2026-09-20T09:05:00Z' WHERE step_id = 'spec'",
            [],
        )
        .unwrap();
        update_workflow_step(
            &mut conn,
            &step_update(id, "spec", StepStatus::Running, Some("s1")),
            "2026-09-20T09:06:00Z".parse().unwrap(),
        )
        .unwrap();
        conn.execute(
            "INSERT INTO workflow_items (workflow_id, step_id, item_id, position, needs, prompt, status)
             VALUES (?1, 'tickets', 't1', 0, '[]', 'do it', 'pending')",
            params![id],
        )
        .unwrap();
        let before = read_workflow(&conn, id).unwrap();
        let sessions_before = workflow_session_rows(&conn);
        assert_eq!(
            before.as_ref().unwrap().steps[0].taken_over_at,
            Some("2026-09-20T09:05:00Z".parse().unwrap())
        );

        index_fixtures(&mut conn);

        assert_eq!(read_workflow(&conn, id).unwrap(), before);
        assert_eq!(workflow_session_rows(&conn), sessions_before);
        let items: i64 = conn
            .query_row("SELECT COUNT(*) FROM workflow_items", [], |row| row.get(0))
            .unwrap();
        assert_eq!(items, 1);
        assert_eq!(list_workflows(&conn, project).unwrap().len(), 1);
    }

    // --- Schema v6 (ticket #127, spec #123): `workflow_sessions`,
    // `workflow_items`, `workflow_steps.stopped_from`.

    /// The rows of `workflow_sessions` as `(workflow, step, item, source,
    /// session, started_at, replaced_at)`, in insertion order.
    type SessionRow = (
        i64,
        String,
        Option<String>,
        String,
        String,
        String,
        Option<String>,
    );

    fn workflow_session_rows(conn: &Connection) -> Vec<SessionRow> {
        let mut stmt = conn
            .prepare(
                "SELECT workflow_id, step_id, item_id, source, session_id, started_at, replaced_at
                 FROM workflow_sessions ORDER BY id",
            )
            .unwrap();
        stmt.query_map([], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
                row.get(6)?,
            ))
        })
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
    }

    /// `stopped_from` of every step of `workflow_id`, by step id.
    fn stopped_from_of_steps(conn: &Connection, workflow_id: i64) -> Vec<(String, Option<String>)> {
        let mut stmt = conn
            .prepare(
                "SELECT step_id, stopped_from FROM workflow_steps
                 WHERE workflow_id = ?1 ORDER BY rowid",
            )
            .unwrap();
        stmt.query_map(params![workflow_id], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }

    #[test]
    fn opening_a_v5_archive_moves_the_step_sessions_to_workflow_sessions_and_keeps_every_row() {
        let temp = tempfile::TempDir::new().unwrap();
        let path = temp.path().join("archive.db");
        {
            let conn = Connection::open(&path).unwrap();
            for sql in [
                SCHEMA_V1_SQL,
                MIGRATION_V2_SQL,
                MIGRATION_V3_SQL,
                MIGRATION_V4_SQL,
                MIGRATION_V5_SQL,
            ] {
                conn.execute_batch(sql).unwrap();
            }
            conn.execute(
                "INSERT INTO projects (root, declared, hidden) VALUES ('/work/app', 1, 0)",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO workflows (id, project_id, template_name, template_text, name, cwd, started_at, ended_at, stop_reason)
                 VALUES (1, 1, 'feature', 'version: 1\nsteps: []\n', 'stopped run', '/work/app',
                         '2026-09-20T09:00:00Z', '2026-09-20T09:10:00Z', 'user')",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO workflows (id, project_id, template_name, template_text, name, cwd, started_at)
                 VALUES (2, 1, 'feature', 'version: 1\nsteps: []\n', 'live run', '/work/app', '2026-09-21T09:00:00Z')",
                [],
            )
            .unwrap();
            for (workflow, step, source, session, status, started, taken) in [
                (
                    1,
                    "spec",
                    "omp",
                    Some("abc"),
                    "stopped",
                    Some("2026-09-20T09:00:01Z"),
                    None,
                ),
                (1, "tickets", "claude-code", None, "pending", None, None),
                (
                    2,
                    "spec",
                    "claude-code",
                    Some("def"),
                    "waiting",
                    Some("2026-09-21T09:00:05Z"),
                    Some("2026-09-21T09:05:00Z"),
                ),
                // No start date although a session: falls back to the Workflow's.
                (2, "tickets", "omp", Some("ghi"), "failed", None, None),
            ] {
                conn.execute(
                    "INSERT INTO workflow_steps
                         (workflow_id, step_id, source, session_id, status, deliverable, started_at, taken_over_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, 'text', ?6, ?7)",
                    params![workflow, step, source, session, status, started, taken],
                )
                .unwrap();
            }
            conn.pragma_update(None, "user_version", 5).unwrap();
        }

        let conn = open(&path).unwrap();

        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        assert_eq!(
            workflow_session_rows(&conn),
            vec![
                (
                    1,
                    "spec".to_string(),
                    None,
                    "omp".to_string(),
                    "abc".to_string(),
                    "2026-09-20T09:00:01Z".to_string(),
                    None
                ),
                (
                    2,
                    "spec".to_string(),
                    None,
                    "claude-code".to_string(),
                    "def".to_string(),
                    "2026-09-21T09:00:05Z".to_string(),
                    None
                ),
                (
                    2,
                    "tickets".to_string(),
                    None,
                    "omp".to_string(),
                    "ghi".to_string(),
                    "2026-09-21T09:00:00Z".to_string(),
                    None
                ),
            ]
        );
        let stopped = read_workflow(&conn, 1).unwrap().unwrap();
        assert_eq!(stopped.name, "stopped run");
        assert_eq!(stopped.stop_reason, Some(StopReason::User));
        assert_eq!(stopped.steps.len(), 2);
        assert_eq!(stopped.steps[0].status, StepStatus::Stopped);
        assert_eq!(stopped.steps[0].session_id.as_deref(), Some("abc"));
        assert_eq!(stopped.steps[1].session_id, None);
        let live = read_workflow(&conn, 2).unwrap().unwrap();
        assert_eq!(live.steps[0].session_id.as_deref(), Some("def"));
        assert_eq!(live.steps[0].status, StepStatus::Waiting);
        assert_eq!(live.steps[0].deliverable.as_deref(), Some("text"));
        assert_eq!(
            live.steps[0].taken_over_at,
            Some("2026-09-21T09:05:00Z".parse().unwrap())
        );
        assert_eq!(live.steps[1].session_id.as_deref(), Some("ghi"));
        for workflow in [1, 2] {
            for (step, stopped_from) in stopped_from_of_steps(&conn, workflow) {
                assert_eq!(stopped_from, None, "{workflow}/{step}");
            }
        }
        let items: i64 = conn
            .query_row("SELECT COUNT(*) FROM workflow_items", [], |row| row.get(0))
            .unwrap();
        assert_eq!(items, 0);
        let step_columns: Vec<String> = conn
            .prepare("SELECT name FROM pragma_table_info('workflow_steps')")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert!(!step_columns.contains(&"session_id".to_string()));
        let linked = session_workflow(&conn, "omp", "abc").unwrap().unwrap();
        assert_eq!((linked.id, linked.step_id.as_str()), (1, "spec"));
    }

    // --- Schema v7 (ticket #144, spec #141): `workflow_steps.input`.

    #[test]
    fn opening_a_v6_archive_adds_the_step_input_and_keeps_every_row() {
        let temp = tempfile::TempDir::new().unwrap();
        let path = temp.path().join("archive.db");
        {
            let conn = Connection::open(&path).unwrap();
            for sql in [
                SCHEMA_V1_SQL,
                MIGRATION_V2_SQL,
                MIGRATION_V3_SQL,
                MIGRATION_V4_SQL,
                MIGRATION_V5_SQL,
                MIGRATION_V6_SQL,
            ] {
                conn.execute_batch(sql).unwrap();
            }
            conn.execute(
                "INSERT INTO projects (root, declared, hidden) VALUES ('/work/app', 1, 0)",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO workflows (id, project_id, template_name, template_text, name, cwd, started_at)
                 VALUES (1, 1, 'feature', 'version: 1\nsteps: []\n', 'my run', '/work/app', '2026-09-21T09:00:00Z')",
                [],
            )
            .unwrap();
            for (step, status, stopped_from) in [
                ("plan", "done", None),
                ("build", "stopped", Some("running")),
            ] {
                conn.execute(
                    "INSERT INTO workflow_steps
                         (workflow_id, step_id, source, status, deliverable, started_at, stopped_from)
                     VALUES (1, ?1, 'omp', ?2, 'text', '2026-09-21T09:00:05Z', ?3)",
                    params![step, status, stopped_from],
                )
                .unwrap();
            }
            conn.execute(
                "INSERT INTO workflow_items (workflow_id, step_id, item_id, position, needs, prompt, status)
                 VALUES (1, 'build', 'one', 0, '[]', 'Do one.', 'stopped')",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO workflow_sessions (workflow_id, step_id, item_id, source, session_id, started_at)
                 VALUES (1, 'plan', NULL, 'omp', 'abc', '2026-09-21T09:00:05Z'),
                        (1, 'build', 'one', 'omp', 'def', '2026-09-21T09:01:00Z')",
                [],
            )
            .unwrap();
            conn.pragma_update(None, "user_version", 6).unwrap();
        }

        let conn = open(&path).unwrap();

        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        let workflow = read_workflow(&conn, 1).unwrap().unwrap();
        assert_eq!(workflow.name, "my run");
        assert_eq!(workflow.steps.len(), 2);
        let (plan, build) = (&workflow.steps[0], &workflow.steps[1]);
        assert_eq!(plan.input, None);
        assert_eq!(build.input, None);
        assert_eq!(plan.status, StepStatus::Done);
        assert_eq!(plan.deliverable.as_deref(), Some("text"));
        assert_eq!(plan.session_id.as_deref(), Some("abc"));
        assert_eq!(build.status, StepStatus::Stopped);
        assert_eq!(build.stopped_from, Some(StoppedFrom::Running));
        assert_eq!(build.items.len(), 1);
        assert_eq!(build.items[0].item_id, "one");
        assert_eq!(build.items[0].session_id.as_deref(), Some("def"));
        assert_eq!(workflow_session_rows(&conn).len(), 2);
    }

    // --- Schema v8 (ticket #168, spec #138): `workflow_items.worktree` and
    // `workflow_items.branch`.

    #[test]
    fn opening_a_v7_archive_adds_the_item_worktree_and_branch_and_keeps_every_row() {
        let temp = tempfile::TempDir::new().unwrap();
        let path = temp.path().join("archive.db");
        {
            let conn = Connection::open(&path).unwrap();
            for sql in [
                SCHEMA_V1_SQL,
                MIGRATION_V2_SQL,
                MIGRATION_V3_SQL,
                MIGRATION_V4_SQL,
                MIGRATION_V5_SQL,
                MIGRATION_V6_SQL,
                MIGRATION_V7_SQL,
            ] {
                conn.execute_batch(sql).unwrap();
            }
            conn.execute(
                "INSERT INTO projects (root, declared, hidden) VALUES ('/work/app', 1, 0)",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO workflows (id, project_id, template_name, template_text, name, cwd, started_at)
                 VALUES (1, 1, 'feature', 'version: 1\nsteps: []\n', 'my run', '/work/app', '2026-09-21T09:00:00Z')",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO workflow_steps
                     (workflow_id, step_id, source, status, input)
                 VALUES (1, 'build', 'omp', 'running', 'the text')",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO workflow_items (workflow_id, step_id, item_id, position, needs, prompt, status)
                 VALUES (1, 'build', 'one', 0, '[]', 'Do one.', 'done'),
                        (1, 'build', 'two', 1, '[\"one\"]', 'Do two.', 'pending')",
                [],
            )
            .unwrap();
            conn.pragma_update(None, "user_version", 7).unwrap();
        }

        let conn = open(&path).unwrap();

        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        let workflow = read_workflow(&conn, 1).unwrap().unwrap();
        let build = &workflow.steps[0];
        assert_eq!(build.input.as_deref(), Some("the text"));
        let items: Vec<(&str, StepStatus, &Option<ItemWorktree>)> = build
            .items
            .iter()
            .map(|item| (item.item_id.as_str(), item.status, &item.worktree))
            .collect();
        assert_eq!(
            items,
            vec![
                ("one", StepStatus::Done, &None),
                ("two", StepStatus::Pending, &None)
            ]
        );
    }

    #[test]
    fn an_items_worktree_and_branch_are_written_with_its_start_and_kept_by_later_writes() {
        let mut conn = in_memory_archive();
        let project = add_project(&conn, "/work/app");
        let id = create_workflow(
            &mut conn,
            &new_workflow(project, "run", &["tickets", "implement"]),
            "2026-09-20T09:00:00Z".parse().unwrap(),
        )
        .unwrap();
        let at = |text: &str| -> DateTime<Utc> { text.parse().unwrap() };
        let mut done = step_update(id, "tickets", StepStatus::Done, None);
        done.freeze = vec![ItemsToFreeze {
            step_id: "implement".to_string(),
            items: frozen_items(),
        }];
        update_workflow_step(&mut conn, &done, at("2026-09-20T09:01:00Z")).unwrap();
        let worktree = ItemWorktree {
            path: "/data/worktrees/1/t1".to_string(),
            branch: "encordia/1/t1".to_string(),
        };

        let mut start = step_update(id, "implement", StepStatus::Running, None);
        let mut item = item_update("t1", StepStatus::Running, Some("s1"));
        item.worktree = Some(worktree.clone());
        start.item = Some(item);
        update_workflow_step(&mut conn, &start, at("2026-09-20T09:02:00Z")).unwrap();
        let mut end = step_update(id, "implement", StepStatus::Running, None);
        end.item = Some(item_update("t1", StepStatus::Done, None));
        update_workflow_step(&mut conn, &end, at("2026-09-20T09:03:00Z")).unwrap();

        let workflow = read_workflow(&conn, id).unwrap().unwrap();
        let items = &workflow.steps[1].items;
        assert_eq!(items[0].status, StepStatus::Done);
        assert_eq!(items[0].worktree, Some(worktree));
        assert_eq!(items[1].worktree, None);
    }

    // --- Schema v9 (spec #138): `workflow_items.merge_result` and
    // `workflow_items.merge_commit`.

    #[test]
    fn opening_a_v8_archive_adds_the_item_merge_and_keeps_every_row() {
        let temp = tempfile::TempDir::new().unwrap();
        let path = temp.path().join("archive.db");
        {
            let conn = Connection::open(&path).unwrap();
            for sql in &MIGRATIONS[..8] {
                conn.execute_batch(sql).unwrap();
            }
            conn.execute(
                "INSERT INTO projects (root, declared, hidden) VALUES ('/work/app', 1, 0)",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO workflows (id, project_id, template_name, template_text, name, cwd, started_at)
                 VALUES (1, 1, 'feature', 'version: 1\nsteps: []\n', 'my run', '/work/app', '2026-09-21T09:00:00Z')",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO workflow_steps (workflow_id, step_id, source, status)
                 VALUES (1, 'build', 'omp', 'running')",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO workflow_items
                     (workflow_id, step_id, item_id, position, needs, prompt, status, worktree, branch)
                 VALUES (1, 'build', 'one', 0, '[]', 'Do one.', 'done', '/data/w/1/one', 'encordia/1/one'),
                        (1, 'build', 'two', 1, '[]', 'Do two.', 'pending', NULL, NULL)",
                [],
            )
            .unwrap();
            conn.pragma_update(None, "user_version", 8).unwrap();
        }

        let conn = open(&path).unwrap();

        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        let workflow = read_workflow(&conn, 1).unwrap().unwrap();
        let items = &workflow.steps[0].items;
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].status, StepStatus::Done);
        assert_eq!(
            items[0].worktree,
            Some(ItemWorktree {
                path: "/data/w/1/one".to_string(),
                branch: "encordia/1/one".to_string(),
            })
        );
        assert_eq!(items[0].merge, None);
        assert_eq!(items[1].merge, None);
    }

    #[test]
    fn an_items_merge_is_written_with_its_done_and_kept_by_later_writes() {
        let mut conn = in_memory_archive();
        let project = add_project(&conn, "/work/app");
        let id = create_workflow(
            &mut conn,
            &new_workflow(project, "run", &["tickets", "implement"]),
            "2026-09-20T09:00:00Z".parse().unwrap(),
        )
        .unwrap();
        let at = |text: &str| -> DateTime<Utc> { text.parse().unwrap() };
        let mut done = step_update(id, "tickets", StepStatus::Done, None);
        done.freeze = vec![ItemsToFreeze {
            step_id: "implement".to_string(),
            items: frozen_items(),
        }];
        update_workflow_step(&mut conn, &done, at("2026-09-20T09:01:00Z")).unwrap();
        let merged = ItemMerge::Merged {
            commit: "0123456789abcdef0123456789abcdef01234567".to_string(),
        };
        let write = |conn: &mut Connection, item: &str, merge: Option<ItemMerge>, when: &str| {
            let mut update = step_update(id, "implement", StepStatus::Running, None);
            update.item = Some(ItemUpdate {
                merge,
                ..item_update(item, StepStatus::Done, None)
            });
            update_workflow_step(conn, &update, at(when)).unwrap();
        };

        write(
            &mut conn,
            "t1",
            Some(merged.clone()),
            "2026-09-20T09:02:00Z",
        );
        write(
            &mut conn,
            "t2",
            Some(ItemMerge::Nothing),
            "2026-09-20T09:03:00Z",
        );
        // A later write that says nothing of the merge keeps it.
        write(&mut conn, "t1", None, "2026-09-20T09:04:00Z");

        let workflow = read_workflow(&conn, id).unwrap().unwrap();
        let items = &workflow.steps[1].items;
        assert_eq!(items[0].merge, Some(merged));
        assert_eq!(items[1].merge, Some(ItemMerge::Nothing));
    }

    // --- Schema v10 (spec #177): `diff_base`, `diff` and `diff_unavailable`
    // on `workflow_steps` and `workflow_items`.

    #[test]
    fn opening_a_v9_archive_adds_the_diff_columns_and_keeps_every_row() {
        let temp = tempfile::TempDir::new().unwrap();
        let path = temp.path().join("archive.db");
        {
            let conn = Connection::open(&path).unwrap();
            for sql in &MIGRATIONS[..9] {
                conn.execute_batch(sql).unwrap();
            }
            conn.execute(
                "INSERT INTO projects (root, declared, hidden) VALUES ('/work/app', 1, 0)",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO workflows (id, project_id, template_name, template_text, name, cwd, started_at)
                 VALUES (1, 1, 'feature', 'version: 1\nsteps: []\n', 'my run', '/work/app', '2026-09-21T09:00:00Z')",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO workflow_steps (workflow_id, step_id, source, status)
                 VALUES (1, 'build', 'omp', 'done')",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO workflow_items
                     (workflow_id, step_id, item_id, position, needs, prompt, status)
                 VALUES (1, 'build', 'one', 0, '[]', 'Do one.', 'done')",
                [],
            )
            .unwrap();
            conn.pragma_update(None, "user_version", 9).unwrap();
        }

        let conn = open(&path).unwrap();

        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        let workflow = read_workflow(&conn, 1).unwrap().unwrap();
        assert_eq!(workflow.steps.len(), 1);
        assert_eq!(workflow.steps[0].status, StepStatus::Done);
        assert_eq!(workflow.steps[0].items.len(), 1);
        for item in [None, Some("one")] {
            assert_eq!(
                read_unit_diff(&conn, 1, "build", item).unwrap(),
                Some(UnitDiff::default()),
                "{item:?}"
            );
        }
    }

    #[test]
    fn the_diff_columns_of_a_step_and_of_an_item_are_written_and_kept_by_later_writes() {
        let mut conn = in_memory_archive();
        let project = add_project(&conn, "/work/app");
        let id = create_workflow(
            &mut conn,
            &new_workflow(project, "run", &["tickets", "implement"]),
            "2026-09-20T09:00:00Z".parse().unwrap(),
        )
        .unwrap();
        let at = |text: &str| -> DateTime<Utc> { text.parse().unwrap() };
        let mut done = step_update(id, "tickets", StepStatus::Done, None);
        done.freeze = vec![ItemsToFreeze {
            step_id: "implement".to_string(),
            items: frozen_items(),
        }];
        update_workflow_step(&mut conn, &done, at("2026-09-20T09:01:00Z")).unwrap();

        // The base comes with the start, the frozen text with the end.
        let mut start = step_update(id, "tickets", StepStatus::Running, None);
        start.diff = DiffUpdate {
            base: Some("1111".to_string()),
            ..DiffUpdate::default()
        };
        update_workflow_step(&mut conn, &start, at("2026-09-20T09:02:00Z")).unwrap();
        let mut end = step_update(id, "tickets", StepStatus::Waiting, None);
        end.diff = DiffUpdate {
            diff: Some("diff --git a/x b/x\n".to_string()),
            ..DiffUpdate::default()
        };
        update_workflow_step(&mut conn, &end, at("2026-09-20T09:03:00Z")).unwrap();
        // A write that says nothing of the diff keeps all of it.
        let quiet = step_update(id, "tickets", StepStatus::Done, None);
        update_workflow_step(&mut conn, &quiet, at("2026-09-20T09:04:00Z")).unwrap();

        assert_eq!(
            read_unit_diff(&conn, id, "tickets", None).unwrap(),
            Some(UnitDiff {
                base: Some("1111".to_string()),
                diff: Some("diff --git a/x b/x\n".to_string()),
                unavailable: None,
            })
        );

        // An item's own columns, and the reason a diff cannot be given.
        let mut item_start = step_update(id, "implement", StepStatus::Running, None);
        item_start.item = Some(ItemUpdate {
            diff: DiffUpdate {
                unavailable: Some("not a git repository".to_string()),
                ..DiffUpdate::default()
            },
            ..item_update("t1", StepStatus::Running, None)
        });
        update_workflow_step(&mut conn, &item_start, at("2026-09-20T09:05:00Z")).unwrap();

        assert_eq!(
            read_unit_diff(&conn, id, "implement", Some("t1")).unwrap(),
            Some(UnitDiff {
                base: None,
                diff: None,
                unavailable: Some("not a git repository".to_string()),
            })
        );
        assert_eq!(
            read_unit_diff(&conn, id, "implement", Some("t2")).unwrap(),
            Some(UnitDiff::default())
        );
        assert_eq!(
            read_unit_diff(&conn, id, "implement", Some("nope")).unwrap(),
            None
        );
        let stored = read_workflow(&conn, id).unwrap().unwrap();
        assert_eq!(stored.steps[0].diff_base.as_deref(), Some("1111"));
        assert_eq!(stored.steps[1].items[0].diff_base, None);
    }

    #[test]
    fn a_clear_puts_the_diff_live_again_keeping_the_base_for_a_step_and_for_an_item() {
        let mut conn = in_memory_archive();
        let project = add_project(&conn, "/work/app");
        let id = create_workflow(
            &mut conn,
            &new_workflow(project, "run", &["tickets", "implement"]),
            "2026-09-20T09:00:00Z".parse().unwrap(),
        )
        .unwrap();
        let at = |text: &str| -> DateTime<Utc> { text.parse().unwrap() };
        let mut done = step_update(id, "tickets", StepStatus::Done, None);
        done.freeze = vec![ItemsToFreeze {
            step_id: "implement".to_string(),
            items: frozen_items(),
        }];
        update_workflow_step(&mut conn, &done, at("2026-09-20T09:01:00Z")).unwrap();
        let frozen = DiffUpdate {
            base: Some("1111".to_string()),
            diff: Some("diff --git a/x b/x\n".to_string()),
            unavailable: Some("old reason".to_string()),
            clear: false,
        };
        let mut gate = step_update(id, "implement", StepStatus::Waiting, None);
        gate.diff = frozen.clone();
        gate.item = Some(ItemUpdate {
            diff: frozen.clone(),
            ..item_update("t1", StepStatus::Waiting, None)
        });
        let mut step_gate = step_update(id, "tickets", StepStatus::Waiting, None);
        step_gate.diff = frozen.clone();
        update_workflow_step(&mut conn, &gate, at("2026-09-20T09:02:00Z")).unwrap();
        update_workflow_step(&mut conn, &step_gate, at("2026-09-20T09:02:00Z")).unwrap();

        let live = DiffUpdate {
            clear: true,
            ..DiffUpdate::default()
        };
        let mut refused = step_update(id, "tickets", StepStatus::Running, None);
        refused.diff = live.clone();
        update_workflow_step(&mut conn, &refused, at("2026-09-20T09:03:00Z")).unwrap();
        let mut item_refused = step_update(id, "implement", StepStatus::Running, None);
        item_refused.item = Some(ItemUpdate {
            diff: live,
            ..item_update("t1", StepStatus::Running, None)
        });
        update_workflow_step(&mut conn, &item_refused, at("2026-09-20T09:03:00Z")).unwrap();

        let only_base = UnitDiff {
            base: Some("1111".to_string()),
            diff: None,
            unavailable: None,
        };
        assert_eq!(
            read_unit_diff(&conn, id, "tickets", None).unwrap(),
            Some(only_base.clone())
        );
        assert_eq!(
            read_unit_diff(&conn, id, "implement", Some("t1")).unwrap(),
            Some(only_base)
        );

        // A clear that carries a text replaces the stored one outright.
        let mut again = step_update(id, "tickets", StepStatus::Waiting, None);
        again.diff = DiffUpdate {
            diff: Some("new".to_string()),
            clear: true,
            ..DiffUpdate::default()
        };
        update_workflow_step(&mut conn, &again, at("2026-09-20T09:04:00Z")).unwrap();
        assert_eq!(
            read_unit_diff(&conn, id, "tickets", None).unwrap(),
            Some(UnitDiff {
                base: Some("1111".to_string()),
                diff: Some("new".to_string()),
                unavailable: None,
            })
        );
    }

    #[test]
    fn a_workflow_keeps_the_texts_its_steps_were_created_with_verbatim() {
        let mut conn = in_memory_archive();
        let project = add_project(&conn, "/work/app");
        let mut workflow = new_workflow(project, "run", &["spec", "tickets", "build"]);
        let text = "  Add a dark mode\n\n- tables\n  - charts  \n";
        workflow.steps[0].input = Some(text.to_string());
        workflow.steps[2].input = Some("Small commits.".to_string());

        let id = create_workflow(
            &mut conn,
            &workflow,
            "2026-09-20T09:00:00Z".parse().unwrap(),
        )
        .unwrap();

        let stored = read_workflow(&conn, id).unwrap().unwrap();
        let inputs: Vec<Option<&str>> = stored
            .steps
            .iter()
            .map(|step| step.input.as_deref())
            .collect();
        assert_eq!(inputs, vec![Some(text), None, Some("Small commits.")]);
    }

    fn step_update(
        workflow_id: i64,
        step_id: &str,
        status: StepStatus,
        session_id: Option<&str>,
    ) -> StepUpdate {
        StepUpdate {
            workflow_id,
            step_id: step_id.to_string(),
            status,
            session_id: session_id.map(str::to_string),
            deliverable: None,
            failure: None,
            workflow_ends: false,
            taken_over: false,
            retried: false,
            item: None,
            diff: DiffUpdate::default(),
            freeze: Vec::new(),
            state: None,
            clears_warning: false,
        }
    }

    #[test]
    fn a_step_keeps_one_current_session_that_a_clear_replaces_in_place() {
        let mut conn = in_memory_archive();
        let project = add_project(&conn, "/work/app");
        let id = create_workflow(
            &mut conn,
            &new_workflow(project, "run", &["spec", "tickets"]),
            "2026-09-20T09:00:00Z".parse().unwrap(),
        )
        .unwrap();
        let at = |text: &str| -> DateTime<Utc> { text.parse().unwrap() };
        let update = |conn: &mut Connection, update: StepUpdate, now: &str| {
            update_workflow_step(conn, &update, at(now)).unwrap();
        };

        update(
            &mut conn,
            step_update(id, "spec", StepStatus::Running, Some("s1")),
            "2026-09-20T09:01:00Z",
        );
        // The same session named again (a status change) changes nothing.
        update(
            &mut conn,
            step_update(id, "spec", StepStatus::Waiting, Some("s1")),
            "2026-09-20T09:02:00Z",
        );
        // No session in the update: the current one is kept.
        update(
            &mut conn,
            step_update(id, "spec", StepStatus::Done, None),
            "2026-09-20T09:03:00Z",
        );
        let rows = workflow_session_rows(&conn);
        assert_eq!(rows.len(), 1);
        assert_eq!(
            (rows[0].1.as_str(), rows[0].3.as_str(), rows[0].4.as_str()),
            ("spec", "omp", "s1")
        );
        assert_eq!(rows[0].5, "2026-09-20T09:01:00+00:00");
        assert_eq!(
            read_workflow(&conn, id).unwrap().unwrap().steps[0]
                .session_id
                .as_deref(),
            Some("s1")
        );

        // A `/clear`: another session replaces the current one, in place.
        update(
            &mut conn,
            step_update(id, "spec", StepStatus::Waiting, Some("s2")),
            "2026-09-20T09:04:00Z",
        );

        let rows = workflow_session_rows(&conn);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].4, "s2");
        assert_eq!(rows[0].6, None);
        let workflow = read_workflow(&conn, id).unwrap().unwrap();
        assert_eq!(workflow.steps[0].session_id.as_deref(), Some("s2"));
        assert_eq!(workflow.steps[1].session_id, None);
        assert_eq!(session_workflow(&conn, "omp", "s1").unwrap(), None);
        assert_eq!(
            session_workflow(&conn, "omp", "s2")
                .unwrap()
                .unwrap()
                .step_id,
            "spec"
        );
    }

    #[test]
    fn stopping_a_workflow_records_what_its_running_and_waiting_steps_were_doing() {
        let mut conn = in_memory_archive();
        let project = add_project(&conn, "/work/app");
        let id = create_workflow(
            &mut conn,
            &new_workflow(project, "run", &["spec", "tickets", "implement", "review"]),
            "2026-09-20T09:00:00Z".parse().unwrap(),
        )
        .unwrap();
        let now: DateTime<Utc> = "2026-09-20T09:05:00Z".parse().unwrap();
        for (step, status) in [
            ("spec", StepStatus::Done),
            ("tickets", StepStatus::Waiting),
            ("implement", StepStatus::Running),
        ] {
            update_workflow_step(&mut conn, &step_update(id, step, status, None), now).unwrap();
        }

        stop_workflow(&mut conn, id, StopReason::User, now, &[]).unwrap();

        assert_eq!(
            stopped_from_of_steps(&conn, id),
            vec![
                ("spec".to_string(), None),
                ("tickets".to_string(), Some("waiting".to_string())),
                ("implement".to_string(), Some("running".to_string())),
                ("review".to_string(), None),
            ]
        );
        let workflow = read_workflow(&conn, id).unwrap().unwrap();
        let statuses: Vec<StepStatus> = workflow.steps.iter().map(|step| step.status).collect();
        assert_eq!(
            statuses,
            vec![
                StepStatus::Done,
                StepStatus::Stopped,
                StepStatus::Stopped,
                StepStatus::Pending
            ]
        );
    }

    #[test]
    fn the_startup_stop_of_workflows_in_progress_records_stopped_from_too() {
        let mut conn = in_memory_archive();
        let project = add_project(&conn, "/work/app");
        let id = create_workflow(
            &mut conn,
            &new_workflow(project, "run", &["spec", "tickets"]),
            "2026-09-20T09:00:00Z".parse().unwrap(),
        )
        .unwrap();
        let now: DateTime<Utc> = "2026-09-20T09:05:00Z".parse().unwrap();
        update_workflow_step(
            &mut conn,
            &step_update(id, "spec", StepStatus::Running, None),
            now,
        )
        .unwrap();

        stop_workflows_in_progress(&mut conn, now, &[]).unwrap();

        assert_eq!(
            stopped_from_of_steps(&conn, id),
            vec![
                ("spec".to_string(), Some("running".to_string())),
                ("tickets".to_string(), None),
            ]
        );
    }

    #[test]
    fn stopping_a_workflow_records_stopped_from_on_its_running_and_waiting_items() {
        let mut conn = in_memory_archive();
        let project = add_project(&conn, "/work/app");
        let id = create_workflow(
            &mut conn,
            &new_workflow(project, "run", &["implement"]),
            "2026-09-20T09:00:00Z".parse().unwrap(),
        )
        .unwrap();
        for (item, position, status) in [
            ("t1", 0, "done"),
            ("t2", 1, "waiting"),
            ("t3", 2, "pending"),
        ] {
            conn.execute(
                "INSERT INTO workflow_items (workflow_id, step_id, item_id, position, needs, prompt, status)
                 VALUES (?1, 'implement', ?2, ?3, '[]', 'do it', ?4)",
                params![id, item, position, status],
            )
            .unwrap();
        }

        stop_workflow(
            &mut conn,
            id,
            StopReason::Serve,
            "2026-09-20T09:05:00Z".parse().unwrap(),
            &[],
        )
        .unwrap();

        let rows: Vec<(String, String, Option<String>)> = conn
            .prepare(
                "SELECT item_id, status, stopped_from FROM workflow_items
                 WHERE workflow_id = ?1 ORDER BY position",
            )
            .unwrap()
            .query_map(params![id], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(
            rows,
            vec![
                ("t1".to_string(), "done".to_string(), None),
                (
                    "t2".to_string(),
                    "stopped".to_string(),
                    Some("waiting".to_string())
                ),
                ("t3".to_string(), "pending".to_string(), None),
            ]
        );
    }

    #[test]
    fn a_stopped_workflow_reads_back_what_each_step_and_item_was_doing() {
        let mut conn = in_memory_archive();
        let project = add_project(&conn, "/work/app");
        let id = create_workflow(
            &mut conn,
            &new_workflow(project, "run", &["spec", "implement", "review"]),
            "2026-09-20T09:00:00Z".parse().unwrap(),
        )
        .unwrap();
        for (item, position, status) in [("t1", 0, "running"), ("t2", 1, "pending")] {
            conn.execute(
                "INSERT INTO workflow_items (workflow_id, step_id, item_id, position, needs, prompt, status)
                 VALUES (?1, 'implement', ?2, ?3, '[]', 'do it', ?4)",
                params![id, item, position, status],
            )
            .unwrap();
        }
        update_workflow_step(
            &mut conn,
            &step_update(id, "spec", StepStatus::Waiting, Some("s1")),
            "2026-09-20T09:01:00Z".parse().unwrap(),
        )
        .unwrap();
        stop_workflow(
            &mut conn,
            id,
            StopReason::User,
            "2026-09-20T09:05:00Z".parse().unwrap(),
            &[],
        )
        .unwrap();

        let stored = read_workflow(&conn, id).unwrap().unwrap();

        let steps = &stored.steps;
        assert_eq!(steps[0].stopped_from, Some(StoppedFrom::Waiting));
        assert_eq!(steps[1].stopped_from, None);
        assert_eq!(steps[2].stopped_from, None);
        assert_eq!(steps[1].items[0].stopped_from, Some(StoppedFrom::Running));
        assert_eq!(steps[1].items[1].stopped_from, None);
    }

    fn stopped_for_resume(conn: &mut Connection) -> i64 {
        let project = add_project(conn, "/work/app");
        let id = create_workflow(
            conn,
            &new_workflow(project, "run", &["spec", "tickets"]),
            "2026-09-20T09:00:00Z".parse().unwrap(),
        )
        .unwrap();
        for (step, status, session) in [
            ("spec", StepStatus::Running, "killed"),
            ("tickets", StepStatus::Waiting, "gated"),
        ] {
            update_workflow_step(
                conn,
                &step_update(id, step, status, Some(session)),
                "2026-09-20T09:01:00Z".parse().unwrap(),
            )
            .unwrap();
        }
        stop_workflow(
            conn,
            id,
            StopReason::User,
            "2026-09-20T09:05:00Z".parse().unwrap(),
            &[],
        )
        .unwrap();
        id
    }

    fn resumed(
        step: &str,
        status: StepStatus,
        run_again: bool,
        session: Option<&str>,
    ) -> ResumedUnit {
        ResumedUnit {
            step_id: step.to_string(),
            item_id: None,
            status,
            run_again,
            session_id: session.map(str::to_string),
            failure: None,
            live_diff: false,
            new_base: None,
            state: None,
        }
    }

    #[test]
    fn a_resume_clears_the_stop_and_puts_each_step_back_in_one_write() {
        let mut conn = in_memory_archive();
        let id = stopped_for_resume(&mut conn);

        resume_workflow(
            &mut conn,
            &ResumeUpdate {
                workflow_id: id,
                units: vec![
                    resumed("spec", StepStatus::Running, true, Some("fresh")),
                    resumed("tickets", StepStatus::Waiting, false, None),
                ],
                repeated: Vec::new(),
                workflow_ends: false,
            },
            "2026-09-20T09:10:00Z".parse().unwrap(),
        )
        .unwrap();

        let stored = read_workflow(&conn, id).unwrap().unwrap();
        assert_eq!(stored.stop_reason, None);
        assert_eq!(stored.ended_at, None);
        let [spec, tickets] = &stored.steps[..] else {
            panic!("two steps");
        };
        assert_eq!(spec.status, StepStatus::Running);
        assert_eq!(spec.session_id.as_deref(), Some("fresh"));
        assert_eq!(spec.ended_at, None);
        assert_eq!(spec.stopped_from, None);
        let [earlier] = &spec.earlier_sessions[..] else {
            panic!("the killed session is kept");
        };
        assert_eq!(
            (earlier.session_id.as_str(), earlier.replaced_by.as_str()),
            ("killed", "resume")
        );
        assert_eq!(earlier.failure, None);
        assert_eq!(tickets.status, StepStatus::Waiting);
        assert_eq!(tickets.session_id.as_deref(), Some("gated"));
        assert!(tickets.earlier_sessions.is_empty());
        assert_eq!(tickets.ended_at, None);
    }

    #[test]
    fn a_resume_that_fails_halfway_or_of_a_workflow_not_stopped_writes_nothing() {
        let mut conn = in_memory_archive();
        let id = stopped_for_resume(&mut conn);
        let before = read_workflow(&conn, id).unwrap().unwrap();
        let at = "2026-09-20T09:10:00Z".parse().unwrap();

        // The second unit is not `stopped`: the first one's write is undone.
        let mut update = ResumeUpdate {
            workflow_id: id,
            units: vec![
                resumed("spec", StepStatus::Running, true, Some("fresh")),
                resumed("unknown", StepStatus::Waiting, false, None),
            ],
            repeated: Vec::new(),
            workflow_ends: false,
        };
        assert!(resume_workflow(&mut conn, &update, at).is_err());
        assert_eq!(read_workflow(&conn, id).unwrap().unwrap(), before);

        // Resumed once, a second Resume finds it not stopped.
        update.units.truncate(1);
        resume_workflow(&mut conn, &update, at).unwrap();
        let after = read_workflow(&conn, id).unwrap().unwrap();
        assert!(resume_workflow(&mut conn, &update, at).is_err());
        assert_eq!(read_workflow(&conn, id).unwrap().unwrap(), after);
    }

    fn frozen_items() -> Vec<Item> {
        vec![
            Item {
                id: "t1".to_string(),
                needs: Vec::new(),
                prompt: "Do the first.".to_string(),
            },
            Item {
                id: "t2".to_string(),
                needs: vec!["t1".to_string()],
                prompt: "Do the second.\nCarefully.".to_string(),
            },
        ]
    }

    fn item_update(item_id: &str, status: StepStatus, session_id: Option<&str>) -> ItemUpdate {
        ItemUpdate {
            item_id: item_id.to_string(),
            status,
            session_id: session_id.map(str::to_string),
            deliverable: None,
            failure: None,
            taken_over: false,
            retried: false,
            worktree: None,
            merge: None,
            conflict: None,
            diff: DiffUpdate::default(),
        }
    }

    #[test]
    fn a_workflow_read_while_the_engine_writes_never_mixes_a_step_with_the_items_of_another_write()
    {
        let temp = tempfile::TempDir::new().unwrap();
        let path = temp.path().join("archive.db");
        let mut conn = open(&path).unwrap();
        let project = add_project(&conn, "/work/app");
        let id = create_workflow(
            &mut conn,
            &new_workflow(project, "run", &["tickets", "implement"]),
            "2026-09-20T09:00:00Z".parse().unwrap(),
        )
        .unwrap();
        let now: DateTime<Utc> = "2026-09-20T09:01:00Z".parse().unwrap();
        let mut done = step_update(id, "tickets", StepStatus::Done, None);
        done.freeze = vec![ItemsToFreeze {
            step_id: "implement".to_string(),
            items: frozen_items(),
        }];
        update_workflow_step(&mut conn, &done, now).unwrap();

        // The engine moves the item and the repeated step together, in one
        // write each time, as `Manager::set_status` does.
        let writer = std::thread::spawn(move || {
            for turn in 0..2000 {
                let status = if turn % 2 == 0 {
                    StepStatus::Running
                } else {
                    StepStatus::Waiting
                };
                let mut update = step_update(id, "implement", status, None);
                update.item = Some(item_update("t1", status, None));
                update_workflow_step(&mut conn, &update, now).unwrap();
            }
        });
        let reader = open_read_only(&path).unwrap();
        while !writer.is_finished() {
            let workflow = read_workflow(&reader, id).unwrap().unwrap();
            let step = &workflow.steps[1];
            if let Some(item) = step.items.iter().find(|item| item.item_id == "t1")
                && item.status != StepStatus::Pending
            {
                assert_eq!(step.status, item.status, "a torn read of the Workflow");
            }
        }
        writer.join().unwrap();
    }

    #[test]
    fn a_step_becoming_done_freezes_its_items_in_the_same_write_and_item_changes_move_the_repeated_step()
     {
        let mut conn = in_memory_archive();
        let project = add_project(&conn, "/work/app");
        let id = create_workflow(
            &mut conn,
            &new_workflow(project, "run", &["tickets", "implement"]),
            "2026-09-20T09:00:00Z".parse().unwrap(),
        )
        .unwrap();
        let at = |text: &str| -> DateTime<Utc> { text.parse().unwrap() };

        let mut done = step_update(id, "tickets", StepStatus::Done, Some("s0"));
        done.freeze = vec![ItemsToFreeze {
            step_id: "implement".to_string(),
            items: frozen_items(),
        }];
        update_workflow_step(&mut conn, &done, at("2026-09-20T09:01:00Z")).unwrap();

        let workflow = read_workflow(&conn, id).unwrap().unwrap();
        assert_eq!(workflow.steps[0].items, Vec::new());
        let items = &workflow.steps[1].items;
        assert_eq!(
            items
                .iter()
                .map(|item| (item.item_id.as_str(), item.needs.clone(), item.status))
                .collect::<Vec<_>>(),
            vec![
                ("t1", Vec::new(), StepStatus::Pending),
                ("t2", vec!["t1".to_string()], StepStatus::Pending),
            ]
        );
        assert_eq!(items[1].prompt, "Do the second.\nCarefully.");

        // t1 runs: the step's row says so in the same write.
        let mut running = step_update(id, "implement", StepStatus::Running, None);
        running.item = Some(item_update("t1", StepStatus::Running, Some("i1")));
        update_workflow_step(&mut conn, &running, at("2026-09-20T09:02:00Z")).unwrap();
        // t1 fails with a reason; the step is failed.
        let mut failed = step_update(id, "implement", StepStatus::Failed, None);
        failed.item = Some(ItemUpdate {
            failure: Some("exit code 3".to_string()),
            ..item_update("t1", StepStatus::Failed, None)
        });
        update_workflow_step(&mut conn, &failed, at("2026-09-20T09:03:00Z")).unwrap();

        let workflow = read_workflow(&conn, id).unwrap().unwrap();
        let step = &workflow.steps[1];
        assert_eq!(step.status, StepStatus::Failed);
        assert_eq!(step.session_id, None);
        assert_eq!(step.failure, None);
        assert_eq!(step.started_at, Some(at("2026-09-20T09:02:00Z")));
        assert_eq!(step.ended_at, Some(at("2026-09-20T09:03:00Z")));
        let first = &step.items[0];
        assert_eq!(first.status, StepStatus::Failed);
        assert_eq!(first.session_id.as_deref(), Some("i1"));
        assert_eq!(first.failure.as_deref(), Some("exit code 3"));
        assert_eq!(first.started_at, Some(at("2026-09-20T09:02:00Z")));
        assert_eq!(first.ended_at, Some(at("2026-09-20T09:03:00Z")));
        assert_eq!(step.items[1].started_at, None);
        // The item's session names the step and the item; the step's own
        // has no item.
        let linked = session_workflow(&conn, "claude-code", "i1")
            .unwrap()
            .unwrap();
        assert_eq!(
            (linked.step_id.as_str(), linked.item_id.as_deref()),
            ("implement", Some("t1"))
        );
        let linked = session_workflow(&conn, "claude-code", "s0")
            .unwrap()
            .unwrap();
        assert_eq!(
            (linked.step_id.as_str(), linked.item_id.as_deref()),
            ("tickets", None)
        );
    }

    #[test]
    fn an_item_that_does_not_exist_rolls_the_whole_update_back() {
        let mut conn = in_memory_archive();
        let project = add_project(&conn, "/work/app");
        let id = create_workflow(
            &mut conn,
            &new_workflow(project, "run", &["implement"]),
            "2026-09-20T09:00:00Z".parse().unwrap(),
        )
        .unwrap();
        let mut update = step_update(id, "implement", StepStatus::Running, None);
        update.item = Some(item_update("ghost", StepStatus::Running, Some("i1")));

        let error =
            update_workflow_step(&mut conn, &update, "2026-09-20T09:01:00Z".parse().unwrap())
                .unwrap_err();

        assert!(format!("{error:#}").contains("ghost"), "{error:#}");
        let workflow = read_workflow(&conn, id).unwrap().unwrap();
        assert_eq!(workflow.steps[0].status, StepStatus::Pending);
        assert!(workflow_session_rows(&conn).is_empty());
    }

    #[test]
    fn earlier_sessions_of_a_step_and_of_an_item_are_read_oldest_first_with_what_replaced_them() {
        let mut conn = in_memory_archive();
        let project = add_project(&conn, "/work/app");
        let id = create_workflow(
            &mut conn,
            &new_workflow(project, "run", &["tickets", "implement"]),
            "2026-09-20T09:00:00Z".parse().unwrap(),
        )
        .unwrap();
        let mut done = step_update(id, "tickets", StepStatus::Done, None);
        done.freeze = vec![ItemsToFreeze {
            step_id: "implement".to_string(),
            items: frozen_items(),
        }];
        update_workflow_step(&mut conn, &done, "2026-09-20T09:01:00Z".parse().unwrap()).unwrap();
        for (step, item, session, replaced_by, failure) in [
            ("tickets", None, "old-1", "retry", Some("exit code 3")),
            ("tickets", None, "old-2", "resume", None),
            ("tickets", None, "current", "", None),
            ("implement", Some("t1"), "item-old", "retry", Some("killed")),
            ("implement", Some("t2"), "other-item", "resume", None),
        ] {
            let replaced = !replaced_by.is_empty();
            conn.execute(
                "INSERT INTO workflow_sessions
                     (workflow_id, step_id, item_id, source, session_id, started_at,
                      replaced_at, replaced_by, failure)
                 VALUES (?1, ?2, ?3, 'omp', ?4, '2026-09-20T09:02:00Z', ?5, ?6, ?7)",
                params![
                    id,
                    step,
                    item,
                    session,
                    replaced.then_some("2026-09-20T09:03:00Z"),
                    replaced.then_some(replaced_by),
                    failure
                ],
            )
            .unwrap();
        }

        let workflow = read_workflow(&conn, id).unwrap().unwrap();

        let tickets = &workflow.steps[0];
        assert_eq!(tickets.session_id.as_deref(), Some("current"));
        assert_eq!(
            tickets
                .earlier_sessions
                .iter()
                .map(|earlier| {
                    (
                        earlier.session_id.as_str(),
                        earlier.replaced_by.as_str(),
                        earlier.failure.as_deref(),
                    )
                })
                .collect::<Vec<_>>(),
            vec![
                ("old-1", "retry", Some("exit code 3")),
                ("old-2", "resume", None)
            ]
        );
        assert_eq!(
            tickets.earlier_sessions[0].replaced_at,
            "2026-09-20T09:03:00Z".parse::<DateTime<Utc>>().unwrap()
        );
        let implement = &workflow.steps[1];
        assert_eq!(implement.earlier_sessions, Vec::new());
        assert_eq!(implement.items[0].session_id, None);
        assert_eq!(implement.items[0].earlier_sessions.len(), 1);
        assert_eq!(
            implement.items[0].earlier_sessions[0].session_id,
            "item-old"
        );
        assert_eq!(
            implement.items[1].earlier_sessions[0].session_id,
            "other-item"
        );
    }

    // --- Schema v11 (spec #214, ADR 0017 and 0018): the derived `llm_calls`
    // table and the user data `model_prices`.

    fn row_count(conn: &Connection, table: &str) -> i64 {
        conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
            row.get(0)
        })
        .unwrap()
    }

    /// `(model, input, output, cache read, cache write, recorded total,
    /// recorded input cost)` of the main agent's calls of `session_id`, in
    /// call order.
    #[allow(clippy::type_complexity)]
    fn main_agent_call_rows(
        conn: &Connection,
        session_id: &str,
    ) -> Vec<(Option<String>, i64, i64, i64, i64, Option<f64>, Option<f64>)> {
        let mut stmt = conn
            .prepare(
                "SELECT c.model, c.usage_input, c.usage_output, c.usage_cache_read,
                        c.usage_cache_write, c.recorded_cost, c.recorded_cost_input
                 FROM llm_calls c
                 JOIN agents a ON a.source = c.source AND a.session_id = c.session_id
                              AND a.id = c.agent_id
                 WHERE c.session_id = ?1 AND a.parent_id IS NULL
                 ORDER BY c.position",
            )
            .unwrap();
        stmt.query_map(params![session_id], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
                row.get(6)?,
            ))
        })
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
    }

    const MODEL_SWITCH_SESSION: &str = "01a0d9c1-0000-7000-8000-000000000001";

    #[test]
    fn opening_a_v10_archive_builds_llm_calls_for_every_session_even_when_its_files_are_gone() {
        let temp = tempfile::TempDir::new().unwrap();
        let omp_root = temp.path().join("omp");
        let claude_root = temp.path().join("claude");
        copy_dir_recursive(&fixture_root("calls/omp/sessions"), &omp_root);
        copy_dir_recursive(&fixture_root("calls/claude-code/projects"), &claude_root);
        let path = temp.path().join("archive.db");
        {
            let mut conn = open(&path).unwrap();
            index_source(&mut conn, &OmpAdapter, &omp_root).unwrap();
            index_source(&mut conn, &ClaudeCodeAdapter, &claude_root).unwrap();
            // An Archive as v10 left it: no per-call rows, no Price history,
            // no tool call ends, no Status history.
            conn.execute_batch(
                "DROP TABLE IF EXISTS llm_calls;
                 DROP TABLE IF EXISTS model_prices;
                 DROP TABLE IF EXISTS workflow_unit_states;
                 ALTER TABLE tool_calls DROP COLUMN ended_at;
                 ALTER TABLE workflows DROP COLUMN cancelled_at;
                 ALTER TABLE workflow_steps DROP COLUMN warning;
                 ALTER TABLE workflow_items DROP COLUMN warning;
                 ALTER TABLE workflow_items DROP COLUMN conflict_commit;
                 ALTER TABLE workflow_items DROP COLUMN conflict_files;
                 ALTER TABLE workflows DROP COLUMN inputs;
                 ALTER TABLE workflows DROP COLUMN start_ref;
                 ALTER TABLE workflows DROP COLUMN start_commit;
                 ALTER TABLE workflows DROP COLUMN worktree_cleanup;
                 ALTER TABLE workflows DROP COLUMN includes;
                 DROP TABLE IF EXISTS subscription_sources;
                 ALTER TABLE workflows DROP COLUMN firing_id;
                 DROP TABLE IF EXISTS trigger_armings;
                 DROP TABLE IF EXISTS trigger_texts;
                 DROP TABLE IF EXISTS trigger_consumed_keys;
                 DROP TABLE IF EXISTS trigger_pending;
                 DROP TABLE IF EXISTS trigger_firings;
                 DROP TABLE IF EXISTS trigger_check_failures;
                 DROP TABLE IF EXISTS trigger_missed;
                 DROP TABLE IF EXISTS trigger_pause;
                 DROP TABLE IF EXISTS trigger_check_sessions;
                 PRAGMA user_version = 10;",
            )
            .unwrap();
        }
        // The sessions' files are gone: only the raw layer remembers them.
        fs::remove_dir_all(&omp_root).unwrap();
        fs::remove_dir_all(&claude_root).unwrap();
        let kept = [
            "raw_sessions",
            "raw_files",
            "raw_lines",
            "sessions",
            "agents",
            "tool_calls",
            "session_projects",
            "projects",
        ];
        let before: Vec<i64> = {
            let conn = Connection::open(&path).unwrap();
            kept.iter().map(|table| row_count(&conn, table)).collect()
        };
        assert!(before.iter().all(|count| *count > 0), "{before:?}");

        let conn = open(&path).unwrap();

        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        let after: Vec<i64> = kept.iter().map(|table| row_count(&conn, table)).collect();
        assert_eq!(after, before);
        let from_agents: i64 = conn
            .query_row("SELECT SUM(llm_calls) FROM agents", [], |row| row.get(0))
            .unwrap();
        assert_eq!(row_count(&conn, "llm_calls"), from_agents);
        // The model-switch session: three calls, two models, the recorded
        // cost of each one (values of the fixture file).
        assert_eq!(
            main_agent_call_rows(&conn, MODEL_SWITCH_SESSION),
            vec![
                (
                    Some("claude-opus-5-5".to_string()),
                    10,
                    60,
                    0,
                    2000,
                    Some(0.01405),
                    Some(5e-05)
                ),
                (
                    Some("claude-opus-5-5".to_string()),
                    12,
                    30,
                    2010,
                    0,
                    Some(0.00181),
                    Some(6e-05)
                ),
                (
                    Some("claude-sonnet-5".to_string()),
                    15,
                    90,
                    2100,
                    500,
                    Some(0.003925),
                    Some(4.5e-05)
                ),
            ]
        );
    }

    #[test]
    fn indexing_replaces_a_sessions_llm_calls_rows() {
        let temp = tempfile::TempDir::new().unwrap();
        let omp_root = temp.path().join("omp");
        copy_dir_recursive(&fixture_root("calls/omp/sessions"), &omp_root);
        let mut conn = in_memory_archive();
        index_source(&mut conn, &OmpAdapter, &omp_root).unwrap();
        let calls_before = row_count(&conn, "llm_calls");
        assert!(calls_before > 0);

        // Appending a line to the file re-indexes the session: its rows are
        // replaced, not added to.
        let main = omp_root.join("-Users-demo-code-calls-app").join(format!(
            "2026-10-01T09-00-00-000Z_{MODEL_SWITCH_SESSION}.jsonl"
        ));
        let mut content = fs::read_to_string(&main).unwrap();
        content.push_str(r#"{"type":"message","id":"a4","parentId":"a3","timestamp":"2026-10-01T09:01:00.000Z","message":{"role":"assistant","content":[{"type":"text","text":"Done."}],"api":"anthropic-messages","provider":"anthropic","model":"claude-sonnet-5","usage":{"input":1,"output":2,"cacheRead":3,"cacheWrite":4,"totalTokens":10},"stopReason":"stop"}}"#);
        content.push('\n');
        fs::write(&main, content).unwrap();
        index_source(&mut conn, &OmpAdapter, &omp_root).unwrap();

        assert_eq!(row_count(&conn, "llm_calls"), calls_before + 1);
        let rows = main_agent_call_rows(&conn, MODEL_SWITCH_SESSION);
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[3].1, 1);
        assert_eq!(rows[3].5, None);
    }

    #[test]
    fn a_sessions_agent_calls_come_main_agent_first_whatever_the_agent_ids() {
        let conn = in_memory_archive();
        insert_session(&conn, "claude-code", "s1", None, None);
        // The subagent's id sorts before the main agent's: the agents still
        // come in the order they were archived.
        for (position, id, input) in [(0, "f0-main", 100), (1, "a1-sub", 7)] {
            conn.execute(
                "INSERT INTO agents (
                     source, session_id, position, id, llm_calls, usage_input, usage_output,
                     usage_cache_read, usage_cache_write
                 ) VALUES ('claude-code', 's1', ?1, ?2, 1, ?3, 0, 0, 0)",
                params![position, id, input],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO llm_calls (
                     source, session_id, agent_id, position, usage_input, usage_output,
                     usage_cache_read, usage_cache_write
                 ) VALUES ('claude-code', 's1', ?1, 0, ?2, 0, 0, 0)",
                params![id, input],
            )
            .unwrap();
        }

        let agents = read_session_agent_calls(&conn, "claude-code", "s1").unwrap();

        let inputs: Vec<u64> = agents.iter().map(|calls| calls[0].usage.input).collect();
        assert_eq!(inputs, vec![100, 7]);
    }

    const TWO_MODELS: &str = r#"{
        "model-a": {"input_cost_per_token": 0.000003, "output_cost_per_token": 0.000015,
                    "cache_read_input_token_cost": 3e-7, "cache_creation_input_token_cost": 0.00000375,
                    "max_input_tokens": 200000},
        "anthropic/model-b": {"input_cost_per_token": 0.000001, "output_cost_per_token": 0.000005}
    }"#;

    fn table(json: &str) -> PriceTable {
        PriceTable::from_litellm_json(json).unwrap()
    }

    /// `(valid_from, input cost, max_input_tokens)` of `model`'s rows, oldest
    /// first.
    fn price_rows(conn: &Connection, model: &str) -> Vec<(String, f64, Option<i64>)> {
        let mut stmt = conn
            .prepare(
                "SELECT valid_from, input_cost, max_input_tokens FROM model_prices
                 WHERE model = ?1 ORDER BY valid_from",
            )
            .unwrap();
        stmt.query_map(params![model], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
    }

    #[test]
    fn recording_a_price_table_adds_one_row_per_model_and_stores_every_price() {
        let mut conn = in_memory_archive();

        let added =
            record_model_prices(&mut conn, &table(TWO_MODELS), at("2026-10-01T09:00:00Z")).unwrap();

        assert_eq!(added, 2);
        assert_eq!(row_count(&conn, "model_prices"), 2);
        let row: (f64, f64, f64, f64, Option<i64>) = conn
            .query_row(
                "SELECT input_cost, output_cost, cache_read_cost, cache_write_cost, max_input_tokens
                 FROM model_prices WHERE model = 'model-a'",
                [],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(row, (0.000003, 0.000015, 3e-7, 0.00000375, Some(200000)));
        // A model with no window stores none; its key is LiteLLM's own.
        assert_eq!(
            price_rows(&conn, "anthropic/model-b")[0].2,
            None,
            "no Context window"
        );
    }

    #[test]
    fn recording_the_same_table_twice_adds_nothing() {
        let mut conn = in_memory_archive();
        record_model_prices(&mut conn, &table(TWO_MODELS), at("2026-10-01T09:00:00Z")).unwrap();

        let added =
            record_model_prices(&mut conn, &table(TWO_MODELS), at("2026-10-08T09:00:00Z")).unwrap();

        assert_eq!(added, 0);
        assert_eq!(row_count(&conn, "model_prices"), 2);
    }

    #[test]
    fn a_changed_price_or_window_adds_one_row_for_that_model_only() {
        let mut conn = in_memory_archive();
        record_model_prices(&mut conn, &table(TWO_MODELS), at("2026-10-01T09:00:00Z")).unwrap();
        let cheaper = TWO_MODELS.replace("0.000003,", "0.000002,");
        let added =
            record_model_prices(&mut conn, &table(&cheaper), at("2026-10-08T09:00:00Z")).unwrap();
        assert_eq!(added, 1);
        let bigger_window = cheaper.replace("200000", "1000000");
        let added = record_model_prices(
            &mut conn,
            &table(&bigger_window),
            at("2026-10-15T09:00:00Z"),
        )
        .unwrap();
        assert_eq!(added, 1);

        let rows = price_rows(&conn, "model-a");
        assert_eq!(
            rows.iter().map(|row| row.1).collect::<Vec<_>>(),
            vec![0.000003, 0.000002, 0.000002]
        );
        assert_eq!(
            rows.iter().map(|row| row.2).collect::<Vec<_>>(),
            vec![Some(200000), Some(200000), Some(1000000)]
        );
        assert_eq!(price_rows(&conn, "anthropic/model-b").len(), 1);
    }

    #[test]
    fn the_price_history_read_back_gives_each_date_its_version_of_every_price() {
        let mut conn = in_memory_archive();
        record_model_prices(&mut conn, &table(TWO_MODELS), at("2026-10-01T09:00:00Z")).unwrap();
        let cheaper = TWO_MODELS.replace("0.000003,", "0.000002,");
        record_model_prices(&mut conn, &table(&cheaper), at("2026-10-08T09:00:00Z")).unwrap();

        let history = load_price_history(&conn).unwrap();

        let first = ModelPrice {
            input: 0.000003,
            output: 0.000015,
            cache_read: 3e-7,
            cache_write: 0.00000375,
            max_input_tokens: Some(200000),
        };
        let second = ModelPrice {
            input: 0.000002,
            ..first
        };
        for (when, expected) in [
            (Some("2026-09-01T00:00:00Z"), first),
            (Some("2026-10-05T00:00:00Z"), first),
            (Some("2026-10-09T00:00:00Z"), second),
            (None, second),
        ] {
            assert_eq!(
                history.price_at("model-a", None, when.map(at)),
                Some(expected),
                "{when:?}"
            );
        }
        assert_eq!(
            history.context_window_at("model-a", None, None),
            Some(200000)
        );
        // A key with a provider prefix is found through the call's provider.
        assert!(
            history
                .price_at("model-b", Some("anthropic"), None)
                .is_some()
        );
    }

    #[test]
    fn a_table_that_is_not_newer_than_the_newest_row_adds_nothing_even_when_prices_differ() {
        let mut conn = in_memory_archive();
        record_model_prices(&mut conn, &table(TWO_MODELS), at("2026-10-08T09:00:00Z")).unwrap();
        let cheaper = TWO_MODELS.replace("0.000003,", "0.000002,");

        // Older than the newest row, then the very same instant.
        for valid_from in ["2026-10-01T09:00:00Z", "2026-10-08T09:00:00Z"] {
            let added = record_model_prices(&mut conn, &table(&cheaper), at(valid_from)).unwrap();
            assert_eq!(added, 0, "{valid_from}");
        }

        assert_eq!(row_count(&conn, "model_prices"), 2);
        assert_eq!(price_rows(&conn, "model-a")[0].1, 0.000003);
    }

    #[test]
    fn a_model_that_vanishes_from_the_table_keeps_its_last_row_and_a_returning_one_adds_a_row() {
        let mut conn = in_memory_archive();
        record_model_prices(&mut conn, &table(TWO_MODELS), at("2026-10-01T09:00:00Z")).unwrap();
        let only_a = r#"{"model-a": {"input_cost_per_token": 0.000003,
            "output_cost_per_token": 0.000015, "cache_read_input_token_cost": 3e-7,
            "cache_creation_input_token_cost": 0.00000375, "max_input_tokens": 200000}}"#;

        let added =
            record_model_prices(&mut conn, &table(only_a), at("2026-10-08T09:00:00Z")).unwrap();
        assert_eq!(added, 0);
        assert_eq!(price_rows(&conn, "anthropic/model-b").len(), 1);

        // It comes back at another price: a new version, the old one kept.
        let dearer_b = TWO_MODELS.replace("0.000001,", "0.000002,");
        let added =
            record_model_prices(&mut conn, &table(&dearer_b), at("2026-10-15T09:00:00Z")).unwrap();
        assert_eq!(added, 1);
        assert_eq!(price_rows(&conn, "anthropic/model-b").len(), 2);
    }

    #[test]
    fn the_price_history_survives_a_reindex_and_a_rebuild_of_the_derived_rows() {
        let temp = tempfile::TempDir::new().unwrap();
        let omp_root = temp.path().join("omp");
        copy_dir_recursive(&fixture_root("calls/omp/sessions"), &omp_root);
        let mut conn = in_memory_archive();
        record_model_prices(&mut conn, &table(TWO_MODELS), at("2026-10-01T09:00:00Z")).unwrap();

        index_source(&mut conn, &OmpAdapter, &omp_root).unwrap();
        let main = omp_root.join("-Users-demo-code-calls-app").join(format!(
            "2026-10-01T09-00-00-000Z_{MODEL_SWITCH_SESSION}.jsonl"
        ));
        let mut content = fs::read_to_string(&main).unwrap();
        content.push('\n');
        fs::write(&main, content).unwrap();
        let (_, changes) = index_source(&mut conn, &OmpAdapter, &omp_root).unwrap();
        assert_eq!(changes.len(), 1, "the session was re-indexed");
        let tx = conn.transaction().unwrap();
        rebuild_all_derived(&tx).unwrap();
        tx.commit().unwrap();

        assert_eq!(row_count(&conn, "model_prices"), 2);
        assert_eq!(price_rows(&conn, "model-a").len(), 1);
    }

    // --- Schema v12 (spec #214, ADR 0019): `tool_calls`
    // gains `ended_at`, every session's derived rows are rebuilt from its
    // raw layer, and the user-data table `workflow_unit_states` appears.

    #[test]
    fn opening_the_previous_archive_fills_tool_call_ends_and_adds_an_empty_unit_state_table() {
        let temp = tempfile::TempDir::new().unwrap();
        let path = temp.path().join("archive.db");
        let main = fixture_root(
            "calls/claude-code/projects/-Users-demo-code-calls-app/ca110003-0000-4000-8000-000000000003.jsonl",
        );
        let session_id = "ca110003-0000-4000-8000-000000000003";
        {
            let mut conn = Connection::open(&path).unwrap();
            for sql in &MIGRATIONS[..11] {
                conn.execute_batch(sql).unwrap();
            }
            // The raw layer only, as an Archive whose files are gone has it.
            let tx = conn.transaction().unwrap();
            tx.execute(
                "INSERT INTO raw_sessions (source, session_id, main_file_path)
                 VALUES ('claude-code', ?1, ?2)",
                params![session_id, main.to_string_lossy()],
            )
            .unwrap();
            let read = ClaudeCodeAdapter
                .read_session(main.parent().unwrap(), &main.to_string_lossy())
                .unwrap();
            for file in &read.files {
                write_raw_file(
                    &tx,
                    "claude-code",
                    session_id,
                    &file.relative_path,
                    &file.content,
                    file.fingerprint,
                    file.kind,
                )
                .unwrap();
            }
            tx.commit().unwrap();
            conn.execute(
                "INSERT INTO projects (root, declared, hidden) VALUES ('/work/app', 1, 0)",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO workflows (id, project_id, template_name, template_text, name, cwd, started_at)
                 VALUES (1, 1, 'feature', 'version: 1\nsteps: []\n', 'my run', '/work/app', '2026-09-21T09:00:00Z')",
                [],
            )
            .unwrap();
            conn.pragma_update(None, "user_version", 11).unwrap();
        }

        let conn = open(&path).unwrap();

        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        let mut stmt = conn
            .prepare(
                "SELECT tool_call_id, ended_at FROM tool_calls WHERE session_id = ?1
                 ORDER BY tool_call_id",
            )
            .unwrap();
        let ends: Vec<(String, Option<DateTime<Utc>>)> = stmt
            .query_map([session_id], |row| {
                let ended: Option<String> = row.get(1)?;
                Ok((
                    row.get(0)?,
                    ended.map(|text| text.parse::<DateTime<Utc>>().unwrap()),
                ))
            })
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        let end = |text: &str| Some(text.parse::<DateTime<Utc>>().unwrap());
        assert_eq!(
            ends,
            vec![
                ("toolu_ls1".to_string(), end("2026-10-01T11:00:12Z")),
                ("toolu_ls2".to_string(), end("2026-10-01T14:00:25Z")),
                ("toolu_task1".to_string(), end("2026-10-01T11:00:40Z")),
                ("toolu_task2".to_string(), end("2026-10-01T14:01:00Z")),
            ]
        );
        // The Workflow is kept and has no Status history.
        assert_eq!(read_workflow(&conn, 1).unwrap().unwrap().name, "my run");
        let states: i64 = conn
            .query_row("SELECT COUNT(*) FROM workflow_unit_states", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(states, 0);
    }

    // --- Schema v13 (spec #238, ADR 0021): `workflows` gains the nullable
    // `cancelled_at`.

    #[test]
    fn opening_the_previous_archive_adds_a_null_cancellation_date_and_keeps_every_workflow() {
        let temp = tempfile::TempDir::new().unwrap();
        let path = temp.path().join("archive.db");
        {
            let conn = Connection::open(&path).unwrap();
            for sql in &MIGRATIONS[..12] {
                conn.execute_batch(sql).unwrap();
            }
            conn.execute(
                "INSERT INTO projects (root, declared, hidden) VALUES ('/work/app', 1, 0)",
                [],
            )
            .unwrap();
            conn.execute_batch(
                "INSERT INTO workflows (id, project_id, template_name, template_text, name, cwd, started_at)
                 VALUES (1, 1, 'feature', 'version: 1\nsteps: []\n', 'running one', '/work/app', '2026-09-21T09:00:00Z');
                 INSERT INTO workflows (id, project_id, template_name, template_text, name, cwd, started_at, ended_at, stop_reason)
                 VALUES (2, 1, 'feature', 'version: 1\nsteps: []\n', 'stopped one', '/work/app', '2026-09-21T10:00:00Z', '2026-09-21T10:30:00Z', 'user');",
            )
            .unwrap();
            conn.pragma_update(None, "user_version", 12).unwrap();
        }

        let conn = open(&path).unwrap();

        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        let in_progress = read_workflow(&conn, 1).unwrap().unwrap();
        assert_eq!(in_progress.name, "running one");
        assert_eq!(in_progress.stop_reason, None);
        assert_eq!(in_progress.ended_at, None);
        assert_eq!(in_progress.cancelled_at, None);
        let stopped = read_workflow(&conn, 2).unwrap().unwrap();
        assert_eq!(stopped.name, "stopped one");
        assert_eq!(stopped.stop_reason, Some(StopReason::User));
        assert_eq!(
            stopped.ended_at,
            Some("2026-09-21T10:30:00Z".parse::<DateTime<Utc>>().unwrap())
        );
        assert_eq!(stopped.cancelled_at, None);
    }

    // --- Schema v14 (spec #270, ticket #272): `workflow_steps` and
    // `workflow_items` gain the nullable `warning`.

    #[test]
    fn opening_the_previous_archive_adds_a_null_warning_to_steps_and_items_and_keeps_every_row() {
        let temp = tempfile::TempDir::new().unwrap();
        let path = temp.path().join("archive.db");
        {
            let conn = Connection::open(&path).unwrap();
            for sql in &MIGRATIONS[..13] {
                conn.execute_batch(sql).unwrap();
            }
            conn.execute(
                "INSERT INTO projects (root, declared, hidden) VALUES ('/work/app', 1, 0)",
                [],
            )
            .unwrap();
            conn.execute_batch(
                "INSERT INTO workflows (id, project_id, template_name, template_text, name, cwd, started_at)
                 VALUES (1, 1, 'feature', 'version: 1\nsteps: []\n', 'a run', '/work/app', '2026-09-21T09:00:00Z');
                 INSERT INTO workflow_steps (workflow_id, step_id, source, status, deliverable)
                 VALUES (1, 'plan', 'omp', 'done', 'the plan');
                 INSERT INTO workflow_steps (workflow_id, step_id, source, status)
                 VALUES (1, 'build', 'omp', 'running');
                 INSERT INTO workflow_items (workflow_id, step_id, item_id, position, needs, prompt, status)
                 VALUES (1, 'build', 't1', 0, '[]', 'Do the first.', 'running');",
            )
            .unwrap();
            conn.pragma_update(None, "user_version", 13).unwrap();
        }

        let conn = open(&path).unwrap();

        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        let stored = read_workflow(&conn, 1).unwrap().unwrap();
        let [plan, build] = &stored.steps[..] else {
            panic!("two steps");
        };
        assert_eq!(plan.status, StepStatus::Done);
        assert_eq!(plan.deliverable.as_deref(), Some("the plan"));
        assert_eq!(plan.warning, None);
        assert_eq!(build.status, StepStatus::Running);
        assert_eq!(build.warning, None);
        let [item] = &build.items[..] else {
            panic!("one item");
        };
        assert_eq!(item.prompt, "Do the first.");
        assert_eq!(item.warning, None);
    }

    #[test]
    fn a_written_warning_is_read_back_on_a_step_and_an_item_and_only_a_new_autonomous_run_clears_it()
     {
        let mut conn = in_memory_archive();
        let project = add_project(&conn, "/work/app");
        let id = create_workflow(
            &mut conn,
            &new_workflow(project, "run", &["tickets", "implement"]),
            "2026-09-20T09:00:00Z".parse().unwrap(),
        )
        .unwrap();
        let at = |text: &str| -> DateTime<Utc> { text.parse().unwrap() };
        let warning_of_step = |conn: &Connection, step: usize| {
            read_workflow(conn, id).unwrap().unwrap().steps[step]
                .warning
                .clone()
        };
        let warning_of_item = |conn: &Connection| {
            read_workflow(conn, id).unwrap().unwrap().steps[1].items[0]
                .warning
                .clone()
        };

        // A step: written, kept by a change that starts no autonomous run
        // (its gate wait), cleared by the one that does (a refused gate).
        update_workflow_step(
            &mut conn,
            &step_update(id, "tickets", StepStatus::Running, Some("s1")),
            at("2026-09-20T09:01:00Z"),
        )
        .unwrap();
        set_unit_warning(&mut conn, id, "tickets", None, Some("effort ignored")).unwrap();
        assert_eq!(warning_of_step(&conn, 0).as_deref(), Some("effort ignored"));
        update_workflow_step(
            &mut conn,
            &step_update(id, "tickets", StepStatus::Waiting, None),
            at("2026-09-20T09:02:00Z"),
        )
        .unwrap();
        assert_eq!(warning_of_step(&conn, 0).as_deref(), Some("effort ignored"));
        let mut refused = step_update(id, "tickets", StepStatus::Running, None);
        refused.clears_warning = true;
        update_workflow_step(&mut conn, &refused, at("2026-09-20T09:03:00Z")).unwrap();
        assert_eq!(warning_of_step(&conn, 0), None);

        // An item carries its own, and its step's row stays without one.
        let mut done = step_update(id, "tickets", StepStatus::Done, None);
        done.freeze = vec![ItemsToFreeze {
            step_id: "implement".to_string(),
            items: frozen_items(),
        }];
        update_workflow_step(&mut conn, &done, at("2026-09-20T09:04:00Z")).unwrap();
        let mut started = step_update(id, "implement", StepStatus::Running, None);
        started.item = Some(item_update("t1", StepStatus::Running, Some("i1")));
        update_workflow_step(&mut conn, &started, at("2026-09-20T09:05:00Z")).unwrap();
        set_unit_warning(&mut conn, id, "implement", Some("t1"), Some("item warning")).unwrap();
        assert_eq!(warning_of_item(&conn).as_deref(), Some("item warning"));
        assert_eq!(warning_of_step(&conn, 1), None);
        let mut waits = step_update(id, "implement", StepStatus::Waiting, None);
        waits.item = Some(item_update("t1", StepStatus::Waiting, None));
        update_workflow_step(&mut conn, &waits, at("2026-09-20T09:06:00Z")).unwrap();
        assert_eq!(warning_of_item(&conn).as_deref(), Some("item warning"));
        let mut retried = step_update(id, "implement", StepStatus::Running, None);
        retried.item = Some(item_update("t1", StepStatus::Running, Some("i2")));
        retried.clears_warning = true;
        update_workflow_step(&mut conn, &retried, at("2026-09-20T09:07:00Z")).unwrap();
        assert_eq!(warning_of_item(&conn), None);

        // Writing `None` clears, and a unit that does not exist is an error.
        set_unit_warning(&mut conn, id, "implement", Some("t1"), Some("again")).unwrap();
        set_unit_warning(&mut conn, id, "implement", Some("t1"), None).unwrap();
        assert_eq!(warning_of_item(&conn), None);
        assert!(set_unit_warning(&mut conn, id, "implement", Some("t9"), Some("x")).is_err());
        assert!(set_unit_warning(&mut conn, id, "unknown", None, Some("x")).is_err());
    }

    #[test]
    fn a_resume_that_runs_a_unit_again_clears_its_warning_and_one_back_to_a_wait_keeps_it() {
        let mut conn = in_memory_archive();
        let id = stopped_for_resume(&mut conn);
        set_unit_warning(&mut conn, id, "spec", None, Some("ran with the default")).unwrap();
        set_unit_warning(&mut conn, id, "tickets", None, Some("ran with the default")).unwrap();

        resume_workflow(
            &mut conn,
            &ResumeUpdate {
                workflow_id: id,
                units: vec![
                    resumed("spec", StepStatus::Running, true, Some("fresh")),
                    resumed("tickets", StepStatus::Waiting, false, None),
                ],
                repeated: Vec::new(),
                workflow_ends: false,
            },
            "2026-09-20T09:10:00Z".parse().unwrap(),
        )
        .unwrap();

        let stored = read_workflow(&conn, id).unwrap().unwrap();
        assert_eq!(stored.steps[0].warning, None);
        assert_eq!(
            stored.steps[1].warning.as_deref(),
            Some("ran with the default")
        );
    }

    // --- Schema v15 (spec #285, ticket #287, ADR 0028):
    // `workflow_items.conflict_commit` and `conflict_files`.

    #[test]
    fn opening_the_previous_archive_adds_null_conflict_columns_and_keeps_every_item() {
        let temp = tempfile::TempDir::new().unwrap();
        let path = temp.path().join("archive.db");
        {
            let conn = Connection::open(&path).unwrap();
            for sql in &MIGRATIONS[..14] {
                conn.execute_batch(sql).unwrap();
            }
            conn.execute(
                "INSERT INTO projects (root, declared, hidden) VALUES ('/work/app', 1, 0)",
                [],
            )
            .unwrap();
            conn.execute_batch(
                "INSERT INTO workflows (id, project_id, template_name, template_text, name, cwd, started_at)
                 VALUES (1, 1, 'feature', 'version: 1\nsteps: []\n', 'a run', '/work/app', '2026-09-21T09:00:00Z');
                 INSERT INTO workflow_steps (workflow_id, step_id, source, status)
                 VALUES (1, 'build', 'omp', 'running');
                 INSERT INTO workflow_items (workflow_id, step_id, item_id, position, needs, prompt, status, warning)
                 VALUES (1, 'build', 't1', 0, '[]', 'Do the first.', 'done', 'a warning');
                 INSERT INTO workflow_items (workflow_id, step_id, item_id, position, needs, prompt, status)
                 VALUES (1, 'build', 't2', 1, '[\"t1\"]', 'Do the second.', 'running');",
            )
            .unwrap();
            conn.pragma_update(None, "user_version", 14).unwrap();
        }

        let conn = open(&path).unwrap();

        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        let stored = read_workflow(&conn, 1).unwrap().unwrap();
        let [build] = &stored.steps[..] else {
            panic!("one step");
        };
        let [t1, t2] = &build.items[..] else {
            panic!("two items");
        };
        assert_eq!(t1.status, StepStatus::Done);
        assert_eq!(t1.warning.as_deref(), Some("a warning"));
        assert_eq!(t1.conflict, None);
        assert_eq!(t2.prompt, "Do the second.");
        assert_eq!(t2.conflict, None);
    }

    // --- Schema v16 (spec #314, ticket #320, ADR 0031): `workflows.inputs`.

    #[test]
    fn opening_the_previous_archive_adds_a_null_inputs_column_and_keeps_every_workflow() {
        let temp = tempfile::TempDir::new().unwrap();
        let path = temp.path().join("archive.db");
        {
            let conn = Connection::open(&path).unwrap();
            for sql in &MIGRATIONS[..15] {
                conn.execute_batch(sql).unwrap();
            }
            conn.execute(
                "INSERT INTO projects (root, declared, hidden) VALUES ('/work/app', 1, 0)",
                [],
            )
            .unwrap();
            conn.execute_batch(
                "INSERT INTO workflows (id, project_id, template_name, template_text, name, cwd, started_at)
                 VALUES (1, 1, 'feature', 'version: 1\nsteps: []\n', 'a run', '/work/app', '2026-09-21T09:00:00Z');
                 INSERT INTO workflow_steps (workflow_id, step_id, source, status, input)
                 VALUES (1, 'build', 'omp', 'running', 'an idea');",
            )
            .unwrap();
            conn.pragma_update(None, "user_version", 15).unwrap();
        }

        let conn = open(&path).unwrap();

        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        let stored = read_workflow(&conn, 1).unwrap().unwrap();
        assert_eq!(stored.name, "a run");
        assert!(stored.workflow_inputs.is_empty());
        assert_eq!(stored.steps[0].input.as_deref(), Some("an idea"));
        let raw: Option<String> = conn
            .query_row("SELECT inputs FROM workflows WHERE id = 1", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(raw, None);
    }

    #[test]
    fn the_workflow_inputs_written_at_creation_are_read_back_verbatim_and_none_stay_null() {
        let mut conn = in_memory_archive();
        let project = add_project(&conn, "/work/app");
        let text = "  Add a dark mode\n\"quoted\" {{branch}}\n";
        let mut with = new_workflow(project, "with", &["spec"]);
        with.workflow_inputs = [
            ("idea".to_string(), text.to_string()),
            ("branch".to_string(), "main".to_string()),
        ]
        .into();
        let without = new_workflow(project, "without", &["spec"]);
        let at = "2026-09-20T09:00:00Z".parse().unwrap();

        let with_id = create_workflow(&mut conn, &with, at).unwrap();
        let without_id = create_workflow(&mut conn, &without, at).unwrap();

        let stored = read_workflow(&conn, with_id).unwrap().unwrap();
        assert_eq!(
            stored.workflow_inputs.get("idea").map(String::as_str),
            Some(text)
        );
        assert_eq!(
            stored.workflow_inputs.get("branch").map(String::as_str),
            Some("main")
        );
        assert_eq!(stored.workflow_inputs.len(), 2);
        let stored = read_workflow(&conn, without_id).unwrap().unwrap();
        assert!(stored.workflow_inputs.is_empty());
        let raw: Option<String> = conn
            .query_row(
                "SELECT inputs FROM workflows WHERE id = ?1",
                [without_id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(raw, None);
    }

    // --- Schema v17 (spec #328, ticket #331, ADR 0032): `workflows.start_ref`
    // and `workflows.start_commit`.

    #[test]
    fn opening_the_previous_archive_adds_null_start_columns_and_keeps_every_workflow() {
        let temp = tempfile::TempDir::new().unwrap();
        let path = temp.path().join("archive.db");
        {
            let conn = Connection::open(&path).unwrap();
            for sql in &MIGRATIONS[..16] {
                conn.execute_batch(sql).unwrap();
            }
            conn.execute(
                "INSERT INTO projects (root, declared, hidden) VALUES ('/work/app', 1, 0)",
                [],
            )
            .unwrap();
            conn.execute_batch(
                "INSERT INTO workflows (id, project_id, template_name, template_text, name, cwd, started_at, inputs)
                 VALUES (1, 1, 'feature', 'version: 1\nsteps: []\n', 'a run', '/work/app', '2026-09-21T09:00:00Z', '{\"idea\":\"x\"}');
                 INSERT INTO workflow_steps (workflow_id, step_id, source, status, input)
                 VALUES (1, 'build', 'omp', 'running', 'an idea');",
            )
            .unwrap();
            conn.pragma_update(None, "user_version", 16).unwrap();
        }

        let conn = open(&path).unwrap();

        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        let stored = read_workflow(&conn, 1).unwrap().unwrap();
        assert_eq!(stored.name, "a run");
        assert_eq!(stored.start, None);
        assert_eq!(
            stored.workflow_inputs.get("idea").map(String::as_str),
            Some("x")
        );
        assert_eq!(stored.steps[0].input.as_deref(), Some("an idea"));
        let raw: (Option<String>, Option<String>) = conn
            .query_row(
                "SELECT start_ref, start_commit FROM workflows WHERE id = 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(raw, (None, None));
    }

    // --- Schema v18 (spec #353, ticket #356, ADR 0037): `subscription_sources`.

    #[test]
    fn opening_a_v17_archive_adds_an_empty_subscription_sources_table_and_keeps_every_row() {
        let temp = tempfile::TempDir::new().unwrap();
        let path = temp.path().join("archive.db");
        {
            let conn = Connection::open(&path).unwrap();
            for sql in &MIGRATIONS[..17] {
                conn.execute_batch(sql).unwrap();
            }
            conn.execute(
                "INSERT INTO projects (root, declared, hidden) VALUES ('/work/app', 1, 0)",
                [],
            )
            .unwrap();
            conn.execute_batch(
                "INSERT INTO workflows (id, project_id, template_name, template_text, name, cwd, started_at, start_ref, start_commit)
                 VALUES (1, 1, 'feature', 'version: 1\nsteps: []\n', 'a run', '/work/app', '2026-09-21T09:00:00Z', 'origin/main', '1a2b3c4');
                 INSERT INTO launched_sessions (source, session_id, requested_model, name, launched_at)
                 VALUES ('opencode', 's1', NULL, 'a name', '2026-09-21T09:00:00Z');",
            )
            .unwrap();
            conn.pragma_update(None, "user_version", 17).unwrap();
        }

        let conn = open(&path).unwrap();

        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        let count = |table: &str| -> i64 {
            conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                row.get(0)
            })
            .unwrap()
        };
        assert_eq!(count("subscription_sources"), 0);
        assert_eq!(count("projects"), 1);
        assert_eq!(count("workflows"), 1);
        assert_eq!(count("launched_sessions"), 1);
    }

    // --- Schema v19 (spec #387, ticket #389, ADR 0042 and 0043): the user
    // data of Triggers.

    const TRIGGER_TABLES: [&str; 9] = [
        "trigger_armings",
        "trigger_texts",
        "trigger_consumed_keys",
        "trigger_pending",
        "trigger_firings",
        "trigger_check_failures",
        "trigger_missed",
        "trigger_pause",
        "trigger_check_sessions",
    ];

    #[test]
    fn opening_a_v18_archive_adds_empty_trigger_tables_and_keeps_every_row() {
        let temp = tempfile::TempDir::new().unwrap();
        let path = temp.path().join("archive.db");
        {
            let conn = Connection::open(&path).unwrap();
            for sql in &MIGRATIONS[..18] {
                conn.execute_batch(sql).unwrap();
            }
            conn.execute(
                "INSERT INTO projects (root, declared, hidden) VALUES ('/work/app', 1, 0)",
                [],
            )
            .unwrap();
            conn.execute_batch(
                "INSERT INTO workflows (id, project_id, template_name, template_text, name, cwd, started_at)
                 VALUES (1, 1, 'feature', 'version: 1\nsteps: []\n', 'a run', '/work/app', '2026-09-21T09:00:00Z');
                 INSERT INTO workflow_steps (workflow_id, step_id, source, status)
                 VALUES (1, 'build', 'omp', 'running');
                 INSERT INTO launched_sessions (source, session_id, requested_model, name, launched_at)
                 VALUES ('opencode', 's1', NULL, 'a name', '2026-09-21T09:00:00Z');
                 INSERT INTO subscription_sources (source, tracked, tracked_at)
                 VALUES ('opencode', 1, '2026-11-02T10:00:00.000Z');",
            )
            .unwrap();
            conn.pragma_update(None, "user_version", 18).unwrap();
        }

        let conn = open(&path).unwrap();

        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        let count = |table: &str| -> i64 {
            conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                row.get(0)
            })
            .unwrap()
        };
        for table in TRIGGER_TABLES {
            assert_eq!(count(table), 0, "{table}");
        }
        assert_eq!(count("projects"), 1);
        assert_eq!(count("workflows"), 1);
        assert_eq!(count("workflow_steps"), 1);
        assert_eq!(count("launched_sessions"), 1);
        assert_eq!(count("subscription_sources"), 1);
        let firing: Option<i64> = conn
            .query_row("SELECT firing_id FROM workflows WHERE id = 1", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(firing, None, "a migrated Workflow has no trigger link");
    }

    // --- Schema v20 (spec #407, ticket #414, ADR 0047): a trigger's Last check
    // is kept with its Arming.

    const LAST_CHECK_COLUMNS: [&str; 8] = [
        "check_started_at",
        "check_in_progress",
        "last_check_started_at",
        "last_check_ended_at",
        "last_check_outcome",
        "last_check_found",
        "last_check_baseline",
        "last_check_workflow_id",
    ];

    fn columns_of(conn: &Connection, table: &str) -> Vec<String> {
        let mut stmt = conn
            .prepare(&format!("SELECT name FROM pragma_table_info('{table}')"))
            .unwrap();
        stmt.query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<Vec<String>>>()
            .unwrap()
    }

    #[test]
    fn a_new_archive_opens_at_v20_with_the_last_check_columns_on_the_armings() {
        let temp = tempfile::TempDir::new().unwrap();

        let conn = open(&temp.path().join("archive.db")).unwrap();

        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        let columns = columns_of(&conn, "trigger_armings");
        for column in LAST_CHECK_COLUMNS {
            assert!(columns.contains(&column.to_string()), "{column}");
        }
    }

    #[test]
    fn opening_a_v19_archive_adds_the_last_check_columns_and_keeps_every_row() {
        let temp = tempfile::TempDir::new().unwrap();
        let path = temp.path().join("archive.db");
        {
            let conn = Connection::open(&path).unwrap();
            for sql in &MIGRATIONS[..19] {
                conn.execute_batch(sql).unwrap();
            }
            conn.execute_batch(
                "INSERT INTO projects (root, declared, hidden) VALUES ('/work/app', 1, 0);
                 INSERT INTO trigger_armings
                    (project_id, name, kind, armed_at, place_cwd, baseline_pending, edge_result)
                 VALUES (1, 'chain', 'command', '2026-11-02T10:00:00.000Z', '/work/app', 0, 'failure');
                 INSERT INTO trigger_texts (project_id, name, position, role, path, text)
                 VALUES (1, 'chain', 0, 'trigger', '.encordia/triggers/chain.yaml', 'version: 1');
                 INSERT INTO trigger_consumed_keys (project_id, name, key, consumed_at)
                 VALUES (1, 'chain', 'k1', '2026-11-02T10:01:00.000Z');
                 INSERT INTO trigger_firings
                    (project_id, name, fired_at, key, found_values, outcome, lapsed, consumed_keys)
                 VALUES (1, 'chain', '2026-11-02T10:01:00.000Z', 'k1', '{}', 'launched', 0, '[\"k1\"]');",
            )
            .unwrap();
            conn.pragma_update(None, "user_version", 19).unwrap();
        }

        let conn = open(&path).unwrap();

        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        let columns = columns_of(&conn, "trigger_armings");
        for column in LAST_CHECK_COLUMNS {
            assert!(columns.contains(&column.to_string()), "{column}");
        }
        let count = |table: &str| -> i64 {
            conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                row.get(0)
            })
            .unwrap()
        };
        assert_eq!(count("trigger_armings"), 1);
        assert_eq!(count("trigger_texts"), 1);
        assert_eq!(count("trigger_consumed_keys"), 1);
        assert_eq!(count("trigger_firings"), 1);
        let (edge_result, started, ended): (Option<String>, Option<String>, Option<String>) = conn
            .query_row(
                "SELECT edge_result, check_started_at, last_check_ended_at FROM trigger_armings",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(
            edge_result.as_deref(),
            Some("failure"),
            "the Arming is untouched"
        );
        assert_eq!((started, ended), (None, None), "no check is known yet");
    }

    // --- Schema v22 (spec #636, ticket #637): `workflows.worktree_cleanup`.

    #[test]
    fn opening_a_v21_archive_adds_worktree_cleanup_and_keeps_every_workflow() {
        let temp = tempfile::TempDir::new().unwrap();
        let path = temp.path().join("archive.db");
        {
            let conn = Connection::open(&path).unwrap();
            for sql in &MIGRATIONS[..21] {
                conn.execute_batch(sql).unwrap();
            }
            conn.execute_batch(
                "INSERT INTO projects (root, declared, hidden) VALUES ('/work/app', 1, 0);
                 INSERT INTO workflows (id, project_id, template_name, template_text, name, cwd, started_at)
                 VALUES (1, 1, 't', 'x', 'flow', '/work/app', '2026-11-02T10:00:00.000Z');",
            )
            .unwrap();
            conn.pragma_update(None, "user_version", 21).unwrap();
        }

        let conn = open(&path).unwrap();

        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        let recorded: Option<String> = conn
            .query_row(
                "SELECT worktree_cleanup FROM workflows WHERE id = 1",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(recorded, None, "a migrated Workflow has no cleanup");
        record_worktree_cleanup(&conn, 1, "kept: 2 uncommitted files").unwrap();
        let stored = read_workflow(&conn, 1).unwrap().unwrap();
        assert_eq!(
            stored.worktree_cleanup.as_deref(),
            Some("kept: 2 uncommitted files")
        );
    }

    // --- Schema v23 (spec #651, ticket #655): `workflows.includes`.

    #[test]
    fn opening_a_v22_archive_adds_includes_and_keeps_every_workflow() {
        let temp = tempfile::TempDir::new().unwrap();
        let path = temp.path().join("archive.db");
        {
            let conn = Connection::open(&path).unwrap();
            for sql in &MIGRATIONS[..22] {
                conn.execute_batch(sql).unwrap();
            }
            conn.execute_batch(
                "INSERT INTO projects (root, declared, hidden) VALUES ('/work/app', 1, 0);
                 INSERT INTO workflows (id, project_id, template_name, template_text, name, cwd, started_at)
                 VALUES (1, 1, 't', 'x', 'flow', '/work/app', '2026-11-02T10:00:00.000Z');",
            )
            .unwrap();
            conn.pragma_update(None, "user_version", 22).unwrap();
        }

        let conn = open(&path).unwrap();

        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        let migrated = read_workflow(&conn, 1).unwrap().unwrap();
        assert_eq!(migrated.name, "flow");
        assert!(
            migrated.includes.is_empty(),
            "a migrated Workflow froze none"
        );
    }

    // --- Schema v24 (spec #651, ticket #658): `trigger_armings.includes`.

    #[test]
    fn opening_a_v23_archive_adds_the_armed_includes_and_keeps_every_arming() {
        let temp = tempfile::TempDir::new().unwrap();
        let path = temp.path().join("archive.db");
        {
            let conn = Connection::open(&path).unwrap();
            for sql in &MIGRATIONS[..23] {
                conn.execute_batch(sql).unwrap();
            }
            conn.execute_batch(
                "INSERT INTO projects (root, declared, hidden) VALUES ('/work/app', 1, 0);
                 INSERT INTO trigger_armings (project_id, name, kind, armed_at, place_cwd, baseline_pending)
                 VALUES (1, 'nightly', 'cron', '2026-11-02T10:00:00.000Z', '/work/app', 0);",
            )
            .unwrap();
            conn.pragma_update(None, "user_version", 23).unwrap();
        }

        let conn = open(&path).unwrap();

        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, 24);
        let arming = crate::trigger_store::read_arming(&conn, 1, "nightly")
            .unwrap()
            .unwrap();
        assert_eq!(arming.kind, "cron");
        assert!(arming.includes.is_empty(), "a migrated Arming froze none");
    }

    #[test]
    fn the_includes_of_a_workflow_are_read_back_as_they_were_frozen() {
        let mut conn = in_memory_archive();
        let project_id = add_project(&conn, "/work/app");
        let mut workflow = new_workflow(project_id, "run", &["build"]);
        workflow.includes.insert(
            "shared".to_string(),
            FrozenInclude {
                repository: "file:///repos/shared".to_string(),
                reference: "main".to_string(),
                commit: "0123456789abcdef0123456789abcdef01234567".to_string(),
                uses: Vec::new(),
            },
        );
        let id = create_workflow(&mut conn, &workflow, Utc::now()).unwrap();

        let stored = read_workflow(&conn, id).unwrap().unwrap();

        assert_eq!(stored.includes, workflow.includes);
        let raw: String = conn
            .query_row(
                "SELECT includes FROM workflows WHERE id = ?1",
                [id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            raw,
            r#"{"shared":{"repository":"file:///repos/shared","ref":"main","commit":"0123456789abcdef0123456789abcdef01234567"}}"#
        );
    }

    #[test]
    fn what_an_include_is_used_for_is_stored_as_a_list_of_uses() {
        let mut conn = in_memory_archive();
        let project_id = add_project(&conn, "/work/app");
        let mut workflow = new_workflow(project_id, "run", &["build"]);
        workflow.includes.insert(
            "shared".to_string(),
            FrozenInclude {
                repository: "file:///repos/shared".to_string(),
                reference: "main".to_string(),
                commit: "0123456789abcdef0123456789abcdef01234567".to_string(),
                uses: vec![IncludeUse::Template, IncludeUse::Trigger],
            },
        );
        let id = create_workflow(&mut conn, &workflow, Utc::now()).unwrap();

        let raw: String = conn
            .query_row(
                "SELECT includes FROM workflows WHERE id = ?1",
                [id],
                |row| row.get(0),
            )
            .unwrap();

        assert_eq!(
            raw,
            r#"{"shared":{"repository":"file:///repos/shared","ref":"main","commit":"0123456789abcdef0123456789abcdef01234567","uses":["template","trigger"]}}"#
        );
        let stored = read_workflow(&conn, id).unwrap().unwrap();
        assert_eq!(stored.includes, workflow.includes);
    }

    // --- Schema v21 (spec #449, ticket #450): the Last check and each Firing
    // say whether they came from a Manual check.

    #[test]
    fn opening_a_v20_archive_adds_the_manual_columns_and_keeps_every_row() {
        let temp = tempfile::TempDir::new().unwrap();
        let path = temp.path().join("archive.db");
        {
            let conn = Connection::open(&path).unwrap();
            for sql in &MIGRATIONS[..20] {
                conn.execute_batch(sql).unwrap();
            }
            conn.execute_batch(
                "INSERT INTO projects (root, declared, hidden) VALUES ('/work/app', 1, 0);
                 INSERT INTO trigger_armings
                    (project_id, name, kind, armed_at, place_cwd, baseline_pending,
                     last_check_started_at, last_check_ended_at, last_check_outcome,
                     last_check_found, last_check_baseline)
                 VALUES (1, 'chain', 'command', '2026-11-02T10:00:00.000Z', '/work/app', 0,
                     '2026-11-02T10:01:00.000Z', '2026-11-02T10:01:01.000Z', 'found', 1, 0);
                 INSERT INTO trigger_firings
                    (project_id, name, fired_at, key, found_values, outcome, lapsed, consumed_keys)
                 VALUES (1, 'chain', '2026-11-02T10:01:00.000Z', 'k1', '{}', 'launched', 0, '[\"k1\"]');",
            )
            .unwrap();
            conn.pragma_update(None, "user_version", 20).unwrap();
        }

        let conn = open(&path).unwrap();

        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        assert!(columns_of(&conn, "trigger_armings").contains(&"last_check_manual".to_string()));
        assert!(columns_of(&conn, "trigger_firings").contains(&"manual".to_string()));
        let armings = crate::trigger_store::read_armings(&conn, 1).unwrap();
        assert_eq!(armings.len(), 1);
        let last_check = armings[0].last_check.as_ref().unwrap();
        assert!(!last_check.manual, "a migrated Last check is not manual");
        let firings = crate::trigger_store::read_firings(&conn, 1, "chain").unwrap();
        assert_eq!(firings.len(), 1);
        assert!(!firings[0].manual, "a migrated Firing is not manual");
    }

    #[test]
    fn indexing_and_rebuilding_the_derived_rows_leave_the_trigger_data_alone() {
        use crate::trigger_store::{
            self as store, ArmedPlace, ArmingText, EdgeResult, FiringOutcome, NewArming, NewFiring,
            Occurrence,
        };
        let temp = tempfile::TempDir::new().unwrap();
        let sessions = temp.path().join("sessions");
        let mut conn = in_memory_archive();
        let project = add_project(&conn, "/work/app");
        let at: DateTime<Utc> = "2026-11-02T10:00:00Z".parse().unwrap();
        let occurrence = Occurrence {
            key: "k1".to_string(),
            subject: Some("pr-1".to_string()),
            values: BTreeMap::from([("pr".to_string(), "1".to_string())]),
        };
        store::arm(
            &mut conn,
            &NewArming {
                project_id: project,
                name: "chain".to_string(),
                kind: "workflow_end".to_string(),
                place: ArmedPlace::Cwd("/work/app".to_string()),
                baseline_pending: true,
                includes: BTreeMap::new(),
                texts: vec![ArmingText {
                    role: "trigger".to_string(),
                    path: ".encordia/triggers/chain.yaml".to_string(),
                    text: "version: 1\n".to_string(),
                }],
            },
            at,
        )
        .unwrap();
        store::set_edge_result(&conn, project, "chain", EdgeResult::Failure).unwrap();
        let armed_at = store::read_arming(&conn, project, "chain")
            .unwrap()
            .unwrap()
            .armed_at;
        store::record_check(
            &conn,
            project,
            "chain",
            armed_at,
            &store::CheckPhase::Start { started_at: at },
        )
        .unwrap();
        store::record_check(
            &conn,
            project,
            "chain",
            armed_at,
            &store::CheckPhase::End {
                last_check: Some(store::LastCheck {
                    started_at: at,
                    ended_at: at,
                    result: encordia_core::trigger::CheckResult::Found { occurrences: 2 },
                    baseline: false,
                    manual: false,
                    workflow_id: Some(3),
                }),
            },
        )
        .unwrap();
        store::record_firing(
            &mut conn,
            &NewFiring {
                project_id: project,
                name: "chain".to_string(),
                occurrence: occurrence.clone(),
                outcome: FiringOutcome::Deferred,
                reason: Some("running".to_string()),
                workflow_id: None,
                lapsed: false,
                manual: false,
                consumed_keys: vec!["old".to_string()],
                pending_add: vec![occurrence],
                pending_drop: Vec::new(),
            },
            at,
        )
        .unwrap();
        store::record_check_failure(&conn, project, "chain", "timed out", at).unwrap();
        store::record_missed(&conn, project, "chain", 3, store::MissedCause::Paused, at).unwrap();
        store::set_pause(&conn, true, at).unwrap();
        store::record_check_session(&conn, "claude-code", "s1", project, "chain", at).unwrap();
        let snapshot = |conn: &Connection| {
            (
                store::read_armings(conn, project).unwrap(),
                store::read_firings(conn, project, "chain").unwrap(),
                store::read_consumed_keys(conn, project, "chain").unwrap(),
                store::read_pending(conn, project, "chain").unwrap(),
                store::read_check_failures(conn, project, "chain").unwrap(),
                store::read_missed(conn, project, "chain").unwrap(),
                store::read_pause(conn).unwrap(),
                store::read_check_session(conn, "claude-code", "s1").unwrap(),
            )
        };
        let before = snapshot(&conn);

        write_claude_session(&sessions, "s1", None, "2026-09-20T10:00:00Z");
        index_source(&mut conn, &ClaudeCodeAdapter, &sessions).unwrap();
        let tx = conn.transaction().unwrap();
        rebuild_derived(&tx, &ClaudeCodeAdapter, CLAUDE_CODE, "s1").unwrap();
        tx.commit().unwrap();

        assert_eq!(snapshot(&conn), before);
        assert_eq!(before.0.len(), 1);
        assert_eq!(before.1.len(), 1);
    }

    #[test]
    fn setting_the_same_tracking_again_only_moves_tracked_at_and_reports_no_change() {
        let conn = in_memory_archive();
        let at = |text: &str| -> DateTime<Utc> { text.parse().unwrap() };
        let row = |conn: &Connection| -> (bool, String) {
            conn.query_row(
                "SELECT tracked, tracked_at FROM subscription_sources WHERE source = 'opencode'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap()
        };

        // No row means not tracked: turning it off changes nothing.
        assert!(!set_source_tracked(&conn, "opencode", false, at("2026-11-02T09:00:00Z")).unwrap());
        assert!(read_tracked_sources(&conn).unwrap().is_empty());
        assert!(set_source_tracked(&conn, "opencode", true, at("2026-11-02T10:00:00Z")).unwrap());
        assert_eq!(row(&conn), (true, "2026-11-02T10:00:00.000Z".to_string()));
        assert!(!set_source_tracked(&conn, "opencode", true, at("2026-11-02T11:00:00Z")).unwrap());
        assert_eq!(row(&conn), (true, "2026-11-02T11:00:00.000Z".to_string()));
        assert_eq!(
            read_tracked_sources(&conn).unwrap(),
            BTreeSet::from(["opencode".to_string()])
        );
        assert!(set_source_tracked(&conn, "opencode", false, at("2026-11-02T12:00:00Z")).unwrap());
        assert_eq!(row(&conn), (false, "2026-11-02T12:00:00.000Z".to_string()));
        assert!(read_tracked_sources(&conn).unwrap().is_empty());
    }

    #[test]
    fn indexing_and_rebuilding_the_derived_rows_leave_the_tracked_sources_alone() {
        let temp = tempfile::TempDir::new().unwrap();
        let sessions = temp.path().join("sessions");
        let mut conn = in_memory_archive();
        set_source_tracked(
            &conn,
            "claude-code",
            true,
            "2026-11-02T10:00:00Z".parse().unwrap(),
        )
        .unwrap();

        write_claude_session(&sessions, "s1", None, "2026-09-20T10:00:00Z");
        index_source(&mut conn, &ClaudeCodeAdapter, &sessions).unwrap();
        let tx = conn.transaction().unwrap();
        rebuild_derived(&tx, &ClaudeCodeAdapter, CLAUDE_CODE, "s1").unwrap();
        tx.commit().unwrap();

        assert_eq!(
            read_tracked_sources(&conn).unwrap(),
            BTreeSet::from(["claude-code".to_string()])
        );
    }

    #[test]
    fn the_start_written_at_creation_is_read_back_and_a_workflow_without_one_has_none() {
        let mut conn = in_memory_archive();
        let project = add_project(&conn, "/work/app");
        let mut with = new_workflow(project, "with", &["spec"]);
        with.start = Some(WorkflowStart {
            reference: "origin/main".to_string(),
            commit: "1a2b3c4d5e6f1a2b3c4d5e6f1a2b3c4d5e6f1a2b".to_string(),
        });
        let without = new_workflow(project, "without", &["spec"]);
        let at = "2026-09-20T09:00:00Z".parse().unwrap();

        let with_id = create_workflow(&mut conn, &with, at).unwrap();
        let without_id = create_workflow(&mut conn, &without, at).unwrap();

        let stored = read_workflow(&conn, with_id).unwrap().unwrap();
        assert_eq!(stored.start, with.start);
        let stored = read_workflow(&conn, without_id).unwrap().unwrap();
        assert_eq!(stored.start, None);
    }

    #[test]
    fn a_conflict_is_written_survives_done_failed_and_stopped_is_overwritten_and_cleared_by_a_retry()
     {
        let mut conn = in_memory_archive();
        let project = add_project(&conn, "/work/app");
        let id = create_workflow(
            &mut conn,
            &new_workflow(project, "run", &["tickets", "implement"]),
            "2026-09-20T09:00:00Z".parse().unwrap(),
        )
        .unwrap();
        let at = |text: &str| -> DateTime<Utc> { text.parse().unwrap() };
        let mut done = step_update(id, "tickets", StepStatus::Done, None);
        done.freeze = vec![ItemsToFreeze {
            step_id: "implement".to_string(),
            items: frozen_items(),
        }];
        update_workflow_step(&mut conn, &done, at("2026-09-20T09:01:00Z")).unwrap();
        let conflict = |commit: &str, files: &[&str]| ItemConflict {
            commit: commit.to_string(),
            files: files.iter().map(|file| file.to_string()).collect(),
        };
        let write = |conn: &mut Connection,
                     status: StepStatus,
                     conflict: Option<ItemConflict>,
                     retried: bool,
                     when: &str| {
            let mut update = step_update(id, "implement", StepStatus::Running, None);
            update.item = Some(ItemUpdate {
                conflict,
                retried,
                ..item_update("t1", status, None)
            });
            update_workflow_step(conn, &update, at(when)).unwrap();
        };
        let read = |conn: &Connection, item: usize| {
            read_workflow(conn, id).unwrap().unwrap().steps[1].items[item]
                .conflict
                .clone()
        };

        // Written with the opening of a resolution, the item running.
        let first = conflict("aaaa111", &["src/lib.rs", "docs/a b.md"]);
        write(
            &mut conn,
            StepStatus::Running,
            Some(first.clone()),
            false,
            "2026-09-20T09:02:00Z",
        );
        assert_eq!(read(&conn, 0), Some(first.clone()));
        assert_eq!(read(&conn, 1), None);
        // A write that says nothing of it keeps it, whatever the status.
        for (status, when) in [
            (StepStatus::Stopped, "2026-09-20T09:03:00Z"),
            (StepStatus::Failed, "2026-09-20T09:04:00Z"),
            (StepStatus::Done, "2026-09-20T09:05:00Z"),
        ] {
            write(&mut conn, status, None, false, when);
            assert_eq!(read(&conn, 0), Some(first.clone()), "after {status:?}");
        }
        // A second recording overwrites the first.
        let second = conflict("bbbb222", &["src/main.rs"]);
        write(
            &mut conn,
            StepStatus::Running,
            Some(second.clone()),
            false,
            "2026-09-20T09:06:00Z",
        );
        assert_eq!(read(&conn, 0), Some(second));
        // A Retry forgets it.
        write(
            &mut conn,
            StepStatus::Running,
            None,
            true,
            "2026-09-20T09:07:00Z",
        );
        assert_eq!(read(&conn, 0), None);
    }

    #[test]
    fn indexing_and_rebuilding_the_derived_rows_leave_a_recorded_conflict_alone() {
        let temp = tempfile::TempDir::new().unwrap();
        let sessions = temp.path().join("sessions");
        let mut conn = in_memory_archive();
        let project = add_project(&conn, "/work/app");
        let id = create_workflow(
            &mut conn,
            &new_workflow(project, "run", &["tickets", "implement"]),
            "2026-09-20T09:00:00Z".parse().unwrap(),
        )
        .unwrap();
        let mut done = step_update(id, "tickets", StepStatus::Done, None);
        done.freeze = vec![ItemsToFreeze {
            step_id: "implement".to_string(),
            items: frozen_items(),
        }];
        update_workflow_step(&mut conn, &done, "2026-09-20T09:01:00Z".parse().unwrap()).unwrap();
        let conflict = ItemConflict {
            commit: "aaaa111".to_string(),
            files: vec!["src/lib.rs".to_string()],
        };
        let mut update = step_update(id, "implement", StepStatus::Running, None);
        update.item = Some(ItemUpdate {
            conflict: Some(conflict.clone()),
            ..item_update("t1", StepStatus::Running, None)
        });
        update_workflow_step(&mut conn, &update, "2026-09-20T09:02:00Z".parse().unwrap()).unwrap();

        write_claude_session(&sessions, "s1", None, "2026-09-20T10:00:00Z");
        index_source(&mut conn, &ClaudeCodeAdapter, &sessions).unwrap();
        let tx = conn.transaction().unwrap();
        rebuild_derived(&tx, &ClaudeCodeAdapter, CLAUDE_CODE, "s1").unwrap();
        tx.commit().unwrap();

        let stored = read_workflow(&conn, id).unwrap().unwrap();
        assert_eq!(stored.steps[1].items[0].conflict, Some(conflict));
    }
}
