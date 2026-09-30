//! Terminals (ADR 0004, spec #72): a Source's own interactive interface
//! running as the direct child of a server-side PTY, driven by views over
//! a WebSocket. The pure functions here (validation, argv, ids) build what
//! is launched; [`Terminals`] owns the running ones.

use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Duration;

use anyhow::{Context, Result};
use portable_pty::{CommandBuilder, MasterPty, PtySize, native_pty_system};
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::oneshot;

use crate::Source;

/// The output a new view is replayed: the last 256 KiB.
const REPLAY_CAPACITY: usize = 256 * 1024;

/// The size of a new PTY, until a view sends a resize.
const INITIAL_COLS: u16 = 80;
const INITIAL_ROWS: u16 = 24;

/// How long after the child exited the views are told anyway, when
/// something else (a grandchild) still holds the PTY open.
const EXIT_GRACE: Duration = Duration::from_millis(500);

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

/// Claude Code's arguments for a new session: the id it must use, then
/// `--model` and `--name` when given. Each value is its own argument.
pub fn claude_launch_args(
    session_id: &str,
    model: Option<&str>,
    name: Option<&str>,
) -> Vec<String> {
    let mut args = vec!["--session-id".to_string(), session_id.to_string()];
    if let Some(model) = model {
        args.push("--model".to_string());
        args.push(model.to_string());
    }
    if let Some(name) = name {
        args.push("--name".to_string());
        args.push(name.to_string());
    }
    args
}

/// oh-my-pi's arguments for a new session: `--model` when given. It has
/// no flag for a session id or a name.
pub fn omp_launch_args(model: Option<&str>) -> Vec<String> {
    match model {
        Some(model) => vec!["--model".to_string(), model.to_string()],
        None => Vec::new(),
    }
}

fn random_bytes<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0u8; N];
    getrandom::getrandom(&mut bytes)
        .map_err(|err| anyhow::anyhow!("cannot get random bytes: {err}"))?;
    Ok(bytes)
}

/// A fresh session id for a Claude Code launch: a random UUID, v4 layout
/// (lowercase, `8-4-4-4-12`).
pub fn new_session_id() -> Result<String> {
    let mut bytes = random_bytes::<16>()?;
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
    Ok(random_bytes::<16>()?
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

/// The program to run for a Source: `program` itself when it holds a `/`
/// (an explicit path), else the first executable file of that name in the
/// directories of `path_var` (the value of `PATH`). Looked up at each
/// launch, so installing the program while `serve` runs is enough.
fn find_program(program: &str, path_var: Option<std::ffi::OsString>) -> Option<PathBuf> {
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

/// The program each Source runs, by name (looked up in `PATH`) or by path:
/// configuration of the [`Terminals`] so tests inject a fake program.
#[derive(Debug, Clone)]
pub struct TerminalConfig {
    pub claude_program: String,
    pub omp_program: String,
}

impl Default for TerminalConfig {
    fn default() -> Self {
        TerminalConfig {
            claude_program: "claude".to_string(),
            omp_program: "omp".to_string(),
        }
    }
}

/// What to start: a new session of `source` in the directory `cwd`, with
/// the model and Session name already validated ([`validate_model`],
/// [`validate_name`]).
pub struct LaunchRequest {
    pub source: Source,
    pub cwd: PathBuf,
    pub model: Option<String>,
    pub name: Option<String>,
}

/// A Terminal that started: its id and, when the Source's session id is
/// known before it runs (Claude Code's `--session-id`), that id.
pub struct Launched {
    pub terminal_id: String,
    pub session_id: Option<String>,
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

/// What a view attached to a Terminal receives, in order: the replay of
/// the buffered output (when there is any), the live output, and once the
/// Source is gone, its exit code (`None` when a signal killed it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ViewEvent {
    Output(Vec<u8>),
    Exit(Option<i32>),
}

/// One view's end of a Terminal: it ends when the Terminal is gone.
pub type View = tokio::sync::mpsc::UnboundedReceiver<ViewEvent>;

/// Everything the manager thread reads off its one channel: requests from
/// the async side, and what the PTY threads of each Terminal report.
enum Request {
    Launch {
        request: LaunchRequest,
        reply: oneshot::Sender<std::result::Result<Launched, LaunchError>>,
    },
    Attach {
        terminal_id: String,
        reply: oneshot::Sender<Option<View>>,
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
}

/// The handle on the running Terminals: cheap to clone, every method talks
/// to the manager thread through a channel. The thread owns every PTY, so
/// no lock is shared.
#[derive(Clone)]
pub struct Terminals {
    requests: Sender<Request>,
}

impl Terminals {
    /// Starts the manager thread.
    pub fn start(config: TerminalConfig) -> Terminals {
        let (requests, inbox) = mpsc::channel();
        let manager = Manager {
            config,
            requests: requests.clone(),
            terminals: HashMap::new(),
        };
        thread::spawn(move || manager.run(inbox));
        Terminals { requests }
    }

    /// Starts a Terminal running the Source's program as the direct child
    /// of a new PTY.
    pub async fn launch(
        &self,
        request: LaunchRequest,
    ) -> std::result::Result<Launched, LaunchError> {
        let (reply, answer) = oneshot::channel();
        self.requests
            .send(Request::Launch { request, reply })
            .map_err(|_| manager_gone())?;
        answer.await.map_err(|_| manager_gone())?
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
    master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
    /// The last [`REPLAY_CAPACITY`] bytes of output, oldest first.
    replay: VecDeque<u8>,
    views: Vec<UnboundedSender<ViewEvent>>,
    /// `Some(code)` once the child exited.
    exit: Option<Option<i32>>,
    output_ended: bool,
    exit_sent: bool,
}

impl Terminal {
    fn send_to_views(&mut self, event: &ViewEvent) {
        self.views.retain(|view| view.send(event.clone()).is_ok());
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

struct Manager {
    config: TerminalConfig,
    /// Handed to the PTY threads of each Terminal to report back.
    requests: Sender<Request>,
    terminals: HashMap<String, Terminal>,
}

impl Manager {
    fn run(mut self, inbox: Receiver<Request>) {
        for request in inbox {
            match request {
                Request::Launch { request, reply } => {
                    let _ = reply.send(self.launch(request));
                }
                Request::Attach { terminal_id, reply } => {
                    let _ = reply.send(self.attach(&terminal_id));
                }
                Request::Input { terminal_id, bytes } => {
                    if let Some(terminal) = self.terminals.get_mut(&terminal_id) {
                        let _ = terminal
                            .writer
                            .write_all(&bytes)
                            .and_then(|()| terminal.writer.flush());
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
                    }
                }
                Request::ExitGrace { terminal_id } => {
                    if let Some(terminal) = self.terminals.get_mut(&terminal_id) {
                        terminal.finish_if_exited(true);
                    }
                }
            }
        }
    }

    fn launch(&mut self, request: LaunchRequest) -> std::result::Result<Launched, LaunchError> {
        let program_name = match request.source {
            Source::ClaudeCode => &self.config.claude_program,
            Source::Omp => &self.config.omp_program,
        };
        let program = find_program(program_name, std::env::var_os("PATH"))
            .ok_or_else(|| LaunchError::ProgramNotFound(program_name.clone()))?;
        if !request.cwd.is_dir() {
            return Err(LaunchError::DirectoryMissing(request.cwd));
        }
        let (args, session_id) = match request.source {
            Source::ClaudeCode => {
                let session_id = new_session_id()?;
                let args = claude_launch_args(
                    &session_id,
                    request.model.as_deref(),
                    request.name.as_deref(),
                );
                (args, Some(session_id))
            }
            Source::Omp => (omp_launch_args(request.model.as_deref()), None),
        };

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
        command.args(&args);
        command.cwd(&request.cwd);
        command.env("TERM", "xterm-256color");
        let mut child = pair
            .slave
            .spawn_command(command)
            .with_context(|| format!("starting {}", program.display()))?;
        // Only the child holds the slave end now: the reader sees the end
        // of the output once the child is gone.
        drop(pair.slave);

        {
            let requests = self.requests.clone();
            let terminal_id = terminal_id.clone();
            thread::spawn(move || read_output(reader, &terminal_id, &requests));
        }
        {
            let requests = self.requests.clone();
            let terminal_id = terminal_id.clone();
            thread::spawn(move || {
                let exit_code = match child.wait() {
                    Ok(status) if status.signal().is_none() => Some(status.exit_code() as i32),
                    _ => None,
                };
                let _ = requests.send(Request::Exited {
                    terminal_id: terminal_id.clone(),
                    exit_code,
                });
                thread::sleep(EXIT_GRACE);
                let _ = requests.send(Request::ExitGrace { terminal_id });
            });
        }

        self.terminals.insert(
            terminal_id.clone(),
            Terminal {
                master: pair.master,
                writer,
                replay: VecDeque::new(),
                views: Vec::new(),
                exit: None,
                output_ended: false,
                exit_sent: false,
            },
        );
        Ok(Launched {
            terminal_id,
            session_id,
        })
    }

    fn attach(&mut self, terminal_id: &str) -> Option<View> {
        let terminal = self.terminals.get_mut(terminal_id)?;
        let (view, events) = tokio::sync::mpsc::unbounded_channel();
        if !terminal.replay.is_empty() {
            let replay: Vec<u8> = terminal.replay.iter().copied().collect();
            let _ = view.send(ViewEvent::Output(replay));
        }
        if terminal.exit_sent
            && let Some(code) = terminal.exit
        {
            let _ = view.send(ViewEvent::Exit(code));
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
}
