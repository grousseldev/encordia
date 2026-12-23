//! The session of an `agent` trigger (milestone 10, spec #387, ticket #402,
//! ADR 0046): what one Trigger check runs.
//!
//! One autonomous session, run like a step of a Workflow (the step
//! arguments of [`crate::workflows::args`], the per-Source rules of ADR 0026
//! and 0027 for OpenCode), in the project root: Claude Code and OpenCode get
//! a session id encordia chose, oh-my-pi names its own on its first output
//! line. There is no timeout: the session runs until its process exits.
//! Stopping `serve`, the Trigger pause and disarming set `cancelled`, which
//! gives the process group `SIGTERM` and, after the grace, `SIGKILL`.
//!
//! When the process exits, the Source is indexed, the last Marked reply of
//! the session's main agent is read (the rule of a step's deliverable) and
//! its `occurrences` block is parsed with the line rules of a structured
//! command. A non-zero exit, no Marked reply, no block or several blocks are
//! Trigger check failures.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{ChildStderr, ChildStdout, Command, Stdio};
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Duration;

use encordia_core::trigger::{self, StructuredOutput, Trigger, When};
use encordia_core::workflow::{Step, StepSource};

use crate::command_check::{Interrupted, collect, wait_group};
use crate::terminal::{OpenCodeIds, find_program, new_session_id};
use crate::workflows::{self, args};
use crate::writer::WriterRequest;

/// The longest line of the Source's output that is looked at, in bytes: a
/// longer one is skipped.
const MAX_LINE: u64 = workflows::MAX_ERROR_LINE;

/// What to run.
pub struct AgentSpec {
    /// The validated `agent` trigger.
    pub trigger: Trigger,
    /// The trigger's identity, which its sessions are linked to.
    pub project_id: i64,
    pub name: String,
    /// The directory the session runs in: the project root.
    pub root: PathBuf,
    /// The Source's program, a name looked up on `path_var` or a path.
    pub program: String,
    pub path_var: Option<std::ffi::OsString>,
    /// Whether this `serve` indexes the Source: its session would never
    /// reach the Archive otherwise.
    pub indexed: bool,
    pub db_path: PathBuf,
    pub writer: Sender<WriterRequest>,
    /// How long the session is waited for in the Archive once it exited.
    pub index_delay: Duration,
    /// How long a process group has to end on `SIGTERM` before `SIGKILL`.
    pub kill_grace: Duration,
    /// The extraction whose skills the trigger reads, for an Included
    /// trigger (ADR 0068): `None` reads those of the project.
    pub skills_root: Option<PathBuf>,
}

/// One start of the Source's process.
struct Start {
    args: Vec<String>,
    /// The prompt, written on the process's stdin (OpenCode); `None` leaves
    /// it closed.
    stdin: Option<String>,
}

/// What the Source's output told.
#[derive(Default)]
struct Seen {
    /// oh-my-pi's session id, on its first line.
    session_id: Option<String>,
    /// OpenCode's last error message, or Copilot CLI's last stderr line.
    error: Option<String>,
}

/// How a start ended.
struct Ended {
    seen: Seen,
    /// Why the process did not exit cleanly.
    failure: Option<String>,
}

/// Runs the session until its process exits or `cancelled` is set, and reads
/// the Occurrences of its deliverable. An `Err` is a Trigger check failure's
/// reason (or, once cancelled, a result the caller drops).
pub fn run(spec: &AgentSpec, cancelled: &AtomicBool) -> Result<StructuredOutput, String> {
    let When::Agent { values, .. } = &spec.trigger.when else {
        return Err("the trigger is no agent".to_string());
    };
    let step = spec.trigger.agent_step().ok_or("the trigger is no agent")?;
    if !spec.indexed {
        return Err(format!(
            "serve does not index {}: restart it without --source to run this trigger",
            workflows::source_name(step.source)
        ));
    }
    let skill_paths = match &spec.skills_root {
        Some(extraction) => workflows::skill_paths_with(
            &spec.root,
            &step.skills,
            &BTreeMap::from([(workflows::OWN_SKILLS.to_string(), extraction.clone())]),
        )?,
        None => workflows::skill_paths(&spec.root, &step.skills)?,
    };
    let prompt = spec
        .trigger
        .agent_prompt(&skill_paths)
        .ok_or("the trigger is no agent")?;
    let program = find_program(&spec.program, spec.path_var.clone())
        .ok_or_else(|| format!("program {} not found on PATH", spec.program))?;
    let (chosen, start, fallback) = start_of(&step, &prompt, spec.skills_root.as_slice())?;
    // Linked before the process starts, so the session is never seen in the
    // Archive without its link.
    if let Some(id) = &chosen {
        link_session(spec, &step, id)?;
    }

    let mut ended = start_process(spec, &program, &step, &start, cancelled)?;
    if let Some(id) = &ended.seen.session_id {
        link_session(spec, &step, id)?;
    }
    // A Model variant OpenCode does not have: the same session runs again
    // with the model's default (ADR 0027).
    if let (Some(fallback), Some(error)) = (fallback, &ended.seen.error)
        && ended.failure.is_some()
        && args::is_variant_unavailable(error)
    {
        ended = start_process(spec, &program, &step, &fallback, cancelled)?;
    }
    if let Some(failure) = ended.failure {
        return Err(failure);
    }
    let session_id = chosen
        .or(ended.seen.session_id)
        .ok_or("no session id printed")?;
    let adapter = workflows::source_of(step.source).adapter();
    let deliverable = workflows::read_deliverable(
        &spec.db_path,
        &spec.writer,
        adapter,
        (&session_id, 0),
        spec.index_delay,
    )
    .map_err(workflows::ReadFailure::into_reason)?;
    trigger::parse_occurrences(&deliverable.text, values)
}

/// Links the session to the trigger, so that it is counted out of workflow
/// with a "trigger check" badge instead of looking like an observed one.
fn link_session(spec: &AgentSpec, step: &Step, session_id: &str) -> Result<(), String> {
    workflows::ask_writer(&spec.writer, |reply| {
        WriterRequest::RecordTriggerCheckSession {
            source: workflows::source_name(step.source).to_string(),
            session_id: session_id.to_string(),
            project_id: spec.project_id,
            name: spec.name.clone(),
            reply,
        }
    })
    .map_err(|err| format!("cannot link the check's session: {err:#}"))
}

/// The first start of `step`'s session with the session id encordia chose
/// for it (none for oh-my-pi), and the start that replaces it when OpenCode
/// refuses its Model variant.
fn start_of(
    step: &Step,
    prompt: &str,
    add_dirs: &[PathBuf],
) -> Result<(Option<String>, Start, Option<Start>), String> {
    let with_dirs = |args| args::with_add_dirs(step.source, args, add_dirs);
    match step.source {
        StepSource::ClaudeCode => {
            let id = new_session_id().map_err(|err| format!("{err:#}"))?;
            let args = with_dirs(args::claude_step_args(&id, step, prompt));
            Ok((Some(id), Start { args, stdin: None }, None))
        }
        StepSource::Omp => {
            let args = with_dirs(args::omp_step_args(step, prompt));
            Ok((None, Start { args, stdin: None }, None))
        }
        StepSource::OpenCode => {
            let id = OpenCodeIds::default()
                .next()
                .map_err(|err| format!("{err:#}"))?;
            let start = |args| Start {
                args,
                stdin: Some(prompt.to_string()),
            };
            let first = start(with_dirs(args::opencode_run_args(&id, step)));
            let fallback = start(with_dirs(args::opencode_fallback_args(&id, step)));
            Ok((Some(id), first, Some(fallback)))
        }
        StepSource::Copilot => {
            let id = new_session_id().map_err(|err| format!("{err:#}"))?;
            let args = with_dirs(args::copilot_step_args(&id, step, prompt));
            Ok((Some(id), Start { args, stdin: None }, None))
        }
    }
}

/// Starts the Source's process in its own group and waits for it, killing the
/// group when `cancelled` is set.
fn start_process(
    spec: &AgentSpec,
    program: &Path,
    step: &Step,
    start: &Start,
    cancelled: &AtomicBool,
) -> Result<Ended, String> {
    let mut child = Command::new(program)
        .args(&start.args)
        .current_dir(&spec.root)
        .env("PWD", &spec.root)
        .stdin(if start.stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(if step.source == StepSource::Copilot {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .process_group(0)
        .spawn()
        .map_err(|err| format!("cannot start {}: {err}", program.display()))?;
    let group = child.id();
    if let Some(text) = start.stdin.clone() {
        // A large prompt must not block the check; a write that fails
        // because the process already exited is no failure, its exit
        // decides.
        let mut pipe = child.stdin.take().expect("stdin is piped");
        thread::spawn(move || {
            let _ = pipe.write_all(text.as_bytes());
        });
    }
    let seen = read_output(child.stdout.take().expect("stdout is piped"), step.source);
    let stderr_error = child.stderr.take().map(read_stderr);
    let status = match wait_group(&mut child, cancelled, None, spec.kill_grace) {
        Ok(status) => Ok(status),
        Err(Interrupted::Wait(err)) => return Err(format!("cannot wait for the process: {err}")),
        Err(Interrupted::Cancelled | Interrupted::TimedOut) => {
            return Err("the check was cancelled".to_string());
        }
    };
    let mut seen = collect(&seen, group);
    if let Some(stderr_error) = stderr_error {
        seen.error = collect(&stderr_error, group);
    }
    let failure = workflows::exit_failure(status).map(|reason| match &seen.error {
        Some(message) if step.source == StepSource::OpenCode => {
            workflows::one_line(&format!("opencode: {message}"))
        }
        Some(message) if step.source == StepSource::Copilot => {
            workflows::one_line(&format!("copilot: {message}"))
        }
        _ => reason,
    });
    Ok(Ended { seen, failure })
}

/// Reads Copilot CLI's stderr to its end on a thread of its own and sends
/// its last non-blank line, `Error: ` stripped, which is its failure reason.
fn read_stderr(stderr: ChildStderr) -> Receiver<Option<String>> {
    let (done, error) = mpsc::channel();
    thread::spawn(move || {
        let (messages, received) = mpsc::channel();
        workflows::send_error_messages(
            &mut BufReader::new(stderr),
            &messages,
            args::copilot_stderr_message,
        );
        let _ = done.send(received.try_iter().last());
    });
    error
}

/// Reads the Source's output to its end on a thread of its own, looking at
/// what the Source gives: oh-my-pi's session line, OpenCode's error lines.
/// The rest is drained, so the process never blocks on a full pipe.
fn read_output(stdout: ChildStdout, source: StepSource) -> Receiver<Seen> {
    let (done, seen) = mpsc::channel();
    thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        let mut found = Seen::default();
        let mut line = Vec::new();
        let mut first = true;
        loop {
            line.clear();
            let read = match reader.by_ref().take(MAX_LINE).read_until(b'\n', &mut line) {
                Ok(0) | Err(_) => break,
                Ok(read) => read,
            };
            if !line.ends_with(b"\n") && read as u64 == MAX_LINE {
                workflows::skip_rest_of_line(&mut reader);
            } else {
                match source {
                    StepSource::Omp if first => found.session_id = args::parse_session_line(&line),
                    StepSource::OpenCode => {
                        if let Some(message) = args::opencode_error_message(&line) {
                            found.error = Some(message);
                        }
                    }
                    _ => {}
                }
            }
            first = false;
        }
        let _ = done.send(found);
    });
    seen
}

#[cfg(test)]
mod tests {
    use encordia_core::workflow::{Effort, Permissions};

    use super::*;

    fn step(source: StepSource, permissions: Permissions) -> Step {
        Step {
            id: "check".to_string(),
            source,
            model: "some-model".to_string(),
            effort: Effort::Low,
            interactive: false,
            gate: false,
            skills: Vec::new(),
            needs: Vec::new(),
            for_each: None,
            parallel: false,
            input: None,
            prompt: String::new(),
            deliverable: None,
            deliverable_format: None,
            permissions,
            deliverables_from: Vec::new(),
        }
    }

    fn extraction() -> Vec<PathBuf> {
        vec![PathBuf::from("/cache/abc/extractions/0123")]
    }

    fn starts(step: &Step, dirs: &[PathBuf]) -> Vec<Vec<String>> {
        let (_, first, fallback) = start_of(step, "Do it.", dirs).unwrap();
        std::iter::once(first)
            .chain(fallback)
            .map(|start| start.args)
            .collect()
    }

    const PERMISSIONS: [Permissions; 3] =
        [Permissions::Default, Permissions::Edits, Permissions::All];

    #[test]
    fn an_included_check_on_claude_code_gets_the_extraction_before_the_prompt() {
        for permissions in PERMISSIONS {
            let args = &starts(&step(StepSource::ClaudeCode, permissions), &extraction())[0];
            let at = args.iter().position(|arg| arg == "--add-dir").unwrap();
            assert_eq!(args[at + 1], "/cache/abc/extractions/0123", "{args:?}");
            let dashes = args.iter().position(|arg| arg == "--").unwrap();
            assert!(at + 2 <= dashes, "{args:?}");
        }
    }

    #[test]
    fn an_included_check_on_copilot_gets_the_extraction() {
        for permissions in PERMISSIONS {
            let args = &starts(&step(StepSource::Copilot, permissions), &extraction())[0];
            assert_eq!(
                args[args.len() - 2..],
                ["--add-dir", "/cache/abc/extractions/0123"],
                "{args:?}"
            );
        }
    }

    #[test]
    fn an_included_check_on_opencode_or_oh_my_pi_gets_no_add_dir() {
        for (source, count) in [(StepSource::OpenCode, 2), (StepSource::Omp, 1)] {
            let step = step(source, Permissions::All);
            let all_starts = starts(&step, &extraction());
            assert_eq!(all_starts.len(), count);
            assert!(all_starts.iter().flatten().all(|arg| arg != "--add-dir"));
        }
    }

    #[test]
    fn a_check_that_is_not_included_keeps_its_arguments() {
        let sources = [
            StepSource::ClaudeCode,
            StepSource::Omp,
            StepSource::OpenCode,
            StepSource::Copilot,
        ];
        for source in sources {
            for permissions in PERMISSIONS {
                let step = step(source, permissions);
                let (id, first, fallback) = start_of(&step, "Do it.", &[]).unwrap();
                let id = id.unwrap_or_default();
                let (raw_first, raw_fallback) = match source {
                    StepSource::ClaudeCode => (args::claude_step_args(&id, &step, "Do it."), None),
                    StepSource::Omp => (args::omp_step_args(&step, "Do it."), None),
                    StepSource::OpenCode => (
                        args::opencode_run_args(&id, &step),
                        Some(args::opencode_fallback_args(&id, &step)),
                    ),
                    StepSource::Copilot => (args::copilot_step_args(&id, &step, "Do it."), None),
                };
                assert_eq!(first.args, raw_first);
                assert_eq!(fallback.map(|start| start.args), raw_fallback);
            }
        }
    }
}
