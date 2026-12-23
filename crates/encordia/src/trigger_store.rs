//! The Archive's user data for Triggers (schema v19, spec #387, ADR 0042 and
//! 0043): Armings with their texts, consumed keys, pending Occurrences,
//! Firings, Trigger check failures, the Trigger pause and the link from an
//! agent check's session to its trigger.
//!
//! User data like `projects`: indexing and `rebuild_derived` never read,
//! rebuild or delete it. Every write is made by the writer thread, through a
//! [`crate::writer::WriterRequest`]; a trigger is identified by its project
//! and its name.

use std::collections::BTreeMap;

use anyhow::{Context, Result, bail};
use chrono::{DateTime, SecondsFormat, Utc};
use rusqlite::{Connection, OptionalExtension, Row, params};

use encordia_core::trigger::CheckResult;

use crate::archive::{FrozenInclude, parse_utc};

/// One of the texts an Arming accepted: its role (`trigger`, `template`,
/// `skill`, `script`), its path and the text itself.
pub use encordia_core::arming::ArmingText;

/// A trigger changed state, fired or failed: what `GET /api/events` sends as
/// a `trigger-change` event (spec #387), the trigger being (`project_id`,
/// `name`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, ts_rs::TS)]
#[ts(export)]
pub struct TriggerChange {
    pub project_id: i64,
    pub name: String,
}

/// The local choice of an Arming: a directory of the project, or a new
/// Workflow worktree for every launch, started from `from`, or no place at
/// all when the template has a Start ref (ADR 0061): every launch makes its
/// Workflow worktree there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArmedPlace {
    Cwd(String),
    NewWorktree { from: String },
    StartRef,
}

/// The result of a command in edge mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EdgeResult {
    Success,
    Failure,
}

impl EdgeResult {
    fn as_str(self) -> &'static str {
        match self {
            EdgeResult::Success => "success",
            EdgeResult::Failure => "failure",
        }
    }

    fn parse(text: &str) -> Result<EdgeResult> {
        match text {
            "success" => Ok(EdgeResult::Success),
            "failure" => Ok(EdgeResult::Failure),
            other => bail!("unknown edge result {other:?}"),
        }
    }
}

/// An Arming to record: replaces the trigger's current one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewArming {
    pub project_id: i64,
    pub name: String,
    pub kind: String,
    pub place: ArmedPlace,
    /// Whether the Baseline check is still to run.
    pub baseline_pending: bool,
    /// The Include commit the Arming freezes, by alias (ADR 0068): empty for
    /// a trigger that uses no Include.
    pub includes: BTreeMap<String, FrozenInclude>,
    pub texts: Vec<ArmingText>,
}

/// An Arming as the Archive holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredArming {
    pub project_id: i64,
    pub name: String,
    pub kind: String,
    pub armed_at: DateTime<Utc>,
    pub place: ArmedPlace,
    pub baseline_pending: bool,
    /// The edge mode's last result; `None` until a check made one.
    pub edge_result: Option<EdgeResult>,
    /// The reason of the last refusal recorded since the last launch or
    /// Arming.
    pub last_refusal: Option<String>,
    /// The trigger's file is gone: the row is kept, the trigger is not armed.
    pub removed: bool,
    /// The start of the latest `command` or `agent` check: the base of
    /// `every`.
    pub check_started_at: Option<DateTime<Utc>>,
    /// A `command` or `agent` check has started and has not ended.
    pub check_in_progress: bool,
    /// The latest finished check of this Arming.
    pub last_check: Option<LastCheck>,
    /// The Include commit frozen at Arming, by alias; empty when none.
    pub includes: BTreeMap<String, FrozenInclude>,
    pub texts: Vec<ArmingText>,
}

/// The latest finished Trigger check of an Arming (spec #407, ADR 0047).
/// For a `cron` due time or a `workflow_end` end looked at, the start and the
/// end are the same instant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LastCheck {
    pub started_at: DateTime<Utc>,
    pub ended_at: DateTime<Utc>,
    pub result: CheckResult,
    /// The check was the Baseline check.
    pub baseline: bool,
    /// The check was a Manual check.
    pub manual: bool,
    /// The Workflow whose end a `workflow_end` check looked at.
    pub workflow_id: Option<i64>,
}

/// One of the two writes of a Trigger check, dated by the manager's `Clock`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckPhase {
    /// A `command` or `agent` check starts at `started_at`.
    Start { started_at: DateTime<Utc> },
    /// A check ends. With no `last_check` (it was killed, or the trigger no
    /// longer runs) only "in progress" is cleared.
    End { last_check: Option<LastCheck> },
}

/// What encordia decided for one Occurrence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum FiringOutcome {
    Launched,
    Deferred,
    Refused,
}

impl FiringOutcome {
    fn as_str(self) -> &'static str {
        match self {
            FiringOutcome::Launched => "launched",
            FiringOutcome::Deferred => "deferred",
            FiringOutcome::Refused => "refused",
        }
    }

    fn parse(text: &str) -> Result<FiringOutcome> {
        match text {
            "launched" => Ok(FiringOutcome::Launched),
            "deferred" => Ok(FiringOutcome::Deferred),
            "refused" => Ok(FiringOutcome::Refused),
            other => bail!("unknown firing outcome {other:?}"),
        }
    }
}

/// One Occurrence a check found: a key, an optional Subject and values.
pub use encordia_core::firing::Occurrence;

/// A Firing to record, with what it changes in the same transaction: the
/// keys it consumes and the pending Occurrences it adds or drops.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewFiring {
    pub project_id: i64,
    pub name: String,
    pub occurrence: Occurrence,
    pub outcome: FiringOutcome,
    pub reason: Option<String>,
    /// The Workflow a `launched` Firing started.
    pub workflow_id: Option<i64>,
    /// A cron due time that lapsed, or a refused one that is lost.
    pub lapsed: bool,
    /// The check that made this Firing was a Manual check.
    pub manual: bool,
    pub consumed_keys: Vec<String>,
    pub pending_add: Vec<Occurrence>,
    pub pending_drop: Vec<String>,
}

/// A Firing as the Archive holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredFiring {
    pub id: i64,
    pub project_id: i64,
    pub name: String,
    pub fired_at: DateTime<Utc>,
    pub occurrence: Occurrence,
    pub outcome: FiringOutcome,
    pub reason: Option<String>,
    pub workflow_id: Option<i64>,
    pub lapsed: bool,
    pub manual: bool,
    pub consumed_keys: Vec<String>,
}

/// A key that never launches again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsumedKey {
    pub key: String,
    pub consumed_at: DateTime<Utc>,
    /// The Firing that consumed it; `None` for a Baseline check.
    pub firing_id: Option<i64>,
}

/// A deferred Occurrence, kept to retry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredPending {
    pub occurrence: Occurrence,
    pub found_at: DateTime<Utc>,
}

/// A Trigger check failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredCheckFailure {
    pub failed_at: DateTime<Utc>,
    pub reason: String,
}

/// The Trigger pause.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredPause {
    pub paused: bool,
    pub since: Option<DateTime<Utc>>,
}

/// Why a Workflow end was not fired for: the Trigger pause was on, or the
/// trigger needed review.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum MissedCause {
    Paused,
    NeedsReview,
}

impl MissedCause {
    fn as_str(self) -> &'static str {
        match self {
            MissedCause::Paused => "paused",
            MissedCause::NeedsReview => "needs_review",
        }
    }

    fn parse(text: &str) -> Result<MissedCause> {
        match text {
            "paused" => Ok(MissedCause::Paused),
            "needs_review" => Ok(MissedCause::NeedsReview),
            other => bail!("unknown cause of a missed Workflow end {other:?}"),
        }
    }
}

/// A Workflow end a trigger produced no Occurrence for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredMissed {
    pub workflow_id: i64,
    pub cause: MissedCause,
    pub missed_at: DateTime<Utc>,
}

/// The trigger an agent check's session belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckSessionLink {
    pub project_id: i64,
    pub name: String,
    pub checked_at: DateTime<Utc>,
}

/// One session of a trigger's agent checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredCheckSession {
    pub source: String,
    pub session_id: String,
    pub checked_at: DateTime<Utc>,
}

fn stamp(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn read_date(text: &str) -> Result<DateTime<Utc>> {
    parse_utc(text).with_context(|| format!("parsing the date {text:?}"))
}

/// Records an Arming at `at`, replacing the trigger's current one and its
/// texts, in one transaction. The consumed keys, the Firings and the pending
/// Occurrences are kept; the edge result, the last refusal, the `removed`
/// flag and the Last check with the check in progress are reset.
pub fn arm(conn: &mut Connection, arming: &NewArming, at: DateTime<Utc>) -> Result<()> {
    let tx = conn.transaction().context("starting the Arming")?;
    let includes = if arming.includes.is_empty() {
        None
    } else {
        Some(serde_json::to_string(&arming.includes).context("encoding the armed includes")?)
    };
    let (cwd, from) = match &arming.place {
        ArmedPlace::Cwd(cwd) => (Some(cwd), None),
        ArmedPlace::NewWorktree { from } => (None, Some(from)),
        ArmedPlace::StartRef => (None, None),
    };
    tx.execute(
        "INSERT INTO trigger_armings
            (project_id, name, kind, armed_at, place_cwd, place_from, baseline_pending, includes)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
         ON CONFLICT (project_id, name) DO UPDATE SET
            kind = ?3, armed_at = ?4, place_cwd = ?5, place_from = ?6, baseline_pending = ?7, includes = ?8,
            edge_result = NULL, last_refusal = NULL, removed = 0,
            check_started_at = NULL, check_in_progress = NULL, last_check_started_at = NULL,
            last_check_ended_at = NULL, last_check_outcome = NULL, last_check_found = NULL,
            last_check_baseline = NULL, last_check_workflow_id = NULL,
            last_check_manual = NULL",
        params![
            arming.project_id,
            arming.name,
            arming.kind,
            stamp(at),
            cwd,
            from,
            arming.baseline_pending,
            includes
        ],
    )
    .context("recording the Arming")?;
    write_texts(&tx, arming.project_id, &arming.name, &arming.texts)?;
    tx.commit().context("committing the Arming")
}

fn write_texts(
    tx: &rusqlite::Transaction,
    project_id: i64,
    name: &str,
    texts: &[ArmingText],
) -> Result<()> {
    tx.execute(
        "DELETE FROM trigger_texts WHERE project_id = ?1 AND name = ?2",
        params![project_id, name],
    )
    .context("clearing the armed texts")?;
    for (position, text) in texts.iter().enumerate() {
        tx.execute(
            "INSERT INTO trigger_texts (project_id, name, position, role, path, text)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                project_id,
                name,
                position as i64,
                text.role,
                text.path,
                text.text
            ],
        )
        .context("recording an armed text")?;
    }
    Ok(())
}

/// Disarms a trigger: its armed texts and its pending Occurrences are
/// dropped, its consumed keys and its Firings are kept. With `removed` (its
/// file is gone) the Arming row stays, flagged; otherwise it is deleted.
/// Returns whether the trigger had an Arming.
pub fn disarm(conn: &mut Connection, project_id: i64, name: &str, removed: bool) -> Result<bool> {
    let tx = conn.transaction().context("starting the disarming")?;
    tx.execute(
        "DELETE FROM trigger_texts WHERE project_id = ?1 AND name = ?2",
        params![project_id, name],
    )
    .context("dropping the armed texts")?;
    tx.execute(
        "DELETE FROM trigger_pending WHERE project_id = ?1 AND name = ?2",
        params![project_id, name],
    )
    .context("dropping the pending Occurrences")?;
    let changed = if removed {
        tx.execute(
            "UPDATE trigger_armings SET removed = 1 WHERE project_id = ?1 AND name = ?2",
            params![project_id, name],
        )
    } else {
        tx.execute(
            "DELETE FROM trigger_armings WHERE project_id = ?1 AND name = ?2",
            params![project_id, name],
        )
    }
    .context("disarming the trigger")?;
    tx.commit().context("committing the disarming")?;
    Ok(changed > 0)
}

fn arming_from_row(row: &Row) -> Result<StoredArming> {
    let cwd: Option<String> = row.get("place_cwd")?;
    let from: Option<String> = row.get("place_from")?;
    let place = match (cwd, from) {
        (Some(cwd), None) => ArmedPlace::Cwd(cwd),
        (None, Some(from)) => ArmedPlace::NewWorktree { from },
        (None, None) => ArmedPlace::StartRef,
        _ => bail!("an Arming has at most one place"),
    };
    let edge_result: Option<String> = row.get("edge_result")?;
    Ok(StoredArming {
        project_id: row.get("project_id")?,
        name: row.get("name")?,
        kind: row.get("kind")?,
        armed_at: read_date(&row.get::<_, String>("armed_at")?)?,
        place,
        baseline_pending: row.get("baseline_pending")?,
        edge_result: edge_result.as_deref().map(EdgeResult::parse).transpose()?,
        last_refusal: row.get("last_refusal")?,
        removed: row.get("removed")?,
        check_started_at: read_optional_date(row.get("check_started_at")?)?,
        check_in_progress: row
            .get::<_, Option<bool>>("check_in_progress")?
            .unwrap_or(false),
        last_check: last_check_from_row(row)?,
        includes: match row.get::<_, Option<String>>("includes")? {
            Some(text) => serde_json::from_str(&text)
                .with_context(|| format!("an Arming has the includes {text:?}"))?,
            None => BTreeMap::new(),
        },
        texts: Vec::new(),
    })
}

fn read_optional_date(text: Option<String>) -> Result<Option<DateTime<Utc>>> {
    text.as_deref().map(read_date).transpose()
}

fn last_check_from_row(row: &Row) -> Result<Option<LastCheck>> {
    let outcome: Option<String> = row.get("last_check_outcome")?;
    let Some(outcome) = outcome else {
        return Ok(None);
    };
    let result = match outcome.as_str() {
        "found" => CheckResult::Found {
            occurrences: row
                .get::<_, Option<u32>>("last_check_found")?
                .context("a found check has no count")?,
        },
        "failed" => CheckResult::Failed,
        other => bail!("unknown check outcome {other:?}"),
    };
    let started_at: Option<String> = row.get("last_check_started_at")?;
    let ended_at: Option<String> = row.get("last_check_ended_at")?;
    Ok(Some(LastCheck {
        started_at: read_date(&started_at.context("a check has no start")?)?,
        ended_at: read_date(&ended_at.context("a check has no end")?)?,
        result,
        baseline: row
            .get::<_, Option<bool>>("last_check_baseline")?
            .unwrap_or(false),
        manual: row
            .get::<_, Option<bool>>("last_check_manual")?
            .unwrap_or(false),
        workflow_id: row.get("last_check_workflow_id")?,
    }))
}

/// Writes one phase of a Trigger check for the Arming (`project_id`, `name`,
/// `armed_at`), and returns whether it was written: an Arming that is no
/// longer the current one (a re-arming, a disarming) is left as it is, so a
/// check that ends late never brings back a stale Last check.
pub fn record_check(
    conn: &Connection,
    project_id: i64,
    name: &str,
    armed_at: DateTime<Utc>,
    phase: &CheckPhase,
) -> Result<bool> {
    let changed = match phase {
        CheckPhase::Start { started_at } => conn.execute(
            "UPDATE trigger_armings SET check_started_at = ?4, check_in_progress = 1
             WHERE project_id = ?1 AND name = ?2 AND armed_at = ?3",
            params![project_id, name, stamp(armed_at), stamp(*started_at)],
        ),
        CheckPhase::End { last_check: None } => conn.execute(
            "UPDATE trigger_armings SET check_in_progress = 0
             WHERE project_id = ?1 AND name = ?2 AND armed_at = ?3",
            params![project_id, name, stamp(armed_at)],
        ),
        CheckPhase::End {
            last_check: Some(check),
        } => {
            let (outcome, found) = match check.result {
                CheckResult::Found { occurrences } => ("found", Some(occurrences)),
                CheckResult::Failed => ("failed", None),
            };
            conn.execute(
                "UPDATE trigger_armings SET check_in_progress = 0,
                    last_check_started_at = ?4, last_check_ended_at = ?5,
                    last_check_outcome = ?6, last_check_found = ?7,
                    last_check_baseline = ?8, last_check_workflow_id = ?9,
                    last_check_manual = ?10
                 WHERE project_id = ?1 AND name = ?2 AND armed_at = ?3",
                params![
                    project_id,
                    name,
                    stamp(armed_at),
                    stamp(check.started_at),
                    stamp(check.ended_at),
                    outcome,
                    found,
                    check.baseline,
                    check.workflow_id,
                    check.manual
                ],
            )
        }
    }
    .context("recording a Trigger check")?;
    Ok(changed > 0)
}

fn read_texts(conn: &Connection, project_id: i64, name: &str) -> Result<Vec<ArmingText>> {
    let mut stmt = conn
        .prepare(
            "SELECT role, path, text FROM trigger_texts
             WHERE project_id = ?1 AND name = ?2 ORDER BY position",
        )
        .context("preparing the read of the armed texts")?;
    let texts = stmt
        .query_map(params![project_id, name], |row| {
            Ok(ArmingText {
                role: row.get(0)?,
                path: row.get(1)?,
                text: row.get(2)?,
            })
        })
        .context("reading the armed texts")?
        .collect::<rusqlite::Result<Vec<_>>>()
        .context("reading an armed text")?;
    Ok(texts)
}

/// The Arming of a trigger, with its texts.
pub fn read_arming(conn: &Connection, project_id: i64, name: &str) -> Result<Option<StoredArming>> {
    let mut stmt = conn
        .prepare("SELECT * FROM trigger_armings WHERE project_id = ?1 AND name = ?2")
        .context("preparing the read of an Arming")?;
    let arming = stmt
        .query_row(params![project_id, name], |row| Ok(arming_from_row(row)))
        .optional()
        .context("reading an Arming")?
        .transpose()?;
    match arming {
        Some(mut arming) => {
            arming.texts = read_texts(conn, project_id, name)?;
            Ok(Some(arming))
        }
        None => Ok(None),
    }
}

/// Every Arming of a project, by trigger name, with its texts.
pub fn read_armings(conn: &Connection, project_id: i64) -> Result<Vec<StoredArming>> {
    let mut stmt = conn
        .prepare("SELECT * FROM trigger_armings WHERE project_id = ?1 ORDER BY name")
        .context("preparing the read of the Armings")?;
    let mut armings = stmt
        .query_map(params![project_id], |row| Ok(arming_from_row(row)))
        .context("reading the Armings")?
        .collect::<rusqlite::Result<Vec<_>>>()
        .context("reading an Arming")?
        .into_iter()
        .collect::<Result<Vec<_>>>()?;
    for arming in &mut armings {
        arming.texts = read_texts(conn, project_id, &arming.name)?;
    }
    Ok(armings)
}

/// Every live Arming of `kind` in every project, by project then trigger
/// name, with its texts: what a timer looks at.
pub fn read_armings_of_kind(conn: &Connection, kind: &str) -> Result<Vec<StoredArming>> {
    let mut stmt = conn
        .prepare(
            "SELECT * FROM trigger_armings WHERE kind = ?1 AND removed = 0
             ORDER BY project_id, name",
        )
        .context("preparing the read of the Armings of a kind")?;
    let mut armings = stmt
        .query_map(params![kind], |row| Ok(arming_from_row(row)))
        .context("reading the Armings of a kind")?
        .collect::<rusqlite::Result<Vec<_>>>()
        .context("reading an Arming")?
        .into_iter()
        .collect::<Result<Vec<_>>>()?;
    for arming in &mut armings {
        arming.texts = read_texts(conn, arming.project_id, &arming.name)?;
    }
    Ok(armings)
}

fn write_pending(
    tx: &rusqlite::Transaction,
    project_id: i64,
    name: &str,
    add: &[Occurrence],
    drop: &[String],
    at: DateTime<Utc>,
) -> Result<()> {
    for occurrence in add {
        tx.execute(
            "INSERT INTO trigger_pending (project_id, name, key, subject, found_values, found_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT (project_id, name, key) DO UPDATE SET subject = ?4, found_values = ?5",
            params![
                project_id,
                name,
                occurrence.key,
                occurrence.subject,
                encode(&occurrence.values)?,
                stamp(at)
            ],
        )
        .context("recording a pending Occurrence")?;
    }
    for key in drop {
        tx.execute(
            "DELETE FROM trigger_pending WHERE project_id = ?1 AND name = ?2 AND key = ?3",
            params![project_id, name, key],
        )
        .context("dropping a pending Occurrence")?;
    }
    Ok(())
}

fn write_consumed(
    tx: &rusqlite::Transaction,
    project_id: i64,
    name: &str,
    keys: &[String],
    firing_id: Option<i64>,
    at: DateTime<Utc>,
) -> Result<()> {
    for key in keys {
        tx.execute(
            "INSERT OR IGNORE INTO trigger_consumed_keys (project_id, name, key, consumed_at, firing_id)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![project_id, name, key, stamp(at), firing_id],
        )
        .context("recording a consumed key")?;
    }
    Ok(())
}

fn encode<T: serde::Serialize>(value: &T) -> Result<String> {
    serde_json::to_string(value).context("encoding a trigger value")
}

/// Records a Firing at `at` with its consumed keys and its pending changes,
/// in one transaction, and returns its id. A `refused` Firing becomes the
/// trigger's last refusal; a `launched` one forgets it; a `deferred` one
/// leaves it.
pub fn record_firing(conn: &mut Connection, firing: &NewFiring, at: DateTime<Utc>) -> Result<i64> {
    let tx = conn.transaction().context("starting the Firing")?;
    let id = record_firing_in(&tx, firing, at)?;
    tx.commit().context("committing the Firing")?;
    Ok(id)
}

/// [`record_firing`] inside `tx`, which the caller commits: how a launch
/// writes its Workflow and its Firing together.
pub fn record_firing_in(
    tx: &rusqlite::Transaction,
    firing: &NewFiring,
    at: DateTime<Utc>,
) -> Result<i64> {
    tx.execute(
        "INSERT INTO trigger_firings
            (project_id, name, fired_at, key, subject, found_values, outcome, reason,
             workflow_id, lapsed, consumed_keys, manual)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
        params![
            firing.project_id,
            firing.name,
            stamp(at),
            firing.occurrence.key,
            firing.occurrence.subject,
            encode(&firing.occurrence.values)?,
            firing.outcome.as_str(),
            firing.reason,
            firing.workflow_id,
            firing.lapsed,
            encode(&firing.consumed_keys)?,
            firing.manual
        ],
    )
    .context("recording the Firing")?;
    let id = tx.last_insert_rowid();
    write_consumed(
        tx,
        firing.project_id,
        &firing.name,
        &firing.consumed_keys,
        Some(id),
        at,
    )?;
    write_pending(
        tx,
        firing.project_id,
        &firing.name,
        &firing.pending_add,
        &firing.pending_drop,
        at,
    )?;
    match firing.outcome {
        FiringOutcome::Refused => {
            tx.execute(
                "UPDATE trigger_armings SET last_refusal = ?3 WHERE project_id = ?1 AND name = ?2",
                params![firing.project_id, firing.name, firing.reason],
            )
            .context("remembering the refusal")?;
        }
        FiringOutcome::Launched => {
            tx.execute(
                "UPDATE trigger_armings SET last_refusal = NULL WHERE project_id = ?1 AND name = ?2",
                params![firing.project_id, firing.name],
            )
            .context("forgetting the last refusal")?;
        }
        FiringOutcome::Deferred => {}
    }
    Ok(id)
}

/// Consumes `keys` without a Firing, as a Baseline check does; a key already
/// consumed is kept as it was, and a consumed key is no longer pending. With
/// `ends_baseline` the trigger's Baseline check is no longer pending.
pub fn consume_keys(
    conn: &mut Connection,
    project_id: i64,
    name: &str,
    keys: &[String],
    ends_baseline: bool,
    at: DateTime<Utc>,
) -> Result<()> {
    let tx = conn.transaction().context("starting the consumption")?;
    write_consumed(&tx, project_id, name, keys, None, at)?;
    write_pending(&tx, project_id, name, &[], keys, at)?;
    if ends_baseline {
        tx.execute(
            "UPDATE trigger_armings SET baseline_pending = 0 WHERE project_id = ?1 AND name = ?2",
            params![project_id, name],
        )
        .context("ending the Baseline check")?;
    }
    tx.commit().context("committing the consumption")
}

/// Adds Occurrences to the pending ones (a key already pending takes the new
/// Subject and values and keeps its found date) and drops the pending keys
/// in `drop`, in one transaction.
pub fn update_pending(
    conn: &mut Connection,
    project_id: i64,
    name: &str,
    add: &[Occurrence],
    drop: &[String],
    at: DateTime<Utc>,
) -> Result<()> {
    let tx = conn.transaction().context("starting the pending update")?;
    write_pending(&tx, project_id, name, add, drop, at)?;
    tx.commit().context("committing the pending update")
}

fn decode_values(text: &str) -> Result<BTreeMap<String, String>> {
    serde_json::from_str(text).context("decoding the values of an Occurrence")
}

/// A trigger's Firings, newest first.
pub fn read_firings(conn: &Connection, project_id: i64, name: &str) -> Result<Vec<StoredFiring>> {
    let mut stmt = conn
        .prepare(
            "SELECT id, fired_at, key, subject, found_values, outcome, reason, workflow_id,
                    lapsed, consumed_keys, manual
             FROM trigger_firings WHERE project_id = ?1 AND name = ?2 ORDER BY id DESC",
        )
        .context("preparing the read of the Firings")?;
    let rows = stmt
        .query_map(params![project_id, name], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, Option<String>>(6)?,
                row.get::<_, Option<i64>>(7)?,
                row.get::<_, bool>(8)?,
                row.get::<_, String>(9)?,
                row.get::<_, Option<bool>>(10)?.unwrap_or(false),
            ))
        })
        .context("reading the Firings")?
        .collect::<rusqlite::Result<Vec<_>>>()
        .context("reading a Firing")?;
    rows.into_iter()
        .map(
            |(
                id,
                fired_at,
                key,
                subject,
                values,
                outcome,
                reason,
                workflow_id,
                lapsed,
                consumed,
                manual,
            )| {
                Ok(StoredFiring {
                    id,
                    project_id,
                    name: name.to_string(),
                    fired_at: read_date(&fired_at)?,
                    occurrence: Occurrence {
                        key,
                        subject,
                        values: decode_values(&values)?,
                    },
                    outcome: FiringOutcome::parse(&outcome)?,
                    reason,
                    workflow_id,
                    lapsed,
                    manual,
                    consumed_keys: serde_json::from_str(&consumed)
                        .context("decoding the consumed keys of a Firing")?,
                })
            },
        )
        .collect()
}

/// A trigger's consumed keys, in the order they were consumed.
pub fn read_consumed_keys(
    conn: &Connection,
    project_id: i64,
    name: &str,
) -> Result<Vec<ConsumedKey>> {
    let mut stmt = conn
        .prepare(
            "SELECT key, consumed_at, firing_id FROM trigger_consumed_keys
             WHERE project_id = ?1 AND name = ?2 ORDER BY rowid",
        )
        .context("preparing the read of the consumed keys")?;
    let rows = stmt
        .query_map(params![project_id, name], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<i64>>(2)?,
            ))
        })
        .context("reading the consumed keys")?
        .collect::<rusqlite::Result<Vec<_>>>()
        .context("reading a consumed key")?;
    rows.into_iter()
        .map(|(key, consumed_at, firing_id)| {
            Ok(ConsumedKey {
                key,
                consumed_at: read_date(&consumed_at)?,
                firing_id,
            })
        })
        .collect()
}

/// A trigger's pending Occurrences, in the order they were found.
pub fn read_pending(conn: &Connection, project_id: i64, name: &str) -> Result<Vec<StoredPending>> {
    let mut stmt = conn
        .prepare(
            "SELECT key, subject, found_values, found_at FROM trigger_pending
             WHERE project_id = ?1 AND name = ?2 ORDER BY rowid",
        )
        .context("preparing the read of the pending Occurrences")?;
    let rows = stmt
        .query_map(params![project_id, name], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
            ))
        })
        .context("reading the pending Occurrences")?
        .collect::<rusqlite::Result<Vec<_>>>()
        .context("reading a pending Occurrence")?;
    rows.into_iter()
        .map(|(key, subject, values, found_at)| {
            Ok(StoredPending {
                occurrence: Occurrence {
                    key,
                    subject,
                    values: decode_values(&values)?,
                },
                found_at: read_date(&found_at)?,
            })
        })
        .collect()
}

/// Records a Trigger check failure at `at`. The trigger stays armed.
pub fn record_check_failure(
    conn: &Connection,
    project_id: i64,
    name: &str,
    reason: &str,
    at: DateTime<Utc>,
) -> Result<()> {
    conn.execute(
        "INSERT INTO trigger_check_failures (project_id, name, failed_at, reason)
         VALUES (?1, ?2, ?3, ?4)",
        params![project_id, name, stamp(at), reason],
    )
    .context("recording a Trigger check failure")?;
    Ok(())
}

/// A trigger's check failures, newest first.
pub fn read_check_failures(
    conn: &Connection,
    project_id: i64,
    name: &str,
) -> Result<Vec<StoredCheckFailure>> {
    let mut stmt = conn
        .prepare(
            "SELECT failed_at, reason FROM trigger_check_failures
             WHERE project_id = ?1 AND name = ?2 ORDER BY id DESC",
        )
        .context("preparing the read of the check failures")?;
    let rows = stmt
        .query_map(params![project_id, name], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .context("reading the check failures")?
        .collect::<rusqlite::Result<Vec<_>>>()
        .context("reading a check failure")?;
    rows.into_iter()
        .map(|(failed_at, reason)| {
            Ok(StoredCheckFailure {
                failed_at: read_date(&failed_at)?,
                reason,
            })
        })
        .collect()
}

/// Keeps the edge mode's last result with the trigger's Arming.
pub fn set_edge_result(
    conn: &Connection,
    project_id: i64,
    name: &str,
    result: EdgeResult,
) -> Result<()> {
    conn.execute(
        "UPDATE trigger_armings SET edge_result = ?3 WHERE project_id = ?1 AND name = ?2",
        params![project_id, name, result.as_str()],
    )
    .context("recording the edge result")?;
    Ok(())
}

/// Turns the Trigger pause on or off. Pausing again keeps the date it began;
/// returns whether the pause changed.
pub fn set_pause(conn: &Connection, paused: bool, at: DateTime<Utc>) -> Result<bool> {
    let changed = if paused {
        conn.execute(
            "INSERT OR IGNORE INTO trigger_pause (id, since) VALUES (1, ?1)",
            params![stamp(at)],
        )
    } else {
        conn.execute("DELETE FROM trigger_pause WHERE id = 1", [])
    }
    .context("setting the Trigger pause")?;
    Ok(changed > 0)
}

/// The Trigger pause.
pub fn read_pause(conn: &Connection) -> Result<StoredPause> {
    let since: Option<String> = conn
        .query_row("SELECT since FROM trigger_pause WHERE id = 1", [], |row| {
            row.get(0)
        })
        .optional()
        .context("reading the Trigger pause")?;
    Ok(StoredPause {
        paused: since.is_some(),
        since: since.as_deref().map(read_date).transpose()?,
    })
}

/// Records that the end of Workflow `workflow_id` produced no Occurrence of
/// the trigger, at `at`. A Workflow already recorded keeps its first record
/// (a retried Workflow ends again). Returns whether it was recorded now.
pub fn record_missed(
    conn: &Connection,
    project_id: i64,
    name: &str,
    workflow_id: i64,
    cause: MissedCause,
    at: DateTime<Utc>,
) -> Result<bool> {
    let changed = conn
        .execute(
            "INSERT OR IGNORE INTO trigger_missed
                (project_id, name, workflow_id, cause, missed_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![project_id, name, workflow_id, cause.as_str(), stamp(at)],
        )
        .context("recording a missed Workflow end")?;
    Ok(changed > 0)
}

/// A trigger's missed Workflow ends, newest first.
pub fn read_missed(conn: &Connection, project_id: i64, name: &str) -> Result<Vec<StoredMissed>> {
    let mut stmt = conn
        .prepare(
            "SELECT workflow_id, cause, missed_at FROM trigger_missed
             WHERE project_id = ?1 AND name = ?2 ORDER BY rowid DESC",
        )
        .context("preparing the read of the missed Workflow ends")?;
    let rows = stmt
        .query_map(params![project_id, name], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })
        .context("reading the missed Workflow ends")?
        .collect::<rusqlite::Result<Vec<_>>>()
        .context("reading a missed Workflow end")?;
    rows.into_iter()
        .map(|(workflow_id, cause, missed_at)| {
            Ok(StoredMissed {
                workflow_id,
                cause: MissedCause::parse(&cause)?,
                missed_at: read_date(&missed_at)?,
            })
        })
        .collect()
}

/// The (project, name) of every trigger that has an Arming and whose file is
/// not gone.
pub fn read_armed(conn: &Connection) -> Result<Vec<(i64, String)>> {
    let mut stmt = conn
        .prepare(
            "SELECT project_id, name FROM trigger_armings WHERE removed = 0
             ORDER BY project_id, name",
        )
        .context("preparing the read of the armed triggers")?;
    let armed = stmt
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .context("reading the armed triggers")?
        .collect::<rusqlite::Result<Vec<_>>>()
        .context("reading an armed trigger")?;
    Ok(armed)
}

/// The names of the project's triggers that have history: a Firing, a
/// consumed key, a check failure, a missed Workflow end or a check session.
/// Pending Occurrences are not history. In name order.
pub fn read_names_with_history(conn: &Connection, project_id: i64) -> Result<Vec<String>> {
    let mut stmt = conn
        .prepare(
            "SELECT name FROM trigger_firings WHERE project_id = ?1
             UNION SELECT name FROM trigger_consumed_keys WHERE project_id = ?1
             UNION SELECT name FROM trigger_check_failures WHERE project_id = ?1
             UNION SELECT name FROM trigger_missed WHERE project_id = ?1
             UNION SELECT name FROM trigger_check_sessions WHERE project_id = ?1
             ORDER BY name",
        )
        .context("preparing the read of the triggers with history")?;
    let names = stmt
        .query_map(params![project_id], |row| row.get(0))
        .context("reading the triggers with history")?
        .collect::<rusqlite::Result<Vec<String>>>()
        .context("reading a trigger name with history")?;
    Ok(names)
}

/// Links an agent check's session to its trigger, at `at`.
pub fn record_check_session(
    conn: &Connection,
    source: &str,
    session_id: &str,
    project_id: i64,
    name: &str,
    at: DateTime<Utc>,
) -> Result<()> {
    conn.execute(
        "INSERT INTO trigger_check_sessions (source, session_id, project_id, name, checked_at)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT (source, session_id) DO UPDATE SET
            project_id = ?3, name = ?4, checked_at = ?5",
        params![source, session_id, project_id, name, stamp(at)],
    )
    .context("linking an agent check's session")?;
    Ok(())
}

/// The trigger a session is an agent check of, if any.
pub fn read_check_session(
    conn: &Connection,
    source: &str,
    session_id: &str,
) -> Result<Option<CheckSessionLink>> {
    let row: Option<(i64, String, String)> = conn
        .query_row(
            "SELECT project_id, name, checked_at FROM trigger_check_sessions
             WHERE source = ?1 AND session_id = ?2",
            params![source, session_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .context("reading an agent check's session")?;
    row.map(|(project_id, name, checked_at)| {
        Ok(CheckSessionLink {
            project_id,
            name,
            checked_at: read_date(&checked_at)?,
        })
    })
    .transpose()
}

/// The sessions of a trigger's agent checks, newest first.
pub fn read_check_sessions(
    conn: &Connection,
    project_id: i64,
    name: &str,
) -> Result<Vec<StoredCheckSession>> {
    let mut stmt = conn
        .prepare(
            "SELECT source, session_id, checked_at FROM trigger_check_sessions
             WHERE project_id = ?1 AND name = ?2 ORDER BY checked_at DESC, session_id",
        )
        .context("preparing the read of the agent check sessions")?;
    let rows = stmt
        .query_map(params![project_id, name], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })
        .context("reading the agent check sessions")?
        .collect::<rusqlite::Result<Vec<_>>>()
        .context("reading an agent check session")?;
    rows.into_iter()
        .map(|(source, session_id, checked_at)| {
            Ok(StoredCheckSession {
                source,
                session_id,
                checked_at: read_date(&checked_at)?,
            })
        })
        .collect()
}
