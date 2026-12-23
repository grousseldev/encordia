//! The command lines of the Workflow steps, one pure builder per Source
//! and mode (spec #97, #109, ADR 0008), like the Terminal's launch
//! arguments: every value is its own argument and the prompt is always the
//! last one, after `--`, so a prompt that starts with `-` is never read as
//! a flag. Both Sources honour `--`, in print mode (checked on oh-my-pi
//! 18.4: a prompt starting with `-` or `--model=…` reaches the session as
//! text, where without `--` it is an "unknown flag" error) and in
//! interactive mode (checked by hand on Claude Code 2.1.286 and oh-my-pi
//! 18.4.8, in a PTY: `claude --session-id <uuid> --model haiku --effort
//! low -- "--model=bogus Reply with …"` and `omp --thinking low
//! --approval-mode write -- "--model=bogus Reply with …"` both showed the
//! whole string as the first user message and kept the model).
//!
//! The autonomous builders run a step with `-p`; the interactive ones
//! (`*_interactive_*`) open the Source's own interface in a Terminal with
//! the prompt as its initial message, and a resume carries no prompt at
//! all (the Source reopens the session as it was).
//!
//! Permissions (`default` passes no flag). Checked on oh-my-pi 18.4: under
//! `--approval-mode write` a `bash` tool call of a non-interactive run is
//! not approved: the tool answers "requires approval but no interactive UI
//! available" and the run goes on without the command, so a step that must
//! run commands needs `permissions: all`.

use std::path::PathBuf;

use encordia_core::workflow::{Permissions, Step, StepSource};

/// `args` with `--add-dir <dir>` for each extraction of a Shared skill's
/// Include (ADR 0067), whatever the Permissions: Claude Code and Copilot CLI
/// only, OpenCode and oh-my-pi get `args` as they are. For Claude Code the
/// flags go before the `--` that precedes the prompt (a variadic flag ends
/// at it); for Copilot CLI, whose prompt is a `--prompt=` argument, at the end.
pub fn with_add_dirs(source: StepSource, mut args: Vec<String>, dirs: &[PathBuf]) -> Vec<String> {
    let flags: Vec<String> = match source {
        StepSource::ClaudeCode | StepSource::Copilot => dirs
            .iter()
            .flat_map(|dir| ["--add-dir".to_string(), dir.to_string_lossy().into_owned()])
            .collect(),
        StepSource::Omp | StepSource::OpenCode => return args,
    };
    let at = match source {
        StepSource::ClaudeCode => args.iter().position(|arg| arg == "--"),
        _ => None,
    }
    .unwrap_or(args.len());
    args.splice(at..at, flags);
    args
}

/// Claude Code's arguments for a new step session: print mode with
/// streamed JSON (`--verbose` is required with it), the session id
/// encordia chose, the step's model and effort, the permission flag its
/// `permissions` ask for, then the prompt.
pub fn claude_step_args(session_id: &str, step: &Step, prompt: &str) -> Vec<String> {
    claude_args(["--session-id", session_id], step, prompt)
}

/// Claude Code's arguments to resume the session of a step whose gate was
/// refused: the same print mode, model, effort and permission flag as the
/// first run, the comment as the prompt.
pub fn claude_resume_args(session_id: &str, step: &Step, comment: &str) -> Vec<String> {
    claude_args(["--resume", session_id], step, comment)
}

/// oh-my-pi's arguments for a new step session: print mode with JSON
/// output (its first line names the session: [`parse_session_line`]), the
/// step's model and thinking level, the approval mode its `permissions`
/// ask for, then the prompt. oh-my-pi has no flag for a session id.
pub fn omp_step_args(step: &Step, prompt: &str) -> Vec<String> {
    omp_args(None, step, prompt)
}

/// oh-my-pi's arguments to resume the session of a step whose gate was
/// refused: the same JSON print mode, model, thinking level and approval
/// mode as the first run, the comment as the prompt. The session id is
/// attached to the flag (`--resume=<id>`): it is an optional-value flag.
pub fn omp_resume_args(session_id: &str, step: &Step, comment: &str) -> Vec<String> {
    omp_args(Some(session_id), step, comment)
}

/// Claude Code's arguments for a new interactive step Terminal: no print
/// flags, the session id encordia chose, the step's model and effort, the
/// permission flag its `permissions` ask for, then the prompt after `--`.
pub fn claude_interactive_step_args(session_id: &str, step: &Step, prompt: &str) -> Vec<String> {
    let mut args: Vec<String> = ["--session-id", session_id].map(String::from).to_vec();
    args.extend(claude_flags(step));
    args.extend(["--".to_string(), prompt.to_string()]);
    args
}

/// Claude Code's arguments to resume the session of an interactive step in
/// a new Terminal: the same flags, no prompt and so no `--`.
pub fn claude_interactive_resume_args(session_id: &str, step: &Step) -> Vec<String> {
    let mut args: Vec<String> = ["--resume", session_id].map(String::from).to_vec();
    args.extend(claude_flags(step));
    args
}

/// oh-my-pi's arguments for a new interactive step Terminal: the step's
/// model and thinking level, the approval mode its `permissions` ask for,
/// then the prompt after `--`. oh-my-pi has no flag for a session id: the
/// Terminal learns it from the Source's state file (ADR 0005).
pub fn omp_interactive_step_args(step: &Step, prompt: &str) -> Vec<String> {
    let mut args = omp_flags(step);
    args.extend(["--".to_string(), prompt.to_string()]);
    args
}

/// oh-my-pi's arguments to resume the session of an interactive step in a
/// new Terminal: `--resume=<id>` (an optional-value flag, so attached),
/// then the same flags, no prompt and so no `--`.
pub fn omp_interactive_resume_args(session_id: &str, step: &Step) -> Vec<String> {
    let mut args = vec![format!("--resume={session_id}")];
    args.extend(omp_flags(step));
    args
}

/// Claude Code's command line, new session or resume: `session` is the
/// flag naming the session and its value.
fn claude_args(session: [&str; 2], step: &Step, prompt: &str) -> Vec<String> {
    let mut args: Vec<String> = ["-p", "--output-format", "stream-json", "--verbose"]
        .into_iter()
        .chain(session)
        .map(String::from)
        .collect();
    args.extend(claude_flags(step));
    args.extend(["--".to_string(), prompt.to_string()]);
    args
}

/// The flags a step gives Claude Code whatever the mode: model, effort and
/// the permission mode its `permissions` ask for (none for `default`).
fn claude_flags(step: &Step) -> Vec<String> {
    let mut flags: Vec<String> = ["--model", &step.model, "--effort", step.effort.as_str()]
        .map(String::from)
        .to_vec();
    let mode = match step.permissions {
        Permissions::Default => None,
        Permissions::Edits => Some("acceptEdits"),
        Permissions::All => Some("bypassPermissions"),
    };
    if let Some(mode) = mode {
        flags.extend(["--permission-mode", mode].map(String::from));
    }
    flags
}

/// oh-my-pi's command line, new session (`resume` `None`) or resume.
fn omp_args(resume: Option<&str>, step: &Step, prompt: &str) -> Vec<String> {
    let mut args: Vec<String> = ["-p", "--mode", "json"].map(String::from).to_vec();
    if let Some(session_id) = resume {
        args.push(format!("--resume={session_id}"));
    }
    args.extend(omp_flags(step));
    args.extend(["--".to_string(), prompt.to_string()]);
    args
}

/// The flags a step gives oh-my-pi whatever the mode: model, thinking level
/// and the approval mode its `permissions` ask for (none for `default`).
fn omp_flags(step: &Step) -> Vec<String> {
    let mut flags: Vec<String> = ["--model", &step.model, "--thinking", step.effort.as_str()]
        .map(String::from)
        .to_vec();
    let mode = match step.permissions {
        Permissions::Default => None,
        Permissions::Edits => Some("write"),
        Permissions::All => Some("yolo"),
    };
    if let Some(mode) = mode {
        flags.extend(["--approval-mode", mode].map(String::from));
    }
    flags
}

/// The session id in oh-my-pi's first output line,
/// `{"type":"session","id":"<id>",…}`; `None` for any other line.
pub fn parse_session_line(line: &[u8]) -> Option<String> {
    let value: serde_json::Value = serde_json::from_slice(line).ok()?;
    if value.get("type")?.as_str()? != "session" {
        return None;
    }
    let id = value.get("id")?.as_str()?;
    (!id.is_empty()).then(|| id.to_string())
}

/// OpenCode's arguments to run a step on `session_id`, a new session or the
/// one of a refused gate alike (`--session` creates a session at that id and
/// continues an existing one): `run` on its own private server
/// (`--standalone`: stopping the process stops the session), JSON output,
/// the step's `provider/model` with its effort as the Model variant
/// (`#<effort>`, ADR 0026), and `--auto` for `permissions: all` (`default`
/// passes nothing; `edits` is refused by the template's validation). There
/// is no `--` and no message argument: OpenCode records a prompt given as an
/// argument between quotes (doubled after `--`), so the prompt is written on
/// its stdin.
pub fn opencode_run_args(session_id: &str, step: &Step) -> Vec<String> {
    opencode_args(
        session_id,
        step,
        format!("{}#{}", step.model, step.effort.as_str()),
    )
}

/// [`opencode_run_args`] without the Model variant: the run that replaces
/// one OpenCode refused with `Variant unavailable for …` (ADR 0027), on the
/// same session, so the model runs with OpenCode's default configuration.
pub fn opencode_fallback_args(session_id: &str, step: &Step) -> Vec<String> {
    opencode_args(session_id, step, step.model.clone())
}

fn opencode_args(session_id: &str, step: &Step, model: String) -> Vec<String> {
    let mut args: Vec<String> = [
        "run",
        "--standalone",
        "--session",
        session_id,
        "--format",
        "json",
        "--model",
    ]
    .map(String::from)
    .to_vec();
    args.push(model);
    if step.permissions == Permissions::All {
        args.push("--auto".to_string());
    }
    args
}

/// Whether the message of an OpenCode error line says the run's Model
/// variant does not exist for its model (`Variant unavailable for
/// <provider/model>: <variant>`): the only message the engine runs the unit
/// again for (ADR 0027), any other being a plain failure.
pub fn is_variant_unavailable(message: &str) -> bool {
    message.starts_with("Variant unavailable for ")
}

/// The Step warning of a unit that ran with OpenCode's default for its model
/// because its Effort is not a Model variant of it.
pub fn variant_warning(step: &Step) -> String {
    format!(
        "effort \"{}\" is not a variant of {}: ran with OpenCode's default",
        step.effort.as_str(),
        step.model
    )
}

/// The message of an OpenCode error line, `{"type":"error", …, "error":
/// {"type": …, "message": …}}` (printed on stdout before a non-zero exit);
/// `None` for any other line, one without a text `error.message`, or a
/// blank message.
pub fn opencode_error_message(line: &[u8]) -> Option<String> {
    let value: serde_json::Value = serde_json::from_slice(line).ok()?;
    if value.get("type")?.as_str()? != "error" {
        return None;
    }
    let message = value.get("error")?.get("message")?.as_str()?;
    (!message.trim().is_empty()).then(|| message.to_string())
}

/// OpenCode's arguments for a new interactive step Terminal: its minimal
/// interface on a private server (`--standalone`: closing the Terminal
/// stops the Source), on the session id encordia chose, the step's
/// `provider/model` with its effort as the Model variant, and the prompt
/// attached to its flag (`--prompt=<prompt>`, one argument, so a prompt that
/// starts with `-` is never read as a flag; `mini` sends it and records it
/// as written). Never `--auto`: `mini` has none, the user approves tool
/// calls by hand (an interactive OpenCode step takes `permissions: default`
/// only).
pub fn opencode_interactive_step_args(session_id: &str, step: &Step, prompt: &str) -> Vec<String> {
    let mut args = opencode_interactive_resume_args(session_id, step);
    args.push(format!("--prompt={prompt}"));
    args
}

/// OpenCode's arguments to resume the session of an interactive step in a
/// new Terminal (Takeover, Reopen terminal): the same command on the
/// session's own id (`--session` continues it, never a fork), no prompt.
pub fn opencode_interactive_resume_args(session_id: &str, step: &Step) -> Vec<String> {
    let mut args: Vec<String> = ["mini", "--standalone", "--session", session_id]
        .map(String::from)
        .to_vec();
    args.extend(["--model".to_string(), opencode_model(step)]);
    args
}

/// The step's model with its effort as the Model variant:
/// `provider/model#<effort>`.
fn opencode_model(step: &Step) -> String {
    format!("{}#{}", step.model, step.effort.as_str())
}

/// Copilot CLI's arguments for a new autonomous step session: the prompt as
/// `--prompt=<prompt>` (one argument, so a prompt that starts with `-` is
/// never read as a flag), the session id encordia chose, the step's model
/// and effort, no question to the user, no colour, JSON output, then the
/// Permissions flags. Never `--trust-folder`: Copilot CLI refuses it with
/// `--session-id` and `--resume`, and an untrusted folder does not block a
/// prompt-mode run. Nothing goes on stdin.
pub fn copilot_step_args(session_id: &str, step: &Step, prompt: &str) -> Vec<String> {
    copilot_print_args(
        vec!["--session-id".to_string(), session_id.to_string()],
        step,
        prompt,
        true,
    )
}

/// Copilot CLI's arguments for a refused gate: the same session resumed
/// (`--resume=<id>`) with the comment as its prompt, the same model, effort
/// and Permissions.
pub fn copilot_resume_args(session_id: &str, step: &Step, comment: &str) -> Vec<String> {
    copilot_print_args(vec![format!("--resume={session_id}")], step, comment, true)
}

/// [`copilot_step_args`] without `--reasoning-effort` and its value: the run
/// that replaces one whose Effort Copilot CLI refused for the model.
pub fn copilot_fallback_args(session_id: &str, step: &Step, prompt: &str) -> Vec<String> {
    copilot_print_args(
        vec!["--session-id".to_string(), session_id.to_string()],
        step,
        prompt,
        false,
    )
}

/// Copilot CLI's arguments for a new interactive step Terminal: `-i
/// <prompt>` (its interface with the prompt already sent), the session id
/// encordia chose, the step's model and effort and its Permissions flags.
pub fn copilot_interactive_step_args(session_id: &str, step: &Step, prompt: &str) -> Vec<String> {
    let mut args: Vec<String> = ["-i", prompt, "--session-id", session_id]
        .map(String::from)
        .to_vec();
    args.extend(copilot_model_effort(step, true));
    args.extend(copilot_permission_flags(step));
    args
}

/// Copilot CLI's arguments to resume the session of an interactive step in a
/// new Terminal (Takeover, Reopen terminal), as `terminal::copilot_resume_args`
/// does (ADR 0056): `--session-id <id>` on the exact id, never `--resume`,
/// then the step's model, effort and Permissions, no prompt.
pub fn copilot_interactive_resume_args(session_id: &str, step: &Step) -> Vec<String> {
    let mut args = vec!["--session-id".to_string(), session_id.to_string()];
    args.extend(copilot_model_effort(step, true));
    args.extend(copilot_permission_flags(step));
    args
}

/// [`copilot_resume_args`] without `--reasoning-effort` and its value: the
/// run that replaces a refused gate's resume whose Effort Copilot CLI refused.
pub fn copilot_resume_fallback_args(session_id: &str, step: &Step, comment: &str) -> Vec<String> {
    copilot_print_args(vec![format!("--resume={session_id}")], step, comment, false)
}

/// The Step warning of a unit that ran with the model's default reasoning
/// level because Copilot CLI refused its Effort for the model.
pub fn copilot_effort_warning(step: &Step) -> String {
    format!(
        "effort \"{}\" is not supported by {}: ran with the model's default reasoning level",
        step.effort.as_str(),
        step.model
    )
}

fn copilot_print_args(
    session: Vec<String>,
    step: &Step,
    prompt: &str,
    with_effort: bool,
) -> Vec<String> {
    let mut args = vec![format!("--prompt={prompt}")];
    args.extend(session);
    args.extend(copilot_model_effort(step, with_effort));
    args.extend(["--no-ask-user", "--no-color", "--output-format", "json"].map(String::from));
    args.extend(copilot_permission_flags(step));
    args
}

fn copilot_model_effort(step: &Step, with_effort: bool) -> Vec<String> {
    let mut flags = vec!["--model".to_string(), step.model.clone()];
    if with_effort {
        flags.extend([
            "--reasoning-effort".to_string(),
            step.effort.as_str().to_string(),
        ]);
    }
    flags
}

/// Copilot CLI's Permissions flags: none for `default`, `--allow-tool=write`
/// for `edits`, `--allow-all` for `all`.
fn copilot_permission_flags(step: &Step) -> Vec<String> {
    match step.permissions {
        Permissions::Default => Vec::new(),
        Permissions::Edits => vec!["--allow-tool=write".to_string()],
        Permissions::All => vec!["--allow-all".to_string()],
    }
}

/// Whether a Copilot CLI error message says the run's Effort is not
/// supported by its model: the only message the engine runs the step again
/// for (ADR 0027), any other being a plain failure.
pub fn is_copilot_effort_unsupported(message: &str) -> bool {
    let message = message.to_lowercase();
    (message.contains("reasoning effort") || message.contains("reasoning_effort"))
        && (message.contains("not support") || message.contains("unsupported"))
}

/// The error message of one line of Copilot CLI's stderr: the line without
/// its line break and without a leading `Error: `; `None` for a blank line.
/// Copilot CLI writes its failure there as one line (`Error: <message>`),
/// never as an event on stdout.
pub fn copilot_stderr_message(line: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(line);
    let text = text.trim();
    let message = text.strip_prefix("Error:").map_or(text, str::trim_start);
    (!message.is_empty()).then(|| message.to_string())
}

#[cfg(test)]
mod tests {
    use encordia_core::workflow::{Effort, Permissions, Step, StepSource};

    use super::*;

    fn step(source: StepSource, effort: Effort, permissions: Permissions) -> Step {
        Step {
            id: "s".to_string(),
            source,
            model: "some-model".to_string(),
            effort,
            interactive: false,
            gate: false,
            skills: Vec::new(),
            needs: Vec::new(),
            for_each: None,
            parallel: false,
            input: None,
            prompt: "unused: the prompt is an argument".to_string(),
            deliverable: None,
            deliverable_format: None,
            permissions,
            deliverables_from: Vec::new(),
        }
    }

    const ALL_PERMISSIONS: [Permissions; 3] =
        [Permissions::Default, Permissions::Edits, Permissions::All];

    fn extraction() -> Vec<PathBuf> {
        vec![PathBuf::from("/cache/abc/extractions/0123")]
    }

    #[test]
    fn claude_code_and_copilot_get_the_extraction_as_add_dir_whatever_the_permissions() {
        for permissions in ALL_PERMISSIONS {
            let claude = step(StepSource::ClaudeCode, Effort::High, permissions);
            let copilot = step(StepSource::Copilot, Effort::High, permissions);
            let claude_runs = [
                claude_step_args("id", &claude, "Do it."),
                claude_resume_args("id", &claude, "Do it."),
                claude_interactive_step_args("id", &claude, "Do it."),
                claude_interactive_resume_args("id", &claude),
            ];
            let copilot_runs = [
                copilot_step_args("id", &copilot, "Do it."),
                copilot_resume_args("id", &copilot, "Do it."),
                copilot_interactive_step_args("id", &copilot, "Do it."),
                copilot_interactive_resume_args("id", &copilot),
            ];

            for args in claude_runs {
                let with = with_add_dirs(StepSource::ClaudeCode, args.clone(), &extraction());
                let at = with.iter().position(|arg| arg == "--add-dir").unwrap();
                assert_eq!(with[at + 1], "/cache/abc/extractions/0123", "{with:?}");
                assert_eq!(with.len(), args.len() + 2);
                if let Some(dashes) = with.iter().position(|arg| arg == "--") {
                    assert!(at + 2 <= dashes, "before the prompt: {with:?}");
                    assert_eq!(with[dashes + 1..], args[args.len() - 1..], "{with:?}");
                }
            }
            for args in copilot_runs {
                let with = with_add_dirs(StepSource::Copilot, args.clone(), &extraction());
                assert_eq!(&with[..args.len()], &args[..], "{with:?}");
                assert_eq!(
                    with[args.len()..],
                    ["--add-dir", "/cache/abc/extractions/0123"]
                );
            }
        }
    }

    #[test]
    fn opencode_and_oh_my_pi_get_no_add_dir() {
        for permissions in ALL_PERMISSIONS {
            let omp = omp_step_args(&step(StepSource::Omp, Effort::Low, permissions), "p");
            let opencode = opencode_run_args(
                "ses_x",
                &step(StepSource::OpenCode, Effort::Low, permissions),
            );

            assert_eq!(
                with_add_dirs(StepSource::Omp, omp.clone(), &extraction()),
                omp
            );
            assert_eq!(
                with_add_dirs(StepSource::OpenCode, opencode.clone(), &extraction()),
                opencode
            );
        }
    }

    #[test]
    fn a_step_without_shared_skill_keeps_its_arguments() {
        let claude = claude_step_args(
            "id",
            &step(StepSource::ClaudeCode, Effort::Low, Permissions::All),
            "p",
        );
        assert_eq!(
            with_add_dirs(StepSource::ClaudeCode, claude.clone(), &[]),
            claude
        );
    }

    const EFFORTS: [(Effort, &str); 5] = [
        (Effort::Low, "low"),
        (Effort::Medium, "medium"),
        (Effort::High, "high"),
        (Effort::Xhigh, "xhigh"),
        (Effort::Max, "max"),
    ];

    #[test]
    fn a_claude_code_step_runs_print_mode_with_its_session_id_model_effort_then_the_prompt_after_two_dashes()
     {
        for (effort, name) in EFFORTS {
            let step = step(StepSource::ClaudeCode, effort, Permissions::Default);

            let args = claude_step_args("the-id", &step, "Do it.");

            assert_eq!(
                args,
                [
                    "-p",
                    "--output-format",
                    "stream-json",
                    "--verbose",
                    "--session-id",
                    "the-id",
                    "--model",
                    "some-model",
                    "--effort",
                    name,
                    "--",
                    "Do it."
                ]
            );
        }
    }

    #[test]
    fn claude_code_permissions_are_a_permission_mode_only_when_the_template_grants_something() {
        for (permissions, flag) in [
            (Permissions::Default, None),
            (Permissions::Edits, Some("acceptEdits")),
            (Permissions::All, Some("bypassPermissions")),
        ] {
            let step = step(StepSource::ClaudeCode, Effort::High, permissions);

            let args = claude_step_args("id", &step, "p");

            let at = args.iter().position(|arg| arg == "--permission-mode");
            match flag {
                None => assert_eq!(at, None, "{args:?}"),
                Some(mode) => {
                    let at = at.unwrap_or_else(|| panic!("no flag in {args:?}"));
                    assert_eq!(args[at + 1], mode);
                    // After the effort, before the separator and the prompt.
                    assert_eq!(args[at - 2], "--effort");
                    assert_eq!(args[at + 2], "--");
                }
            }
        }
    }

    #[test]
    fn an_oh_my_pi_step_runs_print_mode_json_with_its_model_thinking_then_the_prompt_after_two_dashes()
     {
        for (effort, name) in EFFORTS {
            let step = step(StepSource::Omp, effort, Permissions::Default);

            let args = omp_step_args(&step, "Do it.");

            assert_eq!(
                args,
                [
                    "-p",
                    "--mode",
                    "json",
                    "--model",
                    "some-model",
                    "--thinking",
                    name,
                    "--",
                    "Do it."
                ]
            );
        }
    }

    #[test]
    fn oh_my_pi_permissions_are_an_approval_mode_only_when_the_template_grants_something() {
        for (permissions, mode) in [
            (Permissions::Default, None),
            (Permissions::Edits, Some("write")),
            (Permissions::All, Some("yolo")),
        ] {
            let step = step(StepSource::Omp, Effort::Low, permissions);

            let args = omp_step_args(&step, "p");

            let at = args.iter().position(|arg| arg == "--approval-mode");
            match mode {
                None => assert_eq!(at, None, "{args:?}"),
                Some(mode) => {
                    let at = at.unwrap_or_else(|| panic!("no flag in {args:?}"));
                    assert_eq!(args[at + 1], mode);
                    assert_eq!(args[at - 2], "--thinking");
                    assert_eq!(args[at + 2], "--");
                }
            }
        }
    }

    #[test]
    fn a_claude_code_resume_continues_the_session_with_the_same_model_effort_and_the_comment_after_two_dashes()
     {
        for (effort, name) in EFFORTS {
            let step = step(StepSource::ClaudeCode, effort, Permissions::Default);

            let args = claude_resume_args("the-id", &step, "Fix the title.");

            assert_eq!(
                args,
                [
                    "-p",
                    "--output-format",
                    "stream-json",
                    "--verbose",
                    "--resume",
                    "the-id",
                    "--model",
                    "some-model",
                    "--effort",
                    name,
                    "--",
                    "Fix the title."
                ]
            );
        }
    }

    #[test]
    fn an_oh_my_pi_resume_continues_the_session_with_the_same_model_thinking_and_the_comment_after_two_dashes()
     {
        for (effort, name) in EFFORTS {
            let step = step(StepSource::Omp, effort, Permissions::Default);

            let args = omp_resume_args("the-id", &step, "Fix the title.");

            assert_eq!(
                args,
                [
                    "-p",
                    "--mode",
                    "json",
                    "--resume=the-id",
                    "--model",
                    "some-model",
                    "--thinking",
                    name,
                    "--",
                    "Fix the title."
                ]
            );
        }
    }

    #[test]
    fn a_resume_keeps_the_permission_flag_of_the_first_run() {
        for (permissions, claude_mode, omp_mode) in [
            (Permissions::Default, None, None),
            (Permissions::Edits, Some("acceptEdits"), Some("write")),
            (Permissions::All, Some("bypassPermissions"), Some("yolo")),
        ] {
            let claude_step = step(StepSource::ClaudeCode, Effort::High, permissions);
            let omp_step = step(StepSource::Omp, Effort::High, permissions);

            let claude = claude_resume_args("id", &claude_step, "c");
            let omp = omp_resume_args("id", &omp_step, "c");

            for (args, flag, value, before) in [
                (claude, "--permission-mode", claude_mode, "--effort"),
                (omp, "--approval-mode", omp_mode, "--thinking"),
            ] {
                let at = args.iter().position(|arg| arg == flag);
                match value {
                    None => assert_eq!(at, None, "{args:?}"),
                    Some(value) => {
                        let at = at.unwrap_or_else(|| panic!("no flag in {args:?}"));
                        assert_eq!(args[at + 1], value);
                        assert_eq!(args[at - 2], before);
                        assert_eq!(args[at + 2], "--");
                    }
                }
            }
        }
    }

    #[test]
    fn a_comment_is_the_last_argument_of_a_resume_whatever_it_looks_like() {
        for comment in [
            "-starts with a dash",
            "--model=other",
            "--resume=x",
            "--",
            "@file.md",
            "two\nlines",
        ] {
            for permissions in [Permissions::Default, Permissions::All] {
                let claude = claude_resume_args(
                    "id",
                    &step(StepSource::ClaudeCode, Effort::Low, permissions),
                    comment,
                );
                let omp = omp_resume_args(
                    "id",
                    &step(StepSource::Omp, Effort::Low, permissions),
                    comment,
                );

                for args in [claude, omp] {
                    assert_eq!(args.last().map(String::as_str), Some(comment));
                    assert_eq!(args[args.len() - 2], "--");
                    assert_eq!(args.iter().filter(|arg| *arg == "--").count(), {
                        if comment == "--" { 2 } else { 1 }
                    });
                }
            }
        }
    }

    #[test]
    fn a_prompt_is_the_last_argument_whatever_it_looks_like() {
        let prompts = [
            "-starts with a dash",
            "--model=other",
            "--",
            "@file.md",
            "two\nlines",
            "",
        ];
        for prompt in prompts {
            for permissions in [Permissions::Default, Permissions::All] {
                let claude = claude_step_args(
                    "id",
                    &step(StepSource::ClaudeCode, Effort::Low, permissions),
                    prompt,
                );
                let omp = omp_step_args(&step(StepSource::Omp, Effort::Low, permissions), prompt);

                for args in [claude, omp] {
                    assert_eq!(args.last().map(String::as_str), Some(prompt));
                    assert_eq!(args[args.len() - 2], "--");
                    // The separator appears once before the prompt: nothing
                    // built from the step sits after it.
                    assert_eq!(args.iter().filter(|arg| *arg == "--").count(), {
                        if prompt == "--" { 2 } else { 1 }
                    });
                }
            }
        }
    }

    #[test]
    fn a_new_interactive_claude_code_step_has_no_print_flags_and_ends_with_the_prompt_after_two_dashes()
     {
        for (effort, name) in EFFORTS {
            for (permissions, mode) in [
                (Permissions::Default, None),
                (Permissions::Edits, Some("acceptEdits")),
                (Permissions::All, Some("bypassPermissions")),
            ] {
                let step = step(StepSource::ClaudeCode, effort, permissions);

                let args = claude_interactive_step_args("the-id", &step, "Do it.");

                let mut expected = vec![
                    "--session-id",
                    "the-id",
                    "--model",
                    "some-model",
                    "--effort",
                    name,
                ];
                if let Some(mode) = mode {
                    expected.extend(["--permission-mode", mode]);
                }
                expected.extend(["--", "Do it."]);
                assert_eq!(args, expected);
            }
        }
    }

    #[test]
    fn a_new_interactive_oh_my_pi_step_passes_model_thinking_and_approval_mode_then_the_prompt() {
        for (effort, name) in EFFORTS {
            for (permissions, mode) in [
                (Permissions::Default, None),
                (Permissions::Edits, Some("write")),
                (Permissions::All, Some("yolo")),
            ] {
                let step = step(StepSource::Omp, effort, permissions);

                let args = omp_interactive_step_args(&step, "Do it.");

                let mut expected = vec!["--model", "some-model", "--thinking", name];
                if let Some(mode) = mode {
                    expected.extend(["--approval-mode", mode]);
                }
                expected.extend(["--", "Do it."]);
                assert_eq!(args, expected);
            }
        }
    }

    #[test]
    fn resuming_an_interactive_step_passes_the_same_flags_but_no_prompt_and_no_separator() {
        for (effort, name) in EFFORTS {
            for (permissions, claude_mode, omp_mode) in [
                (Permissions::Default, None, None),
                (Permissions::Edits, Some("acceptEdits"), Some("write")),
                (Permissions::All, Some("bypassPermissions"), Some("yolo")),
            ] {
                let claude = claude_interactive_resume_args(
                    "the-id",
                    &step(StepSource::ClaudeCode, effort, permissions),
                );
                let omp = omp_interactive_resume_args(
                    "the-id",
                    &step(StepSource::Omp, effort, permissions),
                );

                let mut expected = vec!["--resume", "the-id", "--model", "some-model"];
                expected.extend(["--effort", name]);
                if let Some(mode) = claude_mode {
                    expected.extend(["--permission-mode", mode]);
                }
                assert_eq!(claude, expected);

                let mut expected = vec!["--resume=the-id", "--model", "some-model"];
                expected.extend(["--thinking", name]);
                if let Some(mode) = omp_mode {
                    expected.extend(["--approval-mode", mode]);
                }
                assert_eq!(omp, expected);
            }
        }
    }

    #[test]
    fn an_interactive_prompt_is_the_last_argument_whatever_it_looks_like() {
        for prompt in [
            "-starts with a dash",
            "--model=other",
            "--",
            "@file.md",
            "two\nlines",
        ] {
            for permissions in [Permissions::Default, Permissions::All] {
                let claude = claude_interactive_step_args(
                    "id",
                    &step(StepSource::ClaudeCode, Effort::Low, permissions),
                    prompt,
                );
                let omp = omp_interactive_step_args(
                    &step(StepSource::Omp, Effort::Low, permissions),
                    prompt,
                );

                for args in [claude, omp] {
                    assert_eq!(args.last().map(String::as_str), Some(prompt));
                    assert_eq!(args[args.len() - 2], "--");
                    assert_eq!(args.iter().filter(|arg| *arg == "--").count(), {
                        if prompt == "--" { 2 } else { 1 }
                    });
                }
            }
        }
    }

    #[test]
    fn the_session_id_is_read_from_the_first_line_when_it_is_a_session_line() {
        let line =
            br#"{"type":"session","version":3,"id":"01a0d931-8e47","timestamp":"t","cwd":"/w"}"#;
        assert_eq!(parse_session_line(line), Some("01a0d931-8e47".to_string()));
        assert_eq!(
            parse_session_line(b"{\"type\":\"session\",\"id\":\"x\"}\n"),
            Some("x".to_string())
        );
    }

    #[test]
    fn a_first_line_that_is_not_a_session_line_gives_no_session_id() {
        for line in [
            &b""[..],
            b"not json",
            b"{\"type\":\"agent_start\"}",
            b"{\"type\":\"session\"}",
            b"{\"type\":\"session\",\"id\":\"\"}",
            b"{\"type\":\"session\",\"id\":7}",
            b"{\"id\":\"x\"}",
            b"[\"session\"]",
        ] {
            assert_eq!(
                parse_session_line(line),
                None,
                "{:?}",
                String::from_utf8_lossy(line)
            );
        }
    }

    #[test]
    fn an_opencode_step_runs_standalone_on_its_session_with_json_output_and_its_model_and_effort_as_the_variant()
     {
        for (effort, name) in EFFORTS {
            let step = step(StepSource::OpenCode, effort, Permissions::Default);

            let args = opencode_run_args("ses_abc", &step);

            assert_eq!(
                args,
                [
                    "run".to_string(),
                    "--standalone".to_string(),
                    "--session".to_string(),
                    "ses_abc".to_string(),
                    "--format".to_string(),
                    "json".to_string(),
                    "--model".to_string(),
                    format!("some-model#{name}"),
                ]
            );
        }
    }

    #[test]
    fn an_opencode_step_is_auto_approved_only_when_the_template_grants_all() {
        for (permissions, auto) in [(Permissions::Default, false), (Permissions::All, true)] {
            let step = step(StepSource::OpenCode, Effort::High, permissions);

            let args = opencode_run_args("ses_abc", &step);

            assert_eq!(args.iter().any(|arg| arg == "--auto"), auto, "{args:?}");
            if auto {
                assert_eq!(args.last().map(String::as_str), Some("--auto"));
            }
        }
    }

    #[test]
    fn an_opencode_command_line_has_no_separator_and_no_prompt_the_prompt_is_on_stdin() {
        let mut step = step(StepSource::OpenCode, Effort::Low, Permissions::All);
        step.prompt = "-starts with a dash".to_string();

        let args = opencode_run_args("ses_abc", &step);

        assert!(!args.iter().any(|arg| arg == "--"), "{args:?}");
        assert!(
            !args.iter().any(|arg| arg.contains("dash")),
            "no message argument: {args:?}"
        );
    }

    #[test]
    fn a_new_interactive_opencode_step_is_mini_with_the_prompt_attached_to_its_flag() {
        for (effort, name) in EFFORTS {
            let step = step(StepSource::OpenCode, effort, Permissions::Default);

            let args = opencode_interactive_step_args("ses_abc", &step, "Talk it over.");

            assert_eq!(
                args,
                [
                    "mini".to_string(),
                    "--standalone".to_string(),
                    "--session".to_string(),
                    "ses_abc".to_string(),
                    "--model".to_string(),
                    format!("some-model#{name}"),
                    "--prompt=Talk it over.".to_string(),
                ]
            );
        }
    }

    #[test]
    fn a_prompt_that_starts_with_a_dash_stays_inside_the_one_prompt_argument() {
        let step = step(StepSource::OpenCode, Effort::Low, Permissions::Default);

        let args = opencode_interactive_step_args("ses_abc", &step, "--model=bogus\nsecond line");

        assert_eq!(
            args.last().map(String::as_str),
            Some("--prompt=--model=bogus\nsecond line")
        );
        assert_eq!(args.len(), 7, "{args:?}");
        assert!(!args.iter().any(|arg| arg == "--"), "{args:?}");
    }

    #[test]
    fn resuming_an_interactive_opencode_step_is_mini_on_its_session_with_no_prompt_and_no_auto() {
        for permissions in [Permissions::Default, Permissions::All] {
            let step = step(StepSource::OpenCode, Effort::High, permissions);

            let args = opencode_interactive_resume_args("ses_abc", &step);

            assert_eq!(
                args,
                [
                    "mini".to_string(),
                    "--standalone".to_string(),
                    "--session".to_string(),
                    "ses_abc".to_string(),
                    "--model".to_string(),
                    "some-model#high".to_string(),
                ]
            );
        }
    }

    #[test]
    fn a_new_interactive_opencode_step_is_never_auto_approved() {
        let step = step(StepSource::OpenCode, Effort::High, Permissions::All);

        let args = opencode_interactive_step_args("ses_abc", &step, "p");

        assert!(!args.iter().any(|arg| arg == "--auto"), "{args:?}");
    }

    #[test]
    fn an_error_line_gives_its_message_whatever_else_it_carries() {
        let line = br#"{"type":"error","sessionID":"ses_a","error":{"type":"provider.no-route","message":"Variant unavailable for p/m: high","data":{"x":1}},"extra":[1,2]}"#;

        assert_eq!(
            opencode_error_message(line).as_deref(),
            Some("Variant unavailable for p/m: high")
        );
    }

    #[test]
    fn a_line_that_is_not_an_error_with_a_text_message_gives_no_message() {
        for line in [
            "",
            "not json",
            r#"{"type":"text","error":{"message":"not an error line"}}"#,
            r#"{"type":"error"}"#,
            r#"{"type":"error","error":{"type":"x"}}"#,
            r#"{"type":"error","error":{"message":7}}"#,
            r#"{"type":"error","error":{"message":"   "}}"#,
            r#"{"type":"error","error":"plain"}"#,
            r#"["error"]"#,
        ] {
            assert_eq!(opencode_error_message(line.as_bytes()), None, "{line}");
        }
    }

    #[test]
    fn only_a_message_that_starts_with_variant_unavailable_for_asks_for_the_fallback() {
        assert!(is_variant_unavailable("Variant unavailable for p/m: ultra"));
        for message in [
            "",
            "Variant unavailable",
            "variant unavailable for p/m: ultra",
            "opencode: Variant unavailable for p/m: ultra",
            "Unknown variant ultra for p/m",
            " Variant unavailable for p/m: ultra",
        ] {
            assert!(!is_variant_unavailable(message), "{message:?}");
        }
    }

    #[test]
    fn the_fallback_command_line_is_the_failed_runs_without_the_variant() {
        for (effort, name) in EFFORTS {
            for permissions in [Permissions::Default, Permissions::All] {
                let step = step(StepSource::OpenCode, effort, permissions);
                let failed = opencode_run_args("ses_abc", &step);

                let fallback = opencode_fallback_args("ses_abc", &step);

                let without: Vec<String> = failed
                    .iter()
                    .map(|arg| {
                        arg.strip_suffix(&format!("#{name}"))
                            .unwrap_or(arg)
                            .to_string()
                    })
                    .collect();
                assert_ne!(fallback, failed);
                assert_eq!(fallback, without);
                assert!(
                    !fallback.iter().any(|arg| arg.contains('#')),
                    "{fallback:?}"
                );
            }
        }
    }

    #[test]
    fn the_step_warning_of_a_fallback_names_the_effort_and_the_model() {
        let step = step(StepSource::OpenCode, Effort::Xhigh, Permissions::Default);

        assert_eq!(
            variant_warning(&step),
            "effort \"xhigh\" is not a variant of some-model: ran with OpenCode's default"
        );
    }

    fn copilot_step(permissions: Permissions) -> Step {
        let mut step = step(StepSource::Copilot, Effort::High, permissions);
        step.model = "gpt 5 \"x\"".to_string();
        step
    }

    #[test]
    fn a_copilot_step_runs_non_interactive_on_its_session_with_json_output_and_no_trust_flag() {
        let args = copilot_step_args("the-id", &copilot_step(Permissions::Default), "Do it.");

        assert_eq!(
            args,
            [
                "--prompt=Do it.",
                "--session-id",
                "the-id",
                "--model",
                "gpt 5 \"x\"",
                "--reasoning-effort",
                "high",
                "--no-ask-user",
                "--no-color",
                "--output-format",
                "json",
            ]
        );
    }

    #[test]
    fn no_copilot_run_passes_trust_folder_which_the_cli_refuses_with_a_session() {
        let step = copilot_step(Permissions::All);

        for args in [
            copilot_step_args("id", &step, "p"),
            copilot_resume_args("id", &step, "c"),
            copilot_fallback_args("id", &step, "p"),
            copilot_resume_fallback_args("id", &step, "c"),
        ] {
            assert!(!args.iter().any(|a| a == "--trust-folder"), "{args:?}");
        }
    }

    #[test]
    fn copilot_permissions_map_to_no_flag_write_or_allow_all_in_every_mode() {
        for (permissions, flags) in [
            (Permissions::Default, vec![]),
            (Permissions::Edits, vec!["--allow-tool=write"]),
            (Permissions::All, vec!["--allow-all"]),
        ] {
            let step = copilot_step(permissions);
            for args in [
                copilot_step_args("id", &step, "p"),
                copilot_resume_args("id", &step, "c"),
                copilot_fallback_args("id", &step, "p"),
                copilot_interactive_step_args("id", &step, "p"),
                copilot_interactive_resume_args("id", &step),
            ] {
                assert!(args.ends_with(&flags.iter().map(|f| f.to_string()).collect::<Vec<_>>()));
                let permission_args = args.iter().filter(|a| a.starts_with("--allow")).count();
                assert_eq!(permission_args, flags.len(), "{args:?}");
            }
        }
    }

    #[test]
    fn a_copilot_prompt_starting_with_dashes_stays_one_prompt_argument() {
        let step = copilot_step(Permissions::Default);

        let args = copilot_step_args("id", &step, "--model=bogus\nsecond \"line\"");

        assert_eq!(args[0], "--prompt=--model=bogus\nsecond \"line\"");
        assert_eq!(args.iter().filter(|a| *a == "--model").count(), 1);
        let args = copilot_interactive_step_args("id", &step, "--model=bogus");
        assert_eq!(&args[..2], ["-i", "--model=bogus"]);
    }

    #[test]
    fn a_refused_gate_resumes_the_session_with_the_comment_and_the_same_settings() {
        let step = copilot_step(Permissions::Edits);

        let args = copilot_resume_args("the-id", &step, "Fix it");

        let mut expected = copilot_step_args("the-id", &step, "Fix it");
        expected.splice(
            0..3,
            ["--prompt=Fix it".to_string(), "--resume=the-id".to_string()],
        );
        assert_eq!(args, expected);
        assert!(!args.iter().any(|a| a == "--session-id"));
    }

    #[test]
    fn the_copilot_fallback_is_the_run_without_the_reasoning_effort() {
        for (effort, name) in EFFORTS {
            let step = step(StepSource::Copilot, effort, Permissions::All);
            let failed = copilot_step_args("id", &step, "p");

            let fallback = copilot_fallback_args("id", &step, "p");

            let position = failed
                .iter()
                .position(|a| a == "--reasoning-effort")
                .unwrap();
            assert_eq!(failed[position + 1], name);
            let mut without = failed.clone();
            without.drain(position..position + 2);
            assert_eq!(fallback, without);
        }
    }

    #[test]
    fn an_interactive_copilot_step_sends_its_prompt_and_a_resume_sends_none() {
        let step = copilot_step(Permissions::Default);

        assert_eq!(
            copilot_interactive_step_args("id", &step, "Talk."),
            [
                "-i",
                "Talk.",
                "--session-id",
                "id",
                "--model",
                "gpt 5 \"x\"",
                "--reasoning-effort",
                "high"
            ]
        );
        assert_eq!(
            copilot_interactive_resume_args("id", &step),
            [
                "--session-id",
                "id",
                "--model",
                "gpt 5 \"x\"",
                "--reasoning-effort",
                "high"
            ]
        );
    }

    #[test]
    fn a_copilot_stderr_line_gives_its_message_without_the_error_prefix() {
        for (line, message) in [
            (
                "Error: Model \"auto\" is not available.\n",
                "Model \"auto\" is not available.",
            ),
            ("Error:   spaced\r\n", "spaced"),
            ("no prefix", "no prefix"),
            ("  Error: indented  ", "indented"),
            ("error: lower case stays", "error: lower case stays"),
        ] {
            assert_eq!(
                copilot_stderr_message(line.as_bytes()).as_deref(),
                Some(message),
                "{line:?}"
            );
        }
    }

    #[test]
    fn a_blank_copilot_stderr_line_gives_no_message() {
        for line in ["", "\n", "  \r\n", "Error:", "Error: \n"] {
            assert_eq!(copilot_stderr_message(line.as_bytes()), None, "{line:?}");
        }
    }

    #[test]
    fn only_an_unsupported_reasoning_effort_message_asks_for_the_copilot_fallback() {
        assert!(is_copilot_effort_unsupported(
            "Model gpt-4.1 does not support reasoning effort"
        ));
        assert!(is_copilot_effort_unsupported(
            "Reasoning effort 'max' is not supported by model x"
        ));
        assert!(is_copilot_effort_unsupported(
            "Model \"auto\" does not support reasoning effort configuration (requested: \"low\")."
        ));
        for message in ["", "Rate limit exceeded", "Model not found", "effort"] {
            assert!(!is_copilot_effort_unsupported(message), "{message:?}");
        }
    }
}
