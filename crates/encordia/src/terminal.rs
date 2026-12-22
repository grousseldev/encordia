//! Terminals (ADR 0004, spec #72): a Source's own interactive interface
//! running as the direct child of a server-side PTY, driven by views over
//! a WebSocket. The pure functions here (validation, argv, ids) build what
//! is launched; [`Terminals`] owns the running ones, lists them, closes
//! them (`SIGHUP`, then `SIGKILL` after [`CLOSE_GRACE`]) and announces every
//! open, exit, close and change of current session on a broadcast channel.
//! [`state_files`] tells which session each Terminal runs.
//!
//! A Terminal may run a Workflow step instead (spec #109): the request then
//! carries a [`StepLink`] and the step, whose model, effort and permissions
//! build the command line ([`crate::workflows::args`]). It is an ordinary
//! Terminal, except that its sessions are not Launched sessions (a step's
//! session belongs to its Workflow) and that it tells its owner, on the
//! channel given to [`Terminals::start`], when its current session
//! changes, when its Source exits and when it is closed ([`StepEvent`]).

use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use portable_pty::{CommandBuilder, MasterPty, PtySize, native_pty_system};
use tokio::sync::mpsc::Sender as ViewSender;
use tokio::sync::{broadcast, oneshot};

use encordia_core::workflow::Step;

use crate::Source;
use crate::workflows::args;
use crate::writer::WriterRequest;

/// The requested model and Session name of a session; none for a session
/// begun after a `/clear`.
#[derive(Debug, Default)]
struct Labels {
    model: Option<String>,
    name: Option<String>,
}

/// Whose sessions a new Terminal runs: the user's, recorded as Launched
/// sessions with the launch's labels, or a Workflow step's, recorded as
/// none (the step's link names them).
enum Owner {
    Launched(Labels),
    Step(StepLink),
}

/// What [`Manager::spawn`] starts: the Source's program with `args` in
/// `cwd`, for project `project_id`, running `session_id` from the start
/// when it is known (a Claude Code launch's `--session-id`, a resume).
struct NewTerminal {
    project_id: i64,
    source: Source,
    cwd: PathBuf,
    args: Vec<String>,
    session_id: Option<String>,
    owner: Owner,
}

/// The output a new view is replayed: the last 256 KiB.
const REPLAY_CAPACITY: usize = 256 * 1024;

/// How many events a view may have waiting before it counts as stuck and
/// is disconnected.
const VIEW_CAPACITY: usize = 512;

/// The size of a new PTY, until a view sends a resize.
const INITIAL_COLS: u16 = 80;
const INITIAL_ROWS: u16 = 24;

/// How long after the child exited the views are told anyway, when
/// something else (a grandchild) still holds the PTY open.
const EXIT_GRACE: Duration = Duration::from_millis(500);

/// How long a closed Terminal's Source has to end after `SIGHUP` before
/// it gets `SIGKILL`.
const CLOSE_GRACE: Duration = Duration::from_secs(3);

/// How many Terminal changes a subscriber may lag behind.
const CHANGES_CAPACITY: usize = 64;

/// How often a running Terminal's state file is read.
const STATE_POLL_INTERVAL: Duration = Duration::from_secs(1);

/// Longest model accepted, in characters.
const MAX_MODEL_LEN: usize = 200;

/// Longest Session name accepted, in characters.
const MAX_NAME_LEN: usize = 100;

/// A model as `--model` may receive it: trimmed, 1 to 200 characters from
/// `A-Za-z0-9._-:/@[]`, not starting with `-` (so it can never be read as
/// a flag). Empty (after trimming) is `Ok(None)`: the Source's default.
/// `Err` is a readable message.
pub fn validate_model(raw: &str) -> std::result::Result<Option<String>, String> {
    let model = raw.trim();
    if model.is_empty() {
        return Ok(None);
    }
    if model.chars().count() > MAX_MODEL_LEN {
        return Err(format!("model is longer than {MAX_MODEL_LEN} characters"));
    }
    if model.starts_with('-') {
        return Err("model must not start with '-'".to_string());
    }
    let allowed = |c: char| c.is_ascii_alphanumeric() || "._-:/@[]".contains(c);
    if !model.chars().all(allowed) {
        return Err("model may only contain letters, digits and . _ - : / @ [ ]".to_string());
    }
    Ok(Some(model.to_string()))
}

/// A Session name: trimmed, at most 100 characters, no control character.
/// Empty (after trimming) is `Ok(None)`. `Err` is a readable message.
pub fn validate_name(raw: &str) -> std::result::Result<Option<String>, String> {
    let name = raw.trim();
    if name.is_empty() {
        return Ok(None);
    }
    if name.chars().count() > MAX_NAME_LEN {
        return Err(format!("name is longer than {MAX_NAME_LEN} characters"));
    }
    if name.chars().any(char::is_control) {
        return Err("name must not contain control characters".to_string());
    }
    Ok(Some(name.to_string()))
}

/// Appends `--model <model>` and `--name <name>` to `args`, each only when
/// given, each value its own argument.
fn push_model_and_name(args: &mut Vec<String>, model: Option<&str>, name: Option<&str>) {
    for (flag, value) in [("--model", model), ("--name", name)] {
        if let Some(value) = value {
            args.push(flag.to_string());
            args.push(value.to_string());
        }
    }
}

/// Claude Code's arguments for a new session: the id it must use, then
/// `--model` and `--name` when given. Each value is its own argument.
pub fn claude_launch_args(
    session_id: &str,
    model: Option<&str>,
    name: Option<&str>,
) -> Vec<String> {
    let mut args = vec!["--session-id".to_string(), session_id.to_string()];
    push_model_and_name(&mut args, model, name);
    args
}

/// oh-my-pi's arguments for a new session: `--model` when given. It has
/// no flag for a session id or a name.
pub fn omp_launch_args(model: Option<&str>) -> Vec<String> {
    let mut args = Vec::new();
    push_model_and_name(&mut args, model, None);
    args
}

/// OpenCode's arguments for a new session: its minimal interface on a
/// private server (`--standalone`, so closing the Terminal stops the
/// Source and the user's shared server is never used), on the session id
/// encordia chose (`--session` creates a session that does not exist),
/// then `--model` (`provider/model`) when given. Each value is its own
/// argument, and never `-c`: it would take the directory's latest session
/// without checking it is free.
pub fn opencode_launch_args(session_id: &str, model: Option<&str>) -> Vec<String> {
    let mut args = vec![
        "mini".to_string(),
        "--standalone".to_string(),
        "--session".to_string(),
        session_id.to_string(),
    ];
    push_model_and_name(&mut args, model, None);
    args
}

/// OpenCode's arguments to resume a session: the same command as a launch,
/// on the session's own id (`--session` continues an existing session, never
/// a fork), so `mini` shows its history again.
pub fn opencode_resume_args(session_id: &str, model: Option<&str>) -> Vec<String> {
    opencode_launch_args(session_id, model)
}

/// Copilot CLI's arguments for a new session: the UUID v4 encordia chose
/// (`--session-id`), then `--model` and `--name` when given. Each value is
/// its own argument.
pub fn copilot_launch_args(
    session_id: &str,
    model: Option<&str>,
    name: Option<&str>,
) -> Vec<String> {
    let mut args = vec!["--session-id".to_string(), session_id.to_string()];
    push_model_and_name(&mut args, model, name);
    args
}

/// Copilot CLI's arguments to resume a session: `--session-id` on its exact
/// id (never `--resume`, which also takes a prefix or a name, nor
/// `--continue`), then `--model` when given. Never `--name`.
pub fn copilot_resume_args(session_id: &str, model: Option<&str>) -> Vec<String> {
    let mut args = vec!["--session-id".to_string(), session_id.to_string()];
    push_model_and_name(&mut args, model, None);
    args
}

/// An OpenCode session id, in OpenCode's own format: `ses_`, 12 lowercase
/// hex characters, then 14 base62 characters (30 in all). The hex part is
/// the one's complement, kept to its low 48 bits, of `ms * 4096 + counter`
/// (`ms` the creation time in Unix milliseconds, `counter` telling apart
/// the ids of one millisecond), so ids decrease as time increases within
/// one period of 2^36 ms; the base62 part is made of `random` bytes.
pub fn opencode_session_id(ms: u64, counter: u64, random: [u8; 14]) -> String {
    const BASE62: &[u8; 62] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    let time = !(ms.wrapping_mul(0x1000).wrapping_add(counter)) & 0xffff_ffff_ffff;
    let mut id = format!("ses_{time:012x}");
    id.extend(
        random
            .iter()
            .map(|byte| BASE62[*byte as usize % 62] as char),
    );
    id
}

/// Creates OpenCode session ids: remembers the last millisecond and how
/// many ids it gave in it, as OpenCode's own generator does (the counter
/// starts at 1 and restarts with each new millisecond). The Terminal
/// manager and the Workflow engine each own one, on their own thread: the
/// ids of the two never collide (14 random base62 characters).
#[derive(Debug, Default)]
pub(crate) struct OpenCodeIds {
    last_ms: u64,
    counter: u64,
}

impl OpenCodeIds {
    /// A new id, dated now. encordia creates it before it starts OpenCode
    /// on it (`--session` creates a session that does not exist).
    pub(crate) fn next(&mut self) -> Result<String> {
        let ms = Utc::now().timestamp_millis().max(0) as u64;
        self.next_at(ms)
    }

    /// A new id, dated `ms` (Unix milliseconds).
    fn next_at(&mut self, ms: u64) -> Result<String> {
        if ms != self.last_ms {
            self.last_ms = ms;
            self.counter = 0;
        }
        self.counter += 1;
        let bytes = random_16_bytes()?;
        let mut random = [0u8; 14];
        random.copy_from_slice(&bytes[..14]);
        Ok(opencode_session_id(ms, self.counter, random))
    }
}

/// Claude Code's arguments to resume a session: `--resume <id>` (the same
/// session, never a fork), then `--model` and `--name` when given.
pub fn claude_resume_args(
    session_id: &str,
    model: Option<&str>,
    name: Option<&str>,
) -> Vec<String> {
    let mut args = vec!["--resume".to_string(), session_id.to_string()];
    push_model_and_name(&mut args, model, name);
    args
}

/// oh-my-pi's arguments to resume a session: `--resume=<id>`, then
/// `--model` when given. It has no flag for a name.
pub fn omp_resume_args(session_id: &str, model: Option<&str>) -> Vec<String> {
    let mut args = vec![format!("--resume={session_id}")];
    push_model_and_name(&mut args, model, None);
    args
}

/// 16 random bytes: what a session id and a Terminal id are made of.
fn random_16_bytes() -> Result<[u8; 16]> {
    let mut bytes = [0u8; 16];
    getrandom::getrandom(&mut bytes)
        .map_err(|err| anyhow::anyhow!("cannot get random bytes: {err}"))?;
    Ok(bytes)
}

/// A fresh session id for a Claude Code launch: a random UUID, v4 layout
/// (lowercase, `8-4-4-4-12`).
pub fn new_session_id() -> Result<String> {
    let mut bytes = random_16_bytes()?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    Ok(format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    ))
}

/// A Terminal id: 16 random bytes as 32 lowercase hex characters.
pub fn new_terminal_id() -> Result<String> {
    Ok(random_16_bytes()?
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

/// The program to run for a Source: `program` itself when it holds a `/`
/// (an explicit path), else the first executable file of that name in the
/// directories of `path_var` (the value of `PATH`). Looked up at each
/// launch, so installing the program while `serve` runs is enough.
pub(crate) fn find_program(program: &str, path_var: Option<std::ffi::OsString>) -> Option<PathBuf> {
    if program.contains('/') {
        let path = PathBuf::from(program);
        return is_executable_file(&path).then_some(path);
    }
    std::env::split_paths(&path_var?)
        .map(|dir| dir.join(program))
        .find(|candidate| is_executable_file(candidate))
}

fn is_executable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .map(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

/// What the [`Terminals`] run and read, injectable so tests use a fake
/// program and temporary state-file directories: the program each Source
/// runs, by name (looked up in `PATH`) or by path, the directories of the
/// Sources' runtime state files ([`state_files`]) and how often they are
/// polled.
#[derive(Debug, Clone)]
pub struct TerminalConfig {
    pub claude_program: String,
    pub omp_program: String,
    pub opencode_program: String,
    pub copilot_program: String,
    /// Claude Code's `<pid>.json` state files.
    pub claude_state_dir: PathBuf,
    /// oh-my-pi's `<tty>` state files.
    pub omp_state_dir: PathBuf,
    pub poll_interval: Duration,
}

impl TerminalConfig {
    /// The real programs (`claude`, `omp`) and their state directories
    /// under `home`, polled every [`STATE_POLL_INTERVAL`].
    pub fn new(home: &Path) -> TerminalConfig {
        TerminalConfig {
            claude_program: "claude".to_string(),
            omp_program: "omp".to_string(),
            opencode_program: "opencode".to_string(),
            copilot_program: "copilot".to_string(),
            claude_state_dir: home.join(".claude").join("sessions"),
            omp_state_dir: home.join(".omp").join("agent").join("terminal-sessions"),
            poll_interval: STATE_POLL_INTERVAL,
        }
    }
}

/// The Workflow step a Terminal runs: what `TerminalRow.workflow` shows and
/// what [`StepEvent`] names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepLink {
    pub workflow_id: i64,
    pub workflow_name: String,
    pub step_id: String,
    /// The item of the repeated step the Terminal runs; `None` for a step
    /// that does not repeat.
    pub item_id: Option<String>,
}

/// A new session for a Workflow step: the step (its model, effort and
/// permissions build the command line) and the prompt, which the Source
/// receives as its first message.
pub struct StepLaunch {
    pub link: StepLink,
    pub step: Step,
    pub prompt: String,
    /// The extractions of the Shared skills' Includes, given to the Source
    /// as `--add-dir` ([`args::with_add_dirs`]).
    pub add_dirs: Vec<PathBuf>,
}

/// The session of a Workflow step to reopen: no prompt, the Source reopens
/// the session as it was.
pub struct StepResume {
    pub link: StepLink,
    pub step: Step,
    /// As [`StepLaunch::add_dirs`].
    pub add_dirs: Vec<PathBuf>,
}

/// What to start: a new session of `source` in the directory `cwd` for
/// project `project_id`, with the model and Session name already validated
/// ([`validate_model`], [`validate_name`]). With a `step`, the step's own
/// model decides, `model` and `name` are not used and the session is not
/// recorded as a Launched session.
pub struct LaunchRequest {
    pub project_id: i64,
    pub source: Source,
    pub cwd: PathBuf,
    pub model: Option<String>,
    pub name: Option<String>,
    pub step: Option<StepLaunch>,
}

/// What to resume: session `session_id` of `source`, in the directory
/// `cwd` it recorded, for its project `project_id`; the model and Session
/// name already validated like a launch's. With a `step`, the same rules as
/// for a [`LaunchRequest`].
pub struct ResumeRequest {
    pub project_id: i64,
    pub source: Source,
    pub cwd: PathBuf,
    pub session_id: String,
    pub model: Option<String>,
    pub name: Option<String>,
    pub step: Option<StepResume>,
}

/// The Terminal a resume ended up with. `already_running` is set when the
/// session is the current session of a running Terminal: nothing was
/// started and `terminal_id` is that Terminal's.
#[derive(Debug)]
pub struct Resumed {
    pub terminal_id: String,
    pub already_running: bool,
}

/// What the manager answers a launch or a resume: the Terminal, and while
/// the writer thread records a session the Terminal knew from the start,
/// `recorded`, which ends once it answered. [`Terminals::launch`] and
/// [`Terminals::resume`] wait for it, so a client that reads the session
/// right after finds it launched.
struct Opened {
    terminal_id: String,
    already_running: bool,
    recorded: Option<oneshot::Receiver<()>>,
}

impl Opened {
    /// Once the writer thread recorded the Terminal's first session, if it
    /// was recording one (whether it succeeded or not).
    async fn once_recorded(mut self) -> Opened {
        if let Some(recorded) = self.recorded.take() {
            let _ = recorded.await;
        }
        self
    }
}

/// Why a launch did not start a Terminal.
#[derive(Debug)]
pub enum LaunchError {
    /// The Source's program is not on the `PATH` (or not at its path).
    ProgramNotFound(String),
    /// The working directory does not exist.
    DirectoryMissing(PathBuf),
    /// The PTY or the child process could not be created.
    Failed(anyhow::Error),
}

impl From<anyhow::Error> for LaunchError {
    fn from(err: anyhow::Error) -> Self {
        LaunchError::Failed(err)
    }
}

/// What is known of a Terminal, as [`Terminals::list`] and
/// [`Terminals::get`] report it.
#[derive(Debug, Clone)]
pub struct TerminalInfo {
    pub id: String,
    pub project_id: i64,
    pub source: Source,
    pub cwd: PathBuf,
    pub started_at: DateTime<Utc>,
    /// `None` while the Source runs; `Some(code)` once it exited, `code`
    /// being `None` when a signal killed it.
    pub exit: Option<Option<i32>>,
    pub current_session: Option<String>,
    pub previous_sessions: Vec<String>,
    /// The Workflow step the Terminal runs, if any.
    pub step: Option<StepLink>,
}

/// What a step Terminal tells its owner, on the channel given to
/// [`Terminals::start`]: which Terminal and step, and what happened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepEvent {
    pub terminal_id: String,
    pub link: StepLink,
    pub kind: StepEventKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StepEventKind {
    /// The Terminal now runs `session_id`: the session it starts with when
    /// that is known from the start, then each change (`/clear`, or the
    /// first session oh-my-pi's state file names).
    SessionChanged { session_id: String },
    /// The Source exited (`exit_code` is `None` when a signal killed it);
    /// the Terminal stays, exited, until it is closed.
    SourceExited { exit_code: Option<i32> },
    /// The Terminal was closed, by [`Terminals::close`] or the shutdown.
    Closed,
}

/// A Terminal was opened, closed, its Source exited or its current
/// session changed: what
/// [`Terminals::subscribe`] receives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalChange {
    pub terminal_id: String,
    pub project_id: i64,
}

/// What a view attached to a Terminal receives, in order: the replay of
/// the buffered output (when there is any), the live output, and once the
/// Source is gone, its exit code (`None` when a signal killed it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ViewEvent {
    Output(Vec<u8>),
    Exit(Option<i32>),
}

/// One view's end of a Terminal: it ends when the Terminal is gone or when
/// the view fell more than [`VIEW_CAPACITY`] events behind (it is then
/// disconnected and reconnects, to get its output back from the replay).
pub type View = tokio::sync::mpsc::Receiver<ViewEvent>;

/// Everything the manager thread reads off its one channel: requests from
/// the async side, and what the PTY threads of each Terminal report.
enum Request {
    Launch {
        request: LaunchRequest,
        reply: oneshot::Sender<std::result::Result<Opened, LaunchError>>,
    },
    Resume {
        request: ResumeRequest,
        reply: oneshot::Sender<std::result::Result<Opened, LaunchError>>,
    },
    Attach {
        terminal_id: String,
        reply: oneshot::Sender<Option<View>>,
    },
    List {
        project_id: Option<i64>,
        reply: oneshot::Sender<Vec<TerminalInfo>>,
    },
    Get {
        terminal_id: String,
        reply: oneshot::Sender<Option<TerminalInfo>>,
    },
    /// Closes a Terminal: `true` when it existed.
    Close {
        terminal_id: String,
        reply: oneshot::Sender<bool>,
    },
    /// Closes several Terminals at once: answers when no Source of theirs
    /// is left running (at most [`CLOSE_GRACE`] in all). Unknown ids are
    /// skipped.
    CloseAll {
        terminal_ids: Vec<String>,
        reply: oneshot::Sender<()>,
    },
    /// Closes every Terminal and answers once no Source is left running.
    Shutdown {
        reply: oneshot::Sender<()>,
    },
    Input {
        terminal_id: String,
        bytes: Vec<u8>,
    },
    Resize {
        terminal_id: String,
        cols: u16,
        rows: u16,
    },
    /// From the reader thread: bytes the Source wrote.
    Output {
        terminal_id: String,
        bytes: Vec<u8>,
    },
    /// From the reader thread: the PTY has nothing more to read.
    OutputEnded {
        terminal_id: String,
    },
    /// From the waiter thread: the child exited.
    Exited {
        terminal_id: String,
        exit_code: Option<i32>,
    },
    /// From the waiter thread, a moment after the child exited: tell the
    /// views even if something else still holds the PTY open.
    ExitGrace {
        terminal_id: String,
    },
    /// From the poller thread, every [`TerminalConfig::poll_interval`]:
    /// read the Terminals' state files.
    Poll,
    /// From the helper thread of [`Manager::record_launched_session`]: the
    /// writer thread answered, so the Terminal's opening or session change
    /// can be announced.
    SessionRecorded {
        terminal_id: String,
    },
    /// From [`Quit`]: the last [`Terminals`] handle is gone, the manager
    /// thread ends.
    Quit,
}

/// The handle on the running Terminals: cheap to clone, every method talks
/// to the manager thread through a channel. The thread owns every PTY, so
/// no lock is shared.
#[derive(Clone)]
pub struct Terminals {
    requests: Sender<Request>,
    changes: broadcast::Sender<TerminalChange>,
    _quit: Arc<Quit>,
}

/// Ends the manager thread when the last [`Terminals`] handle is dropped:
/// the manager and its helper threads hold senders to its own channel, so
/// the channel never closes by itself.
struct Quit(Sender<Request>);

impl Drop for Quit {
    fn drop(&mut self) {
        let _ = self.0.send(Request::Quit);
    }
}

impl Terminals {
    /// Starts the manager thread. The events of the step Terminals go to
    /// `step_events` (a dropped receiver is not an error).
    pub fn start(
        config: TerminalConfig,
        writer: Sender<WriterRequest>,
        step_events: Sender<StepEvent>,
    ) -> Terminals {
        let (requests, inbox) = mpsc::channel();
        let (changes, _) = broadcast::channel(CHANGES_CAPACITY);
        let poll_interval = config.poll_interval;
        let manager = Manager {
            config,
            requests: requests.clone(),
            changes: changes.clone(),
            terminals: HashMap::new(),
            launched: 0,
            opencode_ids: OpenCodeIds::default(),
            writer,
            step_events,
        };
        thread::spawn(move || manager.run(inbox));
        let poller = requests.clone();
        thread::spawn(move || {
            while poller.send(Request::Poll).is_ok() {
                thread::sleep(poll_interval);
            }
        });
        Terminals {
            _quit: Arc::new(Quit(requests.clone())),
            requests,
            changes,
        }
    }

    /// Every open, exit, close and change of current session of a
    /// Terminal from now on.
    pub fn subscribe(&self) -> broadcast::Receiver<TerminalChange> {
        self.changes.subscribe()
    }

    /// The Terminals of project `project_id` (every Terminal for `None`),
    /// most recently started first.
    pub async fn list(&self, project_id: Option<i64>) -> Vec<TerminalInfo> {
        let (reply, answer) = oneshot::channel();
        if self
            .requests
            .send(Request::List { project_id, reply })
            .is_err()
        {
            return Vec::new();
        }
        answer.await.unwrap_or_default()
    }

    /// [`Terminals::list`] for a thread that is not async (the Workflow
    /// engine's Worktree cleanup). Never call it from async code.
    pub fn list_blocking(&self, project_id: Option<i64>) -> Vec<TerminalInfo> {
        let (reply, answer) = oneshot::channel();
        if self
            .requests
            .send(Request::List { project_id, reply })
            .is_err()
        {
            return Vec::new();
        }
        answer.blocking_recv().unwrap_or_default()
    }

    /// Terminal `terminal_id`: `None` when there is no such Terminal.
    pub async fn get(&self, terminal_id: &str) -> Option<TerminalInfo> {
        let (reply, answer) = oneshot::channel();
        self.requests
            .send(Request::Get {
                terminal_id: terminal_id.to_string(),
                reply,
            })
            .ok()?;
        answer.await.ok()?
    }

    /// Closes Terminal `terminal_id`: its views end, it is forgotten, and
    /// its Source gets `SIGHUP` then, still running [`CLOSE_GRACE`] later,
    /// `SIGKILL`. `false` when there is no such Terminal.
    pub async fn close(&self, terminal_id: &str) -> bool {
        let (reply, answer) = oneshot::channel();
        let sent = self.requests.send(Request::Close {
            terminal_id: terminal_id.to_string(),
            reply,
        });
        sent.is_ok() && answer.await.unwrap_or(false)
    }

    /// [`Terminals::close`] for a thread that is not async (the Workflow
    /// engine's manager). Never call it from async code: it blocks the
    /// thread.
    pub fn close_blocking(&self, terminal_id: &str) -> bool {
        let (reply, answer) = oneshot::channel();
        let sent = self.requests.send(Request::Close {
            terminal_id: terminal_id.to_string(),
            reply,
        });
        sent.is_ok() && answer.blocking_recv().unwrap_or(false)
    }

    /// Closes Terminals `terminal_ids` like [`Terminals::close`], at once:
    /// the answer comes when every Source of theirs is gone (at most
    /// [`CLOSE_GRACE`]), so a Workflow that is stopped leaves no session
    /// running. Unknown ids are skipped. Never waits itself: wait for the
    /// answer with `blocking_recv` from a thread that is not async (the
    /// Workflow engine's manager or one of its helpers); the receiver
    /// reports an error when the Terminals are gone, which also means
    /// nothing is left to wait for.
    pub fn close_all(&self, terminal_ids: Vec<String>) -> oneshot::Receiver<()> {
        let (reply, answer) = oneshot::channel();
        let _ = self.requests.send(Request::CloseAll {
            terminal_ids,
            reply,
        });
        answer
    }

    /// Closes every Terminal like [`Terminals::close`], but returns only
    /// once every Source is gone (at most [`CLOSE_GRACE`]), so the process
    /// may exit right after without leaving one behind.
    pub async fn shutdown(&self) {
        let (reply, answer) = oneshot::channel();
        if self.requests.send(Request::Shutdown { reply }).is_ok() {
            let _ = answer.await;
        }
    }

    /// Starts a Terminal running the Source's program as the direct child
    /// of a new PTY: its id, once a Claude Code launch's session is
    /// recorded as a Launched session.
    pub async fn launch(&self, request: LaunchRequest) -> std::result::Result<String, LaunchError> {
        let (reply, answer) = oneshot::channel();
        self.requests
            .send(Request::Launch { request, reply })
            .map_err(|_| manager_gone())?;
        let opened = answer.await.map_err(|_| manager_gone())??;
        Ok(opened.once_recorded().await.terminal_id)
    }

    /// Opens a Terminal for a new session of a Workflow step, from a thread
    /// that is not async (the Workflow engine's manager): `step` decides the
    /// command line and its link, the Terminal runs in `cwd` for project
    /// `project_id`. Returns the Terminal's id once it is started. A step
    /// Terminal records no Launched session, so there is nothing to wait
    /// for. Never call it from async code: it blocks the thread.
    pub fn launch_step_blocking(
        &self,
        project_id: i64,
        source: Source,
        cwd: PathBuf,
        step: StepLaunch,
    ) -> std::result::Result<String, LaunchError> {
        let (reply, answer) = oneshot::channel();
        let request = LaunchRequest {
            project_id,
            source,
            cwd,
            model: None,
            name: None,
            step: Some(step),
        };
        self.requests
            .send(Request::Launch { request, reply })
            .map_err(|_| manager_gone())?;
        let opened = answer.blocking_recv().map_err(|_| manager_gone())??;
        Ok(opened.terminal_id)
    }

    /// Resumes a session in a new Terminal, unless it is the current
    /// session of a running one (the check and the start are one step of
    /// the manager thread, so two resumes never start it twice). A new
    /// Terminal is answered once its session is recorded as a Launched
    /// session; the resume of a Workflow step (`request.step`) records
    /// none and closes the exited Terminals of that step, once the new one
    /// started.
    pub async fn resume(
        &self,
        request: ResumeRequest,
    ) -> std::result::Result<Resumed, LaunchError> {
        let (reply, answer) = oneshot::channel();
        self.requests
            .send(Request::Resume { request, reply })
            .map_err(|_| manager_gone())?;
        let opened = answer.await.map_err(|_| manager_gone())??;
        let opened = opened.once_recorded().await;
        Ok(Resumed {
            terminal_id: opened.terminal_id,
            already_running: opened.already_running,
        })
    }

    /// [`Terminals::resume`] for a thread that is not async (the Workflow
    /// engine's manager), for the Terminal of a step. A step Terminal
    /// records no Launched session, so there is nothing to wait for. Never
    /// call it from async code: it blocks the thread.
    pub fn resume_blocking(
        &self,
        request: ResumeRequest,
    ) -> std::result::Result<Resumed, LaunchError> {
        let (reply, answer) = oneshot::channel();
        self.requests
            .send(Request::Resume { request, reply })
            .map_err(|_| manager_gone())?;
        let opened = answer.blocking_recv().map_err(|_| manager_gone())??;
        Ok(Resumed {
            terminal_id: opened.terminal_id,
            already_running: opened.already_running,
        })
    }

    /// Attaches a new view to Terminal `terminal_id`: `None` when there is
    /// no such Terminal.
    pub async fn attach(&self, terminal_id: &str) -> Option<View> {
        let (reply, answer) = oneshot::channel();
        self.requests
            .send(Request::Attach {
                terminal_id: terminal_id.to_string(),
                reply,
            })
            .ok()?;
        answer.await.ok()?
    }

    /// Writes `bytes` to the Terminal's PTY, as typed input.
    pub fn input(&self, terminal_id: &str, bytes: Vec<u8>) {
        let _ = self.requests.send(Request::Input {
            terminal_id: terminal_id.to_string(),
            bytes,
        });
    }

    /// Resizes the Terminal's PTY: the last size sent by any view wins.
    pub fn resize(&self, terminal_id: &str, cols: u16, rows: u16) {
        let _ = self.requests.send(Request::Resize {
            terminal_id: terminal_id.to_string(),
            cols,
            rows,
        });
    }
}

fn manager_gone() -> LaunchError {
    LaunchError::Failed(anyhow::anyhow!("the terminal manager thread is gone"))
}

/// One running Terminal, owned by the manager thread.
struct Terminal {
    project_id: i64,
    source: Source,
    cwd: PathBuf,
    started_at: DateTime<Utc>,
    /// Launch order, to list the newest first.
    launch_order: u64,
    current_session: Option<String>,
    previous_sessions: Vec<String>,
    /// The Workflow step the Terminal runs, if any.
    step: Option<StepLink>,
    /// The requested model and Session name, kept for the first session
    /// the state file names when the launch did not know its id (oh-my-pi).
    first_session_labels: Option<Labels>,
    /// The name of the Source's state file for this PTY (oh-my-pi's
    /// per-tty file), unless the system did not say.
    tty: Option<String>,
    /// The Source's process id, unless the system did not say.
    pid: Option<u32>,
    /// Disconnected once the waiter thread reaped the child: after that
    /// the pid may belong to another process and must not be signalled.
    reaped: Receiver<()>,
    master: Box<dyn MasterPty + Send>,
    /// The writer thread's inbox ([`write_input`]): the manager never
    /// writes to the PTY itself, so a Source that does not read its input
    /// never holds up the other Terminals.
    input: Sender<Vec<u8>>,
    /// The last [`REPLAY_CAPACITY`] bytes of output, oldest first.
    replay: VecDeque<u8>,
    views: Vec<ViewSender<ViewEvent>>,
    /// `Some(code)` once the child exited.
    exit: Option<Option<i32>>,
    output_ended: bool,
    exit_sent: bool,
}

impl Terminal {
    /// The path of the state file the Source keeps for this Terminal's
    /// process: `None` when the system told neither its pid nor its tty.
    fn state_file(&self, config: &TerminalConfig) -> Option<PathBuf> {
        match self.source {
            Source::ClaudeCode => Some(config.claude_state_dir.join(format!("{}.json", self.pid?))),
            Source::Omp => Some(config.omp_state_dir.join(self.tty.as_ref()?)),
            // No file tells which session an OpenCode client is on (ADR
            // 0025): nothing to poll.
            Source::OpenCode => None,
            // Copilot CLI keeps no file for a process (ADR 0056): the session
            // of a Terminal is the one encordia chose.
            Source::Copilot => None,
        }
    }

    fn info(&self, terminal_id: &str) -> TerminalInfo {
        TerminalInfo {
            id: terminal_id.to_string(),
            project_id: self.project_id,
            source: self.source,
            cwd: self.cwd.clone(),
            started_at: self.started_at,
            exit: self.exit,
            current_session: self.current_session.clone(),
            previous_sessions: self.previous_sessions.clone(),
            step: self.step.clone(),
        }
    }

    /// Sends `SIGHUP` to the Source if it still runs. Returns what is
    /// needed to `SIGKILL` it later, and the Terminal's views end as the
    /// rest of the Terminal is dropped.
    fn hang_up(self) -> Option<Kill> {
        let pid = self.pid?;
        if !matches!(self.reaped.try_recv(), Err(TryRecvError::Empty)) {
            return None;
        }
        signal(pid, libc::SIGHUP);
        Some(Kill {
            pid,
            reaped: self.reaped,
        })
    }

    /// Never waits: a view whose queue is full is dropped (its end of the
    /// channel then ends once it read what it had), like a closed one.
    fn send_to_views(&mut self, event: &ViewEvent) {
        self.views
            .retain(|view| view.try_send(event.clone()).is_ok());
    }

    /// Tells the views the Source is gone, once, when the child exited
    /// and its output is fully read (or `force`, after the grace period).
    fn finish_if_exited(&mut self, force: bool) {
        if let Some(code) = self.exit
            && !self.exit_sent
            && (force || self.output_ended)
        {
            self.exit_sent = true;
            self.send_to_views(&ViewEvent::Exit(code));
        }
    }
}

/// What it takes to `SIGKILL` a Source that ignored `SIGHUP`.
struct Kill {
    pid: u32,
    reaped: Receiver<()>,
}

impl Kill {
    /// `SIGKILL` unless the Source is gone within `wait`.
    fn after(self, wait: Duration) {
        if let Err(RecvTimeoutError::Timeout) = self.reaped.recv_timeout(wait) {
            signal(self.pid, libc::SIGKILL);
        }
    }
}

fn signal(pid: u32, sig: libc::c_int) {
    // SAFETY: `kill` only sends a signal; a failure (no such process) is
    // the normal outcome when the Source just ended, and is ignored.
    unsafe {
        libc::kill(pid as libc::pid_t, sig);
    }
}

/// Sends `sig` to every process of the group `group` (a step's process, a
/// git read of the Repository status: each started in its own group).
pub(crate) fn signal_group(group: u32, sig: libc::c_int) {
    // SAFETY: `killpg` only sends a signal; a failure (no such group) is
    // the normal outcome when the group's processes just ended, and is
    // ignored.
    unsafe {
        libc::killpg(group as libc::pid_t, sig);
    }
}

struct Manager {
    config: TerminalConfig,
    /// Handed to the PTY threads of each Terminal to report back.
    requests: Sender<Request>,
    changes: broadcast::Sender<TerminalChange>,
    terminals: HashMap<String, Terminal>,
    /// How many Terminals were launched so far.
    launched: u64,
    /// Creates the session ids of OpenCode launches and step Terminals.
    opencode_ids: OpenCodeIds,
    /// The writer thread, which records the sessions the Terminals run.
    writer: Sender<WriterRequest>,
    /// Where the step Terminals' events go ([`StepEvent`]).
    step_events: Sender<StepEvent>,
}

impl Manager {
    fn run(mut self, inbox: Receiver<Request>) {
        for request in inbox {
            match request {
                Request::Launch { request, reply } => {
                    let _ = reply.send(self.launch(request));
                }
                Request::Resume { request, reply } => {
                    let _ = reply.send(self.resume(request));
                }
                Request::Attach { terminal_id, reply } => {
                    let _ = reply.send(self.attach(&terminal_id));
                }
                Request::List { project_id, reply } => {
                    let _ = reply.send(self.list(project_id));
                }
                Request::Get { terminal_id, reply } => {
                    let info = self.terminals.get(&terminal_id);
                    let _ = reply.send(info.map(|terminal| terminal.info(&terminal_id)));
                }
                Request::Close { terminal_id, reply } => {
                    let _ = reply.send(self.close(&terminal_id));
                }
                Request::CloseAll {
                    terminal_ids,
                    reply,
                } => {
                    let kills: Vec<Kill> = terminal_ids
                        .iter()
                        .filter_map(|terminal_id| self.forget(terminal_id))
                        .flatten()
                        .collect();
                    // Waiting is for a helper: the manager keeps serving.
                    thread::spawn(move || {
                        let deadline = Instant::now() + CLOSE_GRACE;
                        for kill in kills {
                            kill.after(deadline.saturating_duration_since(Instant::now()));
                        }
                        let _ = reply.send(());
                    });
                }
                Request::Shutdown { reply } => {
                    self.shutdown();
                    let _ = reply.send(());
                }
                Request::Input { terminal_id, bytes } => {
                    if let Some(terminal) = self.terminals.get(&terminal_id) {
                        let _ = terminal.input.send(bytes);
                    }
                }
                Request::Resize {
                    terminal_id,
                    cols,
                    rows,
                } => {
                    if let Some(terminal) = self.terminals.get(&terminal_id) {
                        let _ = terminal.master.resize(pty_size(cols, rows));
                    }
                }
                Request::Output { terminal_id, bytes } => {
                    if let Some(terminal) = self.terminals.get_mut(&terminal_id) {
                        terminal.replay.extend(&bytes);
                        let excess = terminal.replay.len().saturating_sub(REPLAY_CAPACITY);
                        terminal.replay.drain(..excess);
                        terminal.send_to_views(&ViewEvent::Output(bytes));
                    }
                }
                Request::OutputEnded { terminal_id } => {
                    if let Some(terminal) = self.terminals.get_mut(&terminal_id) {
                        terminal.output_ended = true;
                        terminal.finish_if_exited(false);
                    }
                }
                Request::Exited {
                    terminal_id,
                    exit_code,
                } => {
                    if let Some(terminal) = self.terminals.get_mut(&terminal_id) {
                        terminal.exit = Some(exit_code);
                        terminal.finish_if_exited(false);
                        let project_id = terminal.project_id;
                        let step = terminal.step.clone();
                        self.announce(terminal_id.clone(), project_id);
                        self.tell_owner(
                            &terminal_id,
                            step,
                            StepEventKind::SourceExited { exit_code },
                        );
                    }
                }
                Request::ExitGrace { terminal_id } => {
                    if let Some(terminal) = self.terminals.get_mut(&terminal_id) {
                        terminal.finish_if_exited(true);
                    }
                }
                Request::Quit => break,
                Request::Poll => self.poll_state_files(),
                Request::SessionRecorded { terminal_id } => {
                    if let Some(terminal) = self.terminals.get(&terminal_id) {
                        self.announce(terminal_id, terminal.project_id);
                    }
                }
            }
        }
    }

    fn launch(&mut self, request: LaunchRequest) -> std::result::Result<Opened, LaunchError> {
        let step_dirs = request
            .step
            .as_ref()
            .map(|launch| (launch.step.source, launch.add_dirs.clone()));
        let (args, session_id, owner) = match (request.step, request.source) {
            (Some(launch), Source::ClaudeCode) => {
                let session_id = new_session_id()?;
                let args =
                    args::claude_interactive_step_args(&session_id, &launch.step, &launch.prompt);
                (args, Some(session_id), Owner::Step(launch.link))
            }
            (Some(launch), Source::Omp) => (
                args::omp_interactive_step_args(&launch.step, &launch.prompt),
                None,
                Owner::Step(launch.link),
            ),
            (None, Source::ClaudeCode) => {
                let session_id = new_session_id()?;
                let args = claude_launch_args(
                    &session_id,
                    request.model.as_deref(),
                    request.name.as_deref(),
                );
                let labels = Labels {
                    model: request.model,
                    name: request.name,
                };
                (args, Some(session_id), Owner::Launched(labels))
            }
            (None, Source::Omp) => {
                let args = omp_launch_args(request.model.as_deref());
                let labels = Labels {
                    model: request.model,
                    name: request.name,
                };
                (args, None, Owner::Launched(labels))
            }
            (Some(launch), Source::OpenCode) => {
                // The session is encordia's from the Terminal's opening;
                // `mini` keeps no state file, so it never changes.
                let session_id = self.opencode_ids.next()?;
                let args =
                    args::opencode_interactive_step_args(&session_id, &launch.step, &launch.prompt);
                (args, Some(session_id), Owner::Step(launch.link))
            }
            (None, Source::OpenCode) => {
                let session_id = self.opencode_ids.next()?;
                let args = opencode_launch_args(&session_id, request.model.as_deref());
                let labels = Labels {
                    model: request.model,
                    name: request.name,
                };
                (args, Some(session_id), Owner::Launched(labels))
            }
            (Some(launch), Source::Copilot) => {
                // The session is encordia's from the Terminal's opening, as
                // for Claude Code: no state file tells which one a client is
                // on, so it never changes.
                let session_id = new_session_id()?;
                let args =
                    args::copilot_interactive_step_args(&session_id, &launch.step, &launch.prompt);
                (args, Some(session_id), Owner::Step(launch.link))
            }
            (None, Source::Copilot) => {
                let session_id = new_session_id()?;
                let args = copilot_launch_args(
                    &session_id,
                    request.model.as_deref(),
                    request.name.as_deref(),
                );
                let labels = Labels {
                    model: request.model,
                    name: request.name,
                };
                (args, Some(session_id), Owner::Launched(labels))
            }
        };
        let args = match step_dirs {
            Some((source, dirs)) => args::with_add_dirs(source, args, &dirs),
            None => args,
        };
        self.spawn(NewTerminal {
            project_id: request.project_id,
            source: request.source,
            cwd: request.cwd,
            args,
            session_id,
            owner,
        })
    }

    fn resume(&mut self, request: ResumeRequest) -> std::result::Result<Opened, LaunchError> {
        let running = self.terminals.iter().find(|(_, terminal)| {
            terminal.exit.is_none()
                && terminal.source == request.source
                && terminal.current_session.as_deref() == Some(request.session_id.as_str())
        });
        if let Some((terminal_id, _)) = running {
            return Ok(Opened {
                terminal_id: terminal_id.clone(),
                already_running: true,
                recorded: None,
            });
        }
        let step_dirs = request
            .step
            .as_ref()
            .map(|resume| (resume.step.source, resume.add_dirs.clone()));
        let (args, owner) = match (request.step, request.source) {
            (Some(resume), Source::ClaudeCode) => (
                args::claude_interactive_resume_args(&request.session_id, &resume.step),
                Owner::Step(resume.link),
            ),
            (Some(resume), Source::Omp) => (
                args::omp_interactive_resume_args(&request.session_id, &resume.step),
                Owner::Step(resume.link),
            ),
            (Some(resume), Source::OpenCode) => (
                args::opencode_interactive_resume_args(&request.session_id, &resume.step),
                Owner::Step(resume.link),
            ),
            (Some(resume), Source::Copilot) => (
                args::copilot_interactive_resume_args(&request.session_id, &resume.step),
                Owner::Step(resume.link),
            ),
            (None, source) => {
                let args = match source {
                    Source::ClaudeCode => claude_resume_args(
                        &request.session_id,
                        request.model.as_deref(),
                        request.name.as_deref(),
                    ),
                    Source::Omp => omp_resume_args(&request.session_id, request.model.as_deref()),
                    Source::OpenCode => {
                        opencode_resume_args(&request.session_id, request.model.as_deref())
                    }
                    Source::Copilot => {
                        copilot_resume_args(&request.session_id, request.model.as_deref())
                    }
                };
                let labels = Labels {
                    model: request.model,
                    name: request.name,
                };
                (args, Owner::Launched(labels))
            }
        };
        let args = match step_dirs {
            Some((source, dirs)) => args::with_add_dirs(source, args, &dirs),
            None => args,
        };
        // The exited Terminals the step left behind, closed once its new
        // one runs (a resume that cannot start leaves them).
        let left_behind: Vec<String> = match &owner {
            Owner::Step(link) => self
                .terminals
                .iter()
                .filter(|(_, terminal)| {
                    terminal.exit.is_some() && terminal.step.as_ref() == Some(link)
                })
                .map(|(terminal_id, _)| terminal_id.clone())
                .collect(),
            Owner::Launched(_) => Vec::new(),
        };
        let opened = self.spawn(NewTerminal {
            project_id: request.project_id,
            source: request.source,
            cwd: request.cwd,
            args,
            session_id: Some(request.session_id),
            owner,
        })?;
        for terminal_id in left_behind {
            self.close(&terminal_id);
        }
        Ok(opened)
    }

    /// Starts the Source's program of `new` as the direct child of a new
    /// PTY and registers the Terminal, with its `session_id` as its current
    /// session. For a Terminal of the user ([`Owner::Launched`]), a session
    /// known from the start is recorded as a Launched session with the
    /// labels and the Terminal is announced once it is
    /// ([`Manager::record_launched_session`]); otherwise the labels wait
    /// for the first session the state file names. A step Terminal
    /// ([`Owner::Step`]) records nothing: it is announced at once and its
    /// owner is told the session it starts with.
    fn spawn(&mut self, new: NewTerminal) -> std::result::Result<Opened, LaunchError> {
        let NewTerminal {
            project_id,
            source,
            cwd,
            args,
            session_id,
            owner,
        } = new;
        let program_name = match source {
            Source::ClaudeCode => &self.config.claude_program,
            Source::Omp => &self.config.omp_program,
            Source::OpenCode => &self.config.opencode_program,
            Source::Copilot => &self.config.copilot_program,
        };
        let program = find_program(program_name, std::env::var_os("PATH"))
            .ok_or_else(|| LaunchError::ProgramNotFound(program_name.clone()))?;
        if !cwd.is_dir() {
            return Err(LaunchError::DirectoryMissing(cwd));
        }

        let terminal_id = new_terminal_id()?;
        let pair = native_pty_system()
            .openpty(pty_size(INITIAL_COLS, INITIAL_ROWS))
            .context("opening a PTY")?;
        let reader = pair
            .master
            .try_clone_reader()
            .context("reading from the PTY")?;
        let writer = pair.master.take_writer().context("writing to the PTY")?;
        let mut command = CommandBuilder::new(&program);
        command.args(args);
        command.cwd(&cwd);
        command.env("TERM", "xterm-256color");
        // The child's real directory is `cwd`, but the `PWD` it would
        // inherit is the one of the shell `serve` was started in, and
        // OpenCode trusts `PWD` over its real directory: its sessions
        // would land in `serve`'s directory, not the project's.
        command.env("PWD", &cwd);
        // The browser's xterm.js (`@xterm/addon-image`) draws Sixel, and
        // iTerm2's inline images in PNG, JPEG or GIF only, never Kitty's
        // protocol. oh-my-pi would otherwise pick a protocol from the
        // terminal `serve` was started in, and sends its WebP screenshots
        // as-is over iTerm2's: Sixel, which it encodes itself from any
        // format, is the one that always shows.
        command.env("PI_FORCE_IMAGE_PROTOCOL", "sixel");
        // Taken before the child exists: any state file it writes is at
        // least this recent.
        let started_at = Utc::now();
        let mut child = pair
            .slave
            .spawn_command(command)
            .with_context(|| format!("starting {}", program.display()))?;
        // Only the child holds the slave end now: the reader sees the end
        // of the output once the child is gone.
        drop(pair.slave);
        let pid = child.process_id();
        let tty = pair
            .master
            .tty_name()
            .and_then(|device| state_files::tty_state_name(&device));
        let (reaped_tx, reaped) = mpsc::channel::<()>();

        {
            let requests = self.requests.clone();
            let terminal_id = terminal_id.clone();
            thread::spawn(move || read_output(reader, &terminal_id, &requests));
        }
        let (input, inputs) = mpsc::channel::<Vec<u8>>();
        thread::spawn(move || write_input(writer, &inputs));
        {
            let requests = self.requests.clone();
            let terminal_id = terminal_id.clone();
            thread::spawn(move || {
                let exit_code = match child.wait() {
                    Ok(status) if status.signal().is_none() => Some(status.exit_code() as i32),
                    _ => None,
                };
                // Reaped: the pid is no longer ours to signal.
                drop(reaped_tx);
                let _ = requests.send(Request::Exited {
                    terminal_id: terminal_id.clone(),
                    exit_code,
                });
                thread::sleep(EXIT_GRACE);
                let _ = requests.send(Request::ExitGrace { terminal_id });
            });
        }

        // A known session is recorded now; else the labels wait for the
        // first session the state file names. A step's sessions are never
        // recorded as Launched sessions.
        let (first_session_labels, to_record, step) = match owner {
            Owner::Step(link) => (None, None, Some(link)),
            Owner::Launched(labels) => match &session_id {
                Some(known) => (None, Some((known.clone(), labels)), None),
                None => (Some(labels), None, None),
            },
        };
        let started_with = session_id.clone();
        self.launched += 1;
        self.terminals.insert(
            terminal_id.clone(),
            Terminal {
                project_id,
                source,
                cwd,
                started_at,
                launch_order: self.launched,
                first_session_labels,
                current_session: session_id,
                previous_sessions: Vec::new(),
                step: step.clone(),
                pid,
                tty,
                reaped,
                master: pair.master,
                input,
                replay: VecDeque::new(),
                views: Vec::new(),
                exit: None,
                output_ended: false,
                exit_sent: false,
            },
        );
        let recorded = to_record.and_then(|(known, labels)| {
            self.record_launched_session(&terminal_id, source, known, labels)
        });
        if recorded.is_none() {
            self.announce(terminal_id.clone(), project_id);
        }
        if let Some(session_id) = started_with {
            self.tell_owner(
                &terminal_id,
                step,
                StepEventKind::SessionChanged { session_id },
            );
        }
        Ok(Opened {
            terminal_id,
            already_running: false,
            recorded,
        })
    }

    /// Tells the subscribers a Terminal opened, exited, closed or changed
    /// its current session.
    fn announce(&self, terminal_id: String, project_id: i64) {
        // No subscriber is not an error.
        let _ = self.changes.send(TerminalChange {
            terminal_id,
            project_id,
        });
    }

    /// Tells the owner of the step Terminals what happened to Terminal
    /// `terminal_id`; nothing when it runs no step.
    fn tell_owner(&self, terminal_id: &str, step: Option<StepLink>, kind: StepEventKind) {
        if let Some(link) = step {
            // The owner may be gone (shutdown): not an error.
            let _ = self.step_events.send(StepEvent {
                terminal_id: terminal_id.to_string(),
                link,
                kind,
            });
        }
    }

    /// Reads the state file of every running Terminal ([`state_files`])
    /// and follows the session it names.
    fn poll_state_files(&mut self) {
        let seen: Vec<(String, String)> = self
            .terminals
            .iter()
            .filter(|(_, terminal)| terminal.exit.is_none())
            .filter_map(|(terminal_id, terminal)| {
                let path = terminal.state_file(&self.config)?;
                let session_id = state_files::read_current_session(
                    terminal.source,
                    &path,
                    terminal.started_at.into(),
                )?;
                Some((terminal_id.clone(), session_id))
            })
            .collect();
        for (terminal_id, session_id) in seen {
            self.follow_session(&terminal_id, session_id);
        }
    }

    /// The Terminal now runs `session_id`: unless that is already its
    /// current session, the current one becomes the most recent previous
    /// session and the new one is recorded as a Launched session (with the
    /// launch's model and name if it is the Terminal's first). The change
    /// is announced once the writer thread recorded it
    /// ([`Request::SessionRecorded`]), so a subscriber that reacts to it
    /// finds the session launched. A step Terminal's session is not
    /// recorded: its change is announced at once and its owner is told.
    fn follow_session(&mut self, terminal_id: &str, session_id: String) {
        let Some(terminal) = self.terminals.get_mut(terminal_id) else {
            return;
        };
        if terminal.current_session.as_deref() == Some(session_id.as_str()) {
            return;
        }
        if let Some(current) = terminal.current_session.take() {
            terminal.previous_sessions.insert(0, current);
        }
        terminal
            .previous_sessions
            .retain(|previous| *previous != session_id);
        terminal.current_session = Some(session_id.clone());
        let labels = terminal.first_session_labels.take().unwrap_or_default();
        let project_id = terminal.project_id;
        let source = terminal.source;
        let step = terminal.step.clone();

        if step.is_some() {
            // A step's session is not a Launched session: nothing to
            // record, so the change is announced at once.
            self.announce(terminal_id.to_string(), project_id);
            self.tell_owner(
                terminal_id,
                step,
                StepEventKind::SessionChanged { session_id },
            );
            return;
        }
        if self
            .record_launched_session(terminal_id, source, session_id, labels)
            .is_none()
        {
            self.announce(terminal_id.to_string(), project_id);
        }
    }

    /// Asks the writer thread to record a session that runs in a Terminal;
    /// a helper thread waits for its answer, reports a failure on stderr
    /// (the Terminal runs whatever happens), then ends the returned
    /// receiver and tells the manager ([`Request::SessionRecorded`]).
    /// `None` when the writer thread is gone: nothing will be recorded or
    /// reported.
    fn record_launched_session(
        &self,
        terminal_id: &str,
        source: Source,
        session_id: String,
        labels: Labels,
    ) -> Option<oneshot::Receiver<()>> {
        let (reply, answer) = mpsc::channel();
        let sent = self.writer.send(WriterRequest::RecordLaunchedSession {
            source: source.adapter().name().to_string(),
            session_id,
            requested_model: labels.model,
            name: labels.name,
            reply,
        });
        if sent.is_err() {
            return None;
        }
        let (done, recorded) = oneshot::channel();
        let requests = self.requests.clone();
        let terminal_id = terminal_id.to_string();
        thread::spawn(move || {
            if let Ok(Err(err)) = answer.recv() {
                eprintln!("error: {err:?}");
            }
            let _ = done.send(());
            let _ = requests.send(Request::SessionRecorded { terminal_id });
        });
        Some(recorded)
    }

    fn list(&self, project_id: Option<i64>) -> Vec<TerminalInfo> {
        let mut terminals: Vec<(&String, &Terminal)> = self
            .terminals
            .iter()
            .filter(|(_, terminal)| project_id.is_none_or(|id| terminal.project_id == id))
            .collect();
        terminals.sort_by_key(|(_, terminal)| std::cmp::Reverse(terminal.launch_order));
        terminals
            .into_iter()
            .map(|(id, terminal)| terminal.info(id))
            .collect()
    }

    /// Forgets the Terminal (its views end), `SIGHUP`s its Source and
    /// announces it. `None` when there is no such Terminal; else what it
    /// takes to `SIGKILL` the Source later, when it still ran.
    fn forget(&mut self, terminal_id: &str) -> Option<Option<Kill>> {
        let terminal = self.terminals.remove(terminal_id)?;
        let project_id = terminal.project_id;
        let step = terminal.step.clone();
        let kill = terminal.hang_up();
        self.announce(terminal_id.to_string(), project_id);
        self.tell_owner(terminal_id, step, StepEventKind::Closed);
        Some(kill)
    }

    /// Forgets the Terminal ([`Manager::forget`]); a helper thread
    /// `SIGKILL`s its Source if it is still there [`CLOSE_GRACE`] later.
    /// `false` when there is no such Terminal.
    fn close(&mut self, terminal_id: &str) -> bool {
        let Some(kill) = self.forget(terminal_id) else {
            return false;
        };
        if let Some(kill) = kill {
            thread::spawn(move || kill.after(CLOSE_GRACE));
        }
        true
    }

    /// Closes every Terminal and waits until their Sources are gone, at
    /// most [`CLOSE_GRACE`] in all.
    fn shutdown(&mut self) {
        let closed: Vec<(String, Terminal)> = self.terminals.drain().collect();
        let mut kills = Vec::new();
        for (terminal_id, terminal) in closed {
            self.tell_owner(&terminal_id, terminal.step.clone(), StepEventKind::Closed);
            kills.extend(terminal.hang_up());
        }
        let deadline = Instant::now() + CLOSE_GRACE;
        for kill in kills {
            kill.after(deadline.saturating_duration_since(Instant::now()));
        }
    }

    fn attach(&mut self, terminal_id: &str) -> Option<View> {
        let terminal = self.terminals.get_mut(terminal_id)?;
        let (view, events) = tokio::sync::mpsc::channel(VIEW_CAPACITY);
        if !terminal.replay.is_empty() {
            let replay: Vec<u8> = terminal.replay.iter().copied().collect();
            let _ = view.try_send(ViewEvent::Output(replay));
        }
        if terminal.exit_sent
            && let Some(code) = terminal.exit
        {
            let _ = view.try_send(ViewEvent::Exit(code));
        }
        terminal.views.push(view);
        Some(events)
    }
}

fn pty_size(cols: u16, rows: u16) -> PtySize {
    PtySize {
        rows,
        cols,
        pixel_width: 0,
        pixel_height: 0,
    }
}

/// The reader thread of one Terminal: forwards what the Source writes
/// until the PTY ends.
fn read_output(mut reader: Box<dyn Read + Send>, terminal_id: &str, requests: &Sender<Request>) {
    let mut buffer = [0u8; 8192];
    loop {
        match reader.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(count) => {
                let sent = requests.send(Request::Output {
                    terminal_id: terminal_id.to_string(),
                    bytes: buffer[..count].to_vec(),
                });
                if sent.is_err() {
                    return;
                }
            }
        }
    }
    let _ = requests.send(Request::OutputEnded {
        terminal_id: terminal_id.to_string(),
    });
}

/// The writer thread of one Terminal: writes the input the views send, in
/// order, until the Terminal is dropped or the PTY refuses it. A write
/// blocks while the Source does not read its input; only this thread waits.
fn write_input(mut writer: Box<dyn Write + Send>, inputs: &Receiver<Vec<u8>>) {
    for bytes in inputs {
        if writer
            .write_all(&bytes)
            .and_then(|()| writer.flush())
            .is_err()
        {
            return;
        }
    }
}

pub(crate) mod state_files;

pub(crate) mod relay;

#[cfg(test)]
mod seam_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_model_is_accepted_when_it_only_holds_model_name_characters() {
        for model in [
            "claude-opus-5-5",
            "anthropic/claude-sonnet-4-5",
            "opus[1m]",
            "gpt-5.1:high",
            "user@host_v1.2",
        ] {
            assert_eq!(
                validate_model(model),
                Ok(Some(model.to_string())),
                "{model}"
            );
        }
    }

    #[test]
    fn a_model_is_trimmed_and_empty_means_none() {
        assert_eq!(validate_model("  opus  "), Ok(Some("opus".to_string())));
        assert_eq!(validate_model(""), Ok(None));
        assert_eq!(validate_model("   "), Ok(None));
    }

    #[test]
    fn a_model_that_could_be_a_flag_or_reach_a_shell_is_refused() {
        for model in [
            "-rf",
            "--dangerous-skip-permissions",
            "two words",
            "a;b",
            "$(id)",
            "a`b`",
            "a|b",
            "a&b",
            "a>b",
            "a'b",
            "a\"b",
            "a\\b",
            "a\nb",
            "modèle",
        ] {
            assert!(
                validate_model(model).is_err(),
                "{model:?} should be refused"
            );
        }
        assert!(validate_model(&"a".repeat(201)).is_err());
        assert!(validate_model(&"a".repeat(200)).is_ok());
    }

    #[test]
    fn a_session_name_is_trimmed_and_empty_means_none() {
        assert_eq!(
            validate_name("  refactor auth  "),
            Ok(Some("refactor auth".to_string()))
        );
        assert_eq!(validate_name(""), Ok(None));
        assert_eq!(validate_name(" \t "), Ok(None));
    }

    #[test]
    fn a_session_name_may_hold_any_printable_text_up_to_100_characters() {
        assert!(validate_name("déploiement — étape 2 🚀").is_ok());
        assert!(validate_name(&"é".repeat(100)).is_ok());
        assert!(validate_name(&"é".repeat(101)).is_err());
    }

    #[test]
    fn a_session_name_with_a_control_character_is_refused() {
        assert!(validate_name("two\nlines").is_err());
        assert!(validate_name("bell\u{7}").is_err());
        assert!(validate_name("esc\u{1b}[31m").is_err());
    }

    #[test]
    fn a_claude_code_launch_starts_with_the_session_id_then_model_then_name() {
        assert_eq!(
            claude_launch_args("sid", None, None),
            ["--session-id", "sid"]
        );
        assert_eq!(
            claude_launch_args("sid", Some("opus"), None),
            ["--session-id", "sid", "--model", "opus"]
        );
        assert_eq!(
            claude_launch_args("sid", None, Some("my work")),
            ["--session-id", "sid", "--name", "my work"]
        );
        assert_eq!(
            claude_launch_args("sid", Some("opus"), Some("my work")),
            [
                "--session-id",
                "sid",
                "--model",
                "opus",
                "--name",
                "my work"
            ]
        );
    }

    #[test]
    fn an_oh_my_pi_launch_only_passes_the_model() {
        assert!(omp_launch_args(None).is_empty());
        assert_eq!(omp_launch_args(Some("opus")), ["--model", "opus"]);
    }

    #[test]
    fn a_claude_code_resume_names_the_session_then_model_then_name_and_never_forks() {
        assert_eq!(claude_resume_args("sid", None, None), ["--resume", "sid"]);
        assert_eq!(
            claude_resume_args("sid", Some("opus"), None),
            ["--resume", "sid", "--model", "opus"]
        );
        assert_eq!(
            claude_resume_args("sid", None, Some("my work")),
            ["--resume", "sid", "--name", "my work"]
        );
        let both = claude_resume_args("sid", Some("opus"), Some("my work"));
        assert_eq!(
            both,
            ["--resume", "sid", "--model", "opus", "--name", "my work"]
        );
        assert!(!both.iter().any(|arg| arg.contains("fork")));
    }

    #[test]
    fn an_oh_my_pi_resume_is_one_resume_argument_then_the_model() {
        assert_eq!(omp_resume_args("abc", None), ["--resume=abc"]);
        assert_eq!(
            omp_resume_args("abc", Some("opus")),
            ["--resume=abc", "--model", "opus"]
        );
    }

    #[test]
    fn an_opencode_launch_is_mini_on_a_private_server_on_the_session_id_and_never_continues() {
        assert_eq!(
            opencode_launch_args("ses_x", None),
            ["mini", "--standalone", "--session", "ses_x"]
        );
        let with_model = opencode_launch_args("ses_x", Some("anthropic/claude-sonnet-5-5"));
        assert_eq!(
            with_model,
            [
                "mini",
                "--standalone",
                "--session",
                "ses_x",
                "--model",
                "anthropic/claude-sonnet-5-5"
            ]
        );
        assert!(
            !with_model
                .iter()
                .any(|arg| arg == "-c" || arg == "--continue")
        );
    }

    #[test]
    fn a_copilot_launch_is_the_session_id_then_model_then_name_each_its_own_argument() {
        assert_eq!(
            copilot_launch_args("0b9c8a52-1111-4222-8333-444455556666", None, None),
            ["--session-id", "0b9c8a52-1111-4222-8333-444455556666"]
        );
        assert_eq!(
            copilot_launch_args("abc", Some("gpt-5 mini"), Some("fix the bug")),
            [
                "--session-id",
                "abc",
                "--model",
                "gpt-5 mini",
                "--name",
                "fix the bug"
            ]
        );
        assert_eq!(
            copilot_launch_args("abc", None, Some("only a name")),
            ["--session-id", "abc", "--name", "only a name"]
        );
    }

    #[test]
    fn a_copilot_resume_is_the_exact_session_id_and_never_a_name_or_a_continue() {
        assert_eq!(copilot_resume_args("abc", None), ["--session-id", "abc"]);
        assert_eq!(
            copilot_resume_args("abc", Some("auto")),
            ["--session-id", "abc", "--model", "auto"]
        );
    }

    #[test]
    fn an_opencode_resume_is_mini_on_the_sessions_own_id_and_never_continues() {
        assert_eq!(
            opencode_resume_args("ses_abc", None),
            ["mini", "--standalone", "--session", "ses_abc"]
        );
        let with_model = opencode_resume_args("ses_abc", Some("openai/gpt-5-mini"));
        assert_eq!(
            with_model,
            [
                "mini",
                "--standalone",
                "--session",
                "ses_abc",
                "--model",
                "openai/gpt-5-mini"
            ]
        );
        for arg in ["-c", "--continue", "--fork"] {
            assert!(!with_model.iter().any(|a| a == arg), "{arg}");
        }
    }

    #[test]
    fn an_opencode_session_id_is_the_prefix_twelve_hex_characters_and_fourteen_base62() {
        let id = opencode_session_id(1_791_897_029_618, 1, [0xff; 14]);
        assert_eq!(id.len(), 30);
        assert!(id.starts_with("ses_"), "{id}");
        assert!(
            id[4..16]
                .chars()
                .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)),
            "{id}"
        );
        assert!(id[16..].chars().all(|c| c.is_ascii_alphanumeric()), "{id}");
    }

    #[test]
    fn a_known_millisecond_and_counter_give_the_hex_part_of_a_real_opencode_session() {
        // `ses_eca9d340dffeYAQbLGdj5EybWf` (fixtures/opencode/real-session.sql)
        // was created at this millisecond, as the first id of that
        // millisecond.
        let id = opencode_session_id(1_791_897_029_618, 1, [0; 14]);
        assert_eq!(&id[..16], "ses_eca9d340dffe");
    }

    #[test]
    fn the_later_of_two_dates_gives_the_smaller_hex_part() {
        let earlier = opencode_session_id(1_791_897_029_618, 1, [0; 14]);
        let later = opencode_session_id(1_791_897_029_619, 1, [0; 14]);
        assert!(later[4..16] < earlier[4..16], "{earlier} {later}");
    }

    #[test]
    fn within_one_millisecond_the_counter_keeps_ids_different_and_in_creation_order() {
        let mut ids = OpenCodeIds::default();
        let first = ids.next_at(1_791_897_029_618).unwrap();
        let second = ids.next_at(1_791_897_029_618).unwrap();
        let third = ids.next_at(1_791_897_029_618).unwrap();
        assert!(first[4..16] > second[4..16], "{first} {second}");
        assert!(second[4..16] > third[4..16], "{second} {third}");
        // The first id of a millisecond has counter 1, as OpenCode's.
        assert_eq!(&first[..16], "ses_eca9d340dffe");
        // A new millisecond restarts the counter and still sorts later.
        let next_ms = ids.next_at(1_791_897_029_619).unwrap();
        assert!(next_ms[4..16] < third[4..16], "{third} {next_ms}");
    }

    #[test]
    fn two_ids_of_the_same_instant_differ_in_their_random_part() {
        let mut ids = OpenCodeIds::default();
        let a = ids.next().unwrap();
        let b = ids.next().unwrap();
        assert_ne!(a[16..], b[16..]);
    }

    #[test]
    fn a_generated_session_id_is_a_random_v4_uuid() {
        let id = new_session_id().unwrap();
        let groups: Vec<&str> = id.split('-').collect();
        assert_eq!(
            groups.iter().map(|g| g.len()).collect::<Vec<_>>(),
            [8, 4, 4, 4, 12]
        );
        assert!(
            id.chars()
                .all(|c| c == '-' || c.is_ascii_digit() || ('a'..='f').contains(&c)),
            "{id}"
        );
        assert!(groups[2].starts_with('4'), "version nibble of {id}");
        assert!(
            groups[3].starts_with(['8', '9', 'a', 'b']),
            "variant nibble of {id}"
        );
        assert_ne!(id, new_session_id().unwrap());
    }

    #[test]
    fn a_terminal_id_is_random_lowercase_hex() {
        let id = new_terminal_id().unwrap();
        assert_eq!(id.len(), 32);
        assert!(
            id.chars()
                .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
        );
        assert_ne!(id, new_terminal_id().unwrap());
    }

    fn write_program(dir: &Path, name: &str, mode: u32) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(name);
        std::fs::write(&path, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
        path
    }

    #[test]
    fn a_program_name_is_looked_up_in_the_path_directories_in_order() {
        let first = tempfile::TempDir::new().unwrap();
        let second = tempfile::TempDir::new().unwrap();
        write_program(first.path(), "plain-file", 0o644);
        write_program(second.path(), "plain-file", 0o755);
        write_program(second.path(), "tool", 0o755);
        let in_first = write_program(first.path(), "tool", 0o755);
        let path_var = std::env::join_paths([first.path(), second.path()]).unwrap();

        assert_eq!(find_program("tool", Some(path_var.clone())), Some(in_first));
        // A file that is not executable is skipped, in favour of a later one.
        assert_eq!(
            find_program("plain-file", Some(path_var)),
            Some(second.path().join("plain-file"))
        );
    }

    #[test]
    fn a_program_that_is_nowhere_on_the_path_is_not_found() {
        let dir = tempfile::TempDir::new().unwrap();
        let path_var = std::env::join_paths([dir.path()]).unwrap();

        assert_eq!(find_program("missing", Some(path_var)), None);
        assert_eq!(find_program("missing", None), None);
    }

    #[test]
    fn a_program_with_a_slash_is_used_as_a_path_and_ignores_the_path_variable() {
        let dir = tempfile::TempDir::new().unwrap();
        let program = write_program(dir.path(), "tool", 0o755);
        let not_executable = write_program(dir.path(), "data", 0o644);

        assert_eq!(
            find_program(program.to_str().unwrap(), None),
            Some(program.clone())
        );
        assert_eq!(find_program(not_executable.to_str().unwrap(), None), None);
        assert_eq!(find_program("/nonexistent/tool", None), None);
    }

    fn fixture_script(name: &str) -> String {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/terminal")
            .join(name)
            .to_string_lossy()
            .into_owned()
    }

    #[tokio::test]
    async fn a_view_that_falls_behind_is_disconnected_and_a_new_one_gets_the_end_from_the_replay() {
        let terminals = Terminals::start(
            TerminalConfig {
                claude_program: "/bin/cat".to_string(),
                omp_program: fixture_script("flood.sh"),
                ..TerminalConfig::new(Path::new("/nonexistent-home"))
            },
            mpsc::channel().0,
            mpsc::channel().0,
        );
        let dir = tempfile::TempDir::new().unwrap();
        let launched = terminals
            .launch(LaunchRequest {
                project_id: 1,
                source: Source::Omp,
                cwd: dir.path().to_path_buf(),
                model: None,
                name: None,
                step: None,
            })
            .await
            .unwrap();
        // Attached before the flood, and never read while it runs.
        let mut stuck = terminals.attach(&launched).await.unwrap();

        // The manager is not held up by it: the Source's exit gets recorded.
        let mut exited = false;
        for _ in 0..600 {
            let info = terminals.get(&launched).await.unwrap();
            if info.exit == Some(Some(0)) {
                exited = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(exited, "the manager never blocks on the stuck view");

        // The stuck view was cut off: it holds a bounded number of events,
        // then its end of the channel ends.
        let mut buffered = 0;
        while tokio::time::timeout(Duration::from_secs(5), stuck.recv())
            .await
            .expect("a disconnected view ends instead of waiting")
            .is_some()
        {
            buffered += 1;
        }
        assert!(buffered <= VIEW_CAPACITY, "{buffered} events buffered");

        // Reconnecting gets the end of the output back through the replay
        // (a view that lags again while the flood is still coming is cut
        // off again: it reconnects until it reaches the exit).
        let mut output = Vec::new();
        'reconnect: for _ in 0..50 {
            output.clear();
            let mut view = terminals.attach(&launched).await.unwrap();
            loop {
                let event = tokio::time::timeout(Duration::from_secs(10), view.recv())
                    .await
                    .expect("a view gets its events");
                match event {
                    Some(ViewEvent::Output(bytes)) => output.extend(bytes),
                    Some(ViewEvent::Exit(_)) => break 'reconnect,
                    None => continue 'reconnect,
                }
            }
        }
        assert!(String::from_utf8_lossy(&output).contains("END-OF-FLOOD"));
    }

    #[tokio::test]
    async fn input_a_source_does_not_read_never_holds_up_the_other_requests() {
        let terminals = Terminals::start(
            TerminalConfig {
                claude_program: "/bin/cat".to_string(),
                omp_program: fixture_script("raw-no-read.sh"),
                ..TerminalConfig::new(Path::new("/nonexistent-home"))
            },
            mpsc::channel().0,
            mpsc::channel().0,
        );
        let dir = tempfile::TempDir::new().unwrap();
        let launched = terminals
            .launch(LaunchRequest {
                project_id: 1,
                source: Source::Omp,
                cwd: dir.path().to_path_buf(),
                model: None,
                name: None,
                step: None,
            })
            .await
            .unwrap();
        let mut view = terminals.attach(&launched).await.unwrap();
        let mut output = Vec::new();
        while !String::from_utf8_lossy(&output).contains("raw-ready") {
            match tokio::time::timeout(Duration::from_secs(5), view.recv()).await {
                Ok(Some(ViewEvent::Output(bytes))) => output.extend(bytes),
                other => panic!("no raw-ready from the program: {other:?}"),
            }
        }

        // A paste far larger than what the PTY holds for a Source in raw
        // mode that does not read it.
        terminals.input(&launched, vec![b'a'; 64 * 1024]);

        let listed = tokio::time::timeout(Duration::from_secs(3), terminals.list(None)).await;
        assert_eq!(listed.expect("the manager answers").len(), 1);
        let closed = tokio::time::timeout(Duration::from_secs(3), terminals.close(&launched)).await;
        assert_eq!(closed.ok(), Some(true), "the Terminal can still be closed");
    }

    /// A Launched session record as the writer thread gets it: `(source,
    /// session_id, requested_model, name)`.
    type Record = (String, String, Option<String>, Option<String>);

    /// The next request the writer thread gets: a Launched session record,
    /// and its reply.
    fn next_record(writer: &Receiver<WriterRequest>) -> (Record, Sender<Result<()>>) {
        let request = writer
            .recv_timeout(Duration::from_secs(5))
            .expect("the writer thread is asked to record the session");
        let WriterRequest::RecordLaunchedSession {
            source,
            session_id,
            requested_model,
            name,
            reply,
        } = request
        else {
            panic!("another writer request");
        };
        ((source, session_id, requested_model, name), reply)
    }

    // Multi-threaded: the test waits for the writer request on a blocking
    // channel while the launch runs.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_terminal_that_knows_its_session_is_answered_and_announced_once_it_is_recorded() {
        let (writer, writer_inbox) = mpsc::channel();
        let terminals = Terminals::start(
            TerminalConfig {
                // Runs until closed whatever its arguments: no exit to
                // announce meanwhile.
                claude_program: fixture_script("args-and-cat.sh"),
                omp_program: fixture_script("args-and-cat.sh"),
                ..TerminalConfig::new(Path::new("/nonexistent-home"))
            },
            writer,
            mpsc::channel().0,
        );
        let mut changes = terminals.subscribe();
        let dir = tempfile::TempDir::new().unwrap();

        // A Claude Code launch: its session is the id it was given.
        let launching = tokio::spawn({
            let terminals = terminals.clone();
            let cwd = dir.path().to_path_buf();
            async move {
                terminals
                    .launch(LaunchRequest {
                        project_id: 1,
                        source: Source::ClaudeCode,
                        cwd,
                        model: Some("opus".to_string()),
                        name: Some("first".to_string()),
                        step: None,
                    })
                    .await
            }
        });
        let (record, reply) = next_record(&writer_inbox);
        assert_eq!(
            (&record.0, &record.2, &record.3),
            (
                &"claude-code".to_string(),
                &Some("opus".to_string()),
                &Some("first".to_string())
            )
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(!launching.is_finished(), "answered before recorded");
        assert!(changes.try_recv().is_err(), "announced before recorded");
        reply.send(Ok(())).unwrap();
        let launched = launching.await.unwrap().unwrap();
        let change = tokio::time::timeout(Duration::from_secs(5), changes.recv()).await;
        assert_eq!(change.unwrap().unwrap().terminal_id, launched);
        let current = terminals.get(&launched).await.unwrap().current_session;
        assert_eq!(current.as_deref(), Some(record.1.as_str()));

        // A resume: its session, with the model and name it asked for.
        let resuming = tokio::spawn({
            let terminals = terminals.clone();
            let cwd = dir.path().to_path_buf();
            async move {
                terminals
                    .resume(ResumeRequest {
                        project_id: 1,
                        source: Source::Omp,
                        cwd,
                        session_id: "omp-sid".to_string(),
                        model: None,
                        name: Some("again".to_string()),
                        step: None,
                    })
                    .await
            }
        });
        let (record, reply) = next_record(&writer_inbox);
        assert_eq!(
            record,
            (
                "omp".to_string(),
                "omp-sid".to_string(),
                None,
                Some("again".to_string())
            )
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(!resuming.is_finished(), "answered before recorded");
        assert!(changes.try_recv().is_err(), "announced before recorded");
        reply.send(Ok(())).unwrap();
        let resumed = resuming.await.unwrap().unwrap();
        let change = tokio::time::timeout(Duration::from_secs(5), changes.recv()).await;
        assert_eq!(change.unwrap().unwrap().terminal_id, resumed.terminal_id);
    }
}
