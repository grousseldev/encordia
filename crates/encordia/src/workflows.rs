//! Workflows (milestone 6a, spec #97, ADR 0008): the executions of a
//! Template, kept in the Archive with their template frozen at launch, and
//! run by `serve`.
//!
//! [`Workflows`] is the handle `serve` shares: cheap to clone, every method
//! talks through a channel to one manager thread, so no lock is shared. The
//! manager owns the Workflows that are still running: it starts every step
//! whose needed steps are done as a process of its Source in non-interactive
//! mode ([`args`] builds the command line), with one waiter thread per
//! process reporting its exit on the manager's channel. After a clean exit
//! a helper thread asks the writer thread to index the step's Source now and
//! reads the content of the last Marked reply of the session's main agent
//! (ADR 0012): the step's deliverable, handed to the later steps in their prompt. A gated step
//! then waits for the user: approving it starts the steps that need it,
//! refusing it resumes the same session with the user's comment (a second
//! process, same flags) and reads the new deliverable, which replaces the
//! old one and is gated again (a resume that adds no Marked reply fails the
//! step). An interactive step (spec #109, ADR 0009) is not run as a process
//! but opened in a Terminal of [`crate::terminal`] once its needed steps
//! are done, with the built prompt as the Source's first message, and is
//! `waiting` for the user. The manager keeps each step's Terminal id (in
//! memory only), follows the Terminal's session from its step events
//! (`serve` hands their receiving end to [`Workflows::start`]) and
//! announces every open, exit and close of a step Terminal; a Source that
//! exits leaves the step `waiting`. The user ends such a step with "Step
//! done": a helper thread reads the last Marked reply of its session (the same
//! read as for an autonomous step), the step is `done` (ending it is its
//! approval, it has no gate), the steps that need it start, then its
//! Terminal is closed; without a Marked reply the step stays `waiting`. A step
//! whose Terminal is gone or whose Source exited can be reopened: its
//! session is resumed in a new Terminal with the step's flags and no prompt
//! (a Terminal that still runs it is handed back instead). After a `/clear`
//! the Terminal runs a new session: the step follows it, so "Step done"
//! reads that conversation and a reopen resumes it. The user may also take
//! over an autonomous step that `failed` with a session, or that waits for
//! its gate (spec #109): its session is resumed (never forked) in a step
//! Terminal with the step's flags and no prompt, and in one write the step
//! is `waiting` for the user, marked taken over (its failure reason is
//! kept) and a failed Workflow, which the manager no longer holds, is
//! loaded back from the Archive, its skill paths resolved again, and
//! `waiting` again. A taken-over step ends like an interactive one, and has
//! no gate left. Stopping a
//! Workflow (the user's Stop, or `serve`'s shutdown) signals the process
//! group of each running step
//! (`SIGTERM`, then `SIGKILL` after a grace), drops the Workflow from the
//! manager so no late event of a killed step starts anything, and records
//! the stop. A Workflow the Archive holds as in progress when the manager
//! starts is stopped the same way (reason `serve`) before any request is
//! read: nothing survives a restart. Every change is
//! recorded through the writer thread (the Archive's only writer) and
//! announced on a broadcast channel.
//!
//! A step with `for_each` (spec #123, ADR 0010) runs once per item listed
//! in the deliverable of the step it repeats over. When that upstream
//! step's deliverable is read, its items block is checked
//! ([`workflow::check_items`]): an invalid one fails the step with every
//! error, before any gate; once the step is `done`, its items are frozen in
//! the Archive, all `pending`, in the same write. The repeated step starts
//! when its needed steps are done and runs its items one at a time, in
//! [`execution::item_order`], each exactly like a step (a [`Unit`] is a
//! step or an item): its row is written with its derived status in the same
//! write as each item, a failed item leaves the items that do not need it
//! to go on, and when every item is
//! done the step is `done` with the concatenation of their deliverables.
//!
//! The items of a parallel step (ADR 0013, spec #138) start all
//! at once, each in an Item worktree of its own that the manager creates
//! with the user's `git` ([`crate::git`]) on a branch of its own: the item's
//! process runs there and its prompt says so. When the item is `done` the
//! manager merges its branch into the Workflow's directory (`--no-ff`),
//! removes the worktree and deletes the branch, then starts what needs the
//! item. Git runs on the manager thread, so a Workflow's git operations
//! never overlap.
//!
//! The status of a Workflow is never stored: [`view`] derives it with the
//! pure rules of `encordia_core::execution`, which the manager also uses
//! to know what to start and when a Workflow is over.

pub(crate) mod args;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{ChildStdout, Command, ExitStatus, Stdio};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use chrono::{DateTime, Local};
use encordia_core::execution::{
    self, InlinedSkill, ItemDeliverable, PreviousDeliverable, PromptContext, ResumeAction,
    RetryRefusal, StepStatus, StopReason, StoppedFrom, TakeoverRefusal, UnitState, WaitingFor,
    WorkflowStatus,
};
use encordia_core::model::AgentTurn;
use encordia_core::source::SourceAdapter;
use encordia_core::workflow::{self, Item, Step, StepSource, TemplateError, WorkflowInput};
use tokio::sync::{broadcast, oneshot};

use crate::Source;
use crate::archive::{
    self, DiffUpdate, FrozenDiff, FrozenInclude, ItemConflict, ItemMerge, ItemUpdate, ItemWorktree,
    ItemsToFreeze, NewWorkflow, ResumeUpdate, ResumedUnit, SessionReadOutcome, StepUpdate,
    StoredWorkflow, StoredWorkflowStep,
};
use crate::git::{Git, Merge};
use crate::include_cache::IncludeCache;
use crate::project;
use crate::template::SKILLS_DIRS;
use crate::terminal::{
    LaunchError, OpenCodeIds, ResumeRequest, Resumed, StepEvent, StepEventKind, StepLaunch,
    StepLink, StepResume, Terminals, find_program, new_session_id, signal_group,
};
use crate::trigger_store::NewFiring;
use crate::worktree_removal;
use crate::writer::WriterRequest;

/// How many Workflow changes a subscriber may lag behind.
const CHANGES_CAPACITY: usize = 64;

/// How long the engine waits for a session to be indexed once its process
/// exited, by default.
const INDEX_DELAY: Duration = Duration::from_secs(10);

/// How many items of parallel steps are active at once when `serve` is not
/// told otherwise.
pub const DEFAULT_MAX_PARALLEL_ITEMS: usize = 3;

/// How often the Archive is read again while a session is awaited.
const INDEX_POLL: Duration = Duration::from_millis(50);

/// How long, once a process whose output is read (oh-my-pi's first line,
/// OpenCode's error line) exited, its waiter thread waits for the report
/// that the output was read: a grandchild that keeps the pipe open must not
/// hold the step up.
const STDOUT_GRACE: Duration = Duration::from_secs(2);

/// How long a step's process group gets, by default, to end on `SIGTERM`
/// before it gets `SIGKILL`, as [`crate::terminal`] closes a Terminal.
const KILL_GRACE: Duration = Duration::from_secs(3);

/// Longest first output line of oh-my-pi that is looked at for its session
/// id, in bytes.
const MAX_FIRST_LINE: u64 = 64 * 1024;

/// Longest output line of OpenCode that is looked at for its error message,
/// in bytes: a longer one is skipped.
pub(crate) const MAX_ERROR_LINE: u64 = 64 * 1024;

/// What the [`Workflows`] run, injectable so tests use fake programs and
/// short delays: the program each Source runs, by name (looked up in
/// `PATH` at each launch) or by path, how long the engine waits for a
/// session to show up in the Archive once its process exited, how
/// long a stopped step's processes get to end on `SIGTERM` before `SIGKILL`,
/// the `git` a parallel step needs (the `PATH` it is looked up in) and the
/// directory item worktrees are created under (ADR 0013), and how many items
/// of parallel steps may be active at once.
#[derive(Debug, Clone)]
pub struct WorkflowConfig {
    pub claude_program: String,
    pub omp_program: String,
    pub opencode_program: String,
    pub copilot_program: String,
    pub index_delay: Duration,
    pub kill_grace: Duration,
    pub git: Git,
    /// `<data dir>/encordia/worktrees` in `serve`: an item's worktree is
    /// `<worktree_root>/<workflow id>/<item id>`.
    pub worktree_root: PathBuf,
    /// How many items of parallel steps may be `running` or waiting for the
    /// user at once, all Workflows together (`serve --max-parallel-items`).
    pub max_parallel_items: usize,
    /// `<data dir>/encordia/includes` in `serve`: the Include cache, where a
    /// Relance or a Reprise reads the extraction of a frozen Include commit
    /// (ADR 0066).
    pub include_cache_root: PathBuf,
}

impl WorkflowConfig {
    /// The real programs (`claude`, `omp`) and `git`, item worktrees under
    /// `worktree_root`.
    pub fn new(worktree_root: PathBuf) -> WorkflowConfig {
        WorkflowConfig {
            claude_program: "claude".to_string(),
            omp_program: "omp".to_string(),
            opencode_program: "opencode".to_string(),
            copilot_program: "copilot".to_string(),
            index_delay: INDEX_DELAY,
            kill_grace: KILL_GRACE,
            git: Git::new(std::env::var_os("PATH")),
            max_parallel_items: DEFAULT_MAX_PARALLEL_ITEMS,
            include_cache_root: worktree_root.with_file_name("includes"),
            worktree_root,
        }
    }
}

#[cfg(test)]
impl WorkflowConfig {
    /// Programs that exist nowhere: a test that launches no Workflow never
    /// runs the developer's real `claude` or `omp`, and a step that does
    /// start fails at once.
    pub fn unavailable() -> WorkflowConfig {
        WorkflowConfig {
            claude_program: "/nonexistent/claude".to_string(),
            omp_program: "/nonexistent/omp".to_string(),
            opencode_program: "/nonexistent/opencode".to_string(),
            copilot_program: "/nonexistent/copilot".to_string(),
            index_delay: Duration::from_millis(200),
            kill_grace: Duration::from_millis(200),
            git: Git::new(None),
            worktree_root: PathBuf::from("/nonexistent/worktrees"),
            max_parallel_items: DEFAULT_MAX_PARALLEL_ITEMS,
            include_cache_root: PathBuf::from("/nonexistent/includes"),
        }
    }
}

/// A Workflow was created or one of its steps changed: what
/// [`Workflows::subscribe`] receives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowChange {
    pub workflow_id: i64,
    pub project_id: i64,
}

/// A Workflow to record and run: `workflow.cwd` is where its steps run,
/// `skill_paths` the paths of each step's skills, by step id, resolved at
/// launch from the project's root ([`step_skill_paths`]).
pub struct LaunchWorkflow {
    pub workflow: NewWorkflow,
    pub skill_paths: HashMap<String, Vec<String>>,
    /// The Firing of the Trigger that launches the Workflow, written with
    /// it; `None` for a launch of the Run box.
    pub firing: Option<NewFiring>,
}

/// What deciding a gate did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GateOutcome {
    /// The step was `waiting` for its gate: the decision is taken.
    Decided,
    /// The step is not `waiting` for its gate (never reached it, already
    /// decided, failed, stopped, waiting for the user in its Terminal, or
    /// its Workflow is over): nothing changed.
    NotWaiting,
    /// A Refuse whose item's recorded worktree is gone: the directory.
    /// Nothing changed, a session never resumes somewhere else than where
    /// its work is.
    DirectoryGone(PathBuf),
}

/// What stopping a Workflow did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopOutcome {
    /// The Workflow was running or waiting: its processes are gone, its
    /// steps and itself are recorded as stopped.
    Stopped,
    /// The Workflow is over (done, failed or stopped already), or the
    /// engine does not run it: nothing changed.
    NotRunning,
}

/// What cancelling a Workflow did (milestone 6g, ADR 0021).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CancelOutcome {
    /// The Workflow is cancelled. A running or waiting one was stopped
    /// first and no Source is left; a stopped or failed one only records
    /// its cancellation date.
    Cancelled,
    /// The Archive has no such Workflow.
    Unknown,
    /// The Workflow is `done`: it keeps its status.
    Done,
    /// The Workflow was cancelled already.
    AlreadyCancelled,
    /// The Archive could not be read or written: why. Nothing changed.
    Failed(String),
}

/// What the write of a Workflow that leaves the engine records.
enum StopRecord {
    /// A Stop, for this reason.
    Stop(StopReason),
    /// The user's Cancel of a running or waiting Workflow: its Stop and its
    /// cancellation date, in one write.
    Cancel,
}

/// What ending an interactive step ("Step done") did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DoneOutcome {
    /// The step is `done`, its dependants started, its Terminal closed.
    Done,
    /// The step is not in its Step terminal (not interactive nor taken
    /// over, not running or waiting, or its Workflow is over): nothing
    /// changed.
    NotInStepTerminal,
    /// The end of that step is already being read: nothing changed.
    InProgress,
    /// The step has no deliverable to hand on yet and goes on waiting: why
    /// (no session, session not in the Archive, no Marked reply).
    NoDeliverable(String),
    /// The step another repeats over holds no valid items block (the
    /// message lists every error): it goes on waiting, the user asks its
    /// agent to fix the block.
    InvalidItems(String),
    /// The deliverable does not match the step's `deliverable_format` (the
    /// message gives the rule and the start of the deliverable): the step
    /// goes on waiting, the user asks its agent for a matching one.
    FormatMismatch(String),
    /// The item of a parallel step cannot be merged: why (uncommitted
    /// changes in its worktree or in the Workflow's directory, a conflict
    /// and its files, git's message). It goes on waiting in its Terminal:
    /// it is not failed, which would lose the session's place, and the
    /// repository is left as it was.
    NotMerged(String),
    /// The Archive could not be indexed or read: why. The step goes on
    /// waiting.
    Failed(String),
}

/// What reopening the Terminal of an interactive step did.
#[derive(Debug)]
pub enum ReopenOutcome {
    /// A new Terminal resumes the step's session: its id.
    Opened(String),
    /// The Source still runs the step's session in a Terminal: its id,
    /// nothing was started.
    AlreadyRunning(String),
    /// The step is not in its Step terminal: nothing changed.
    NotInStepTerminal,
    /// The step has no session to resume yet (its Source has not named
    /// it): nothing changed.
    NoSession,
    /// The Terminal could not start (program not found, directory gone,
    /// PTY): nothing changed.
    Failed(LaunchError),
}

/// What taking over an autonomous step did.
#[derive(Debug)]
pub enum TakeoverOutcome {
    /// A Terminal resumes the step's session: its id. The step is `waiting`
    /// for the user, taken over.
    Opened(String),
    /// The step cannot be taken over: why (its status, an interactive
    /// step, a stopped Workflow, already taken over, no session, a session
    /// not in the Archive, a session that runs in a Terminal). Nothing
    /// changed.
    Refused(String),
    /// A skill of the Workflow is gone from its repository: the message
    /// names it. Nothing changed.
    SkillGone(String),
    /// The Terminal could not start (program not found, directory gone,
    /// PTY), or the Archive could not be read. Nothing changed.
    Failed(LaunchError),
}

/// What retrying a failed step (or item) did.
#[derive(Debug)]
pub enum RetryOutcome {
    /// The step (for a repeated step, its failed item) was started again in
    /// a new session, or opened in its Terminal. It may have failed at once
    /// (a program missing from `PATH`, as at launch): its row says so.
    Started,
    /// The step cannot be retried: why (not failed, Workflow stopped).
    /// Nothing changed.
    Refused(String),
    /// The Workflow's directory is gone, a Source of the steps that may
    /// start is not indexed by this `serve`, a skill is gone, or a parallel
    /// step lacks its git ([`parallel_refusal`]): the message names it.
    /// Nothing changed.
    CannotStart(String),
    /// The Archive could not be read, or git could not remove the failed
    /// attempt's worktree of an item of a parallel step: why. Nothing was
    /// started.
    Failed(String),
}

/// What resuming a stopped Workflow did.
#[derive(Debug)]
pub enum ResumeOutcome {
    /// The Workflow is in progress again: its stopped steps and items are
    /// back where the stop left them and the steps that could start did. A
    /// process or Terminal that could not start (a program missing from
    /// `PATH`, as at launch) failed its step: its row says so.
    Resumed,
    /// The Workflow cannot be resumed: why (not stopped, its stop still
    /// ending, unknown). Nothing changed.
    Refused(String),
    /// The Workflow's directory is gone, a Source of the steps that may run
    /// is not indexed by this `serve`, a skill is gone, or a parallel step
    /// lacks its git ([`parallel_refusal`]): the message names it. Nothing
    /// changed.
    CannotStart(String),
    /// The Archive could not be read or written: why. Nothing runs.
    Failed(String),
}

enum Request {
    Launch {
        launch: Box<LaunchWorkflow>,
        reply: oneshot::Sender<Result<i64>>,
    },
    /// From a stdout thread: oh-my-pi printed its session id. `epoch` is
    /// that of the Workflow's run in `active` when the process started: a
    /// process of an earlier run (killed by a Stop, a Resume may be
    /// running the step again) is ignored.
    SessionKnown {
        workflow_id: i64,
        epoch: u64,
        unit: Unit,
        session_id: String,
    },
    /// From a waiter thread: the process of a step or item ended; `failure`
    /// is why it did not end cleanly. Always after the
    /// [`Request::SessionKnown`] of the same process, when there is one.
    /// `fallback` is the run to start instead of a failure, for an OpenCode
    /// run refused for its Model variant (ADR 0027).
    Exited {
        workflow_id: i64,
        epoch: u64,
        unit: Unit,
        failure: Option<ProcessFailure>,
        fallback: Option<Box<Launch>>,
    },
    /// From a helper thread: what reading the session of an exited step or
    /// item gave, its deliverable or why there is none.
    Delivered {
        workflow_id: i64,
        epoch: u64,
        unit: Unit,
        result: std::result::Result<Deliverable, ReadFailure>,
    },
    /// From the API: the user approves the deliverable of a waiting step.
    Approve {
        workflow_id: i64,
        step_id: String,
        item_id: Option<String>,
        reply: oneshot::Sender<GateOutcome>,
    },
    /// From the API: the user refuses it, with a comment for the session.
    Refuse {
        workflow_id: i64,
        step_id: String,
        item_id: Option<String>,
        comment: String,
        reply: oneshot::Sender<GateOutcome>,
    },
    /// From the API: the user stops a Workflow. Answered once its
    /// processes are gone.
    Stop {
        workflow_id: i64,
        reply: oneshot::Sender<StopOutcome>,
    },
    /// From the helper thread of a user's Stop: every process and Terminal
    /// of the Workflow is gone. Sent before the Stop is answered.
    StopEnded { workflow_id: i64 },
    /// From the API: the user cancels a Workflow. Decided on the manager
    /// thread, so it never races a Retry or a Takeover that reloads the
    /// same Workflow from the Archive.
    Cancel {
        workflow_id: i64,
        reply: oneshot::Sender<CancelOutcome>,
    },
    /// From `serve`'s shutdown: every Workflow is stopped with reason
    /// `serve`. Answered once their processes are gone.
    Shutdown { reply: oneshot::Sender<()> },
    /// From [`Quit`]: the last [`Workflows`] handle is gone, the manager
    /// thread ends.
    Quit,
    /// From a step Terminal (through [`Terminals`]): what happened to it.
    StepEvent(StepEvent),
    /// From the writer thread (through [`Workflows::follow_agent_turns`]): a
    /// session was indexed, with the Agent turn of its Main agent.
    SessionChange(archive::SessionChange),
    /// From the API: the user ends a step waiting for them.
    StepDone {
        workflow_id: i64,
        step_id: String,
        item_id: Option<String>,
        reply: oneshot::Sender<DoneOutcome>,
    },
    /// From a helper thread: what reading the session of a step or item the
    /// user ends gave, with the API's `reply` to answer once it is handled.
    /// `epoch` is as for [`Request::SessionKnown`].
    DoneRead {
        workflow_id: i64,
        epoch: u64,
        unit: Unit,
        result: std::result::Result<Deliverable, ReadFailure>,
        reply: oneshot::Sender<DoneOutcome>,
    },
    /// From the API: the user reopens the Terminal of a step waiting for
    /// them.
    Reopen {
        workflow_id: i64,
        step_id: String,
        item_id: Option<String>,
        reply: oneshot::Sender<ReopenOutcome>,
    },
    /// From the API: the user takes over a failed or gate-waiting step.
    Takeover {
        workflow_id: i64,
        step_id: String,
        item_id: Option<String>,
        reply: oneshot::Sender<TakeoverOutcome>,
    },
    /// From the API: the user retries a failed step or item. `indexed` is
    /// what this `serve` indexes (its `--source`).
    Retry {
        workflow_id: i64,
        step_id: String,
        item_id: Option<String>,
        indexed: Vec<Source>,
        reply: oneshot::Sender<RetryOutcome>,
    },
    /// From the API: the user resumes a stopped Workflow. `indexed` is as
    /// for [`Request::Retry`].
    Resume {
        workflow_id: i64,
        indexed: Vec<Source>,
        reply: oneshot::Sender<ResumeOutcome>,
    },
}

/// The handle on the Workflows: cheap to clone, every method talks to the
/// manager thread through a channel.
#[derive(Clone)]
pub struct Workflows {
    requests: Sender<Request>,
    changes: broadcast::Sender<WorkflowChange>,
    /// What the engine runs, for the agent checks of the Triggers, which run
    /// the Sources the same way.
    config: WorkflowConfig,
    /// The `git` of [`WorkflowConfig`], for the checks the API makes before
    /// a launch.
    git: Git,
    /// The directory item worktrees are created under, for the API's
    /// directory list.
    worktree_root: PathBuf,
    _quit: Arc<Quit>,
}

/// Ends the manager thread when the last [`Workflows`] handle is dropped:
/// the manager and its helper threads hold senders to its own channel, so
/// the channel never closes by itself.
struct Quit(Sender<Request>);

impl Drop for Quit {
    fn drop(&mut self) {
        let _ = self.0.send(Request::Quit);
    }
}

impl Workflows {
    /// Starts the manager thread, which records through `writer`, reads
    /// the Archive at `db_path`, opens the Terminals of interactive steps
    /// through `terminals` and learns what happens to them from
    /// `step_events`, the receiving end of the channel `terminals` was
    /// started with.
    pub fn start(
        config: WorkflowConfig,
        db_path: PathBuf,
        writer: Sender<WriterRequest>,
        terminals: Terminals,
        step_events: Receiver<StepEvent>,
    ) -> Workflows {
        let (requests, inbox) = mpsc::channel();
        let (changes, _) = broadcast::channel(CHANGES_CAPACITY);
        let git = config.git.clone();
        let worktree_root = config.worktree_root.clone();
        let shared_config = config.clone();
        let manager = Manager {
            config,
            db_path,
            writer,
            terminals,
            requests: requests.clone(),
            changes: changes.clone(),
            active: HashMap::new(),
            stopping: HashSet::new(),
            epochs: 0,
            queue: Vec::new(),
            queue_recorded: HashSet::new(),
            placing: false,
            opencode_ids: OpenCodeIds::default(),
            last_turns: HashMap::new(),
        };
        thread::spawn(move || manager.run(inbox));
        {
            // The manager reads one channel: the step events join it.
            let requests = requests.clone();
            thread::spawn(move || {
                for event in step_events {
                    if requests.send(Request::StepEvent(event)).is_err() {
                        break;
                    }
                }
            });
        }
        Workflows {
            _quit: Arc::new(Quit(requests.clone())),
            requests,
            changes,
            config: shared_config,
            git,
            worktree_root,
        }
    }

    /// Follows the Agent turn of the Main agent of the sessions of the units
    /// in their Step terminal (ADR 0048): `changes` are the Session changes
    /// the writer thread sends after indexing, the Agent turn attached in
    /// memory. A unit is `running` while that turn is in progress and
    /// `waiting` for the user once it has ended. Runs on a thread of its own
    /// until `changes` closes.
    pub fn follow_agent_turns(&self, changes: Receiver<archive::SessionChange>) {
        let requests = self.requests.clone();
        thread::spawn(move || {
            for change in changes {
                if requests.send(Request::SessionChange(change)).is_err() {
                    break;
                }
            }
        });
    }

    /// What the engine runs: the program of each Source, how long it waits
    /// for a session to be indexed and how long a killed process has to end.
    pub fn config(&self) -> &WorkflowConfig {
        &self.config
    }

    /// The directory item worktrees are created under: a Workflow never
    /// runs in one of them.
    pub fn worktree_root(&self) -> &Path {
        &self.worktree_root
    }

    /// The `git` of the engine (the `PATH` `serve` was started with), for
    /// the Repository status (ADR 0015).
    pub fn git(&self) -> &Git {
        &self.git
    }

    /// The `git diff` text between the Diff base `base` and the working tree
    /// `dir` as it is now: what a live Step diff shows. Runs `git`: call it
    /// off the async runtime and off the manager thread. It only reads the
    /// repository and writes git objects, so it may run next to a merge.
    pub fn live_diff(&self, dir: &Path, base: &str) -> Result<String> {
        self.git.diff_from(dir, base)
    }

    /// Why a template with a parallel step cannot run in `cwd` for a
    /// project rooted at `project_root` ([`parallel_refusal`]), with this
    /// engine's `git`. Runs `git`: call it off the async runtime.
    pub fn parallel_refusal(
        &self,
        steps: &[Step],
        cwd: &Path,
        project_root: &Path,
    ) -> Option<String> {
        parallel_refusal(&self.git, steps, cwd, project_root)
    }

    /// Every change of a Workflow from now on.
    pub fn subscribe(&self) -> broadcast::Receiver<WorkflowChange> {
        self.changes.subscribe()
    }

    /// Records the Workflow and its pending steps, then starts the steps
    /// that need nothing: its id, once that is done. The later steps start
    /// as their needed steps end.
    pub async fn launch(&self, launch: LaunchWorkflow) -> Result<i64> {
        let (reply, answer) = oneshot::channel();
        self.requests
            .send(Request::Launch {
                launch: Box::new(launch),
                reply,
            })
            .map_err(|_| manager_gone())?;
        answer.await.map_err(|_| manager_gone())?
    }

    /// Approves the deliverable of the `waiting` step `step_id` (item
    /// `item_id` of a repeated step, required for one): it is
    /// `done` and what needs it starts.
    pub async fn approve(
        &self,
        workflow_id: i64,
        step_id: &str,
        item_id: Option<&str>,
    ) -> Result<GateOutcome> {
        let (reply, answer) = oneshot::channel();
        self.requests
            .send(Request::Approve {
                workflow_id,
                step_id: step_id.to_string(),
                item_id: item_id.map(str::to_string),
                reply,
            })
            .map_err(|_| manager_gone())?;
        answer.await.map_err(|_| manager_gone())
    }

    /// Refuses the deliverable of the `waiting` step `step_id` (or its item
    /// `item_id`, as for [`Workflows::approve`]): its session is resumed
    /// with `comment`, it is `running` again and gated once more with the
    /// new deliverable.
    pub async fn refuse(
        &self,
        workflow_id: i64,
        step_id: &str,
        item_id: Option<&str>,
        comment: &str,
    ) -> Result<GateOutcome> {
        let (reply, answer) = oneshot::channel();
        self.requests
            .send(Request::Refuse {
                workflow_id,
                step_id: step_id.to_string(),
                item_id: item_id.map(str::to_string),
                comment: comment.to_string(),
                reply,
            })
            .map_err(|_| manager_gone())?;
        answer.await.map_err(|_| manager_gone())
    }

    /// Stops the running or waiting Workflow `workflow_id` for the user:
    /// the process group of each running step gets `SIGTERM`, then
    /// `SIGKILL` if it is still there after the configured grace; the
    /// running and waiting steps are `stopped` and the Workflow records
    /// reason `user` and its end date. Returns once the processes are gone.
    pub async fn stop(&self, workflow_id: i64) -> Result<StopOutcome> {
        let (reply, answer) = oneshot::channel();
        self.requests
            .send(Request::Stop { workflow_id, reply })
            .map_err(|_| manager_gone())?;
        answer.await.map_err(|_| manager_gone())
    }

    /// Cancels the Workflow `workflow_id` for the user (milestone 6g, ADR
    /// 0021): a `running` or `waiting` one is stopped first, as
    /// [`Workflows::stop`] does, and the answer comes once no Source is
    /// left; a `stopped` or `failed` one records its cancellation date and
    /// nothing else. It can no longer be resumed, retried or taken over.
    pub async fn cancel(&self, workflow_id: i64) -> Result<CancelOutcome> {
        let (reply, answer) = oneshot::channel();
        self.requests
            .send(Request::Cancel { workflow_id, reply })
            .map_err(|_| manager_gone())?;
        answer.await.map_err(|_| manager_gone())
    }

    /// Stops every Workflow like [`Workflows::stop`], with reason `serve`,
    /// and returns once their processes are gone, so `serve` may end right
    /// after without leaving a Source running.
    pub async fn shutdown(&self) {
        let (reply, answer) = oneshot::channel();
        if self.requests.send(Request::Shutdown { reply }).is_ok() {
            let _ = answer.await;
        }
    }

    /// Ends the interactive step `step_id` (or its item `item_id`, as for
    /// [`Workflows::approve`]), `waiting` for the user ("Step done"): reads
    /// the last Marked reply of its session, now, as its deliverable. It is
    /// `done`, what needs it starts, then its Terminal is closed. Returns
    /// once that is done, or why it was not.
    pub async fn step_done(
        &self,
        workflow_id: i64,
        step_id: &str,
        item_id: Option<&str>,
    ) -> Result<DoneOutcome> {
        let (reply, answer) = oneshot::channel();
        self.requests
            .send(Request::StepDone {
                workflow_id,
                step_id: step_id.to_string(),
                item_id: item_id.map(str::to_string),
                reply,
            })
            .map_err(|_| manager_gone())?;
        answer.await.map_err(|_| manager_gone())
    }

    /// Reopens the Terminal of the interactive step `step_id` (or its item
    /// `item_id`, as for [`Workflows::approve`]), `waiting` for the user:
    /// its session is resumed with the step's flags and no prompt in a new
    /// Terminal, unless a Terminal still runs it (then that one is the
    /// answer and nothing starts).
    pub async fn reopen(
        &self,
        workflow_id: i64,
        step_id: &str,
        item_id: Option<&str>,
    ) -> Result<ReopenOutcome> {
        let (reply, answer) = oneshot::channel();
        self.requests
            .send(Request::Reopen {
                workflow_id,
                step_id: step_id.to_string(),
                item_id: item_id.map(str::to_string),
                reply,
            })
            .map_err(|_| manager_gone())?;
        answer.await.map_err(|_| manager_gone())
    }

    /// Takes over the autonomous step `step_id` (or its item `item_id`, as
    /// for [`Workflows::approve`]), `failed` with a session or `waiting`
    /// for its gate: its session is resumed with the step's flags and no
    /// prompt in a new Terminal, and it is `waiting` for the user. A
    /// Workflow the engine no longer holds is loaded back from the Archive
    /// first.
    pub async fn takeover(
        &self,
        workflow_id: i64,
        step_id: &str,
        item_id: Option<&str>,
    ) -> Result<TakeoverOutcome> {
        let (reply, answer) = oneshot::channel();
        self.requests
            .send(Request::Takeover {
                workflow_id,
                step_id: step_id.to_string(),
                item_id: item_id.map(str::to_string),
                reply,
            })
            .map_err(|_| manager_gone())?;
        answer.await.map_err(|_| manager_gone())
    }

    /// Retries the `failed` step `step_id` (or its item `item_id`, as for
    /// [`Workflows::approve`]; a repeated step addressed without an item
    /// retries its failed item): its current session becomes an earlier
    /// one and it runs again in a new session built from its prompt, never
    /// a resume. A Workflow the engine no longer holds (failed) is loaded
    /// back from the Archive first. `indexed` is what this `serve`
    /// indexes: a Source of the steps that may start must be among them.
    pub async fn retry(
        &self,
        workflow_id: i64,
        step_id: &str,
        item_id: Option<&str>,
        indexed: Vec<Source>,
    ) -> Result<RetryOutcome> {
        let (reply, answer) = oneshot::channel();
        self.requests
            .send(Request::Retry {
                workflow_id,
                step_id: step_id.to_string(),
                item_id: item_id.map(str::to_string),
                indexed,
                reply,
            })
            .map_err(|_| manager_gone())?;
        answer.await.map_err(|_| manager_gone())
    }

    /// Resumes the stopped Workflow `workflow_id` (by the user, or because
    /// `serve` stopped): each step and item the stop left `stopped` goes
    /// back where it was ([`execution::resume_action`]), then the steps
    /// whose needs are done start. Refused while the Workflow's Stop is
    /// still ending its processes. `indexed` is what this `serve` indexes:
    /// a Source of the steps that may run must be among them.
    pub async fn resume(&self, workflow_id: i64, indexed: Vec<Source>) -> Result<ResumeOutcome> {
        let (reply, answer) = oneshot::channel();
        self.requests
            .send(Request::Resume {
                workflow_id,
                indexed,
                reply,
            })
            .map_err(|_| manager_gone())?;
        answer.await.map_err(|_| manager_gone())
    }
}

fn manager_gone() -> anyhow::Error {
    anyhow!("the workflow manager thread is gone")
}

/// What runs one session: a step that does not repeat (`item_id` `None`),
/// or one item of a repeated step (spec #123, ADR 0010). A repeated step has
/// no unit of its own: its actions name an item.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Unit {
    step_id: String,
    item_id: Option<String>,
}

impl Unit {
    fn step(step_id: &str) -> Unit {
        Unit {
            step_id: step_id.to_string(),
            item_id: None,
        }
    }

    fn item(step_id: &str, item_id: &str) -> Unit {
        Unit {
            step_id: step_id.to_string(),
            item_id: Some(item_id.to_string()),
        }
    }
}

/// The frozen items of a repeated step, in the order of their block, and
/// the status of each.
struct RepeatedItems {
    items: Vec<Item>,
    statuses: Vec<StepStatus>,
}

/// A Workflow the manager still advances: its frozen steps, what it knows
/// of each, until every step is done, failed or can never start.
struct ActiveWorkflow {
    project_id: i64,
    name: String,
    /// The paths of each step's skills, resolved at launch, by step id.
    skill_paths: HashMap<String, Vec<String>>,
    /// The Include commits frozen with the Workflow, by alias.
    includes: BTreeMap<String, FrozenInclude>,
    /// The text the user gave each step that declares an `input`, frozen
    /// with the Workflow, by step id.
    inputs: HashMap<String, String>,
    /// The text the user gave each Workflow input the template declares
    /// (ADR 0031), frozen with the Workflow, by input id.
    workflow_inputs: BTreeMap<String, String>,
    cwd: PathBuf,
    steps: Vec<Step>,
    /// One per step, in the same order. The status of a repeated step is
    /// the one derived from its items once they are frozen.
    statuses: Vec<StepStatus>,
    /// The items of each repeated step whose upstream step is done, by
    /// step id.
    repeated: HashMap<String, RepeatedItems>,
    /// The session of each step or item that has one.
    sessions: HashMap<Unit, String>,
    /// The deliverable of each step or item that has one; a repeated step's
    /// is the concatenation of its items', once they are all done.
    deliverables: HashMap<Unit, String>,
    /// How many Marked replies the main agent of each session had when its
    /// deliverable was read: a resume must add one.
    marked_replies: HashMap<Unit, usize>,
    /// The Item worktree and branch of each item of a parallel step that
    /// has been started (kept once it is done: where it ran).
    worktrees: HashMap<Unit, ItemWorktree>,
    /// The Conflict resolution each item recorded (ADR 0028), as the
    /// Archive holds it: read back on a reload, forgotten by a Retry.
    conflicts: HashMap<Unit, ItemConflict>,
    /// The process of each running step or item (its pid, also its process
    /// group's id).
    processes: HashMap<Unit, Process>,
    /// The id of the open Terminal of each interactive step or item. Kept
    /// in memory only: a Terminal does not survive a restart either.
    terminals: HashMap<Unit, String>,
    /// The steps and items whose Terminal's Source exited: the Terminal is
    /// still theirs, to close or to reopen, but nothing runs in it, so its
    /// unit cannot be `running`.
    exited_terminals: HashSet<Unit>,
    /// The units whose Terminal was opened without a prompt (Takeover,
    /// Reopen terminal, the `ReopenTerminal` action of Resume), with how many
    /// turn facts their session held then: until a Session change reports
    /// more, the session's Agent turn is the one it stopped in, not an
    /// agent at work (ADR 0048). A unit that moves to another session
    /// (`/clear`) loses its record.
    stale_turns: HashMap<Unit, usize>,
    /// The steps and items the user is ending, whose session is being read:
    /// a second "Step done" waits for the first.
    ending: HashSet<Unit>,
    /// The steps and items the user took over.
    taken_over: HashSet<Unit>,
    /// The steps and items the user is retrying: the next write of each is
    /// the Retry's (see [`archive::StepUpdate::retried`]).
    retrying: HashSet<Unit>,
    /// The Diff base of each step or item that has started (ADR 0014): the
    /// git tree of its directory, recorded just before its first start.
    diff_bases: HashMap<Unit, String>,
    /// What the Step diff of a step or item learned that its next write
    /// records: its base (or why there is none) with its start, its frozen
    /// text (or why there is none) with the change that follows its
    /// process's exit.
    diff_pending: HashMap<Unit, DiffUpdate>,
    /// Which run of the Workflow in `active` this is (a Stop and a Resume
    /// make two): the requests of the threads of a process carry it, so
    /// those of a process an earlier run killed are ignored.
    epoch: u64,
}

impl ActiveWorkflow {
    fn index_of(&self, step_id: &str) -> Option<usize> {
        self.steps.iter().position(|step| step.id == step_id)
    }

    /// The step a unit runs.
    fn step(&self, unit: &Unit) -> Option<&Step> {
        self.index_of(&unit.step_id).map(|index| &self.steps[index])
    }

    /// The item a unit runs, if it is an item.
    fn item(&self, unit: &Unit) -> Option<&Item> {
        let item_id = unit.item_id.as_ref()?;
        let repeated = self.repeated.get(&unit.step_id)?;
        repeated.items.iter().find(|item| &item.id == item_id)
    }

    /// The directory a unit's sessions run in: the Item worktree of an
    /// item of a parallel step, else the Workflow's directory.
    fn cwd_of(&self, unit: &Unit) -> PathBuf {
        match self.worktrees.get(unit) {
            Some(worktree) => PathBuf::from(&worktree.path),
            None => self.cwd.clone(),
        }
    }

    /// Whether the item `unit` runs in an Item worktree of its own: it
    /// belongs to a parallel step.
    fn runs_in_worktree(&self, unit: &Unit) -> bool {
        unit.item_id.is_some() && self.step(unit).is_some_and(|step| step.parallel)
    }

    /// The Item worktree recorded for `unit` when its directory is gone: a
    /// session of the item must never resume somewhere else than where its
    /// work is. `None` for a unit with no worktree, or whose worktree is
    /// there.
    fn missing_worktree(&self, unit: &Unit) -> Option<PathBuf> {
        let path = PathBuf::from(&self.worktrees.get(unit)?.path);
        (!path.is_dir()).then_some(path)
    }

    /// The other item of the step of `unit` that is active when that step
    /// runs its items one at a time ([`execution::other_active_item`]).
    fn other_active_item(&self, unit: &Unit) -> Option<String> {
        let item_id = unit.item_id.as_deref()?;
        let step = &self.steps[self.index_of(&unit.step_id)?];
        let repeated = self.repeated.get(&unit.step_id)?;
        execution::other_active_item(&repeated.items, &repeated.statuses, step.parallel, item_id)
    }

    /// How many items of its parallel steps are active: an item `running`
    /// or in its Step terminal takes a place, one waiting for its gate,
    /// done, failed, stopped or `pending` holds none.
    fn places_taken(&self) -> usize {
        let mut taken = 0;
        for (step_id, repeated) in &self.repeated {
            let Some(step) = self.index_of(step_id).map(|index| &self.steps[index]) else {
                continue;
            };
            if !step.parallel {
                continue;
            }
            for (item, status) in repeated.items.iter().zip(&repeated.statuses) {
                if self.is_working(step, *status, &Unit::item(step_id, &item.id)) {
                    taken += 1;
                }
            }
        }
        taken
    }

    /// The units whose Step diff is live: every step that does not repeat
    /// and every item that is `running` or in its Step terminal (an
    /// interactive or taken-over one). A step waiting for its gate is not:
    /// its diff was frozen when its process exited. Nor is an item in
    /// Conflict resolution (ADR 0028): its diff was frozen before the
    /// failed merge and stays that text, a new freeze would mix in the other
    /// items' work its worktree merged in.
    fn working_units(&self) -> Vec<Unit> {
        let mut units = Vec::new();
        for (step, status) in self.steps.iter().zip(&self.statuses) {
            let Some(repeated) = self.repeated.get(&step.id) else {
                let unit = Unit::step(&step.id);
                if self.is_working(step, *status, &unit) {
                    units.push(unit);
                }
                continue;
            };
            for (item, status) in repeated.items.iter().zip(&repeated.statuses) {
                let unit = Unit::item(&step.id, &item.id);
                if self.is_working(step, *status, &unit) && !self.in_resolution(*status, &unit) {
                    units.push(unit);
                }
            }
        }
        units
    }

    /// Whether a unit of `status` is in Conflict resolution: `running` with
    /// a recorded conflict (a conflict is recorded only by the change that
    /// opens a resolution, and a Retry forgets it; a Takeover leaves the
    /// item `waiting`). So the process a running item tracks is its
    /// resolution's exactly when this holds, and an item left so by a
    /// previous `serve` is in resolution too. A unit in its Step terminal
    /// never is, whatever its status: the user holds it.
    fn in_resolution(&self, status: StepStatus, unit: &Unit) -> bool {
        status == StepStatus::Running
            && self.conflicts.contains_key(unit)
            && !self.in_its_step_terminal(status, unit)
    }

    /// Whether a unit of `status` is in its Step terminal
    /// ([`execution::in_step_terminal`]).
    fn in_its_step_terminal(&self, status: StepStatus, unit: &Unit) -> bool {
        self.step(unit).is_some_and(|step| {
            execution::in_step_terminal(step, status, self.taken_over.contains(unit))
        })
    }

    /// The status of a unit in its Step terminal ([`ActiveWorkflow::status_of`]),
    /// or `None` when it is not in its Step terminal.
    fn step_terminal_status(&self, unit: &Unit) -> Option<StepStatus> {
        self.status_of(unit)
            .filter(|status| self.in_its_step_terminal(*status, unit))
    }

    /// Whether the Terminal of `unit` runs its Source: it has one, and the
    /// Source did not exit.
    fn has_live_terminal(&self, unit: &Unit) -> bool {
        self.terminals.contains_key(unit) && !self.exited_terminals.contains(unit)
    }

    /// Whether a unit of `step` in `status` works: it is `running` or in
    /// its Step terminal.
    fn is_working(&self, step: &Step, status: StepStatus, unit: &Unit) -> bool {
        status == StepStatus::Running
            || execution::in_step_terminal(step, status, self.taken_over.contains(unit))
    }

    /// The status of a unit: its step's, or its item's.
    fn status_of(&self, unit: &Unit) -> Option<StepStatus> {
        let index = self.index_of(&unit.step_id)?;
        let Some(item_id) = &unit.item_id else {
            return Some(self.statuses[index]);
        };
        let repeated = self.repeated.get(&unit.step_id)?;
        let position = repeated.items.iter().position(|item| &item.id == item_id)?;
        Some(repeated.statuses[position])
    }

    /// Moves a unit to `status` in memory; for an item, its repeated step
    /// takes the status derived from its items. `false` for an unknown
    /// unit.
    fn put_status(&mut self, unit: &Unit, status: StepStatus) -> bool {
        let Some(index) = self.index_of(&unit.step_id) else {
            return false;
        };
        let Some(item_id) = &unit.item_id else {
            self.statuses[index] = status;
            return true;
        };
        let Some(repeated) = self.repeated.get_mut(&unit.step_id) else {
            return false;
        };
        let Some(position) = repeated.items.iter().position(|item| &item.id == item_id) else {
            return false;
        };
        repeated.statuses[position] = status;
        self.statuses[index] = execution::repeated_step_status(&repeated.items, &repeated.statuses);
        true
    }

    /// The unit an action addresses: item `item_id` of repeated step
    /// `step_id` (`None` for an item the step does not have, or while its
    /// items are not frozen), or the step itself when no item is named.
    /// A repeated step has no unit of its own: its actions name an item.
    fn addressed_unit(&self, step_id: &str, item_id: Option<&str>) -> Option<Unit> {
        let index = self.index_of(step_id)?;
        let Some(item_id) = item_id else {
            return self.steps[index]
                .for_each
                .is_none()
                .then(|| Unit::step(step_id));
        };
        let repeated = self.repeated.get(step_id)?;
        repeated
            .items
            .iter()
            .find(|item| item.id == item_id)
            .map(|item| Unit::item(step_id, &item.id))
    }

    /// Whether another step repeats over step `step_id`: its deliverable
    /// must hold the items block.
    fn is_upstream(&self, step_id: &str) -> bool {
        self.steps
            .iter()
            .any(|step| step.for_each.as_deref() == Some(step_id))
    }
}

/// The manager thread's state.
struct Manager {
    config: WorkflowConfig,
    db_path: PathBuf,
    writer: Sender<WriterRequest>,
    /// Opens the Terminals of interactive steps.
    terminals: Terminals,
    /// Handed to the threads of each process to report back.
    requests: Sender<Request>,
    changes: broadcast::Sender<WorkflowChange>,
    active: HashMap<i64, ActiveWorkflow>,
    /// The Workflows the user stopped whose processes and Terminals are
    /// not all gone yet: they cannot be resumed meanwhile.
    stopping: HashSet<i64>,
    /// The last [`ActiveWorkflow::epoch`] given.
    epochs: u64,
    /// The items of parallel steps that are ready and wait for a place, in
    /// the order they became ready, all Workflows together.
    queue: Vec<(i64, Unit)>,
    /// The entries of `queue` whose `queue` interval is in the Status
    /// history already.
    queue_recorded: HashSet<(i64, Unit)>,
    /// Whether [`Manager::fill_places`] is running.
    placing: bool,
    /// Creates the session ids of OpenCode steps.
    opencode_ids: OpenCodeIds,
    /// The Agent turn of the Main agent of every session indexed since
    /// `serve` started, by (Source, session id): a Source names its session
    /// (oh-my-pi's state file) after the session was indexed, and that
    /// session's turn is then known already.
    /// With how many turn facts it holds.
    last_turns: HashMap<(String, String), (Option<AgentTurn>, usize)>,
}

impl Manager {
    fn run(mut self, inbox: Receiver<Request>) {
        // Before the first request is read: nothing survives a restart, so
        // no Workflow may claim to run while nothing runs it.
        self.stop_left_in_progress();
        for request in inbox {
            match request {
                Request::Launch { launch, reply } => {
                    let _ = reply.send(self.launch(*launch));
                }
                Request::SessionKnown {
                    workflow_id,
                    epoch,
                    unit,
                    session_id,
                } => {
                    if self.is_epoch(workflow_id, epoch) && self.is_running(workflow_id, &unit) {
                        self.set_status(
                            workflow_id,
                            &unit,
                            StepStatus::Running,
                            Change::session(session_id),
                        );
                    }
                }
                Request::Exited {
                    workflow_id,
                    epoch,
                    unit,
                    failure,
                    fallback,
                } => {
                    if self.is_epoch(workflow_id, epoch) {
                        self.exited(workflow_id, &unit, failure, fallback);
                    }
                }
                Request::Delivered {
                    workflow_id,
                    epoch,
                    unit,
                    result,
                } => {
                    if self.is_epoch(workflow_id, epoch) {
                        self.delivered(workflow_id, &unit, result);
                    }
                }
                Request::Approve {
                    workflow_id,
                    step_id,
                    item_id,
                    reply,
                } => {
                    let _ = reply.send(self.approve(workflow_id, &step_id, item_id.as_deref()));
                }
                Request::Refuse {
                    workflow_id,
                    step_id,
                    item_id,
                    comment,
                    reply,
                } => {
                    let _ = reply.send(self.refuse(
                        workflow_id,
                        &step_id,
                        item_id.as_deref(),
                        &comment,
                    ));
                }
                Request::Stop { workflow_id, reply } => {
                    match self.stop(workflow_id, StopReason::User) {
                        Some(stopped) => {
                            self.stopping.insert(workflow_id);
                            // The Workflow's places are free.
                            self.fill_places();
                            let requests = self.requests.clone();
                            self.end_then(stopped, move || {
                                // Sent before the answer: a Resume asked
                                // once the Stop answered finds it ended.
                                let _ = requests.send(Request::StopEnded { workflow_id });
                                let _ = reply.send(StopOutcome::Stopped);
                            });
                        }
                        None => {
                            let _ = reply.send(StopOutcome::NotRunning);
                        }
                    }
                }
                Request::StopEnded { workflow_id } => {
                    self.stopping.remove(&workflow_id);
                }
                Request::Cancel { workflow_id, reply } => self.cancel(workflow_id, reply),
                Request::Shutdown { reply } => {
                    // The manager waits itself (unlike for a user's Stop):
                    // a second shutdown, queued behind this one, is only
                    // answered once every process is gone.
                    let ids: Vec<i64> = self.active.keys().copied().collect();
                    let mut ended = Ended::default();
                    for id in ids {
                        if let Some(stopped) = self.stop(id, StopReason::Serve) {
                            ended.processes.extend(stopped.processes);
                            ended.terminals.extend(stopped.terminals);
                        }
                    }
                    ended.wait(&self.terminals, self.config.kill_grace);
                    let _ = reply.send(());
                }
                Request::Quit => break,
                Request::StepEvent(event) => self.step_event(event),
                Request::SessionChange(change) => self.agent_turn_changed(change),
                Request::StepDone {
                    workflow_id,
                    step_id,
                    item_id,
                    reply,
                } => self.step_done(workflow_id, step_id, item_id, reply),
                Request::DoneRead {
                    workflow_id,
                    epoch,
                    unit,
                    result,
                    reply,
                } => {
                    let outcome = if self.is_epoch(workflow_id, epoch) {
                        self.done_read(workflow_id, &unit, result)
                    } else {
                        DoneOutcome::NotInStepTerminal
                    };
                    let _ = reply.send(outcome);
                }
                Request::Reopen {
                    workflow_id,
                    step_id,
                    item_id,
                    reply,
                } => {
                    let _ = reply.send(self.reopen(workflow_id, &step_id, item_id.as_deref()));
                }
                Request::Takeover {
                    workflow_id,
                    step_id,
                    item_id,
                    reply,
                } => {
                    let _ = reply.send(self.takeover(workflow_id, &step_id, item_id.as_deref()));
                }
                Request::Retry {
                    workflow_id,
                    step_id,
                    item_id,
                    indexed,
                    reply,
                } => {
                    let _ =
                        reply.send(self.retry(workflow_id, &step_id, item_id.as_deref(), &indexed));
                }
                Request::Resume {
                    workflow_id,
                    indexed,
                    reply,
                } => {
                    let _ = reply.send(self.resume(workflow_id, &indexed));
                }
            }
        }
    }

    /// Stops, through the writer thread, every Workflow the Archive holds
    /// as in progress: a previous `serve` ended (or crashed) while it ran.
    fn stop_left_in_progress(&self) {
        let frozen = self.diffs_left_working();
        let stopped = ask_writer(&self.writer, |reply| {
            WriterRequest::StopWorkflowsInProgress { frozen, reply }
        });
        match stopped {
            Ok(stopped) => {
                for workflow in stopped {
                    self.announce(workflow.workflow_id, workflow.project_id);
                }
            }
            Err(err) => eprintln!("warning: cannot stop the workflows left in progress: {err:#}"),
        }
    }

    /// The Step diff of the units of every Workflow the Archive holds as in
    /// progress that were working when the previous `serve` ended, with
    /// their directories as they are now, for the startup stop. A Workflow
    /// that cannot be read is logged and freezes nothing: it is stopped all
    /// the same.
    fn diffs_left_working(&self) -> Vec<FrozenDiff> {
        let stored = archive::open_read_only(&self.db_path).and_then(|conn| {
            archive::workflows_in_progress(&conn)?
                .into_iter()
                .map(|id| Ok((id, archive::read_workflow(&conn, id)?)))
                .collect::<Result<Vec<_>>>()
        });
        let stored = match stored {
            Ok(stored) => stored,
            Err(err) => {
                eprintln!("warning: cannot read the workflows left in progress: {err:#}");
                return Vec::new();
            }
        };
        let mut frozen = Vec::new();
        for (workflow_id, workflow) in stored {
            let Some(workflow) = workflow else {
                continue;
            };
            match Manager::active_from(&workflow) {
                Ok(active) => {
                    frozen.extend(working_diffs(&self.config.git, workflow_id, &active));
                }
                Err(err) => {
                    eprintln!("warning: cannot freeze the diffs of workflow {workflow_id}: {err:#}")
                }
            }
        }
        frozen
    }

    /// Stops the Workflow the manager runs: it leaves `active` at once, so
    /// the exit of a killed step, the close of its Terminal, or a session
    /// read in flight, is ignored and nothing else starts; every running
    /// step's process group gets `SIGTERM` (the processes are returned,
    /// with the ids of the Terminals of its steps, for
    /// [`Manager::end_then`]); the stop is recorded (the running and
    /// waiting steps are `stopped`, the Step diff of those that were
    /// running or waiting for the user frozen in the same write, see
    /// [`working_diffs`]) and announced. `None` when the manager does not
    /// run it.
    fn stop(&mut self, workflow_id: i64, reason: StopReason) -> Option<Ended> {
        let (ended, recorded) = self.take_down(workflow_id, StopRecord::Stop(reason))?;
        if let Err(err) = recorded {
            eprintln!("warning: cannot record the stop of workflow {workflow_id}: {err:#}");
        }
        Some(ended)
    }

    /// What [`Manager::stop`] does, writing `record` instead of a plain
    /// stop when the user cancels: the processes and Terminals to end, and
    /// whether the write succeeded (the Workflow is gone from `active`
    /// either way).
    fn take_down(&mut self, workflow_id: i64, record: StopRecord) -> Option<(Ended, Result<()>)> {
        let frozen = self.freeze_working_units(workflow_id);
        let active = self.active.remove(&workflow_id)?;
        let processes: Vec<Process> = active.processes.into_values().collect();
        for process in &processes {
            signal_group(process.pid, libc::SIGTERM);
        }
        let recorded = match record {
            StopRecord::Stop(reason) => {
                ask_writer(&self.writer, |reply| WriterRequest::StopWorkflow {
                    workflow_id,
                    reason,
                    frozen,
                    reply,
                })
            }
            StopRecord::Cancel => ask_writer(&self.writer, |reply| WriterRequest::CancelWorkflow {
                workflow_id,
                frozen,
                reply,
            }),
        };
        self.announce(workflow_id, active.project_id);
        self.queue.retain(|(queued, _)| *queued != workflow_id);
        self.queue_recorded
            .retain(|(queued, _)| *queued != workflow_id);
        let ended = Ended {
            processes,
            terminals: active.terminals.into_values().collect(),
        };
        Some((ended, recorded))
    }

    /// The user cancels the Workflow `workflow_id` and `reply` is sent its
    /// outcome. A Workflow the manager runs (`running` or `waiting`) is
    /// stopped first, as a Stop does ([`Manager::take_down`]), the Stop
    /// and the cancellation being recorded in one write; the answer comes
    /// once no Source is left, and its places are free for the queue. Any
    /// other Workflow is read back from the Archive and must not be `done`
    /// ([`Manager::cancel_over`]). Either write is announced.
    fn cancel(&mut self, workflow_id: i64, reply: oneshot::Sender<CancelOutcome>) {
        let stored = match self.read_stored(workflow_id) {
            Ok(Some(stored)) => stored,
            Ok(None) => {
                let _ = reply.send(CancelOutcome::Unknown);
                return;
            }
            Err(err) => {
                let _ = reply.send(CancelOutcome::Failed(format!("{err:#}")));
                return;
            }
        };
        if stored.cancelled_at.is_some() {
            let _ = reply.send(CancelOutcome::AlreadyCancelled);
            return;
        }
        if let Some((ended, recorded)) = self.take_down(workflow_id, StopRecord::Cancel) {
            // The Workflow's places are free.
            self.fill_places();
            let recorded_ok = recorded.is_ok();
            let outcome = match recorded {
                Ok(()) => CancelOutcome::Cancelled,
                Err(err) => CancelOutcome::Failed(format!("cannot record the cancel: {err:#}")),
            };
            let cleanup = recorded_ok.then(|| self.worktree_cleaner());
            self.end_then(ended, move || {
                // The running step has stopped: nothing of the Workflow
                // uses its worktree any more.
                if let Some(cleaner) = cleanup {
                    cleaner.run(workflow_id);
                }
                let _ = reply.send(outcome);
            });
            return;
        }
        let _ = reply.send(self.cancel_over(workflow_id, &stored));
    }

    /// The Cancel of a Workflow the manager does not run. A `stopped` one
    /// (a Stop still ending its processes included) or a `failed` one gets
    /// its cancellation date only. One the Archive still shows `running` or
    /// `waiting` (a Stop whose write failed left it out of the engine) gets
    /// the writes of a user's Stop with it: nothing runs, so no diff is
    /// frozen.
    fn cancel_over(&mut self, workflow_id: i64, stored: &StoredWorkflow) -> CancelOutcome {
        match view(stored) {
            Ok(view) => match view.status {
                WorkflowStatus::Done => return CancelOutcome::Done,
                WorkflowStatus::Cancelled => return CancelOutcome::AlreadyCancelled,
                WorkflowStatus::Stopped
                | WorkflowStatus::Failed
                | WorkflowStatus::Running
                | WorkflowStatus::Waiting => {}
            },
            Err(err) => return CancelOutcome::Failed(format!("{err:#}")),
        }
        let recorded = ask_writer(&self.writer, |reply| WriterRequest::CancelWorkflow {
            workflow_id,
            frozen: Vec::new(),
            reply,
        });
        if let Err(err) = recorded {
            return CancelOutcome::Failed(format!("cannot record the cancel: {err:#}"));
        }
        self.announce(workflow_id, stored.project_id);
        self.clean_up_worktree_later(workflow_id);
        CancelOutcome::Cancelled
    }

    /// What the Worktree cleanup of a Workflow needs, owned so that a helper
    /// thread can run it.
    fn worktree_cleaner(&self) -> WorktreeCleaner {
        WorktreeCleaner {
            db_path: self.db_path.clone(),
            writer: self.writer.clone(),
            terminals: self.terminals.clone(),
            git: self.config.git.clone(),
            changes: self.changes.clone(),
        }
    }

    /// Makes the Worktree cleanup of the Workflow on a helper thread: the
    /// manager never waits for git.
    fn clean_up_worktree_later(&self, workflow_id: i64) {
        let cleaner = self.worktree_cleaner();
        thread::spawn(move || cleaner.run(workflow_id));
    }

    /// Runs `then` on a helper thread once everything `ended` holds is gone
    /// ([`Ended::wait`]). The manager never waits for it.
    fn end_then(&self, ended: Ended, then: impl FnOnce() + Send + 'static) {
        let grace = self.config.kill_grace;
        let terminals = self.terminals.clone();
        thread::spawn(move || {
            ended.wait(&terminals, grace);
            then();
        });
    }

    /// Records the Workflow through the writer thread, announces it, then
    /// starts its first steps.
    fn launch(&mut self, launch: LaunchWorkflow) -> Result<i64> {
        let template = workflow::check_frozen(&launch.workflow.template_text)
            .map_err(|errors| anyhow!("the template to launch is invalid: {errors:?}"))?;
        let project_id = launch.workflow.project_id;
        let name = launch.workflow.name.clone();
        let cwd = PathBuf::from(&launch.workflow.cwd);
        let inputs = launch
            .workflow
            .steps
            .iter()
            .filter_map(|step| Some((step.step_id.clone(), step.input.clone()?)))
            .collect();
        let workflow_inputs = launch.workflow.workflow_inputs.clone();
        let includes = launch.workflow.includes.clone();
        let workflow_id = ask_writer(&self.writer, |reply| WriterRequest::CreateWorkflow {
            workflow: Box::new(launch.workflow),
            firing: launch.firing,
            reply,
        })?;
        self.announce(workflow_id, project_id);
        self.hold(
            workflow_id,
            ActiveWorkflow {
                project_id,
                name,
                skill_paths: launch.skill_paths,
                includes,
                inputs,
                workflow_inputs,
                cwd,
                statuses: vec![StepStatus::Pending; template.steps.len()],
                steps: template.steps,
                repeated: HashMap::new(),
                sessions: HashMap::new(),
                deliverables: HashMap::new(),
                marked_replies: HashMap::new(),
                worktrees: HashMap::new(),
                conflicts: HashMap::new(),
                processes: HashMap::new(),
                terminals: HashMap::new(),
                exited_terminals: HashSet::new(),
                stale_turns: HashMap::new(),
                ending: HashSet::new(),
                taken_over: HashSet::new(),
                retrying: HashSet::new(),
                diff_bases: HashMap::new(),
                diff_pending: HashMap::new(),
                epoch: 0,
            },
        );
        self.start_ready_steps(workflow_id);
        Ok(workflow_id)
    }

    /// Starts advancing `active`, a new run of the Workflow: it gets the
    /// next epoch ([`ActiveWorkflow::epoch`]).
    fn hold(&mut self, workflow_id: i64, mut active: ActiveWorkflow) {
        self.epochs += 1;
        active.epoch = self.epochs;
        self.active.insert(workflow_id, active);
    }

    /// Whether the manager runs the Workflow now, in the run `epoch`.
    fn is_epoch(&self, workflow_id: i64, epoch: u64) -> bool {
        self.active
            .get(&workflow_id)
            .is_some_and(|active| active.epoch == epoch)
    }

    fn is_running(&self, workflow_id: i64, unit: &Unit) -> bool {
        self.active
            .get(&workflow_id)
            .is_some_and(|active| active.status_of(unit) == Some(StepStatus::Running))
    }

    /// The step or item the actions on step `step_id` (and item `item_id`,
    /// when named) address: see [`ActiveWorkflow::addressed_unit`].
    fn addressed_unit(
        &self,
        workflow_id: i64,
        step_id: &str,
        item_id: Option<&str>,
    ) -> Option<Unit> {
        self.active
            .get(&workflow_id)?
            .addressed_unit(step_id, item_id)
    }

    /// Starts every step of the Workflow that can start now.
    fn start_ready_steps(&mut self, workflow_id: i64) {
        let Some(active) = self.active.get(&workflow_id) else {
            return;
        };
        let ready = execution::startable_steps(&active.steps, &active.statuses, None);
        for step_id in ready {
            self.start_step(workflow_id, &step_id);
        }
    }

    /// Starts a step whose needed steps are done: a step that does not
    /// repeat runs; a repeated step starts the items that are ready.
    fn start_step(&mut self, workflow_id: i64, step_id: &str) {
        let Some(active) = self.active.get(&workflow_id) else {
            return;
        };
        let Some(step) = active.index_of(step_id).map(|i| &active.steps[i]) else {
            return;
        };
        if step.for_each.is_some() {
            self.start_next_item(workflow_id, step_id);
        } else {
            self.start_unit(workflow_id, Unit::step(step_id));
        }
    }

    /// Starts the head of the queue of items of parallel steps for each
    /// place that is free ([`ActiveWorkflow::places_taken`], all Workflows
    /// together, against `max_parallel_items`). An entry whose item is no
    /// longer ready (its Workflow stopped, say) is dropped. Starting an item
    /// changes statuses, which asks for places again: the call that is
    /// running does the work.
    fn fill_places(&mut self) {
        if self.placing {
            return;
        }
        self.placing = true;
        while !self.queue.is_empty() && self.places_taken() < self.config.max_parallel_items {
            let entry = self.queue.remove(0);
            self.queue_recorded.remove(&entry);
            let (workflow_id, unit) = entry;
            if self.is_ready_item(workflow_id, &unit) {
                self.start_unit(workflow_id, unit);
            }
        }
        self.placing = false;
        self.record_queue();
    }

    /// Writes the `queue` interval of each item that still waits for a place
    /// and has none yet (ADR 0019): an item that got its place at once
    /// never queued, so it has none. Its start, which is a status change,
    /// closes the interval in its own write.
    fn record_queue(&mut self) {
        let unrecorded: Vec<(i64, Unit)> = self
            .queue
            .iter()
            .filter(|entry| !self.queue_recorded.contains(*entry))
            .cloned()
            .collect();
        for entry in unrecorded {
            let (workflow_id, unit) = &entry;
            if let Some(item_id) = &unit.item_id {
                let recorded = ask_writer(&self.writer, |reply| WriterRequest::QueueUnit {
                    workflow_id: *workflow_id,
                    step_id: unit.step_id.clone(),
                    item_id: item_id.clone(),
                    reply,
                });
                if let Err(err) = recorded {
                    eprintln!(
                        "warning: cannot record that item {item_id} of step {} of workflow {workflow_id} waits for a place: {err:#}",
                        unit.step_id
                    );
                }
            }
            self.queue_recorded.insert(entry);
        }
    }

    /// The places taken by the items of parallel steps, all Workflows
    /// together.
    fn places_taken(&self) -> usize {
        self.active.values().map(ActiveWorkflow::places_taken).sum()
    }

    /// Whether the item `unit` is `pending` with its needs done.
    fn is_ready_item(&self, workflow_id: i64, unit: &Unit) -> bool {
        let Some(item_id) = &unit.item_id else {
            return false;
        };
        self.active
            .get(&workflow_id)
            .and_then(|active| active.repeated.get(&unit.step_id))
            .is_some_and(|repeated| {
                execution::ready_items(&repeated.items, &repeated.statuses, true).contains(item_id)
            })
    }

    /// Starts the items of the repeated step `step_id` that are ready
    /// ([`execution::ready_items`]): the `pending` items whose needs are
    /// done, all of them for a parallel step, else
    /// the first one, none while one is running, waiting or stopped (a
    /// `failed` one does not hold the others back). A step whose items were
    /// never frozen `failed`.
    fn start_next_item(&mut self, workflow_id: i64, step_id: &str) {
        let Some(active) = self.active.get(&workflow_id) else {
            return;
        };
        let Some(repeated) = active.repeated.get(step_id) else {
            let reason = format!("the items of step {step_id} are not frozen");
            return self.fail(workflow_id, &Unit::step(step_id), &reason);
        };
        let parallel = active
            .index_of(step_id)
            .is_some_and(|index| active.steps[index].parallel);
        let ready = execution::ready_items(&repeated.items, &repeated.statuses, parallel);
        if parallel {
            // Items of parallel steps wait for a place, together with those
            // of the other Workflows, first ready first served.
            for item_id in ready {
                let entry = (workflow_id, Unit::item(step_id, &item_id));
                if !self.queue.contains(&entry) {
                    self.queue.push(entry);
                }
            }
            return self.fill_places();
        }
        for item_id in ready {
            // An item that cannot start fails, which starts the items that
            // were left ready by itself: this one may have started already.
            let unit = Unit::item(step_id, &item_id);
            let pending = self
                .active
                .get(&workflow_id)
                .is_some_and(|active| active.status_of(&unit) == Some(StepStatus::Pending));
            if pending {
                self.start_unit(workflow_id, unit);
            }
        }
    }

    /// Runs one step or item: its prompt, then its process (autonomous) or
    /// its Terminal (interactive). An autonomous one is then `running`
    /// (with its session when it is known already), an interactive one
    /// `waiting` for the user. One that cannot start is `failed` at once.
    /// An item of a parallel step first gets its worktree
    /// ([`Manager::create_worktree`]), recorded with its start, and runs
    /// there.
    fn start_unit(&mut self, workflow_id: i64, unit: Unit) {
        let worktree = match self.create_worktree(workflow_id, &unit) {
            Ok(worktree) => worktree,
            Err(reason) => return self.fail(workflow_id, &unit, &reason),
        };
        if let (Some(worktree), Some(active)) = (&worktree, self.active.get_mut(&workflow_id)) {
            active.worktrees.insert(unit.clone(), worktree.clone());
        }
        self.record_diff_base(workflow_id, &unit);
        let (step, cwd, prompt) = match self.unit_prompt(workflow_id, &unit) {
            Ok(built) => built,
            Err(reason) => {
                let change = Change {
                    worktree,
                    ..Change::default()
                };
                self.freeze_diff(workflow_id, &unit);
                return self.fail_with(workflow_id, &unit, &reason, change);
            }
        };
        if step.interactive {
            return self.open_terminal(workflow_id, &unit, &step, prompt, worktree);
        }
        match self.spawn(workflow_id, &unit, &step, &cwd, &Run::New { prompt }) {
            Ok((session_id, process)) => {
                self.track(workflow_id, &unit, process);
                self.set_status(
                    workflow_id,
                    &unit,
                    StepStatus::Running,
                    Change {
                        session_id,
                        worktree,
                        new_run: true,
                        ..Change::default()
                    },
                );
            }
            Err(reason) => {
                let change = Change {
                    worktree,
                    ..Change::default()
                };
                self.freeze_diff(workflow_id, &unit);
                self.fail_with(workflow_id, &unit, &reason, change);
            }
        }
    }

    /// Creates the Item worktree of `unit` when it is an item of a parallel
    /// step (ADR 0013): `<worktree root>/<workflow id>/<item id>` on the new
    /// branch `encordia/<workflow id>/<item id>`, started from the current
    /// `HEAD` of the Workflow's directory, a detached one included. `Ok(None)`
    /// for any other unit. `Err` is git's message when the worktree or the
    /// branch cannot be created (a leftover directory, an existing branch).
    /// Item ids hold a-z, 0-9 and `-` only: they are safe in a path and a
    /// branch name. Git runs on the manager thread, so the git operations of
    /// a Workflow never overlap.
    fn create_worktree(
        &self,
        workflow_id: i64,
        unit: &Unit,
    ) -> std::result::Result<Option<ItemWorktree>, String> {
        let Some(active) = self.active.get(&workflow_id) else {
            return Ok(None);
        };
        let Some(item_id) = unit
            .item_id
            .as_deref()
            .filter(|_| active.runs_in_worktree(unit))
        else {
            return Ok(None);
        };
        let path = self
            .config
            .worktree_root
            .join(workflow_id.to_string())
            .join(item_id);
        let branch = format!("encordia/{workflow_id}/{item_id}");
        let git = &self.config.git;
        let head = git.head(&active.cwd).map_err(|err| format!("{err:#}"))?;
        git.add_worktree(&active.cwd, &branch, &path, &head)
            .map_err(|err| format!("{err:#}"))?;
        Ok(Some(ItemWorktree {
            path: path.to_string_lossy().into_owned(),
            branch,
        }))
    }

    /// The failure reason of the item `unit` when its worktree holds
    /// changes that are not committed (anything `git status --porcelain`
    /// reports, untracked files that are not ignored included): encordia
    /// never commits for the user, and a merge would lose them. `Ok` for a
    /// unit with no Item worktree. An `Err` is also git's message when it
    /// cannot say.
    fn check_worktree(&self, workflow_id: i64, unit: &Unit) -> std::result::Result<(), String> {
        let Some(worktree) = self
            .active
            .get(&workflow_id)
            .and_then(|active| active.worktrees.get(unit))
        else {
            return Ok(());
        };
        let files = self
            .config
            .git
            .uncommitted_files(Path::new(&worktree.path), true)
            .map_err(|err| format!("{err:#}"))?;
        if files.is_empty() {
            return Ok(());
        }
        Err(format!(
            "uncommitted changes in the item's worktree: {}",
            files.join(", ")
        ))
    }

    /// [`Manager::merge_item_checked`], the refusal as the failure reason
    /// of the item (or the `409` of "Step done").
    fn merge_item(
        &self,
        workflow_id: i64,
        unit: &Unit,
    ) -> std::result::Result<Option<ItemMerge>, String> {
        self.merge_item_checked(workflow_id, unit)
            .map_err(|refusal| refusal.reason("merge conflict"))
    }

    /// Merges the branch of the done item `unit` of a parallel step into the
    /// Workflow's directory with a merge commit (`--no-ff`), unless it holds
    /// no commit: then there is nothing to merge. encordia never stashes,
    /// commits or forces anything for the user, so first the item's worktree
    /// is checked again for uncommitted changes
    /// ([`Manager::check_worktree`]), then, when there is a merge to make,
    /// the Workflow's directory for tracked ones. A merge that fails is
    /// aborted. `Ok` is how the item was merged (`None` for a unit with no
    /// Item worktree), `Err` why it was not: a conflict keeps the files and
    /// the commit the Workflow's directory was at ([`MergeRefusal`]).
    fn merge_item_checked(
        &self,
        workflow_id: i64,
        unit: &Unit,
    ) -> std::result::Result<Option<ItemMerge>, MergeRefusal> {
        let Some(active) = self.active.get(&workflow_id) else {
            return Err(MergeRefusal::Other("the workflow is gone".to_string()));
        };
        let Some(worktree) = active.worktrees.get(unit) else {
            return Ok(None);
        };
        self.check_worktree(workflow_id, unit)
            .map_err(MergeRefusal::Other)?;
        let git = &self.config.git;
        let other = |err: anyhow::Error| MergeRefusal::Other(format!("{err:#}"));
        let new_commits = git
            .has_new_commits(&active.cwd, &worktree.branch)
            .map_err(other)?;
        if !new_commits {
            return Ok(Some(ItemMerge::Nothing));
        }
        let changed = git.uncommitted_files(&active.cwd, false).map_err(other)?;
        if !changed.is_empty() {
            return Err(MergeRefusal::Other(format!(
                "the workflow's directory has uncommitted changes: {}",
                changed.join(", ")
            )));
        }
        let message = format!(
            "Merge item {} of step {} (encordia workflow {})",
            unit.item_id.as_deref().unwrap_or_default(),
            unit.step_id,
            active.name
        );
        match git.merge_no_ff(&active.cwd, &worktree.branch, &message) {
            Ok(Merge::Merged(commit)) => Ok(Some(ItemMerge::Merged { commit })),
            Ok(Merge::Conflict(files)) => {
                // The merge is in progress: one that cannot be aborted
                // leaves the Workflow's directory mid-merge, which the user
                // must know.
                let abort_failure = git
                    .merge_abort(&active.cwd)
                    .err()
                    .map(|err| format!("{err:#}"));
                // What the item's session is told to merge: where the
                // directory is now, a detached `HEAD` included.
                // A `HEAD` that cannot be read fails the item with git's
                // message, as any other git error of the merge.
                let head = match abort_failure {
                    None => Some(git.head(&active.cwd).map_err(other)?),
                    Some(_) => None,
                };
                Err(MergeRefusal::Conflict {
                    files,
                    head,
                    abort_failure,
                })
            }
            Err(err) => {
                // Best effort: there is no merge to abort when git refused
                // to start one.
                let _ = git.merge_abort(&active.cwd);
                Err(other(err))
            }
        }
    }

    /// The Workflow's directory and the Item worktree of `unit`, `None`
    /// for a unit with none. Read before the item is `done`: that write
    /// may end the Workflow, which the engine then no longer holds.
    fn worktree_of(&self, workflow_id: i64, unit: &Unit) -> Option<(PathBuf, ItemWorktree)> {
        let active = self.active.get(&workflow_id)?;
        let worktree = active.worktrees.get(unit)?.clone();
        Some((active.cwd.clone(), worktree))
    }

    /// Removes the worktree of the merged item `unit` and deletes its
    /// branch (`to_remove`, from [`Manager::worktree_of`]). One that fails
    /// is logged: the item stays `done`.
    fn remove_worktree(
        &self,
        workflow_id: i64,
        unit: &Unit,
        to_remove: Option<(PathBuf, ItemWorktree)>,
    ) {
        let Some((cwd, worktree)) = to_remove else {
            return;
        };
        let git = &self.config.git;
        let removed = git
            .remove_worktree(&cwd, Path::new(&worktree.path))
            .and_then(|()| git.delete_branch(&cwd, &worktree.branch));
        if let Err(err) = removed {
            eprintln!(
                "warning: cannot clean up the worktree of item {} of workflow {workflow_id}: {err:#}",
                unit.item_id.as_deref().unwrap_or_default()
            );
        }
    }

    /// An item of a parallel step is done (its process exited for a step
    /// without a gate, or its gate was approved): its branch is merged
    /// first, then it is `done`, its worktree is removed and what needs it
    /// starts. A merge that conflicts starts the item's Conflict resolution
    /// ([`Manager::start_resolution`]) when it can; any other merge that
    /// fails `failed` the item instead, its worktree kept. Any other unit is
    /// just `done`. Only an item that nobody holds gets here: an interactive
    /// or taken-over item is ended by "Step done", which refuses a conflict
    /// with a `409`.
    fn complete(&mut self, workflow_id: i64, unit: &Unit, change: Change) {
        match self.merge_item_checked(workflow_id, unit) {
            Ok(merge) => self.finish_merged(workflow_id, unit, merge, change),
            Err(MergeRefusal::Conflict {
                files,
                head: Some(commit),
                abort_failure: None,
            }) => self.start_resolution(workflow_id, unit, change, ItemConflict { commit, files }),
            Err(refusal) => {
                let reason = refusal.reason("merge conflict");
                self.fail_with(workflow_id, unit, &reason, change);
            }
        }
    }

    /// The item `unit` was merged (`merge`): it is `done`, its worktree is
    /// removed and what needs it starts.
    fn finish_merged(
        &mut self,
        workflow_id: i64,
        unit: &Unit,
        merge: Option<ItemMerge>,
        change: Change,
    ) {
        let to_remove = self.worktree_of(workflow_id, unit);
        self.set_status(
            workflow_id,
            unit,
            StepStatus::Done,
            Change { merge, ..change },
        );
        self.remove_worktree(workflow_id, unit, to_remove);
        self.after_done(workflow_id, unit);
    }

    /// The merge of the item `unit` conflicted on `conflict` (ADR 0028): its
    /// own session is resumed, never forked, in its kept worktree with the
    /// step's Source, model, Effort and Permissions and the fixed
    /// instruction ([`workflow::conflict_instruction`]) as its message, the
    /// way a refused gate resumes it, and tracked like any item process.
    /// In one write the item stays `running` (it keeps its place among the
    /// parallel items), its `running` interval gives way to a `resolving`
    /// one, the conflict is recorded with `change` (the deliverable read
    /// at its process's exit, if it has just ended) and the Step diff and
    /// warning are left as they are. A session that cannot be resumed
    /// `failed` the item with the conflict recorded.
    fn start_resolution(
        &mut self,
        workflow_id: i64,
        unit: &Unit,
        change: Change,
        conflict: ItemConflict,
    ) {
        let Some(active) = self.active.get(&workflow_id) else {
            return;
        };
        let step = active.step(unit).expect("a known step").clone();
        let cwd = active.cwd_of(unit);
        let Some(session_id) = active.sessions.get(unit).cloned() else {
            return self.fail_with(
                workflow_id,
                unit,
                &resolution_failure(ProcessFailure::Exit("no session to resume".to_string())),
                Change {
                    conflict: Some(conflict),
                    ..change
                },
            );
        };
        let run = Run::Resume {
            session_id,
            comment: workflow::conflict_instruction(&conflict.commit, &conflict.files),
        };
        match self.spawn(workflow_id, unit, &step, &cwd, &run) {
            Ok((_, process)) => {
                self.track(workflow_id, unit, process);
                self.set_status(
                    workflow_id,
                    unit,
                    StepStatus::Running,
                    Change {
                        conflict: Some(conflict),
                        ..change
                    },
                );
            }
            Err(reason) => self.fail_with(
                workflow_id,
                unit,
                &resolution_failure(ProcessFailure::Exit(reason)),
                Change {
                    conflict: Some(conflict),
                    ..change
                },
            ),
        }
    }

    /// The failure reason of the item `unit` when the commit its Conflict
    /// resolution was told to merge is not an ancestor of its branch: a
    /// session that did nothing, or something else, is caught before the
    /// merge is run again. `Err` is also git's message when it cannot say.
    /// `Ok` for a unit with no Item worktree or no recorded conflict.
    fn check_resolution_merged(
        &self,
        workflow_id: i64,
        unit: &Unit,
    ) -> std::result::Result<(), String> {
        let Some(active) = self.active.get(&workflow_id) else {
            return Ok(());
        };
        let (Some(worktree), Some(conflict)) =
            (active.worktrees.get(unit), active.conflicts.get(unit))
        else {
            return Ok(());
        };
        match self
            .config
            .git
            .is_ancestor(&active.cwd, &conflict.commit, &worktree.branch)
        {
            Ok(true) => Ok(()),
            Ok(false) => Err(format!(
                "conflict resolution did not merge {}",
                conflict.commit
            )),
            Err(err) => Err(format!("{err:#}")),
        }
    }

    /// The process of the Conflict resolution of the item `unit` ended with
    /// `failure` (`None` for exit code `0`). In this order, the first that
    /// fails `failed` the item with its worktree, branch and conflict kept:
    /// the exit, uncommitted changes in its worktree, the recorded commit
    /// not merged into its branch, then the merge run again (a conflict is
    /// a failure, never a second resolution). A merge that passes makes it
    /// `done` as any merged item, with no Marked reply read and its
    /// deliverable unchanged.
    fn resolution_ended(&mut self, workflow_id: i64, unit: &Unit, failure: Option<ProcessFailure>) {
        if let Some(failure) = failure {
            return self.fail(workflow_id, unit, &resolution_failure(failure));
        }
        if let Err(reason) = self
            .check_worktree(workflow_id, unit)
            .and_then(|()| self.check_resolution_merged(workflow_id, unit))
        {
            return self.fail(workflow_id, unit, &reason);
        }
        match self.merge_item_checked(workflow_id, unit) {
            Ok(merge) => self.finish_merged(workflow_id, unit, merge, Change::default()),
            Err(refusal) => {
                let reason = refusal.reason("merge conflict after a conflict resolution");
                self.fail(workflow_id, unit, &reason);
            }
        }
    }

    /// Throws away the worktree of the item `unit` and its branch, whatever
    /// they hold (`git worktree remove --force`, `git branch -D`): the
    /// failed attempt's commits are on no branch any more, Take over is how
    /// to keep them. A worktree or branch already gone is no error. The
    /// item no longer has a worktree, until it starts again. `Err` is
    /// git's message.
    fn discard_worktree(
        &mut self,
        workflow_id: i64,
        unit: &Unit,
    ) -> std::result::Result<(), String> {
        let Some(active) = self.active.get(&workflow_id) else {
            return Ok(());
        };
        let Some(worktree) = active.worktrees.get(unit) else {
            return Ok(());
        };
        let git = &self.config.git;
        git.remove_worktree_force(&active.cwd, Path::new(&worktree.path))
            .and_then(|()| git.delete_branch_force(&active.cwd, &worktree.branch))
            .map_err(|err| format!("{err:#}"))?;
        if let Some(active) = self.active.get_mut(&workflow_id) {
            active.worktrees.remove(unit);
        }
        Ok(())
    }

    /// The extraction of each Include `steps` use a Shared skill of, at the
    /// Include commit frozen with the Workflow. The ref is never resolved
    /// again; the cache fetches only when an extraction is missing (ADR
    /// 0066). `Err` is why one cannot be had.
    fn shared_extractions(
        &self,
        includes: &BTreeMap<String, FrozenInclude>,
        steps: &[Step],
    ) -> std::result::Result<SharedExtractions, String> {
        let cache = self.include_cache();
        let mut extractions = SharedExtractions::new();
        for alias in shared_aliases(steps) {
            let frozen = includes
                .get(&alias)
                .ok_or_else(|| format!("include {alias} is not frozen with the workflow"))?;
            cache
                .ensure_commit(&frozen.repository, &frozen.commit)
                .map_err(|err| format!("include {alias}: {err}"))?;
            extractions.insert(alias, cache.extraction(&frozen.repository, &frozen.commit));
        }
        if let Some((alias, frozen)) = includes.iter().find(|(_, frozen)| frozen.template) {
            cache
                .ensure_commit(&frozen.repository, &frozen.commit)
                .map_err(|err| format!("include {alias}: {err}"))?;
            extractions.insert(
                OWN_SKILLS.to_string(),
                cache.extraction(&frozen.repository, &frozen.commit),
            );
        }
        Ok(extractions)
    }

    fn include_cache(&self) -> IncludeCache {
        IncludeCache::new(
            self.config.include_cache_root.clone(),
            self.config.git.clone(),
        )
    }

    /// The extractions a step gets as `--add-dir` (Claude Code and Copilot
    /// CLI): those of the Includes its Shared skills come from.
    fn step_add_dirs(&self, workflow_id: i64, step: &Step) -> Vec<PathBuf> {
        let Some(active) = self.active.get(&workflow_id) else {
            return Vec::new();
        };
        let cache = self.include_cache();
        let shared = shared_aliases(std::slice::from_ref(step));
        active
            .includes
            .iter()
            .filter(|(alias, frozen)| frozen.template || shared.contains(*alias))
            .map(|(_, frozen)| cache.extraction(&frozen.repository, &frozen.commit))
            .collect()
    }

    /// What a new session of a step or item starts with: its step, the
    /// directory it runs in and its prompt ([`execution::build_prompt`]),
    /// with the text of each skill read from the project's root now (an
    /// Inlined skill). `Err` is why there is no prompt: an unknown unit, or
    /// a skill that cannot be read.
    fn unit_prompt(
        &self,
        workflow_id: i64,
        unit: &Unit,
    ) -> std::result::Result<(Step, PathBuf, String), String> {
        let gone = || "the step is gone".to_string();
        let active = self.active.get(&workflow_id).ok_or_else(gone)?;
        let step = active.step(unit).ok_or_else(gone)?.clone();
        let skill_paths = active
            .skill_paths
            .get(&unit.step_id)
            .cloned()
            .unwrap_or_default();
        let skills = if skill_paths.is_empty() {
            Vec::new()
        } else {
            let root = self.project_root(active.project_id)?;
            read_skills(Path::new(&root), &skill_paths)?
        };
        let context = PromptContext {
            skills,
            deliverables: step
                .deliverables_from
                .iter()
                .map(|id| PreviousDeliverable {
                    step_id: id.clone(),
                    text: active
                        .deliverables
                        .get(&Unit::step(id))
                        .cloned()
                        .unwrap_or_default(),
                })
                .collect(),
            upstream: active.is_upstream(&step.id),
            item: active.item(unit).cloned(),
            input: active.inputs.get(&step.id).cloned(),
            branch: active
                .worktrees
                .get(unit)
                .map(|worktree| worktree.branch.clone()),
            workflow_inputs: active.workflow_inputs.clone(),
        };
        let prompt = execution::build_prompt(&step, &context);
        Ok((step, active.cwd_of(unit), prompt))
    }

    /// The root of the project `project_id`, as the Archive holds it.
    fn project_root(&self, project_id: i64) -> std::result::Result<String, String> {
        archive::open_read_only(&self.db_path)
            .and_then(|conn| archive::project_root(&conn, project_id))
            .map_err(|err| format!("{err:#}"))?
            .ok_or_else(|| "unknown project".to_string())
    }

    /// Opens a Terminal running the Source's own interface on `prompt` for
    /// an interactive step or item, in the directory it runs in (the Item
    /// worktree of an item of a parallel step, else the Workflow's), then
    /// sets it `running` (its agent works on the prompt), recording the `worktree` it was given. Its
    /// session comes with the Terminal's [`StepEvent`]s: at once for Claude
    /// Code, with the Source's state file for oh-my-pi. A Terminal that
    /// cannot start (program not found, directory gone, PTY) `failed` it,
    /// the worktree kept.
    fn open_terminal(
        &mut self,
        workflow_id: i64,
        unit: &Unit,
        step: &Step,
        prompt: String,
        worktree: Option<ItemWorktree>,
    ) {
        let change = Change {
            worktree,
            ..Change::default()
        };
        match self.launch_terminal(workflow_id, unit, step, prompt) {
            Ok(()) => self.set_status(workflow_id, unit, StepStatus::Running, change),
            Err(reason) => {
                self.freeze_diff(workflow_id, unit);
                self.fail_with(workflow_id, unit, &reason, change);
            }
        }
    }

    /// Opens the Terminal of [`Manager::open_terminal`] and makes it the
    /// unit's, without recording anything. `Err` is why it could not start.
    fn launch_terminal(
        &mut self,
        workflow_id: i64,
        unit: &Unit,
        step: &Step,
        prompt: String,
    ) -> std::result::Result<(), String> {
        let Some(active) = self.active.get(&workflow_id) else {
            return Err("the workflow is gone".to_string());
        };
        let launch = StepLaunch {
            link: StepLink {
                workflow_id,
                workflow_name: active.name.clone(),
                step_id: unit.step_id.clone(),
                item_id: unit.item_id.clone(),
            },
            step: step.clone(),
            prompt,
            add_dirs: self.step_add_dirs(workflow_id, step),
        };
        let terminal_id = self
            .terminals
            .launch_step_blocking(
                active.project_id,
                source_of(step.source),
                active.cwd_of(unit),
                launch,
            )
            .map_err(launch_failure)?;
        if let Some(active) = self.active.get_mut(&workflow_id) {
            active.terminals.insert(unit.clone(), terminal_id);
            active.exited_terminals.remove(unit);
            active.stale_turns.remove(unit);
        }
        Ok(())
    }

    /// What a step Terminal reported. Only the Terminal a step or item
    /// currently has counts (a stale one, or one of a Workflow that is
    /// over, is ignored). The step follows the Terminal's current session,
    /// keeping its status (the Agent turn decides it, see
    /// [`Manager::agent_turn_changed`]); a Source that exited, or a Terminal
    /// that was closed, leaves the step `waiting` for the user: it is
    /// announced, so a client reads the Terminal's new state.
    fn step_event(&mut self, event: StepEvent) {
        let StepEvent {
            terminal_id,
            link,
            kind,
        } = event;
        let unit = Unit {
            step_id: link.step_id,
            item_id: link.item_id,
        };
        let Some(active) = self.active.get_mut(&link.workflow_id) else {
            return;
        };
        let current = active.terminals.get(&unit);
        if current != Some(&terminal_id) {
            return;
        }
        let project_id = active.project_id;
        match kind {
            StepEventKind::SessionChanged { session_id } => {
                let known = active.sessions.get(&unit) == Some(&session_id);
                let status = active.step_terminal_status(&unit);
                if let (false, Some(status)) = (known, status) {
                    // The record belonged to the session the unit leaves.
                    active.stale_turns.remove(&unit);
                    let source = active
                        .step(&unit)
                        .map(|step| source_name(step.source).to_string());
                    self.set_status(
                        link.workflow_id,
                        &unit,
                        status,
                        Change::session(session_id.clone()),
                    );
                    // The session may have been indexed before it was named.
                    if let Some(source) = source
                        && let Some((turn, facts)) = self
                            .last_turns
                            .get(&(source.clone(), session_id.clone()))
                            .copied()
                    {
                        self.follow_turn(&source, &session_id, turn, facts);
                    }
                }
            }
            StepEventKind::SourceExited { .. } => {
                active.exited_terminals.insert(unit.clone());
                self.hand_back(link.workflow_id, &unit, project_id);
            }
            StepEventKind::Closed => {
                active.terminals.remove(&unit);
                active.exited_terminals.remove(&unit);
                self.hand_back(link.workflow_id, &unit, project_id);
            }
        }
    }

    /// The Terminal of a unit has no agent behind it any more (its Source
    /// exited or it was closed): a `running` unit in its Step terminal is
    /// `waiting` for the user, which is announced as any change is. Any
    /// other unit is only announced, so a client reads the Terminal's new
    /// state.
    fn hand_back(&mut self, workflow_id: i64, unit: &Unit, project_id: i64) {
        let running = self
            .active
            .get(&workflow_id)
            .is_some_and(|active| active.step_terminal_status(unit) == Some(StepStatus::Running));
        if running {
            self.set_status(workflow_id, unit, StepStatus::Waiting, Change::default());
        } else {
            self.announce(workflow_id, project_id);
        }
    }

    /// A session was indexed, with the Agent turn of its Main agent (ADR
    /// 0048). Every unit in its Step terminal whose session it is switches
    /// to match: `running` while the turn is in progress and its Terminal
    /// runs the Source, else `waiting` for the user (an unknown turn counts
    /// as ended). A unit that is not in its Step terminal is left as it is.
    /// A switch takes no place of the parallel queue and frees none.
    fn agent_turn_changed(&mut self, change: archive::SessionChange) {
        self.last_turns.insert(
            (change.source.clone(), change.session_id.clone()),
            (change.main_agent_turn, change.main_agent_turn_facts),
        );
        self.follow_turn(
            &change.source,
            &change.session_id,
            change.main_agent_turn,
            change.main_agent_turn_facts,
        );
    }

    /// Switches the units in their Step terminal on session `session_id` of
    /// `source` to what its Main agent's Agent turn (`turn`) says ([`Manager::agent_turn_changed`]).
    /// A unit reopened without a prompt ignores an `InProgress` Agent turn
    /// until the session holds more turn facts than recorded in
    /// [`ActiveWorkflow::stale_turns`].
    fn follow_turn(
        &mut self,
        source: &str,
        session_id: &str,
        turn: Option<AgentTurn>,
        facts: usize,
    ) {
        let mut switches: Vec<(i64, Unit, StepStatus)> = Vec::new();
        let mut caught_up: Vec<(i64, Unit)> = Vec::new();
        for (workflow_id, active) in &self.active {
            for (unit, unit_session) in &active.sessions {
                if unit_session != session_id {
                    continue;
                }
                let Some(step) = active.step(unit) else {
                    continue;
                };
                if source_name(step.source) != source {
                    continue;
                }
                let Some(status) = active.step_terminal_status(unit) else {
                    continue;
                };
                let stale = match active.stale_turns.get(unit) {
                    Some(recorded) if facts <= *recorded => true,
                    Some(_) => {
                        caught_up.push((*workflow_id, unit.clone()));
                        false
                    }
                    None => false,
                };
                let working =
                    turn == Some(AgentTurn::InProgress) && !stale && active.has_live_terminal(unit);
                let wanted = if working {
                    StepStatus::Running
                } else {
                    StepStatus::Waiting
                };
                if wanted != status {
                    switches.push((*workflow_id, unit.clone(), wanted));
                }
            }
        }
        for (workflow_id, unit) in caught_up {
            if let Some(active) = self.active.get_mut(&workflow_id) {
                active.stale_turns.remove(&unit);
            }
        }
        for (workflow_id, unit, status) in switches {
            self.set_status(workflow_id, &unit, status, Change::default());
        }
    }

    /// How many turn facts the Main agent of session `session_id` holds. The
    /// Source is indexed now (through the writer thread) so that what its
    /// session file already holds is counted, not turned into a later
    /// Session change; if that fails, the count is as far as the Archive and
    /// the last Session change know.
    fn turn_fact_count(&self, source: StepSource, session_id: &str) -> usize {
        let name = source_name(source);
        let _ = ask_writer(&self.writer, |reply| WriterRequest::IndexNow {
            adapter: source_of(source).adapter(),
            reply,
        });
        let known = self
            .last_turns
            .get(&(name.to_string(), session_id.to_string()))
            .map_or(0, |(_, facts)| *facts);
        let adapter = source_of(source).adapter();
        let archived = archive::open_read_only(&self.db_path)
            .and_then(|conn| archive::read_session(&conn, adapter, session_id));
        match archived {
            Ok(SessionReadOutcome::Found(session)) => session
                .main_agent()
                .map_or(known, |agent| agent.turn_fact_count.max(known)),
            _ => known,
        }
    }

    /// Starts the Source's process for `step` in `cwd`, a new session or
    /// the resume of its session ([`Manager::start_process`]). Claude Code
    /// and oh-my-pi get a closed stdin; OpenCode gets the prompt (or the
    /// gate's comment) on a piped one (ADR 0026), and a run that may fall
    /// back on OpenCode's default for its model when its Effort is not a
    /// Model variant (ADR 0027). Returns the session id when encordia chose
    /// it (a new Claude Code or OpenCode session), else it is already known
    /// (a resume) or comes later with a [`Request::SessionKnown`], and the
    /// process. `Err` is the step's failure reason.
    fn spawn(
        &mut self,
        workflow_id: i64,
        unit: &Unit,
        step: &Step,
        cwd: &Path,
        run: &Run,
    ) -> std::result::Result<(Option<String>, Process), String> {
        let program_name = match step.source {
            StepSource::ClaudeCode => &self.config.claude_program,
            StepSource::Omp => &self.config.omp_program,
            StepSource::OpenCode => &self.config.opencode_program,
            StepSource::Copilot => &self.config.copilot_program,
        };
        let program = find_program(program_name, std::env::var_os("PATH"))
            .ok_or_else(|| format!("program {program_name} not found on PATH"))?;
        let (session_id, launch) = match (step.source, run) {
            (StepSource::ClaudeCode, Run::New { prompt }) => {
                let id = new_session_id().map_err(|err| format!("{err:#}"))?;
                let args = args::claude_step_args(&id, step, prompt);
                (
                    Some(id),
                    Launch::closed(program, args, cwd, Reading::Nothing),
                )
            }
            (StepSource::Omp, Run::New { prompt }) => {
                let args = args::omp_step_args(step, prompt);
                (
                    None,
                    Launch::closed(program, args, cwd, Reading::SessionLine),
                )
            }
            (
                StepSource::ClaudeCode,
                Run::Resume {
                    session_id,
                    comment,
                },
            ) => {
                let args = args::claude_resume_args(session_id, step, comment);
                (None, Launch::closed(program, args, cwd, Reading::Nothing))
            }
            (
                StepSource::Omp,
                Run::Resume {
                    session_id,
                    comment,
                },
            ) => {
                let args = args::omp_resume_args(session_id, step, comment);
                (None, Launch::closed(program, args, cwd, Reading::Nothing))
            }
            // The prompt (or the gate's comment) is an argument: nothing on
            // stdin (ADR 0057).
            (StepSource::Copilot, run) => {
                let (args, fallback_args, chosen) = match run {
                    Run::New { prompt } => {
                        let id = new_session_id().map_err(|err| format!("{err:#}"))?;
                        (
                            args::copilot_step_args(&id, step, prompt),
                            args::copilot_fallback_args(&id, step, prompt),
                            Some(id),
                        )
                    }
                    Run::Resume {
                        session_id,
                        comment,
                    } => (
                        args::copilot_resume_args(session_id, step, comment),
                        args::copilot_resume_fallback_args(session_id, step, comment),
                        None,
                    ),
                };
                let launch = Launch {
                    fallback_args: Some(fallback_args),
                    ..Launch::closed(program, args, cwd, Reading::CopilotStderr)
                };
                (chosen, launch)
            }
            // The same command for a new session and a refused gate, which
            // continues the step's session: the text goes on stdin.
            (StepSource::OpenCode, run) => {
                let (id, text, chosen) = match run {
                    Run::New { prompt } => {
                        let id = self.opencode_ids.next().map_err(|err| format!("{err:#}"))?;
                        (id.clone(), prompt, Some(id))
                    }
                    Run::Resume {
                        session_id,
                        comment,
                    } => (session_id.clone(), comment, None),
                };
                let launch = Launch {
                    program,
                    args: args::opencode_run_args(&id, step),
                    stdin: Some(text.clone()),
                    cwd: cwd.to_path_buf(),
                    reading: Reading::ErrorLines,
                    fallback_args: Some(args::opencode_fallback_args(&id, step)),
                };
                (chosen, launch)
            }
        };
        let add_dirs = self.step_add_dirs(workflow_id, step);
        let launch = Launch {
            args: args::with_add_dirs(step.source, launch.args, &add_dirs),
            fallback_args: launch
                .fallback_args
                .map(|fallback| args::with_add_dirs(step.source, fallback, &add_dirs)),
            ..launch
        };
        let process = self.start_process(workflow_id, unit, launch)?;
        Ok((session_id, process))
    }

    /// Starts `launch`: its own process group, stdout drained (oh-my-pi's
    /// first line read for its session id in a new session, OpenCode's
    /// error lines kept for its failure reason), stderr discarded (Copilot
    /// CLI's is read for its failure reason), and the text for its stdin, if
    /// any, written from a helper thread. `PWD` is the directory the process
    /// runs in, as for a Terminal (ADR 0025): a
    /// Source that trusts the inherited `PWD` over its real directory
    /// (OpenCode) would otherwise work in `serve`'s. When the process exits
    /// with an OpenCode error that says its Model variant is unavailable,
    /// its exit carries the same launch with `launch.fallback_args`, the
    /// run to start instead; that run has no fallback of its own, so a
    /// second refusal is a plain failure.
    fn start_process(
        &self,
        workflow_id: i64,
        unit: &Unit,
        launch: Launch,
    ) -> std::result::Result<Process, String> {
        let Launch {
            program,
            args,
            stdin: stdin_text,
            cwd,
            reading,
            fallback_args,
        } = launch;
        let fallback = fallback_args.map(|args| {
            Box::new(Launch {
                program: program.clone(),
                args,
                stdin: stdin_text.clone(),
                cwd: cwd.clone(),
                reading,
                fallback_args: None,
            })
        });
        let mut child = Command::new(&program)
            .args(&args)
            .current_dir(&cwd)
            .env("PWD", &cwd)
            .stdin(if stdin_text.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(if reading == Reading::CopilotStderr {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .process_group(0)
            .spawn()
            .map_err(|err| format!("cannot start {}: {err}", program.display()))?;
        let pid = child.id();
        if let Some(text) = stdin_text {
            // A large prompt must not block the manager thread, and a write
            // that fails because the process already exited is no failure:
            // its exit decides. The pipe closes when the thread is done.
            let mut pipe = child.stdin.take().expect("stdin is piped");
            thread::spawn(move || {
                let _ = pipe.write_all(text.as_bytes());
            });
        }
        let stdout = child.stdout.take().expect("stdout is piped");
        let (settled, settled_rx) = mpsc::channel();
        let (error_messages, error_messages_rx) = mpsc::channel();
        let (reaped, reaped_rx) = mpsc::channel();
        let epoch = self
            .active
            .get(&workflow_id)
            .map_or(0, |active| active.epoch);

        if let Some(stderr) = child.stderr.take() {
            let settled = settled.clone();
            let error_messages = error_messages.clone();
            thread::spawn(move || {
                let mut reader = BufReader::new(stderr);
                send_error_messages(&mut reader, &error_messages, args::copilot_stderr_message);
                let _ = settled.send(());
            });
        }
        {
            let requests = self.requests.clone();
            let unit = unit.clone();
            thread::spawn(move || {
                drain_stdout(
                    stdout,
                    reading,
                    (workflow_id, epoch, &unit),
                    &requests,
                    (&settled, &error_messages),
                );
            });
        }
        {
            let requests = self.requests.clone();
            let unit = unit.clone();
            thread::spawn(move || {
                let status = child.wait();
                let _ = reaped.send(());
                let exit = exit_failure(status);
                let mut failure = exit.clone().map(ProcessFailure::Exit);
                let mut variant_fallback = None;
                match (reading, exit) {
                    // Sent after the session id (if any) went to the
                    // manager: the exit below never overtakes it.
                    (Reading::SessionLine, _) => {
                        let _ = settled_rx.recv_timeout(STDOUT_GRACE);
                    }
                    // Only a failure reads the error line, so a clean exit
                    // never waits for a pipe that a child may still hold.
                    (Reading::CopilotStderr, Some(exit)) => {
                        let _ = settled_rx.recv_timeout(STDOUT_GRACE);
                        let message = error_messages_rx.try_iter().last();
                        if message
                            .as_deref()
                            .is_some_and(args::is_copilot_effort_unsupported)
                        {
                            variant_fallback = fallback;
                        }
                        failure = Some(copilot_failure(&exit, message.as_deref()));
                    }
                    (Reading::ErrorLines, Some(exit)) => {
                        let _ = settled_rx.recv_timeout(STDOUT_GRACE);
                        let message = error_messages_rx.try_iter().last();
                        if message.as_deref().is_some_and(args::is_variant_unavailable) {
                            variant_fallback = fallback;
                        }
                        failure = Some(opencode_failure(&exit, message.as_deref()));
                    }
                    _ => {}
                }
                let _ = requests.send(Request::Exited {
                    workflow_id,
                    epoch,
                    unit,
                    failure,
                    fallback: variant_fallback,
                });
            });
        }
        Ok(Process {
            pid,
            reaped: reaped_rx,
        })
    }

    /// Remembers the process of a running step or item, to stop it.
    fn track(&mut self, workflow_id: i64, unit: &Unit, process: Process) {
        if let Some(active) = self.active.get_mut(&workflow_id) {
            active.processes.insert(unit.clone(), process);
        }
    }

    /// A process ended: a failure, or a clean exit whose session is read on
    /// a helper thread, so no other Workflow waits for the index. An
    /// OpenCode run refused for its Model variant (`fallback`) is no end:
    /// the unit stays `running` on the run that replaces it.
    fn exited(
        &mut self,
        workflow_id: i64,
        unit: &Unit,
        failure: Option<ProcessFailure>,
        fallback: Option<Box<Launch>>,
    ) {
        if let Some(active) = self.active.get_mut(&workflow_id) {
            active.processes.remove(unit);
        }
        if !self.is_running(workflow_id, unit) {
            return;
        }
        if let Some(fallback) = fallback {
            return self.run_without_variant(workflow_id, unit, *fallback);
        }
        if self.is_resolving(workflow_id, unit) {
            return self.resolution_ended(workflow_id, unit, failure);
        }
        self.ended(workflow_id, unit, failure.map(ProcessFailure::into_reason));
    }

    /// Whether the process of the item `unit` is its Conflict resolution's.
    fn is_resolving(&self, workflow_id: i64, unit: &Unit) -> bool {
        self.active.get(&workflow_id).is_some_and(|active| {
            active
                .status_of(unit)
                .is_some_and(|status| active.in_resolution(status, unit))
        })
    }

    /// Runs the unit again at once, once, on the same session without its
    /// Model variant (ADR 0027): no status change, no Status history row
    /// and the Marked replies counted before the run stay as they are. The
    /// new process replaces the refused one as the unit's tracked process,
    /// in the same run epoch, so a Stop kills it. The Step warning
    /// ([`args::variant_warning`]) is written, in a write of its own, once
    /// it runs. A process that cannot start `failed` the unit.
    fn run_without_variant(&mut self, workflow_id: i64, unit: &Unit, fallback: Launch) {
        let Some(warning) = self
            .active
            .get(&workflow_id)
            .and_then(|active| active.step(unit))
            .map(|step| match step.source {
                StepSource::Copilot => args::copilot_effort_warning(step),
                _ => args::variant_warning(step),
            })
        else {
            return;
        };
        match self.start_process(workflow_id, unit, fallback) {
            Ok(process) => {
                self.track(workflow_id, unit, process);
                self.set_warning(workflow_id, unit, &warning);
            }
            Err(reason) if self.is_resolving(workflow_id, unit) => {
                self.resolution_ended(workflow_id, unit, Some(ProcessFailure::Exit(reason)));
            }
            Err(reason) => {
                self.freeze_diff(workflow_id, unit);
                self.fail(workflow_id, unit, &reason);
            }
        }
    }

    /// Records the Step warning of a step or item in a write of its own,
    /// then announces it. A write that fails is a warning on stderr: the
    /// unit runs on.
    fn set_warning(&self, workflow_id: i64, unit: &Unit, warning: &str) {
        let Some(active) = self.active.get(&workflow_id) else {
            return;
        };
        let recorded = ask_writer(&self.writer, |reply| WriterRequest::SetUnitWarning {
            workflow_id,
            step_id: unit.step_id.clone(),
            item_id: unit.item_id.clone(),
            warning: Some(warning.to_string()),
            reply,
        });
        if let Err(err) = recorded {
            eprintln!(
                "warning: cannot record the warning of step {} of workflow {workflow_id}: {err:#}",
                unit.step_id
            );
        }
        self.announce(workflow_id, active.project_id);
    }

    /// The end of an exited process that is not given another run: its
    /// failure, or a clean exit whose session is read on a helper thread.
    fn ended(&mut self, workflow_id: i64, unit: &Unit, failure: Option<String>) {
        self.freeze_diff(workflow_id, unit);
        if let Some(reason) = failure {
            return self.fail(workflow_id, unit, &reason);
        }
        let active = &self.active[&workflow_id];
        let Some(session_id) = active.sessions.get(unit).cloned() else {
            return self.fail(workflow_id, unit, "no session id printed");
        };
        let marked_replies_before = active.marked_replies.get(unit).copied().unwrap_or(0);
        let adapter = source_of(active.step(unit).expect("a known step").source).adapter();
        let requests = self.requests.clone();
        let epoch = active.epoch;
        let writer = self.writer.clone();
        let db_path = self.db_path.clone();
        let delay = self.config.index_delay;
        let unit = unit.clone();
        thread::spawn(move || {
            let result = read_deliverable(
                &db_path,
                &writer,
                adapter,
                (&session_id, marked_replies_before),
                delay,
            );
            let _ = requests.send(Request::Delivered {
                workflow_id,
                epoch,
                unit,
                result,
            });
        });
    }

    /// The session of an exited step or item was read. Its deliverable is
    /// kept; one that does not match the step's `deliverable_format`
    /// `failed` it, before any gate, with the deliverable kept so that the
    /// user sees what the failure is about, and not handed on; a step
    /// another repeats over must hold a valid items block
    /// ([`workflow::check_items`]), else it `failed` with every error,
    /// before any gate, its deliverable kept so that the user sees the
    /// block the errors are about; a gated one then `waiting` for the
    /// user, any other is `done` and what needed it may start. A session
    /// that could not be read `failed` it.
    fn delivered(
        &mut self,
        workflow_id: i64,
        unit: &Unit,
        result: std::result::Result<Deliverable, ReadFailure>,
    ) {
        if !self.is_running(workflow_id, unit) {
            return;
        }
        let Deliverable {
            text,
            marked_replies,
        } = match result {
            Ok(deliverable) => deliverable,
            Err(failure) => return self.fail(workflow_id, unit, &failure.into_reason()),
        };
        let Some(active) = self.active.get_mut(&workflow_id) else {
            return;
        };
        let mismatch = active
            .step(unit)
            .and_then(|step| step.check_deliverable_format(&text).err());
        if let Some(mismatch) = mismatch {
            active.marked_replies.insert(unit.clone(), marked_replies);
            let change = Change {
                deliverable: Some(text),
                ..Change::default()
            };
            return self.fail_with(workflow_id, unit, &mismatch.to_string(), change);
        }
        let gated = active.step(unit).is_some_and(|step| step.gate);
        let invalid_items = if unit.item_id.is_none() && active.is_upstream(&unit.step_id) {
            workflow::check_items(&text).err()
        } else {
            None
        };
        active.deliverables.insert(unit.clone(), text.clone());
        active.marked_replies.insert(unit.clone(), marked_replies);
        if let Some(errors) = invalid_items {
            return self.set_status(
                workflow_id,
                unit,
                StepStatus::Failed,
                Change {
                    deliverable: Some(text),
                    failure: Some(one_line(&items_failure(&errors))),
                    ..Change::default()
                },
            );
        }
        if let Err(reason) = self.check_worktree(workflow_id, unit) {
            let change = Change {
                deliverable: Some(text),
                ..Change::default()
            };
            return self.fail_with(workflow_id, unit, &reason, change);
        }
        let change = Change {
            deliverable: Some(text),
            ..Change::default()
        };
        if gated {
            self.set_status(workflow_id, unit, StepStatus::Waiting, change);
        } else {
            self.complete(workflow_id, unit, change);
        }
    }

    /// What follows a step or item becoming `done`: the repeated step it
    /// belongs to starts its next item (when it is not done itself), and
    /// the steps that needed a step that is done start.
    fn after_done(&mut self, workflow_id: i64, unit: &Unit) {
        if unit.item_id.is_some() {
            self.start_next_item(workflow_id, &unit.step_id);
        }
        self.start_ready_steps(workflow_id);
    }

    /// Whether the step or item is `waiting` for the user's Approve or
    /// Refuse: an interactive one waits for the user's own words, not for a
    /// gate.
    fn is_waiting_for_gate(&self, workflow_id: i64, unit: &Unit) -> bool {
        self.waits_for(workflow_id, unit) == Some(WaitingFor::Gate)
    }

    /// What the step or item waits for, `None` unless it is `waiting`: a
    /// taken-over one waits for the user like an interactive one.
    fn waits_for(&self, workflow_id: i64, unit: &Unit) -> Option<WaitingFor> {
        let active = self.active.get(&workflow_id)?;
        execution::waiting_for(
            active.step(unit)?,
            active.status_of(unit)?,
            active.taken_over.contains(unit),
        )
    }

    /// The user approved the deliverable of a waiting step (for a repeated
    /// step, of the item named): it is `done`, what needs it may start.
    fn approve(&mut self, workflow_id: i64, step_id: &str, item_id: Option<&str>) -> GateOutcome {
        let Some(unit) = self.addressed_unit(workflow_id, step_id, item_id) else {
            return GateOutcome::NotWaiting;
        };
        if !self.is_waiting_for_gate(workflow_id, &unit) {
            return GateOutcome::NotWaiting;
        }
        self.complete(workflow_id, &unit, Change::default());
        GateOutcome::Decided
    }

    /// The user refused the deliverable of a waiting step (or item):
    /// its session is resumed with `comment` and it is `running` again; a
    /// resume that cannot start `failed` it.
    fn refuse(
        &mut self,
        workflow_id: i64,
        step_id: &str,
        item_id: Option<&str>,
        comment: &str,
    ) -> GateOutcome {
        let Some(unit) = self.addressed_unit(workflow_id, step_id, item_id) else {
            return GateOutcome::NotWaiting;
        };
        if !self.is_waiting_for_gate(workflow_id, &unit) {
            return GateOutcome::NotWaiting;
        }
        let active = &self.active[&workflow_id];
        if let Some(path) = active.missing_worktree(&unit) {
            return GateOutcome::DirectoryGone(path);
        }
        let step = active.step(&unit).expect("a known step").clone();
        let cwd = active.cwd_of(&unit);
        let Some(session_id) = active.sessions.get(&unit).cloned() else {
            self.fail(workflow_id, &unit, "no session to resume");
            return GateOutcome::Decided;
        };
        let run = Run::Resume {
            session_id,
            comment: comment.to_string(),
        };
        match self.spawn(workflow_id, &unit, &step, &cwd, &run) {
            Ok((_, process)) => {
                self.track(workflow_id, &unit, process);
                self.clear_diff(workflow_id, &unit);
                self.set_status(
                    workflow_id,
                    &unit,
                    StepStatus::Running,
                    Change {
                        new_run: true,
                        ..Change::default()
                    },
                );
            }
            Err(reason) => self.fail(workflow_id, &unit, &reason),
        }
        GateOutcome::Decided
    }

    /// Whether the step or item is in its Step terminal
    /// ([`execution::in_step_terminal`]): "Step done" and "Reopen terminal"
    /// apply to it.
    fn is_in_step_terminal(&self, workflow_id: i64, unit: &Unit) -> bool {
        self.active
            .get(&workflow_id)
            .is_some_and(|active| active.step_terminal_status(unit).is_some())
    }

    /// The user ends a step in its Step terminal (for a repeated step, its
    /// item): its session is read on a helper thread (as one that
    /// exited is), which answers with [`Request::DoneRead`]. One whose end
    /// is already being read, or that has no session yet, is not touched.
    fn step_done(
        &mut self,
        workflow_id: i64,
        step_id: String,
        item_id: Option<String>,
        reply: oneshot::Sender<DoneOutcome>,
    ) {
        let Some(unit) = self.addressed_unit(workflow_id, &step_id, item_id.as_deref()) else {
            let _ = reply.send(DoneOutcome::NotInStepTerminal);
            return;
        };
        if !self.is_in_step_terminal(workflow_id, &unit) {
            let _ = reply.send(DoneOutcome::NotInStepTerminal);
            return;
        }
        let active = self
            .active
            .get_mut(&workflow_id)
            .expect("a step in its Step terminal has its Workflow");
        if active.ending.contains(&unit) {
            let _ = reply.send(DoneOutcome::InProgress);
            return;
        }
        let Some(session_id) = active.sessions.get(&unit).cloned() else {
            let _ = reply.send(DoneOutcome::NoDeliverable(
                "the step has no session yet: its Source has not named it".to_string(),
            ));
            return;
        };
        active.ending.insert(unit.clone());
        let epoch = active.epoch;
        let adapter = source_of(active.step(&unit).expect("a known step").source).adapter();
        let requests = self.requests.clone();
        let writer = self.writer.clone();
        let db_path = self.db_path.clone();
        let delay = self.config.index_delay;
        thread::spawn(move || {
            // Every Marked reply counts: the user ended the step, not a resume.
            let result = read_deliverable(&db_path, &writer, adapter, (&session_id, 0), delay);
            let _ = requests.send(Request::DoneRead {
                workflow_id,
                epoch,
                unit,
                result,
                reply,
            });
        });
    }

    /// The session of the step or item the user ends was read. With a
    /// Marked reply it is `done` (its end is its approval), what needs it
    /// starts, then its Terminal is closed, if it still has one. An item of
    /// a parallel step is merged first ([`Manager::merge_item`]), and its
    /// worktree removed once it is `done`. Without a Marked reply, with an
    /// upstream step's invalid items block, with an item that cannot be
    /// merged, or when the Archive failed, it stays `waiting`; so it does
    /// when it was stopped meanwhile, which `done` never undoes.
    fn done_read(
        &mut self,
        workflow_id: i64,
        unit: &Unit,
        result: std::result::Result<Deliverable, ReadFailure>,
    ) -> DoneOutcome {
        if let Some(active) = self.active.get_mut(&workflow_id) {
            active.ending.remove(unit);
        }
        if !self.is_in_step_terminal(workflow_id, unit) {
            return DoneOutcome::NotInStepTerminal;
        }
        let Deliverable {
            text,
            marked_replies,
        } = match result {
            Ok(deliverable) => deliverable,
            Err(ReadFailure::Archive(reason)) => return DoneOutcome::Failed(reason),
            Err(failure @ ReadFailure::NotInArchive) => {
                return DoneOutcome::NoDeliverable(failure.into_reason());
            }
            Err(ReadFailure::NoMarkedReply | ReadFailure::NoNewMarkedReply) => {
                return DoneOutcome::NoDeliverable(ASK_FOR_DELIVERABLE.to_string());
            }
        };
        let active = self
            .active
            .get_mut(&workflow_id)
            .expect("a step in its Step terminal has its Workflow");
        if let Some(step) = active.step(unit)
            && let Err(reason) = step.check_deliverable_format(&text)
        {
            return DoneOutcome::FormatMismatch(reason.to_string());
        }
        // A step another repeats over cannot end on a list that cannot run:
        // it stays `waiting`, so the user asks its agent to fix the block.
        if unit.item_id.is_none()
            && active.is_upstream(&unit.step_id)
            && let Err(errors) = workflow::check_items(&text)
        {
            return DoneOutcome::InvalidItems(items_failure(&errors));
        }
        let merge = match self.merge_item(workflow_id, unit) {
            Ok(merge) => merge,
            Err(reason) => return DoneOutcome::NotMerged(reason),
        };
        // The user ended the step: its diff freezes in the write that
        // accepts it. Every refusal above wrote nothing and left it live.
        self.freeze_diff(workflow_id, unit);
        let to_remove = self.worktree_of(workflow_id, unit);
        let active = self
            .active
            .get_mut(&workflow_id)
            .expect("a step in its Step terminal has its Workflow");
        let project_id = active.project_id;
        // Forgotten here, so the Terminal's own `Closed` event is stale and
        // the announce below is the only one.
        let terminal = active.terminals.remove(unit);
        // Closed before the status: a Workflow that becomes `done` here is
        // cleaned up at once, and its Worktree cleanup must not find this
        // Terminal running in its worktree.
        if let Some(terminal_id) = terminal {
            self.terminals.close_blocking(&terminal_id);
        }
        let active = self
            .active
            .get_mut(&workflow_id)
            .expect("a step in its Step terminal has its Workflow");
        active.deliverables.insert(unit.clone(), text.clone());
        active.marked_replies.insert(unit.clone(), marked_replies);
        self.set_status(
            workflow_id,
            unit,
            StepStatus::Done,
            Change {
                deliverable: Some(text),
                merge,
                ..Change::default()
            },
        );
        self.remove_worktree(workflow_id, unit, to_remove);
        self.after_done(workflow_id, unit);
        self.announce(workflow_id, project_id);
        DoneOutcome::Done
    }

    /// The user reopens the Terminal of a step (or item) waiting
    /// for them: the session it follows is resumed with the step's flags
    /// and no prompt in a new Terminal, which it then has; its exited
    /// Terminal, if any, is closed ([`Terminals::resume_blocking`]). A
    /// Terminal that still runs the session is the answer and nothing
    /// starts. It stays `waiting`; the new Terminal is announced.
    fn reopen(&mut self, workflow_id: i64, step_id: &str, item_id: Option<&str>) -> ReopenOutcome {
        let Some(unit) = self.addressed_unit(workflow_id, step_id, item_id) else {
            return ReopenOutcome::NotInStepTerminal;
        };
        if !self.is_in_step_terminal(workflow_id, &unit) {
            return ReopenOutcome::NotInStepTerminal;
        }
        let active = &self.active[&workflow_id];
        let Some(session_id) = active.sessions.get(&unit).cloned() else {
            return ReopenOutcome::NoSession;
        };
        if let Some(path) = active.missing_worktree(&unit) {
            return ReopenOutcome::Failed(LaunchError::DirectoryMissing(path));
        }
        let step = active.step(&unit).expect("a known step").clone();
        let project_id = active.project_id;
        match self.resume_in_terminal(workflow_id, &unit, step, session_id) {
            Ok(resumed) if resumed.already_running => {
                ReopenOutcome::AlreadyRunning(resumed.terminal_id)
            }
            Ok(resumed) => {
                self.announce(workflow_id, project_id);
                ReopenOutcome::Opened(resumed.terminal_id)
            }
            Err(err) => ReopenOutcome::Failed(err),
        }
    }

    /// Resumes the session `session_id` of `step` in a step Terminal of its
    /// Workflow (linked to `unit`), with the step's flags and no prompt
    /// ([`Terminals::resume_blocking`]). A new Terminal becomes the unit's
    /// (the events of the one it replaces, still queued, are stale from
    /// then on); a Terminal that already runs the session is answered as
    /// it is (`already_running`) and the unit's is left unchanged.
    fn resume_in_terminal(
        &mut self,
        workflow_id: i64,
        unit: &Unit,
        step: Step,
        session_id: String,
    ) -> std::result::Result<Resumed, LaunchError> {
        let recorded = self.turn_fact_count(step.source, &session_id);
        let add_dirs = self.step_add_dirs(workflow_id, &step);
        let active = &self.active[&workflow_id];
        let request = ResumeRequest {
            project_id: active.project_id,
            source: source_of(step.source),
            cwd: active.cwd_of(unit),
            session_id,
            model: None,
            name: None,
            step: Some(StepResume {
                link: StepLink {
                    workflow_id,
                    workflow_name: active.name.clone(),
                    step_id: unit.step_id.clone(),
                    item_id: unit.item_id.clone(),
                },
                step,
                add_dirs,
            }),
        };
        let resumed = self.terminals.resume_blocking(request)?;
        if !resumed.already_running
            && let Some(active) = self.active.get_mut(&workflow_id)
        {
            active
                .terminals
                .insert(unit.clone(), resumed.terminal_id.clone());
            active.exited_terminals.remove(unit);
            active.stale_turns.insert(unit.clone(), recorded);
        }
        Ok(resumed)
    }

    /// The user takes over a step. A Workflow the manager does not hold is
    /// loaded back from the Archive ([`Manager::reload`]) and held while
    /// the Takeover succeeds; one that is refused or fails to open leaves
    /// nothing behind.
    fn takeover(
        &mut self,
        workflow_id: i64,
        step_id: &str,
        item_id: Option<&str>,
    ) -> TakeoverOutcome {
        let reloaded = !self.active.contains_key(&workflow_id);
        if reloaded {
            match self.reload(workflow_id) {
                Ok(active) => {
                    self.hold(workflow_id, active);
                }
                Err(outcome) => return outcome,
            }
        }
        let outcome = self.take_over(workflow_id, step_id, item_id, reloaded);
        if reloaded && !matches!(outcome, TakeoverOutcome::Opened(_)) {
            self.active.remove(&workflow_id);
        }
        outcome
    }

    /// The user retries a step. A Workflow the manager does not hold (a
    /// failed one) is loaded back from the Archive and held while the
    /// Retry starts; one that is refused leaves nothing behind.
    fn retry(
        &mut self,
        workflow_id: i64,
        step_id: &str,
        item_id: Option<&str>,
        indexed: &[Source],
    ) -> RetryOutcome {
        let held = self.active.contains_key(&workflow_id);
        if !held {
            match self.load_for_retry(workflow_id) {
                Ok(active) => {
                    self.hold(workflow_id, active);
                }
                Err(outcome) => return outcome,
            }
        }
        let outcome = self.retry_held(workflow_id, step_id, item_id, indexed);
        if !held && !matches!(outcome, RetryOutcome::Started) {
            self.active.remove(&workflow_id);
        }
        outcome
    }

    /// The Workflow `workflow_id` as the Archive holds it, for a Retry.
    /// `Err` is why it cannot be retried from: unknown, stopped, or
    /// unreadable.
    fn load_for_retry(
        &self,
        workflow_id: i64,
    ) -> std::result::Result<ActiveWorkflow, RetryOutcome> {
        let unreadable = |err: anyhow::Error| RetryOutcome::Failed(format!("{err:#}"));
        let stored = self
            .read_stored(workflow_id)
            .map_err(unreadable)?
            .ok_or_else(|| RetryOutcome::Refused("unknown workflow".to_string()))?;
        if stored.cancelled_at.is_some() {
            return Err(RetryOutcome::Refused(retry_refusal_message(
                RetryRefusal::Cancelled,
            )));
        }
        if stored.stop_reason.is_some() {
            return Err(RetryOutcome::Refused(retry_refusal_message(
                RetryRefusal::Stopped,
            )));
        }
        Manager::active_from(&stored).map_err(unreadable)
    }

    /// Retries step `step_id` of the Workflow the manager holds (for a
    /// repeated step, its failed item). The checks come first and change
    /// nothing: the pure rule ([`execution::retry_refusal`]; a Workflow the
    /// manager holds has no stop reason), the Workflow's directory, every
    /// Source of the steps that may start (this one and the `pending`
    /// ones, or with items left to run) among `indexed`, and their skills,
    /// resolved again from the project's root, then the git a parallel
    /// step needs ([`parallel_refusal`]). Then the worktree of a failed item
    /// of a parallel step is thrown away ([`Manager::discard_worktree`]) and
    /// the step or item is started as at launch (an item gets a new
    /// worktree from the current `HEAD`): its next write is the Retry's (the
    /// failed session becomes an earlier one, the failure and end date are
    /// cleared), whether it runs, waits in its Terminal or fails again at
    /// once.
    fn retry_held(
        &mut self,
        workflow_id: i64,
        step_id: &str,
        item_id: Option<&str>,
        indexed: &[Source],
    ) -> RetryOutcome {
        let active = &self.active[&workflow_id];
        let Some(index) = active.index_of(step_id) else {
            return RetryOutcome::Refused("unknown step".to_string());
        };
        let Some(unit) = active.addressed_unit(step_id, item_id) else {
            return RetryOutcome::Refused(retry_refusal_message(RetryRefusal::Status(
                active.statuses[index],
            )));
        };
        let status = active.status_of(&unit).expect("a known unit");
        if let Some(refusal) = execution::retry_refusal(status, None, false) {
            return RetryOutcome::Refused(retry_refusal_message(refusal));
        }
        if let Some(other) = active.other_active_item(&unit) {
            return RetryOutcome::Refused(one_at_a_time_message(step_id, &other));
        }
        if !active.cwd.is_dir() {
            return RetryOutcome::CannotStart(format!(
                "directory {} does not exist",
                active.cwd.display()
            ));
        }
        let to_start: Vec<Step> = active
            .steps
            .iter()
            .zip(&active.statuses)
            .filter(|(step, status)| {
                step.id == step_id
                    || **status == StepStatus::Pending
                    || active
                        .repeated
                        .get(&step.id)
                        .is_some_and(|repeated| repeated.statuses.contains(&StepStatus::Pending))
            })
            .map(|(step, _)| step.clone())
            .collect();
        if let Some(message) = unindexed_steps(&to_start, indexed) {
            return RetryOutcome::CannotStart(message);
        }
        let project_id = active.project_id;
        let root = archive::open_read_only(&self.db_path)
            .and_then(|conn| archive::project_root(&conn, project_id));
        let root = match root {
            Ok(Some(root)) => root,
            Ok(None) => return RetryOutcome::Refused("unknown project".to_string()),
            Err(err) => return RetryOutcome::Failed(format!("{err:#}")),
        };
        let shared = match self.shared_extractions(&active.includes, &to_start) {
            Ok(shared) => shared,
            Err(message) => return RetryOutcome::CannotStart(message),
        };
        let paths = match checked_step_skill_paths(Path::new(&root), &to_start, &shared) {
            Ok(paths) => paths,
            Err(message) => return RetryOutcome::CannotStart(message),
        };
        if let Some(message) = parallel_refusal(
            &self.config.git,
            &self.active[&workflow_id].steps,
            &self.active[&workflow_id].cwd,
            Path::new(&root),
        ) {
            return RetryOutcome::CannotStart(message);
        }
        // The failed attempt's worktree and branch go, its commits with
        // them: the new session gets a worktree of its own, started from
        // the directory's current `HEAD` ([`Manager::start_unit`]).
        if let Err(reason) = self.discard_worktree(workflow_id, &unit) {
            return RetryOutcome::Failed(reason);
        }

        let active = self
            .active
            .get_mut(&workflow_id)
            .expect("the Workflow is held");
        active.skill_paths.extend(paths);
        active.sessions.remove(&unit);
        active.deliverables.remove(&unit);
        active.marked_replies.remove(&unit);
        active.taken_over.remove(&unit);
        active.retrying.insert(unit.clone());
        self.start_unit(workflow_id, unit);
        RetryOutcome::Started
    }

    /// The user resumes a stopped Workflow: it is read back from the
    /// Archive ([`Manager::active_from`]) and held again, as a new run, only
    /// once the checks passed. They change nothing: the stop is over (not
    /// still ending), the Workflow's directory exists, every Source of the
    /// steps that may run (neither `done` nor `failed`) is among `indexed`
    /// and their skills resolve from the project's root, and the git a
    /// parallel step needs is there ([`parallel_refusal`]). Then
    /// [`Manager::put_back`].
    fn resume(&mut self, workflow_id: i64, indexed: &[Source]) -> ResumeOutcome {
        let failed = |err: anyhow::Error| ResumeOutcome::Failed(format!("{err:#}"));
        let stored = match self.read_stored(workflow_id) {
            Ok(Some(stored)) => stored,
            Ok(None) => return ResumeOutcome::Refused("unknown workflow".to_string()),
            Err(err) => return failed(err),
        };
        // Before every other check: a cancelled Workflow never runs again.
        if stored.cancelled_at.is_some() {
            return ResumeOutcome::Refused(CANCELLED_MESSAGE.to_string());
        }
        if self.stopping.contains(&workflow_id) {
            return ResumeOutcome::Refused(
                "the workflow's stop is still ending: its processes are not all gone yet"
                    .to_string(),
            );
        }
        if stored.stop_reason.is_none() || self.active.contains_key(&workflow_id) {
            return ResumeOutcome::Refused(
                "the workflow is not stopped: only a stopped workflow can be resumed".to_string(),
            );
        }
        let mut active = match Manager::active_from(&stored) {
            Ok(active) => active,
            Err(err) => return failed(err),
        };
        if !active.cwd.is_dir() {
            return ResumeOutcome::CannotStart(format!(
                "directory {} does not exist",
                active.cwd.display()
            ));
        }
        let to_run: Vec<Step> = active
            .steps
            .iter()
            .zip(&active.statuses)
            .filter(|(_, status)| !matches!(status, StepStatus::Done | StepStatus::Failed))
            .map(|(step, _)| step.clone())
            .collect();
        if let Some(message) = unindexed_steps(&to_run, indexed) {
            return ResumeOutcome::CannotStart(message);
        }
        let root = archive::open_read_only(&self.db_path)
            .and_then(|conn| archive::project_root(&conn, stored.project_id));
        let root = match root {
            Ok(Some(root)) => root,
            Ok(None) => return ResumeOutcome::Refused("unknown project".to_string()),
            Err(err) => return failed(err),
        };
        let shared = match self.shared_extractions(&active.includes, &to_run) {
            Ok(shared) => shared,
            Err(message) => return ResumeOutcome::CannotStart(message),
        };
        active.skill_paths = match checked_step_skill_paths(Path::new(&root), &to_run, &shared) {
            Ok(paths) => paths,
            Err(message) => return ResumeOutcome::CannotStart(message),
        };
        if let Some(message) = parallel_refusal(
            &self.config.git,
            &active.steps,
            &active.cwd,
            Path::new(&root),
        ) {
            return ResumeOutcome::CannotStart(message);
        }
        if let Some(path) = resume_worktree_gone(&active, &stored) {
            return ResumeOutcome::CannotStart(format!(
                "directory {} does not exist",
                path.display()
            ));
        }
        self.hold(workflow_id, active);
        self.put_back(workflow_id, &stored)
    }

    /// Puts every `stopped` step and item of the Workflow just held
    /// back where its stop left it ([`Manager::put_unit_back`]), records
    /// that, with the end of the stop, in one write, announces it, then
    /// starts what can start: the repeated steps between two items and the
    /// `pending` steps whose needs are done. When the write fails, what was
    /// started is ended and the Workflow stays stopped.
    fn put_back(&mut self, workflow_id: i64, stored: &StoredWorkflow) -> ResumeOutcome {
        let mut stopped: Vec<(Unit, Option<StoppedFrom>)> = Vec::new();
        for row in &stored.steps {
            if row.items.is_empty() {
                if row.status == StepStatus::Stopped {
                    stopped.push((Unit::step(&row.step_id), row.stopped_from));
                }
                continue;
            }
            for item in &row.items {
                if item.status == StepStatus::Stopped {
                    stopped.push((Unit::item(&row.step_id, &item.item_id), item.stopped_from));
                }
            }
        }
        let mut merge_again = Vec::new();
        let units: Vec<ResumedUnit> = stopped
            .into_iter()
            .map(|(unit, stopped_from)| {
                self.put_unit_back(workflow_id, unit, stopped_from, &mut merge_again)
            })
            .collect();

        let active = self
            .active
            .get_mut(&workflow_id)
            .expect("the resumed Workflow is held");
        // A repeated step stopped between two items has no item to put
        // back: it takes the status its items give.
        let mut repeated = Vec::new();
        for row in &stored.steps {
            let (Some(index), Some(items)) = (
                active.index_of(&row.step_id),
                active.repeated.get(&row.step_id),
            ) else {
                continue;
            };
            if row.status == StepStatus::Stopped {
                let derived = execution::repeated_step_status(&items.items, &items.statuses);
                active.statuses[index] = derived;
                repeated.push((row.step_id.clone(), derived));
            }
        }
        let ended_as = execution::workflow_status(&active.steps, &active.statuses, None, false);
        let over = matches!(ended_as, WorkflowStatus::Done | WorkflowStatus::Failed);
        let done = ended_as == WorkflowStatus::Done;
        let project_id = active.project_id;
        let update = ResumeUpdate {
            workflow_id,
            units,
            repeated,
            workflow_ends: over,
        };
        let recorded = ask_writer(&self.writer, |reply| WriterRequest::ResumeWorkflow {
            update,
            reply,
        });
        if let Err(err) = recorded {
            // Nothing was recorded: the Workflow stays stopped in the
            // Archive, so what was started for it ends.
            if let Some(active) = self.active.remove(&workflow_id) {
                for process in active.processes.values() {
                    signal_group(process.pid, libc::SIGTERM);
                }
                for terminal_id in active.terminals.values() {
                    self.terminals.close_blocking(terminal_id);
                }
            }
            return ResumeOutcome::Failed(format!("cannot record the resume: {err:#}"));
        }
        self.announce(workflow_id, project_id);
        if over {
            self.active.remove(&workflow_id);
            if done {
                self.clean_up_worktree_later(workflow_id);
            }
            return ResumeOutcome::Resumed;
        }
        let active = &self.active[&workflow_id];
        // Every repeated step: a parallel one may have `pending` items that
        // wait for a place while others wait for their gate. A step with
        // nothing ready starts nothing.
        let repeated: Vec<String> = active.repeated.keys().cloned().collect();
        for step_id in repeated {
            self.start_next_item(workflow_id, &step_id);
        }
        self.start_ready_steps(workflow_id);
        // The Archive records these items `running`; the merge they stopped
        // short of is made now, and decides what they become (done, a new
        // resolution, failed). Last: it may end the Workflow.
        for unit in merge_again {
            self.complete(workflow_id, &unit, Change::default());
        }
        ResumeOutcome::Resumed
    }

    /// Puts one `stopped` step or item back where the stop left it
    /// ([`execution::resume_action`]), in memory, and starts what it needs:
    /// nothing to wait for its gate again (the deliverable is kept); a new
    /// process in a new session to run it again; a Terminal resuming its
    /// session to wait for the user, or opened on its prompt when it has no
    /// session, which starts the unit `running`; for an
    /// item stopped during its Conflict resolution, nothing yet: it is
    /// `running` and `merge_again` gets it, for the caller to merge it once
    /// the Resume is recorded. What could not start `failed`
    /// it, with the reason as at launch. Returns what the Archive records
    /// for it.
    fn put_unit_back(
        &mut self,
        workflow_id: i64,
        unit: Unit,
        stopped_from: Option<StoppedFrom>,
        merge_again: &mut Vec<Unit>,
    ) -> ResumedUnit {
        let active = &self.active[&workflow_id];
        let step = active.step(&unit).expect("a known step").clone();
        let session_id = active.sessions.get(&unit).cloned();
        let taken_over = active.taken_over.contains(&unit);
        let action = execution::resume_action(
            &step,
            stopped_from,
            taken_over,
            session_id.is_some(),
            active.conflicts.contains_key(&unit),
        );
        let mut resumed = ResumedUnit {
            step_id: unit.step_id.clone(),
            item_id: unit.item_id.clone(),
            status: StepStatus::Waiting,
            run_again: false,
            session_id: None,
            failure: None,
            live_diff: false,
            new_base: None,
            state: None,
        };
        let for_gate = matches!(action, ResumeAction::WaitForGate);
        let merges_again = matches!(action, ResumeAction::MergeAgain);
        let started: std::result::Result<(), String> = match action {
            ResumeAction::WaitForGate => {
                // A refusal later must add a Marked reply to the ones this
                // deliverable already had.
                let marked_replies = session_id
                    .as_deref()
                    .map_or(0, |session| self.marked_count(step.source, session));
                if let Some(active) = self.active.get_mut(&workflow_id) {
                    active.marked_replies.insert(unit.clone(), marked_replies);
                }
                Ok(())
            }
            ResumeAction::RunAgain => self
                .renew_worktree(workflow_id, &unit)
                .and_then(|new_base| {
                    resumed.new_base = new_base;
                    self.run_again(workflow_id, &unit)
                })
                .map(|new_session| {
                    resumed.status = StepStatus::Running;
                    resumed.run_again = true;
                    resumed.session_id = new_session;
                }),
            ResumeAction::ReopenTerminal => self
                .resume_in_terminal(
                    workflow_id,
                    &unit,
                    step.clone(),
                    session_id.expect("the rule asks for a session"),
                )
                .map(|_| ())
                .map_err(launch_failure),
            ResumeAction::OpenTerminal => self
                .unit_prompt(workflow_id, &unit)
                .and_then(|(step, _, prompt)| {
                    self.launch_terminal(workflow_id, &unit, &step, prompt)
                })
                .map(|()| resumed.status = StepStatus::Running),
            ResumeAction::MergeAgain => {
                resumed.status = StepStatus::Running;
                merge_again.push(unit.clone());
                Ok(())
            }
        };
        if let Err(reason) = started {
            resumed.status = StepStatus::Failed;
            resumed.failure = Some(one_line(&reason));
            // The renewed worktree's own work, if any, is all the failed
            // unit has: its diff freezes there, as for any unit that fails.
            if let Some(new_base) = resumed.new_base.as_mut()
                && let Some(active) = self.active.get(&workflow_id)
                && let Some(frozen) = frozen_diff(&self.config.git, workflow_id, active, &unit)
            {
                new_base.diff = frozen.diff;
                new_base.unavailable = new_base.unavailable.take().or(frozen.unavailable);
            }
        }
        // Back to running or waiting for the user: the Step diff is live
        // again on the same base. Back at its gate it keeps its frozen text.
        resumed.live_diff = match resumed.status {
            // An item merged again keeps the text frozen before its failed
            // merge: a live diff would mix in the other items' work.
            StepStatus::Running => !merges_again,
            StepStatus::Waiting => !for_gate,
            _ => false,
        };
        let waiting = execution::waiting_for(&step, resumed.status, taken_over);
        resumed.state = execution::unit_state(resumed.status, waiting);
        if let Some(active) = self.active.get_mut(&workflow_id) {
            active.put_status(&unit, resumed.status);
        }
        resumed
    }

    /// Gives the item `unit` of a parallel step, whose process a Stop
    /// killed, a new worktree for its new session: the old one is thrown
    /// away with its branch, whatever they hold
    /// ([`Manager::discard_worktree`]), and a new one is created from the
    /// current `HEAD` of the Workflow's directory
    /// ([`Manager::create_worktree`]), at the same path and on the same
    /// branch name, so the Archive's record of it stays true. The work was
    /// thrown away, so the unit's Diff base is taken again, in the new
    /// worktree ([`Manager::take_diff_base`]): `Ok` holds what the
    /// Archive records for it. `Ok(None)` for any other unit, which has
    /// nothing to renew. `Err` is git's message.
    fn renew_worktree(
        &mut self,
        workflow_id: i64,
        unit: &Unit,
    ) -> std::result::Result<Option<DiffUpdate>, String> {
        self.discard_worktree(workflow_id, unit)?;
        let Some(worktree) = self.create_worktree(workflow_id, unit)? else {
            return Ok(None);
        };
        if let Some(active) = self.active.get_mut(&workflow_id) {
            active.worktrees.insert(unit.clone(), worktree);
        }
        Ok(self.take_diff_base(workflow_id, unit))
    }

    /// Runs a unit the stop killed again, from its prompt, in a new session
    /// (never a resume of the killed one): its process is tracked, its
    /// killed session and old deliverable are forgotten here (the Archive
    /// keeps the session as an earlier one). Returns the new session id
    /// when encordia chose it (Claude Code); `Err` is the reason the
    /// process could not start.
    fn run_again(
        &mut self,
        workflow_id: i64,
        unit: &Unit,
    ) -> std::result::Result<Option<String>, String> {
        let (step, cwd, prompt) = self.unit_prompt(workflow_id, unit)?;
        let (session_id, process) =
            self.spawn(workflow_id, unit, &step, &cwd, &Run::New { prompt })?;
        self.track(workflow_id, unit, process);
        if let Some(active) = self.active.get_mut(&workflow_id) {
            active.sessions.remove(unit);
            if let Some(session_id) = &session_id {
                active.sessions.insert(unit.clone(), session_id.clone());
            }
            active.deliverables.remove(unit);
            active.marked_replies.remove(unit);
        }
        Ok(session_id)
    }

    /// How many Marked replies the main agent of an archived session has:
    /// `0` when it is not in the Archive.
    fn marked_count(&self, source: StepSource, session_id: &str) -> usize {
        let adapter = source_of(source).adapter();
        let outcome = archive::open_read_only(&self.db_path)
            .and_then(|conn| archive::read_session(&conn, adapter, session_id));
        match outcome {
            Ok(SessionReadOutcome::Found(session)) => {
                execution::marked_reply_count(&execution::main_replies(&session))
            }
            _ => 0,
        }
    }

    /// The Workflow `workflow_id` as the Archive holds it, for a Takeover:
    /// see [`Manager::active_from`]. `Err` is why it cannot be taken over
    /// from: unknown, stopped, or unreadable.
    fn reload(&self, workflow_id: i64) -> std::result::Result<ActiveWorkflow, TakeoverOutcome> {
        let unreadable = |err: anyhow::Error| TakeoverOutcome::Failed(LaunchError::Failed(err));
        let stored = self
            .read_stored(workflow_id)
            .map_err(unreadable)?
            .ok_or_else(|| TakeoverOutcome::Refused("unknown workflow".to_string()))?;
        if stored.cancelled_at.is_some() {
            return Err(TakeoverOutcome::Refused(refusal_message(
                TakeoverRefusal::Cancelled,
            )));
        }
        if stored.stop_reason.is_some() {
            return Err(TakeoverOutcome::Refused(refusal_message(
                TakeoverRefusal::Stopped,
            )));
        }
        Manager::active_from(&stored).map_err(unreadable)
    }

    /// The Workflow `workflow_id` as the Archive holds it; `None` when it
    /// is unknown.
    fn read_stored(&self, workflow_id: i64) -> Result<Option<StoredWorkflow>> {
        let conn = archive::open_read_only(&self.db_path)?;
        archive::read_workflow(&conn, workflow_id)
    }

    /// A stored Workflow as the manager holds one, through its frozen
    /// template: its steps' statuses, their items, sessions and
    /// deliverables, its directory and which steps and items were taken
    /// over. Its skill paths are not known yet (see
    /// [`Manager::take_over`], [`Manager::retry_held`]).
    fn active_from(stored: &StoredWorkflow) -> Result<ActiveWorkflow> {
        let view = view(stored)?;
        let mut active = ActiveWorkflow {
            project_id: stored.project_id,
            name: stored.name.clone(),
            skill_paths: HashMap::new(),
            includes: stored.includes.clone(),
            workflow_inputs: stored.workflow_inputs.clone(),
            inputs: view
                .steps
                .iter()
                .filter_map(|(step, row)| Some((step.id.clone(), row.input.clone()?)))
                .collect(),
            cwd: PathBuf::from(&stored.cwd),
            steps: view.steps.iter().map(|(step, _)| step.clone()).collect(),
            statuses: view.steps.iter().map(|(_, row)| row.status).collect(),
            repeated: HashMap::new(),
            sessions: HashMap::new(),
            deliverables: HashMap::new(),
            marked_replies: HashMap::new(),
            worktrees: HashMap::new(),
            conflicts: HashMap::new(),
            processes: HashMap::new(),
            terminals: HashMap::new(),
            exited_terminals: HashSet::new(),
            stale_turns: HashMap::new(),
            taken_over: HashSet::new(),
            ending: HashSet::new(),
            retrying: HashSet::new(),
            diff_bases: HashMap::new(),
            diff_pending: HashMap::new(),
            epoch: 0,
        };
        for (step, row) in &view.steps {
            let unit = Unit::step(&step.id);
            if let Some(session_id) = &row.session_id {
                active.sessions.insert(unit.clone(), session_id.clone());
            }
            if let Some(base) = &row.diff_base {
                active.diff_bases.insert(unit.clone(), base.clone());
            }
            if let Some(deliverable) = &row.deliverable {
                active
                    .deliverables
                    .insert(unit.clone(), deliverable.clone());
            }
            if row.taken_over_at.is_some() {
                active.taken_over.insert(unit);
            }
            if row.items.is_empty() {
                continue;
            }
            active.repeated.insert(
                step.id.clone(),
                RepeatedItems {
                    items: row
                        .items
                        .iter()
                        .map(|item| Item {
                            id: item.item_id.clone(),
                            needs: item.needs.clone(),
                            prompt: item.prompt.clone(),
                        })
                        .collect(),
                    statuses: row.items.iter().map(|item| item.status).collect(),
                },
            );
            for item in &row.items {
                let unit = Unit::item(&step.id, &item.item_id);
                if let Some(session_id) = &item.session_id {
                    active.sessions.insert(unit.clone(), session_id.clone());
                }
                if let Some(deliverable) = &item.deliverable {
                    active
                        .deliverables
                        .insert(unit.clone(), deliverable.clone());
                }
                if item.taken_over_at.is_some() {
                    active.taken_over.insert(unit.clone());
                }
                if let Some(base) = &item.diff_base {
                    active.diff_bases.insert(unit.clone(), base.clone());
                }
                if let Some(conflict) = &item.conflict {
                    active.conflicts.insert(unit.clone(), conflict.clone());
                }
                if let Some(worktree) = &item.worktree {
                    active.worktrees.insert(unit, worktree.clone());
                }
            }
        }
        Ok(active)
    }

    /// Takes over step `step_id` of the Workflow the manager holds (for a
    /// repeated step, the item `item_id` names; `reloaded` from the Archive just
    /// now, so its skills are still to resolve: those of the steps that may
    /// still start with a prompt, `pending` ones and repeated steps with
    /// items left to run; a resume, the Takeover's included, has no
    /// prompt). The checks come first and change nothing: the pure rule
    /// ([`execution::takeover_refusal`]), the skills, the session in the
    /// Archive (the Source is indexed now when it is not there yet: a
    /// session written just before the step failed may not be indexed) and
    /// no Terminal running it. Then the session is resumed in a Terminal
    /// and, once it is open, the step or item is recorded `waiting` for the
    /// user.
    fn take_over(
        &mut self,
        workflow_id: i64,
        step_id: &str,
        item_id: Option<&str>,
        reloaded: bool,
    ) -> TakeoverOutcome {
        let active = &self.active[&workflow_id];
        let Some(index) = active.index_of(step_id) else {
            return TakeoverOutcome::Refused("unknown step".to_string());
        };
        let Some(unit) = active.addressed_unit(step_id, item_id) else {
            return TakeoverOutcome::Refused(refusal_message(TakeoverRefusal::Status(
                active.statuses[index],
            )));
        };
        let step = active.steps[index].clone();
        let status = active.status_of(&unit).expect("a known unit");
        let taken_over = active.taken_over.contains(&unit);
        let session_id = active.sessions.get(&unit).cloned();
        if let Some(refusal) = execution::takeover_refusal(
            &step,
            status,
            taken_over,
            session_id.is_some(),
            None,
            false,
        ) {
            return TakeoverOutcome::Refused(refusal_message(refusal));
        }
        if let Some(other) = active.other_active_item(&unit) {
            return TakeoverOutcome::Refused(one_at_a_time_message(step_id, &other));
        }
        if let Some(path) = active.missing_worktree(&unit) {
            return TakeoverOutcome::Failed(LaunchError::DirectoryMissing(path));
        }
        let session_id = session_id.expect("the rule asks for a session");
        let project_id = active.project_id;
        if reloaded {
            let skill_paths = archive::open_read_only(&self.db_path)
                .and_then(|conn| archive::project_root(&conn, project_id))
                .map_err(|err| TakeoverOutcome::Failed(LaunchError::Failed(err)));
            let skill_paths = match skill_paths {
                Ok(Some(root)) => {
                    let to_start: Vec<Step> = active
                        .steps
                        .iter()
                        .zip(&active.statuses)
                        .filter(|(step, status)| {
                            **status == StepStatus::Pending
                                || active.repeated.get(&step.id).is_some_and(|repeated| {
                                    repeated.statuses.contains(&StepStatus::Pending)
                                })
                        })
                        .map(|(step, _)| step.clone())
                        .collect();
                    self.shared_extractions(&active.includes, &to_start)
                        .and_then(|shared| {
                            checked_step_skill_paths(Path::new(&root), &to_start, &shared)
                        })
                }
                Ok(None) => return TakeoverOutcome::Refused("unknown project".to_string()),
                Err(outcome) => return outcome,
            };
            match skill_paths {
                Ok(paths) => {
                    self.active
                        .get_mut(&workflow_id)
                        .expect("the Workflow is held")
                        .skill_paths = paths;
                }
                Err(message) => return TakeoverOutcome::SkillGone(message),
            }
        }
        match self.session_archived(step.source, &session_id) {
            Ok(true) => {}
            Ok(false) => {
                return TakeoverOutcome::Refused(
                    "the step's session is not in the Archive: its Source has not written it"
                        .to_string(),
                );
            }
            Err(err) => return TakeoverOutcome::Failed(LaunchError::Failed(err)),
        }
        match self.resume_in_terminal(workflow_id, &unit, step, session_id) {
            Ok(resumed) if resumed.already_running => TakeoverOutcome::Refused(format!(
                "the step's session runs in Terminal {}: close it first",
                resumed.terminal_id
            )),
            Ok(resumed) => {
                self.clear_diff(workflow_id, &unit);
                self.set_status(
                    workflow_id,
                    &unit,
                    StepStatus::Waiting,
                    Change {
                        taken_over: true,
                        ..Change::default()
                    },
                );
                TakeoverOutcome::Opened(resumed.terminal_id)
            }
            Err(err) => TakeoverOutcome::Failed(err),
        }
    }

    /// Whether the Archive holds the session `session_id` of `source`. The
    /// Source is indexed now (through the writer thread) when it does not
    /// yet, then the Archive is read again.
    fn session_archived(&self, source: StepSource, session_id: &str) -> Result<bool> {
        let name = source_name(source);
        let found = || -> Result<bool> {
            let conn = archive::open_read_only(&self.db_path)?;
            Ok(archive::session_resume_target(&conn, name, session_id)?.is_some())
        };
        if found()? {
            return Ok(true);
        }
        ask_writer(&self.writer, |reply| WriterRequest::IndexNow {
            adapter: source_of(source).adapter(),
            reply,
        })?;
        found()
    }

    /// Fails a step or item with `reason`. A failed item does not stop its
    /// repeated step: the items that do not need it go on.
    fn fail(&mut self, workflow_id: i64, unit: &Unit, reason: &str) {
        self.fail_with(workflow_id, unit, reason, Change::default());
    }

    /// [`Manager::fail`], the failed unit also recording what `change` holds
    /// (its deliverable, the worktree it was given).
    fn fail_with(&mut self, workflow_id: i64, unit: &Unit, reason: &str, change: Change) {
        let failure = one_line(reason);
        self.set_status(
            workflow_id,
            unit,
            StepStatus::Failed,
            Change {
                failure: Some(failure),
                ..change
            },
        );
        if unit.item_id.is_some() {
            self.start_next_item(workflow_id, &unit.step_id);
        }
    }

    /// The items to freeze when the step `unit` becomes `done`, for every
    /// step that repeats over it: read from its deliverable (`deliverable`,
    /// else the one kept), which was checked when it was read. `Err` is the
    /// failure reason when it is not valid after all.
    fn items_to_freeze(
        &self,
        workflow_id: i64,
        unit: &Unit,
        deliverable: Option<&str>,
    ) -> std::result::Result<Vec<ItemsToFreeze>, String> {
        let Some(active) = self.active.get(&workflow_id) else {
            return Ok(Vec::new());
        };
        let repeating: Vec<&Step> = active
            .steps
            .iter()
            .filter(|step| step.for_each.as_deref() == Some(unit.step_id.as_str()))
            .collect();
        if repeating.is_empty() {
            return Ok(Vec::new());
        }
        let text = deliverable
            .or_else(|| active.deliverables.get(unit).map(String::as_str))
            .unwrap_or_default();
        let items = workflow::check_items(text).map_err(|errors| items_failure(&errors))?;
        Ok(repeating
            .into_iter()
            .map(|step| ItemsToFreeze {
                step_id: step.id.clone(),
                items: items.clone(),
            })
            .collect())
    }

    /// Moves a step or item to `status` with what it learned, records it
    /// through the writer thread and announces it. A repeated step is
    /// written with its derived status ([`execution::repeated_step_status`])
    /// in the same write as each of its items, and with the concatenation
    /// of their deliverables once all are done. A step that becomes `done`
    /// freezes, in the same write, the items of the steps that repeat over
    /// it. A Workflow that is over (done, or failed with nothing left that
    /// can start) gets its end date in the same write and leaves the
    /// manager.
    fn set_status(&mut self, workflow_id: i64, unit: &Unit, status: StepStatus, change: Change) {
        let frozen = if status == StepStatus::Done && unit.item_id.is_none() {
            match self.items_to_freeze(workflow_id, unit, change.deliverable.as_deref()) {
                Ok(frozen) => frozen,
                Err(reason) => return self.fail(workflow_id, unit, &reason),
            }
        } else {
            Vec::new()
        };
        let Some(active) = self.active.get_mut(&workflow_id) else {
            return;
        };
        let Some(index) = active.index_of(&unit.step_id) else {
            return;
        };
        if let Some(session_id) = &change.session_id {
            active.sessions.insert(unit.clone(), session_id.clone());
        }
        if change.taken_over {
            active.taken_over.insert(unit.clone());
        }
        let waiting = active.step(unit).and_then(|step| {
            execution::waiting_for(step, status, active.taken_over.contains(unit))
        });
        // A change that records a conflict while the item goes on running
        // opens its Conflict resolution: its own state, not `running`.
        let state = if status == StepStatus::Running && change.conflict.is_some() {
            Some(UnitState::Resolving)
        } else {
            execution::unit_state(status, waiting)
        };
        let retried = active.retrying.remove(unit);
        if retried {
            active.conflicts.remove(unit);
        }
        if let Some(conflict) = &change.conflict {
            active.conflicts.insert(unit.clone(), conflict.clone());
        }
        let diff = active.diff_pending.remove(unit).unwrap_or_default();
        let mut item_update = None;
        let mut step_deliverable = None;
        match &unit.item_id {
            None => active.statuses[index] = status,
            Some(item_id) => {
                let Some(repeated) = active.repeated.get_mut(&unit.step_id) else {
                    return;
                };
                let Some(position) = repeated.items.iter().position(|item| &item.id == item_id)
                else {
                    return;
                };
                repeated.statuses[position] = status;
                let derived = execution::repeated_step_status(&repeated.items, &repeated.statuses);
                let order = execution::item_order(&repeated.items);
                active.statuses[index] = derived;
                if derived == StepStatus::Done {
                    let parts: Vec<ItemDeliverable> = order
                        .into_iter()
                        .map(|id| ItemDeliverable {
                            text: active
                                .deliverables
                                .get(&Unit::item(&unit.step_id, &id))
                                .cloned()
                                .unwrap_or_default(),
                            item_id: id,
                        })
                        .collect();
                    let text = execution::repeated_deliverable(&parts);
                    active
                        .deliverables
                        .insert(Unit::step(&unit.step_id), text.clone());
                    step_deliverable = Some(text);
                }
                item_update = Some(ItemUpdate {
                    item_id: item_id.clone(),
                    status,
                    session_id: change.session_id.clone(),
                    deliverable: change.deliverable.clone(),
                    failure: change.failure.clone(),
                    taken_over: change.taken_over,
                    retried,
                    worktree: change.worktree.clone(),
                    merge: change.merge.clone(),
                    conflict: change.conflict.clone(),
                    diff: diff.clone(),
                });
            }
        }
        for items in &frozen {
            active.repeated.insert(
                items.step_id.clone(),
                RepeatedItems {
                    items: items.items.clone(),
                    statuses: vec![StepStatus::Pending; items.items.len()],
                },
            );
        }
        let ended_as = execution::workflow_status(&active.steps, &active.statuses, None, false);
        let over = matches!(ended_as, WorkflowStatus::Done | WorkflowStatus::Failed);
        let done = ended_as == WorkflowStatus::Done;
        let project_id = active.project_id;
        let on_item = item_update.is_some();
        let update = StepUpdate {
            workflow_id,
            step_id: unit.step_id.clone(),
            status: active.statuses[index],
            session_id: if on_item { None } else { change.session_id },
            deliverable: if on_item {
                step_deliverable
            } else {
                change.deliverable
            },
            failure: if on_item { None } else { change.failure },
            workflow_ends: over,
            taken_over: !on_item && change.taken_over,
            retried: retried && !on_item,
            item: item_update,
            diff: if on_item { DiffUpdate::default() } else { diff },
            freeze: frozen,
            state,
            clears_warning: change.new_run,
        };
        let recorded = ask_writer(&self.writer, |reply| WriterRequest::UpdateWorkflowStep {
            update: Box::new(update),
            reply,
        });
        if let Err(err) = recorded {
            eprintln!(
                "warning: cannot record step {} of workflow {workflow_id}: {err:#}",
                unit.step_id
            );
        }
        self.announce(workflow_id, project_id);
        if over {
            self.active.remove(&workflow_id);
            if done {
                self.clean_up_worktree_later(workflow_id);
            }
        }
        // This change may have freed a place.
        self.fill_places();
    }

    /// Records the Diff base of `unit`, just before it starts: the git tree
    /// of its directory as it is now, kept in memory and written with its
    /// start. A Retry in the Workflow's directory never takes one: a unit
    /// that has a base keeps it, so what the failed attempt left there
    /// stays the unit's change and its diff is live again on that base,
    /// and one that has none (a Workflow from before schema v10, a base
    /// that could not be written) keeps its recorded reason or none. A unit
    /// whose work was thrown away (an item in a worktree of its own) takes
    /// a new one. The diff only observes: a base that cannot be written
    /// records why and is logged, and the unit starts anyway.
    fn record_diff_base(&mut self, workflow_id: i64, unit: &Unit) {
        let Some(active) = self.active.get_mut(&workflow_id) else {
            return;
        };
        let in_workflows_directory = !active.runs_in_worktree(unit);
        let has_base = active.diff_bases.contains_key(unit);
        let update = if in_workflows_directory && has_base {
            DiffUpdate {
                clear: true,
                ..DiffUpdate::default()
            }
        } else if in_workflows_directory && active.retrying.contains(unit) {
            return;
        } else {
            match self.take_diff_base(workflow_id, unit) {
                Some(update) => update,
                None => return,
            }
        };
        if let Some(active) = self.active.get_mut(&workflow_id) {
            active.diff_pending.insert(unit.clone(), update);
        }
    }

    /// Writes a git tree of the directory `unit` works in as it is now and
    /// remembers it as the unit's Diff base. The returned update is what the
    /// Archive records: that base, or, when it cannot be written, why
    /// (logged at `warn`), the unit then having no base. `None` for a
    /// Workflow the manager does not hold.
    fn take_diff_base(&mut self, workflow_id: i64, unit: &Unit) -> Option<DiffUpdate> {
        let active = self.active.get_mut(&workflow_id)?;
        Some(match self.config.git.snapshot_tree(&active.cwd_of(unit)) {
            Ok(tree) => {
                active.diff_bases.insert(unit.clone(), tree.clone());
                DiffUpdate {
                    base: Some(tree),
                    clear: true,
                    ..DiffUpdate::default()
                }
            }
            Err(err) => {
                eprintln!(
                    "warning: cannot record the diff base of step {} of workflow {workflow_id}: {err:#}",
                    unit.step_id
                );
                active.diff_bases.remove(unit);
                DiffUpdate {
                    unavailable: Some(one_line(&format!("{err:#}"))),
                    clear: true,
                    ..DiffUpdate::default()
                }
            }
        })
    }

    /// Puts the Step diff of `unit` live again on the same base, in the
    /// write of the change that follows (a refused gate, a Takeover): its
    /// frozen text and reason are cleared. A unit with no base has nothing
    /// to compute from, so its reason stands.
    fn clear_diff(&mut self, workflow_id: i64, unit: &Unit) {
        if let Some(active) = self.active.get_mut(&workflow_id)
            && active.diff_bases.contains_key(unit)
        {
            active.diff_pending.entry(unit.clone()).or_default().clear = true;
        }
    }

    /// Freezes the Step diff of `unit` as it is now, when its process just
    /// exited: the `git diff` text between its Diff base and a tree of its
    /// directory, kept in memory and written with the change of status that
    /// follows. A unit with no base (the diff could not be recorded, or the
    /// Workflow is from before schema v10) freezes nothing. A diff that
    /// cannot be computed (a base pruned by `git gc`, a directory gone)
    /// records why and is logged; the status change happens anyway.
    fn freeze_diff(&mut self, workflow_id: i64, unit: &Unit) {
        let Some(active) = self.active.get_mut(&workflow_id) else {
            return;
        };
        let Some(frozen) = frozen_diff(&self.config.git, workflow_id, active, unit) else {
            return;
        };
        let pending = active.diff_pending.entry(unit.clone()).or_default();
        if frozen.diff.is_some() {
            pending.diff = frozen.diff;
        }
        if frozen.unavailable.is_some() {
            pending.unavailable = frozen.unavailable;
        }
    }

    /// The Step diff of every unit of the Workflow that works (`running`,
    /// or waiting for the user), as it is now, for the write of a stop:
    /// see [`working_diffs`].
    fn freeze_working_units(&self, workflow_id: i64) -> Vec<FrozenDiff> {
        match self.active.get(&workflow_id) {
            Some(active) => working_diffs(&self.config.git, workflow_id, active),
            None => Vec::new(),
        }
    }

    fn announce(&self, workflow_id: i64, project_id: i64) {
        let _ = self.changes.send(WorkflowChange {
            workflow_id,
            project_id,
        });
    }
}

/// The Worktree cleanup (ADR 0061) of a Workflow that became `done` or
/// `cancelled` and runs in a Workflow worktree: removes the worktree when
/// nothing can be lost and records what it did. Any other Workflow gets
/// nothing. A failure never changes the Workflow's status: it is recorded
/// as `kept: <error>`, or logged when even that cannot be written.
struct WorktreeCleaner {
    db_path: PathBuf,
    writer: Sender<WriterRequest>,
    terminals: Terminals,
    git: Git,
    changes: broadcast::Sender<WorkflowChange>,
}

impl WorktreeCleaner {
    /// Runs `git` and blocks on the Terminals: call it off the manager.
    fn run(&self, workflow_id: i64) {
        let result = match self.decide(workflow_id) {
            Ok(Some((project_id, result))) => (project_id, result),
            Ok(None) => return,
            Err(err) => {
                eprintln!(
                    "warning: cannot clean up the worktree of workflow {workflow_id}: {err:#}"
                );
                return;
            }
        };
        let (project_id, result) = result;
        let recorded = ask_writer(&self.writer, |reply| WriterRequest::RecordWorktreeCleanup {
            workflow_id,
            result: result.to_string(),
            reply,
        });
        match recorded {
            Ok(()) => {
                let _ = self.changes.send(WorkflowChange {
                    workflow_id,
                    project_id,
                });
            }
            Err(err) => eprintln!(
                "warning: cannot record the worktree cleanup of workflow {workflow_id}: {err:#}"
            ),
        }
    }

    /// The project and the result to record, `None` when the Workflow has
    /// no Workflow worktree or is not `done` nor `cancelled`.
    fn decide(&self, workflow_id: i64) -> Result<Option<(i64, worktree_removal::WorktreeCleanup)>> {
        let conn = archive::open_read_only(&self.db_path)?;
        let Some(stored) = archive::read_workflow(&conn, workflow_id)? else {
            return Ok(None);
        };
        if stored.start.is_none() || stored.worktree_cleanup.is_some() {
            return Ok(None);
        }
        if !matches!(
            view(&stored)?.status,
            WorkflowStatus::Done | WorkflowStatus::Cancelled
        ) {
            return Ok(None);
        }
        let path = PathBuf::from(&stored.cwd);
        let Some(root) = archive::project_root(&conn, stored.project_id)?.map(PathBuf::from) else {
            return Ok(Some((
                stored.project_id,
                worktree_removal::kept("the project has no root directory"),
            )));
        };
        let result = match self.git.worktree_lock(&root, &path) {
            Ok(lock) => {
                let in_use = worktree_removal::WorktreeUse::gather(
                    &conn,
                    stored.project_id,
                    Some(workflow_id),
                    self.terminals.list_blocking(None),
                    lock,
                )?;
                worktree_removal::cleanup(&self.git, &root, &path, &in_use)
            }
            Err(err) => worktree_removal::kept(&format!("{err:#}")),
        };
        Ok(Some((stored.project_id, result)))
    }
}

/// A running step's process: its pid (also its process group's id, the
/// process leads its own group) and the signal that its waiter thread
/// reaped it (a message, or the sender dropped).
struct Process {
    pid: u32,
    reaped: Receiver<()>,
}

/// What starting a step's process takes ([`Manager::start_process`]).
struct Launch {
    program: PathBuf,
    args: Vec<String>,
    /// The text written on the process's stdin before it closes; `None`
    /// leaves it closed from the start.
    stdin: Option<String>,
    cwd: PathBuf,
    reading: Reading,
    /// The arguments of the run that replaces this one when OpenCode
    /// refuses its Model variant (the same without `#<effort>`, ADR 0027);
    /// `None` when there is no variant to drop.
    fallback_args: Option<Vec<String>>,
}

impl Launch {
    /// A launch with a closed stdin and no fallback (Claude Code, oh-my-pi).
    fn closed(program: PathBuf, args: Vec<String>, cwd: &Path, reading: Reading) -> Self {
        Launch {
            program,
            args,
            stdin: None,
            cwd: cwd.to_path_buf(),
            reading,
            fallback_args: None,
        }
    }
}

/// What a step's process does: start the step's session, or resume it after
/// its gate was refused.
enum Run {
    New { prompt: String },
    Resume { session_id: String, comment: String },
}

/// What a step learned with a change of status: each is kept when `None`.
#[derive(Default)]
struct Change {
    session_id: Option<String>,
    deliverable: Option<String>,
    failure: Option<String>,
    /// The change is the user's Takeover of the step.
    taken_over: bool,
    /// The Item worktree an item of a parallel step was just given.
    worktree: Option<ItemWorktree>,
    /// How the item of a parallel step that is now `done` was merged.
    merge: Option<ItemMerge>,
    /// The change starts a new autonomous run of the unit's Source (its
    /// start, a Retry, a refused gate): the Step warning of the previous run
    /// is cleared in the same write. Not set by the change that only records
    /// the session a running unit announced.
    new_run: bool,
    /// The merge conflict of an item (ADR 0028), recorded with the change.
    /// Given with the status `running` it opens the item's Conflict
    /// resolution; the Step warning is not touched (`new_run` stays false).
    conflict: Option<ItemConflict>,
}

/// Why the merge of an item was refused ([`Manager::merge_item_checked`]).
enum MergeRefusal {
    /// The merge conflicted and was aborted. `head` is the commit the
    /// Workflow's directory was at after the abort, `None` when the abort
    /// failed: `abort_failure` is then git's message, the directory being
    /// left mid-merge.
    Conflict {
        files: Vec<String>,
        head: Option<String>,
        abort_failure: Option<String>,
    },
    /// Anything else: its reason, as the item's failure.
    Other(String),
}

impl MergeRefusal {
    /// The refusal as a failure reason; a conflict says `conflict`, then
    /// its files, and that the merge could not be aborted when it could not.
    fn reason(&self, conflict: &str) -> String {
        match self {
            MergeRefusal::Conflict {
                files,
                abort_failure,
                ..
            } => {
                let mut reason = format!("{conflict}: {}", files.join(", "));
                if let Some(failure) = abort_failure {
                    reason.push_str(&format!("; the merge could not be aborted: {failure}"));
                }
                reason
            }
            MergeRefusal::Other(reason) => reason.clone(),
        }
    }
}

/// Why the process of a step or item did not end cleanly.
#[derive(Debug, Clone, PartialEq)]
enum ProcessFailure {
    /// Its exit status, or why it could not start.
    Exit(String),
    /// The Source's message from its last error line, `<source>: <message>`
    /// on one line ([`opencode_failure`], [`copilot_failure`]): it already
    /// says what failed.
    ErrorLine(String),
}

impl ProcessFailure {
    fn into_reason(self) -> String {
        match self {
            ProcessFailure::Exit(reason) | ProcessFailure::ErrorLine(reason) => reason,
        }
    }
}

/// The failure reason of an item whose Conflict resolution failed with
/// `failure`: its process's exit reason or why it could not start, under
/// `conflict resolution failed:`, or OpenCode's own message as it is.
fn resolution_failure(failure: ProcessFailure) -> String {
    match failure {
        ProcessFailure::Exit(reason) => format!("conflict resolution failed: {reason}"),
        ProcessFailure::ErrorLine(reason) => reason,
    }
}

impl Change {
    fn session(session_id: String) -> Change {
        Change {
            session_id: Some(session_id),
            ..Change::default()
        }
    }
}

/// What reading an exited step's session gave: the content of its last
/// Marked reply, and how many Marked replies its main agent had then.
pub(crate) struct Deliverable {
    pub(crate) text: String,
    marked_replies: usize,
}

/// What the `409` of a Step done tells the user when the session has no
/// Marked reply.
const ASK_FOR_DELIVERABLE: &str = "no deliverable yet: ask the agent for its deliverable between a line `<deliverable>` and a line `</deliverable>`";

/// Why a session's deliverable could not be read.
pub(crate) enum ReadFailure {
    /// The Archive could not be indexed or read: why.
    Archive(String),
    /// The session is not in the Archive.
    NotInArchive,
    /// The session has no Marked reply.
    NoMarkedReply,
    /// The session has no Marked reply more than it had.
    NoNewMarkedReply,
}

impl ReadFailure {
    /// The failure as a step's failure reason.
    pub(crate) fn into_reason(self) -> String {
        match self {
            ReadFailure::Archive(reason) => reason,
            ReadFailure::NotInArchive => "session not found in the Archive".to_string(),
            ReadFailure::NoMarkedReply => {
                "no deliverable: the session has no reply between `<deliverable>` and `</deliverable>`"
                    .to_string()
            }
            ReadFailure::NoNewMarkedReply => {
                "no deliverable: the session has no new marked reply".to_string()
            }
        }
    }
}

/// The read-only extraction of each Include a step names a Shared skill of,
/// by alias (ADR 0067).
pub type SharedExtractions = BTreeMap<String, PathBuf>;

/// The key of [`SharedExtractions`] for the extraction an Included template
/// reads its own skills in (ADR 0067): no alias prefix, the Shared
/// repository's skills only.
pub const OWN_SKILLS: &str = "";

/// The alias of each Shared skill (`<alias>/<skill>`) the steps use.
pub fn shared_aliases(steps: &[Step]) -> BTreeSet<String> {
    steps
        .iter()
        .flat_map(|step| &step.skills)
        .filter_map(|skill| skill.split_once('/'))
        .map(|(alias, _)| alias.to_string())
        .collect()
}

/// The paths of the skills of every step, by step id: see [`skill_paths`].
/// `Err` names the step and the first of its skills that is in no skills
/// directory.
pub fn step_skill_paths(
    project_root: &Path,
    steps: &[Step],
) -> std::result::Result<HashMap<String, Vec<String>>, String> {
    step_skill_paths_with(project_root, steps, &SharedExtractions::new())
}

/// [`step_skill_paths`] with the extractions of the Includes whose Shared
/// skills the steps use.
pub fn step_skill_paths_with(
    project_root: &Path,
    steps: &[Step],
    shared: &SharedExtractions,
) -> std::result::Result<HashMap<String, Vec<String>>, String> {
    steps
        .iter()
        .map(|step| {
            skill_paths_with(project_root, &step.skills, shared)
                .map(|paths| (step.id.clone(), paths))
                .map_err(|reason| format!("step {}: {reason}", step.id))
        })
        .collect()
}

/// [`step_skill_paths_with`] for a request that starts steps (launch, Retry,
/// Resume, Takeover): the `SKILL.md` of each skill is also read, so that a
/// file that cannot be read as UTF-8 text is refused before anything starts.
pub fn checked_step_skill_paths(
    project_root: &Path,
    steps: &[Step],
    shared: &SharedExtractions,
) -> std::result::Result<HashMap<String, Vec<String>>, String> {
    let paths = step_skill_paths_with(project_root, steps, shared)?;
    for step in steps {
        read_skills(project_root, &paths[&step.id])
            .map_err(|reason| format!("step {}: {reason}", step.id))?;
    }
    Ok(paths)
}

/// The Inlined skills at `paths` (relative to the project root), their text
/// read now. `Err` names the skill, its path and the read error.
fn read_skills(
    project_root: &Path,
    paths: &[String],
) -> std::result::Result<Vec<InlinedSkill>, String> {
    paths
        .iter()
        .map(|path| {
            read_skill_text(project_root, path).map(|text| InlinedSkill {
                path: path.clone(),
                text,
            })
        })
        .collect()
}

/// The text of the `SKILL.md` at `path`, relative to `project_root`.
fn read_skill_text(project_root: &Path, path: &str) -> std::result::Result<String, String> {
    std::fs::read_to_string(project_root.join(path)).map_err(|err| {
        let name = Path::new(path)
            .parent()
            .and_then(Path::file_name)
            .map_or(path, |name| name.to_str().unwrap_or(path));
        format!("skill {name}: cannot read {path}: {err}")
    })
}

/// The paths, relative to the repository root, of the `SKILL.md` of each
/// skill, in the given order: `.agents/skills/` first, then
/// `.claude/skills/`, the same lookup as `template check`. `Err` names the
/// first skill that is in neither.
pub(crate) fn skill_paths(
    project_root: &Path,
    skills: &[String],
) -> std::result::Result<Vec<String>, String> {
    skill_paths_with(project_root, skills, &SharedExtractions::new())
}

/// [`skill_paths`] where a Shared skill `<alias>/<skill>` is looked up in the
/// extraction of its Include and gets the absolute path of its `SKILL.md`,
/// so that the agent can read the skill's annex files (ADR 0067).
pub(crate) fn skill_paths_with(
    project_root: &Path,
    skills: &[String],
    shared: &SharedExtractions,
) -> std::result::Result<Vec<String>, String> {
    skills
        .iter()
        .map(|name| {
            if let Some((alias, skill)) = name.split_once('/') {
                let extraction = shared.get(alias).ok_or_else(|| {
                    format!("skill {name}: include {alias} is not frozen with the workflow")
                })?;
                return SKILLS_DIRS
                    .iter()
                    .map(|dir| extraction.join(dir).join(skill).join("SKILL.md"))
                    .find(|path| path.is_file())
                    .map(|path| path.to_string_lossy().into_owned())
                    .ok_or_else(|| {
                        format!(
                            "skill {name} not found in {} of include {alias}",
                            SKILLS_DIRS.join(" or ")
                        )
                    });
            }
            if let Some(extraction) = shared.get(OWN_SKILLS) {
                return SKILLS_DIRS
                    .iter()
                    .map(|dir| extraction.join(dir).join(name).join("SKILL.md"))
                    .find(|path| path.is_file())
                    .map(|path| path.to_string_lossy().into_owned())
                    .ok_or_else(|| {
                        format!(
                            "skill {name} not found in {} of the Shared repository",
                            SKILLS_DIRS.join(" or ")
                        )
                    });
            }
            SKILLS_DIRS
                .iter()
                .map(|dir| format!("{dir}/{name}/SKILL.md"))
                .find(|relative| project_root.join(relative).is_file())
                .ok_or_else(|| format!("skill {name} not found in {}", SKILLS_DIRS.join(" or ")))
        })
        .collect()
}

/// The failure reason of a step whose deliverable holds no valid items
/// block: every error of [`workflow::check_items`], with its line when it
/// has one.
fn items_failure(errors: &[TemplateError]) -> String {
    let found: Vec<String> = errors
        .iter()
        .map(|error| match error.line {
            Some(line) => format!("line {line}: {}", error.message),
            None => error.message.clone(),
        })
        .collect();
    format!("invalid items block: {}", found.join("; "))
}

/// A failure reason on one line: its lines trimmed, blank ones dropped,
/// joined by a space.
pub(crate) fn one_line(reason: &str) -> String {
    reason
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// The Step diff of `unit` as it is now, for the write that freezes it
/// (ADR 0014): the `git diff` text between its Diff base and a tree of its
/// directory, or, when that cannot be computed (a base pruned by `git gc`,
/// a directory gone, a corrupt repository), why, logged at `warn`. `None`
/// for a unit with no base (its diff could not be recorded, or the
/// Workflow is from before schema v10): it freezes nothing.
fn frozen_diff(
    git: &Git,
    workflow_id: i64,
    active: &ActiveWorkflow,
    unit: &Unit,
) -> Option<DiffUpdate> {
    let base = active.diff_bases.get(unit)?;
    let dir = active.cwd_of(unit);
    let computed = git.diff_from(&dir, base);
    Some(match computed {
        Ok(text) => DiffUpdate {
            diff: Some(text),
            ..DiffUpdate::default()
        },
        Err(err) => {
            eprintln!(
                "warning: cannot freeze the diff of step {} of workflow {workflow_id}: {err:#}",
                unit.step_id
            );
            DiffUpdate {
                unavailable: Some(one_line(&format!("{err:#}"))),
                ..DiffUpdate::default()
            }
        }
    })
}

/// The Step diff of every unit of `active` that works (`running`, or
/// waiting for the user), frozen as it is now, for the write of a stop. A
/// unit waiting for its gate was frozen when its process exited: it keeps
/// that text and is not listed.
fn working_diffs(git: &Git, workflow_id: i64, active: &ActiveWorkflow) -> Vec<FrozenDiff> {
    active
        .working_units()
        .into_iter()
        .filter_map(|unit| {
            let diff = frozen_diff(git, workflow_id, active, &unit)?;
            Some(FrozenDiff {
                workflow_id,
                step_id: unit.step_id,
                item_id: unit.item_id,
                diff,
            })
        })
        .collect()
}

/// Why a step Terminal could not start, as the step's failure reason.
fn launch_failure(err: LaunchError) -> String {
    match err {
        LaunchError::ProgramNotFound(program) => format!("program {program} not found on PATH"),
        LaunchError::DirectoryMissing(dir) => format!("directory {} does not exist", dir.display()),
        LaunchError::Failed(err) => format!("{err:#}"),
    }
}

/// What a refusal of a cancelled Workflow says, whichever action it
/// refuses (Resume, Retry, Takeover).
const CANCELLED_MESSAGE: &str = "the workflow is cancelled";

/// The message of a Takeover refused by the pure rule.
fn refusal_message(refusal: TakeoverRefusal) -> String {
    match refusal {
        TakeoverRefusal::Cancelled => CANCELLED_MESSAGE.to_string(),
        TakeoverRefusal::Stopped => {
            "the workflow is stopped: a step of a stopped workflow cannot be taken over".to_string()
        }
        TakeoverRefusal::Interactive => {
            "the step is interactive: it is in its Step terminal".to_string()
        }
        TakeoverRefusal::AlreadyTakenOver => "the step was already taken over".to_string(),
        TakeoverRefusal::Status(status) => format!(
            "the step is {}: only a failed step or one waiting for its gate can be taken over",
            status.as_str()
        ),
        TakeoverRefusal::NoSession => "the step has no session to resume".to_string(),
    }
}

/// The message of a Retry or Take over refused because `other`, another
/// item of a step that runs its items one at a time, is active.
fn one_at_a_time_message(step_id: &str, other: &str) -> String {
    format!(
        "item \"{other}\" of step \"{step_id}\" is active: the step runs its items one at a time"
    )
}

/// The message of a Retry refused by the pure rule.
fn retry_refusal_message(refusal: RetryRefusal) -> String {
    match refusal {
        RetryRefusal::Cancelled => CANCELLED_MESSAGE.to_string(),
        RetryRefusal::Stopped => "the workflow is stopped: resume the workflow first".to_string(),
        RetryRefusal::Status(status) => format!(
            "the step is {}: only a failed step can be retried",
            status.as_str()
        ),
    }
}

/// Why a process that ended is a failure: its exit code or the signal that
/// killed it. `None` for exit code `0`.
pub(crate) fn exit_failure(status: std::io::Result<ExitStatus>) -> Option<String> {
    match status {
        Ok(status) if status.success() => None,
        Ok(status) => Some(match (status.code(), status.signal()) {
            (Some(code), _) => format!("exit code {code}"),
            (None, Some(signal)) => format!("killed by signal {signal}"),
            (None, None) => "ended abnormally".to_string(),
        }),
        Err(err) => Some(format!("cannot wait for the process: {err}")),
    }
}

/// How long, once `SIGKILL` was sent, a process is waited for.
const KILL_WAIT: Duration = Duration::from_secs(1);

/// What a stopped Workflow leaves to end: the processes of its running
/// steps (already sent `SIGTERM`) and the ids of the Terminals of its
/// interactive steps.
#[derive(Default)]
struct Ended {
    processes: Vec<Process>,
    terminals: Vec<String>,
}

impl Ended {
    /// Closes the Terminals (`SIGHUP`, then `SIGKILL` after their grace) and
    /// ends the processes ([`end_processes`]) together, and returns once
    /// every Source is gone. Blocks: never call it from async code.
    fn wait(self, terminals: &Terminals, grace: Duration) {
        let closing = terminals.close_all(self.terminals);
        end_processes(self.processes, grace);
        // An error means the Terminals are gone: nothing left to wait for.
        let _ = closing.blocking_recv();
    }
}

/// Waits for the processes that were sent `SIGTERM`: each has until
/// `grace` (in all) to be reaped, else its group gets `SIGKILL` and it is
/// waited [`KILL_WAIT`] more. They are gone when it returns.
fn end_processes(processes: Vec<Process>, grace: Duration) {
    let deadline = Instant::now() + grace;
    for process in processes {
        let wait = deadline.saturating_duration_since(Instant::now());
        if let Err(RecvTimeoutError::Timeout) = process.reaped.recv_timeout(wait) {
            signal_group(process.pid, libc::SIGKILL);
            let _ = process.reaped.recv_timeout(KILL_WAIT);
        }
    }
}

/// What a step's stdout thread looks for in the output it drains.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reading {
    /// Nothing: the output is discarded.
    Nothing,
    /// oh-my-pi's first line names its session.
    SessionLine,
    /// OpenCode's error lines give the failure reason (ADR 0026).
    ErrorLines,
    /// The output is discarded; Copilot CLI's last stderr line gives the
    /// failure reason (ADR 0057).
    CopilotStderr,
}

/// Reads a process's output to its end and discards it, after having looked
/// at what `reading` asks. A session id on the first line (oh-my-pi) is
/// reported to the manager, then `settled` is told the line was handled
/// either way; the message of each OpenCode error line goes to
/// `error_messages`, and `settled` is told once the output ended.
fn drain_stdout(
    stdout: ChildStdout,
    reading: Reading,
    (workflow_id, epoch, unit): (i64, u64, &Unit),
    requests: &Sender<Request>,
    (settled, error_messages): (&Sender<()>, &Sender<String>),
) {
    let mut reader = BufReader::new(stdout);
    match reading {
        Reading::Nothing => {}
        Reading::SessionLine => {
            let mut line = Vec::new();
            let _ = reader
                .by_ref()
                .take(MAX_FIRST_LINE)
                .read_until(b'\n', &mut line);
            if let Some(session_id) = args::parse_session_line(&line) {
                let _ = requests.send(Request::SessionKnown {
                    workflow_id,
                    epoch,
                    unit: unit.clone(),
                    session_id,
                });
            }
            let _ = settled.send(());
        }
        Reading::ErrorLines => {
            send_error_messages(&mut reader, error_messages, args::opencode_error_message);
            let _ = settled.send(());
        }
        Reading::CopilotStderr => {}
    }
    let _ = std::io::copy(&mut reader, &mut std::io::sink());
}

/// Reads a Source's output line by line to its end and sends the message of
/// each error line, as `error_message` reads it from a line; a line longer
/// than [`MAX_ERROR_LINE`] is skipped whole.
pub(crate) fn send_error_messages(
    reader: &mut impl BufRead,
    messages: &Sender<String>,
    error_message: fn(&[u8]) -> Option<String>,
) {
    let mut line = Vec::new();
    loop {
        line.clear();
        let read = match reader
            .by_ref()
            .take(MAX_ERROR_LINE)
            .read_until(b'\n', &mut line)
        {
            Ok(0) | Err(_) => return,
            Ok(read) => read,
        };
        if !line.ends_with(b"\n") && read as u64 == MAX_ERROR_LINE {
            skip_rest_of_line(reader);
        } else if let Some(message) = error_message(&line) {
            let _ = messages.send(message);
        }
    }
}

/// Reads and drops the rest of the current line, up to and including its
/// line break.
pub(crate) fn skip_rest_of_line(reader: &mut impl BufRead) {
    let mut rest = Vec::new();
    loop {
        rest.clear();
        match reader
            .by_ref()
            .take(MAX_ERROR_LINE)
            .read_until(b'\n', &mut rest)
        {
            Ok(0) | Err(_) => return,
            Ok(_) if rest.ends_with(b"\n") => return,
            Ok(_) => {}
        }
    }
}

/// Why an OpenCode process that exited non-zero failed its step: the
/// message of its last error line, `opencode: <message>` on one line, else
/// `exit_reason`, the reason from its exit status.
fn opencode_failure(exit_reason: &str, error_message: Option<&str>) -> ProcessFailure {
    match error_message {
        Some(message) => ProcessFailure::ErrorLine(one_line(&format!("opencode: {message}"))),
        None => ProcessFailure::Exit(exit_reason.to_string()),
    }
}

/// Why a Copilot CLI process that exited non-zero failed its step: the
/// message of the last line of its stderr, `copilot: <message>` on one line,
/// else `exit_reason`, the reason from its exit status.
fn copilot_failure(exit_reason: &str, error_message: Option<&str>) -> ProcessFailure {
    match error_message {
        Some(message) => ProcessFailure::ErrorLine(one_line(&format!("copilot: {message}"))),
        None => ProcessFailure::Exit(exit_reason.to_string()),
    }
}

/// The deliverable of the session `session_id` of `adapter`'s Source, once
/// its process exited: the content of the last Marked reply of its main
/// agent ([`execution::deliverable`]), which must come with more Marked
/// replies than `marked_replies_before` (the count when the step's previous
/// deliverable was read; `0` for a new session), so a resume that ended
/// without giving a new deliverable never hands back the old one. The
/// writer thread is asked to index that Source first, and again while the
/// session is not in the Archive yet, up to `delay`, so an index older
/// than the exit is never read. `Err` says why not: the Archive failed, or
/// the session has nothing to hand on.
pub(crate) fn read_deliverable(
    db_path: &Path,
    writer: &Sender<WriterRequest>,
    adapter: &'static (dyn SourceAdapter + Sync),
    (session_id, marked_replies_before): (&str, usize),
    delay: Duration,
) -> std::result::Result<Deliverable, ReadFailure> {
    let deadline = Instant::now() + delay;
    loop {
        ask_writer(writer, |reply| WriterRequest::IndexNow { adapter, reply })
            .map_err(|err| ReadFailure::Archive(format!("cannot index the session: {err:#}")))?;
        let outcome = archive::open_read_only(db_path)
            .and_then(|conn| archive::read_session(&conn, adapter, session_id))
            .map_err(|err| ReadFailure::Archive(format!("cannot read the session: {err:#}")))?;
        if let SessionReadOutcome::Found(session) = outcome {
            let replies = execution::main_replies(&session);
            let marked_replies = execution::marked_reply_count(&replies);
            return match execution::deliverable(&replies) {
                Some(text) if marked_replies > marked_replies_before => Ok(Deliverable {
                    text,
                    marked_replies,
                }),
                _ if marked_replies_before == 0 => Err(ReadFailure::NoMarkedReply),
                _ => Err(ReadFailure::NoNewMarkedReply),
            };
        }
        if Instant::now() >= deadline {
            return Err(ReadFailure::NotInArchive);
        }
        thread::sleep(INDEX_POLL);
    }
}

/// Sends the writer thread the request `make` builds around a reply
/// channel, and waits for its answer: how the manager and its helper
/// threads write to the Archive.
pub(crate) fn ask_writer<T>(
    writer: &Sender<WriterRequest>,
    make: impl FnOnce(Sender<Result<T>>) -> WriterRequest,
) -> Result<T> {
    let (reply, answer) = mpsc::channel();
    writer
        .send(make(reply))
        .map_err(|_| anyhow!("the writer thread is gone"))?;
    answer
        .recv()
        .map_err(|_| anyhow!("the writer thread dropped the request"))?
}

/// The name of a Workflow launched without one: `<template> <YYYY-MM-DD
/// HH:MM>`, at `now` in local time.
pub fn default_name(template: &str, now: DateTime<Local>) -> String {
    format!("{template} {}", now.format("%Y-%m-%d %H:%M"))
}

pub(crate) fn source_of(source: StepSource) -> Source {
    match source {
        StepSource::ClaudeCode => Source::ClaudeCode,
        StepSource::Omp => Source::Omp,
        StepSource::OpenCode => Source::OpenCode,
        StepSource::Copilot => Source::Copilot,
    }
}

/// The Archive's name of the Source a step runs on.
pub fn source_name(source: StepSource) -> &'static str {
    source_of(source).adapter().name()
}

/// Why a template cannot run on this `serve`, naming each Source it does
/// not index (`indexed`, from `--source`) and the steps that run on it:
/// their sessions would never reach the Archive. `None` when every step's
/// Source is indexed.
pub fn unindexed_steps(steps: &[Step], indexed: &[Source]) -> Option<String> {
    let mut parts = Vec::new();
    for source in [
        StepSource::Omp,
        StepSource::ClaudeCode,
        StepSource::OpenCode,
        StepSource::Copilot,
    ] {
        if indexed.contains(&source_of(source)) {
            continue;
        }
        let ids: Vec<&str> = steps
            .iter()
            .filter(|step| step.source == source)
            .map(|step| step.id.as_str())
            .collect();
        if !ids.is_empty() {
            parts.push(format!(
                "{} (steps {})",
                source_name(source),
                ids.join(", ")
            ));
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(format!(
            "serve does not index {}: restart it without --source to run this template",
            parts.join(" and ")
        ))
    }
}

/// Why a template with a parallel step cannot run here: each of its items
/// needs a git worktree (ADR 0013), and encordia never falls back to
/// running them one at a time. In this order: `git` is not on the `PATH`,
/// the project (`project_root`) is a plain directory with no repository,
/// `cwd`, the Workflow's directory, is not a git working tree. `None` when
/// no step is parallel or every check passes.
pub fn parallel_refusal(
    git: &Git,
    steps: &[Step],
    cwd: &Path,
    project_root: &Path,
) -> Option<String> {
    if !steps.iter().any(|step| step.parallel) {
        return None;
    }
    if !git.is_available() {
        return Some(
            "`git` was not found: a parallel step needs it to give each item its own worktree, \
             and it must be on the PATH of the shell that started `encordia serve`"
                .to_string(),
        );
    }
    if !project::has_repository(project_root) {
        return Some(format!(
            "the project {} has no git repository: a parallel step needs one to give each item its own worktree",
            project_root.display()
        ));
    }
    match git.is_work_tree(cwd) {
        Ok(true) => None,
        Ok(false) => Some(not_a_work_tree(cwd, "it is inside a git directory")),
        Err(err) => Some(not_a_work_tree(cwd, &format!("{err:#}"))),
    }
}

fn not_a_work_tree(cwd: &Path, why: &str) -> String {
    format!(
        "directory {} is not a git working tree ({why}): a parallel step needs one to give each item its own worktree",
        cwd.display()
    )
}

/// The first Item worktree that is gone among the stopped items of a
/// Workflow a Resume would put back in it (an item that waited for its
/// gate, or for the user in a Terminal): encordia never resumes a session
/// somewhere else than where its work is. An item whose process the stop
/// killed gets a new worktree and needs no old one.
fn resume_worktree_gone(active: &ActiveWorkflow, stored: &StoredWorkflow) -> Option<PathBuf> {
    for row in &stored.steps {
        for item in &row.items {
            let unit = Unit::item(&row.step_id, &item.item_id);
            let Some(step) = active.step(&unit) else {
                continue;
            };
            if item.status != StepStatus::Stopped {
                continue;
            }
            let action = execution::resume_action(
                step,
                item.stopped_from,
                active.taken_over.contains(&unit),
                active.sessions.contains_key(&unit),
                active.conflicts.contains_key(&unit),
            );
            if matches!(action, ResumeAction::RunAgain) {
                continue;
            }
            if let Some(path) = active.missing_worktree(&unit) {
                return Some(path);
            }
        }
    }
    None
}

/// Why the texts a launch gives are not the ones the template asks for,
/// one line per problem: first the Workflow inputs the template declares,
/// in its order, that get no text or a blank one (the only place a text
/// is trimmed, to look at it), then the keys of `workflow_inputs` that name
/// no declared input, then the steps in the template's order, a step that
/// declares an `input` getting no text or a blank one and a text given to
/// a step that declares none, then the keys of `inputs` that name no step.
/// `None` when they match.
pub fn invalid_inputs(
    declared: &[WorkflowInput],
    steps: &[Step],
    workflow_inputs: &BTreeMap<String, String>,
    inputs: &BTreeMap<String, String>,
) -> Option<String> {
    let mut lines = Vec::new();
    for input in declared {
        match workflow_inputs.get(&input.id) {
            Some(text) if !text.trim().is_empty() => {}
            _ => lines.push(format!("workflow input {:?} needs a text", input.id)),
        }
    }
    for id in workflow_inputs.keys() {
        if !declared.iter().any(|input| &input.id == id) {
            lines.push(format!("no workflow input {id:?} in the template"));
        }
    }
    for step in steps {
        let text = inputs.get(&step.id);
        match (&step.input, text) {
            (Some(_), Some(text)) if !text.trim().is_empty() => {}
            (Some(_), _) => lines.push(format!(
                "step {:?} asks for an input: give it a text that is not blank",
                step.id
            )),
            (None, Some(_)) => lines.push(format!(
                "step {:?} asks for no input: give it no text",
                step.id
            )),
            (None, None) => {}
        }
    }
    for id in inputs.keys() {
        if !steps.iter().any(|step| &step.id == id) {
            lines.push(format!("no step {id:?} in the template"));
        }
    }
    if lines.is_empty() {
        None
    } else {
        Some(format!("invalid inputs\n  {}", lines.join("\n  ")))
    }
}

/// A stored Workflow read through its frozen template: its steps in
/// template order, each with its row, its derived status and the Workflow
/// inputs the template declares (the questions; the texts are in the
/// stored Workflow).
pub struct WorkflowView {
    pub status: WorkflowStatus,
    pub workflow_inputs: Vec<WorkflowInput>,
    pub steps: Vec<(Step, StoredWorkflowStep)>,
}

/// Reads `stored` through the template text it froze at launch (whatever
/// the repository says now) and derives its status.
pub fn view(stored: &StoredWorkflow) -> Result<WorkflowView> {
    let template = workflow::check_frozen(&stored.template_text).map_err(|errors| {
        anyhow!(
            "workflow {} froze an invalid template: {errors:?}",
            stored.id
        )
    })?;
    let mut steps = Vec::new();
    for step in template.steps {
        let row = stored
            .steps
            .iter()
            .find(|row| row.step_id == step.id)
            .ok_or_else(|| anyhow!("workflow {} has no row for step {}", stored.id, step.id))?
            .clone();
        steps.push((step, row));
    }
    let template_steps: Vec<Step> = steps.iter().map(|(step, _)| step.clone()).collect();
    let statuses: Vec<_> = steps.iter().map(|(_, row)| row.status).collect();
    let cancelled = stored.cancelled_at.is_some();
    let status =
        execution::workflow_status(&template_steps, &statuses, stored.stop_reason, cancelled);
    Ok(WorkflowView {
        status,
        workflow_inputs: template.inputs,
        steps,
    })
}

#[cfg(test)]
mod tests {
    use std::os::unix::process::ExitStatusExt;

    use super::*;

    #[test]
    fn an_exit_code_of_zero_is_no_failure_and_any_other_code_or_a_signal_is_one() {
        let ok = Ok(ExitStatus::from_raw(0));
        let code_3 = Ok(ExitStatus::from_raw(3 << 8));
        let killed = Ok(ExitStatus::from_raw(9));

        assert_eq!(exit_failure(ok), None);
        assert_eq!(exit_failure(code_3), Some("exit code 3".to_string()));
        assert_eq!(exit_failure(killed), Some("killed by signal 9".to_string()));
    }

    fn error_line(message: &str) -> String {
        format!(r#"{{"type":"error","sessionID":"ses_a","error":{{"message":"{message}"}}}}"#)
    }

    #[test]
    fn every_error_line_of_opencodes_output_is_kept_in_order_and_junk_and_overlong_lines_are_skipped()
     {
        let overlong = error_line(&"x".repeat(MAX_ERROR_LINE as usize));
        // The last line has no line break at the end of the output.
        let output = format!(
            "{}\nnot json\n{overlong}\n{}\n{}",
            error_line("first"),
            error_line("second"),
            error_line("unterminated"),
        );
        let (messages, received) = mpsc::channel();

        send_error_messages(
            &mut output.as_bytes(),
            &messages,
            args::opencode_error_message,
        );
        drop(messages);

        assert_eq!(
            received.iter().collect::<Vec<_>>(),
            ["first", "second", "unterminated"]
        );
    }

    #[test]
    fn an_opencode_failure_is_its_error_message_on_one_line_else_its_exit_reason() {
        assert_eq!(
            opencode_failure("exit code 1", Some("model not found\n  try another")),
            ProcessFailure::ErrorLine("opencode: model not found try another".to_string())
        );
        assert_eq!(
            opencode_failure("exit code 1", None),
            ProcessFailure::Exit("exit code 1".to_string())
        );
    }

    fn repo_with_skills(dirs: &[(&str, &str)]) -> tempfile::TempDir {
        let repo = tempfile::TempDir::new().unwrap();
        for (location, name) in dirs {
            let dir = repo.path().join(location).join(name);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("SKILL.md"), "# skill\n").unwrap();
        }
        repo
    }

    #[test]
    fn a_skill_is_looked_up_in_agents_skills_before_claude_skills_and_keeps_the_steps_order() {
        let repo = repo_with_skills(&[
            (".agents/skills", "both"),
            (".claude/skills", "both"),
            (".claude/skills", "only-claude"),
            (".agents/skills", "only-agents"),
        ]);
        let skills = ["only-claude", "both", "only-agents"].map(String::from);

        let paths = skill_paths(repo.path(), &skills);

        assert_eq!(
            paths,
            Ok(vec![
                ".claude/skills/only-claude/SKILL.md".to_string(),
                ".agents/skills/both/SKILL.md".to_string(),
                ".agents/skills/only-agents/SKILL.md".to_string(),
            ])
        );
    }

    #[test]
    fn a_skill_that_is_in_no_skills_directory_is_an_error_naming_it() {
        let repo = repo_with_skills(&[(".agents/skills", "there")]);
        let skills = ["there", "gone"].map(String::from);

        let error = skill_paths(repo.path(), &skills).unwrap_err();

        assert!(
            error.contains("gone") && !error.contains("there"),
            "{error}"
        );
        assert_eq!(skill_paths(repo.path(), &[]), Ok(Vec::new()));
    }

    #[test]
    fn a_workflow_reloaded_from_the_archive_carries_the_conflict_recorded_on_its_items() {
        let temp = tempfile::TempDir::new().unwrap();
        let mut conn = archive::open(&temp.path().join("archive.db")).unwrap();
        conn.execute("INSERT INTO projects (root) VALUES ('/work/app')", [])
            .unwrap();
        let template = "version: 1\nsteps:\n  - id: plan\n    source: omp\n    model: m\n    effort: low\n    interactive: false\n    prompt: Plan.\n  - id: build\n    for_each: plan\n    parallel: true\n    source: omp\n    model: m\n    effort: low\n    interactive: false\n    prompt: Build.\n";
        let id = archive::create_workflow(
            &mut conn,
            &archive::NewWorkflow {
                includes: Default::default(),
                project_id: 1,
                template_name: "flow".to_string(),
                template_text: template.to_string(),
                name: "run".to_string(),
                cwd: "/work/app".to_string(),
                workflow_inputs: Default::default(),
                start: None,
                steps: ["plan", "build"]
                    .map(|step_id| archive::NewWorkflowStep {
                        step_id: step_id.to_string(),
                        source: "omp".to_string(),
                        input: None,
                    })
                    .to_vec(),
            },
            "2026-10-01T08:00:00Z".parse().unwrap(),
        )
        .unwrap();
        let update = |step: &str, status: StepStatus, item: Option<ItemUpdate>| StepUpdate {
            workflow_id: id,
            step_id: step.to_string(),
            status,
            session_id: None,
            deliverable: None,
            failure: None,
            workflow_ends: false,
            taken_over: false,
            retried: false,
            item,
            diff: DiffUpdate::default(),
            freeze: Vec::new(),
            state: None,
            clears_warning: false,
        };
        let mut planned = update("plan", StepStatus::Done, None);
        planned.freeze = vec![ItemsToFreeze {
            step_id: "build".to_string(),
            items: ["t1", "t2"]
                .map(|item| Item {
                    id: item.to_string(),
                    needs: Vec::new(),
                    prompt: "Do it.".to_string(),
                })
                .to_vec(),
        }];
        archive::update_workflow_step(&mut conn, &planned, "2026-10-01T09:00:00Z".parse().unwrap())
            .unwrap();
        let conflict = archive::ItemConflict {
            commit: "0123456789abcdef0123456789abcdef01234567".to_string(),
            files: vec!["src/lib.rs".to_string()],
        };
        let resolving = update(
            "build",
            StepStatus::Running,
            Some(ItemUpdate {
                item_id: "t1".to_string(),
                status: StepStatus::Running,
                session_id: None,
                deliverable: None,
                failure: None,
                taken_over: false,
                retried: false,
                worktree: None,
                merge: None,
                conflict: Some(conflict.clone()),
                diff: DiffUpdate::default(),
            }),
        );
        archive::update_workflow_step(
            &mut conn,
            &resolving,
            "2026-10-01T10:00:00Z".parse().unwrap(),
        )
        .unwrap();
        let stored = archive::read_workflow(&conn, id).unwrap().unwrap();

        let active = Manager::active_from(&stored).unwrap();

        assert_eq!(
            active.conflicts,
            HashMap::from([(Unit::item("build", "t1"), conflict)])
        );
    }
}

#[cfg(test)]
mod seam_tests;
