//! The command of a `command` trigger (milestone 10, spec #387, ticket #400,
//! ADR 0045): what one Trigger check runs.
//!
//! vibetrace never runs a shell: the program and its arguments are argv. The
//! program is looked up on `serve`'s `PATH`, or taken relative to the project
//! root when it holds a `/`. It runs in the project root with `serve`'s
//! environment, its stdin closed and a process group of its own; its stdout
//! and its stderr are read up to 64 KiB each (the rest is drained and
//! dropped, so a chatty command never blocks on a full pipe). Past its
//! timeout, or when the check is cancelled (the trigger was disarmed, the
//! Trigger pause was turned on, `serve` stops), the process group gets
//! `SIGTERM` and, 3 seconds later, `SIGKILL`.

use std::io::Read;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use crate::terminal::{find_program, signal_group};

/// How much of each of stdout and stderr is kept.
pub const OUTPUT_LIMIT: usize = 64 * 1024;

/// How long a process group has to end on `SIGTERM` before `SIGKILL`.
pub const KILL_GRACE: Duration = Duration::from_secs(3);

/// How long the readers of the pipes are waited for once the process ended:
/// a process it left behind that still holds a pipe is killed after the
/// first wait.
pub(crate) const PIPE_WAIT: Duration = Duration::from_secs(1);

/// What to run.
#[derive(Clone)]
pub struct CommandSpec {
    /// The program and its arguments.
    pub run: Vec<String>,
    /// The directory it runs in: the project root.
    pub root: PathBuf,
    pub timeout: Duration,
    /// The `PATH` the program is looked up in.
    pub path_var: Option<std::ffi::OsString>,
    pub kill_grace: Duration,
}

/// What a command that ran to its end left.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandOutput {
    /// Its exit code; `128 + n` for a process that `n` killed.
    pub exit_code: i32,
    pub stdout: String,
    /// The command printed more than [`OUTPUT_LIMIT`] bytes: the rest of its
    /// stdout was dropped.
    pub stdout_cut: bool,
    /// Only its last line is ever shown.
    pub stderr: String,
}

/// What one pipe kept.
#[derive(Default)]
struct Kept {
    bytes: Vec<u8>,
    /// More than [`OUTPUT_LIMIT`] bytes came through.
    cut: bool,
}

/// Runs the command until it ends, its timeout passes or `cancelled` is set.
/// An `Err` is a Trigger check failure's reason (or, once cancelled, a result
/// the caller drops).
pub fn run(spec: &CommandSpec, cancelled: &AtomicBool) -> Result<CommandOutput, String> {
    let program = program_of(spec)?;
    let mut child = Command::new(&program)
        .args(&spec.run[1..])
        .current_dir(&spec.root)
        .env("PWD", &spec.root)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn()
        .map_err(|err| format!("cannot start {}: {err}", spec.run[0]))?;
    let group = child.id();
    let stdout = read_limited(Box::new(child.stdout.take().expect("stdout is piped")));
    let stderr = read_limited(Box::new(child.stderr.take().expect("stderr is piped")));
    let status = match wait_group(&mut child, cancelled, Some(spec.timeout), spec.kill_grace) {
        Ok(status) => status,
        Err(Interrupted::Wait(err)) => {
            return Err(format!("cannot wait for {}: {err}", spec.run[0]));
        }
        Err(Interrupted::Cancelled) => return Err("the check was cancelled".to_string()),
        Err(Interrupted::TimedOut) => {
            return Err(format!("timed out after {} s", spec.timeout.as_secs()));
        }
    };
    let stdout = collect(&stdout, group);
    let stderr = collect(&stderr, group);
    Ok(CommandOutput {
        exit_code: exit_code_of(status),
        stdout: String::from_utf8_lossy(&stdout.bytes).into_owned(),
        stdout_cut: stdout.cut,
        stderr: String::from_utf8_lossy(&stderr.bytes).into_owned(),
    })
}

/// The program to start: a name looked up on the `PATH`, or a path relative
/// to the root when it holds a `/`.
fn program_of(spec: &CommandSpec) -> Result<PathBuf, String> {
    let name = &spec.run[0];
    if name.contains('/') {
        let path = spec.root.join(name);
        return find_program(&path.to_string_lossy(), None)
            .ok_or_else(|| format!("{name} not found or not executable in the project root"));
    }
    find_program(name, spec.path_var.clone())
        .ok_or_else(|| format!("program {name} not found on PATH"))
}

fn exit_code_of(status: ExitStatus) -> i32 {
    status
        .code()
        .unwrap_or_else(|| 128 + status.signal().unwrap_or(0))
}

/// Reads `pipe` to its end on its own thread, keeping the first
/// [`OUTPUT_LIMIT`] bytes; the thread sends them when the pipe closes.
fn read_limited(mut pipe: Box<dyn Read + Send>) -> Receiver<Kept> {
    let (done, kept) = mpsc::channel();
    thread::spawn(move || {
        let mut bytes: Vec<u8> = Vec::new();
        let mut cut = false;
        let mut buffer = [0u8; 8192];
        loop {
            match pipe.read(&mut buffer) {
                Ok(0) | Err(_) => break,
                Ok(read) => {
                    let room = OUTPUT_LIMIT - bytes.len();
                    cut |= read > room;
                    bytes.extend_from_slice(&buffer[..read.min(room)]);
                }
            }
        }
        let _ = done.send(Kept { bytes, cut });
    });
    kept
}

/// What the reader of a pipe of process group `group` sent once its process
/// ended (nothing when it sent nothing). A process left behind in the group
/// that still holds the pipe is killed, so the check cannot hang.
pub(crate) fn collect<T: Default>(reader: &Receiver<T>, group: u32) -> T {
    if let Ok(sent) = reader.recv_timeout(PIPE_WAIT) {
        return sent;
    }
    signal_group(group, libc::SIGKILL);
    reader.recv_timeout(PIPE_WAIT).unwrap_or_default()
}

/// Why a check's process group was ended before its leader exited.
pub(crate) enum Interrupted {
    /// Waiting for the leader failed.
    Wait(std::io::Error),
    Cancelled,
    TimedOut,
}

/// Waits for `child`, the leader of its own process group, to exit. When
/// waiting fails, `cancelled` is set or `timeout` passes (`None`: never),
/// the group is ended first ([`end_group`], with `grace`).
pub(crate) fn wait_group(
    child: &mut Child,
    cancelled: &AtomicBool,
    timeout: Option<Duration>,
    grace: Duration,
) -> Result<ExitStatus, Interrupted> {
    let group = child.id();
    let started = Instant::now();
    loop {
        let interrupted = match child.try_wait() {
            Ok(Some(status)) => return Ok(status),
            Ok(None) if cancelled.load(Ordering::SeqCst) => Some(Interrupted::Cancelled),
            Ok(None) if timeout.is_some_and(|timeout| started.elapsed() >= timeout) => {
                Some(Interrupted::TimedOut)
            }
            Ok(None) => None,
            Err(err) => Some(Interrupted::Wait(err)),
        };
        if let Some(interrupted) = interrupted {
            end_group(child, group, grace);
            return Err(interrupted);
        }
        thread::sleep(Duration::from_millis(10));
    }
}

/// Whether some process of the group still exists.
pub(crate) fn group_alive(group: u32) -> bool {
    // SAFETY: signal 0 only checks that the group exists.
    unsafe { libc::killpg(group as libc::pid_t, 0) == 0 }
}

/// Ends the process group: `SIGTERM`, then `SIGKILL` once `grace` passed
/// with a process left in it. The leader is reaped.
pub(crate) fn end_group(child: &mut Child, group: u32, grace: Duration) {
    signal_group(group, libc::SIGTERM);
    let started = Instant::now();
    loop {
        let reaped = matches!(child.try_wait(), Ok(Some(_)));
        if reaped && !group_alive(group) {
            return;
        }
        if started.elapsed() >= grace {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    signal_group(group, libc::SIGKILL);
    let _ = child.wait();
}
