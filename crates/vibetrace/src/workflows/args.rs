//! The command lines of the autonomous steps, one pure builder per Source
//! (spec #97, ADR 0008), like the Terminal's launch arguments: every value
//! is its own argument and the prompt is always the last one, after `--`,
//! so a prompt that starts with `-` is never read as a flag. Both Sources
//! honour `--` (checked on oh-my-pi 18.4: a prompt starting with `-` or
//! `--model=…` reaches the session as text, where without `--` it is an
//! "unknown flag" error).
//!
//! Permissions (`default` passes no flag). Checked on oh-my-pi 18.4: under
//! `--approval-mode write` a `bash` tool call of a non-interactive run is
//! not approved: the tool answers "requires approval but no interactive UI
//! available" and the run goes on without the command, so a step that must
//! run commands needs `permissions: all`.

use vibetrace_core::workflow::{Effort, Permissions, Step};

/// The level as both Sources spell it (`--effort`, `--thinking`).
fn effort_name(effort: Effort) -> &'static str {
    match effort {
        Effort::Low => "low",
        Effort::Medium => "medium",
        Effort::High => "high",
        Effort::Xhigh => "xhigh",
        Effort::Max => "max",
    }
}

/// Claude Code's arguments for a new step session: print mode with
/// streamed JSON (`--verbose` is required with it), the session id
/// vibetrace chose, the step's model and effort, the permission flag its
/// `permissions` ask for, then the prompt.
pub fn claude_step_args(session_id: &str, step: &Step, prompt: &str) -> Vec<String> {
    let mut args: Vec<String> = [
        "-p",
        "--output-format",
        "stream-json",
        "--verbose",
        "--session-id",
        session_id,
        "--model",
        &step.model,
        "--effort",
        effort_name(step.effort),
    ]
    .iter()
    .map(|arg| arg.to_string())
    .collect();
    match step.permissions {
        Permissions::Default => {}
        Permissions::Edits => args.extend(["--permission-mode", "acceptEdits"].map(String::from)),
        Permissions::All => {
            args.extend(["--permission-mode", "bypassPermissions"].map(String::from));
        }
    }
    args.extend(["--".to_string(), prompt.to_string()]);
    args
}

/// oh-my-pi's arguments for a new step session: print mode with JSON
/// output (its first line names the session: [`parse_session_line`]), the
/// step's model and thinking level, the approval mode its `permissions`
/// ask for, then the prompt. oh-my-pi has no flag for a session id.
pub fn omp_step_args(step: &Step, prompt: &str) -> Vec<String> {
    let mut args: Vec<String> = [
        "-p",
        "--mode",
        "json",
        "--model",
        &step.model,
        "--thinking",
        effort_name(step.effort),
    ]
    .iter()
    .map(|arg| arg.to_string())
    .collect();
    match step.permissions {
        Permissions::Default => {}
        Permissions::Edits => args.extend(["--approval-mode", "write"].map(String::from)),
        Permissions::All => args.extend(["--approval-mode", "yolo"].map(String::from)),
    }
    args.extend(["--".to_string(), prompt.to_string()]);
    args
}

/// Claude Code's arguments to resume the session of a step whose gate was
/// refused: the same print mode, model, effort and permission flag as the
/// first run, the comment as the prompt.
pub fn claude_resume_args(session_id: &str, step: &Step, comment: &str) -> Vec<String> {
    let mut args: Vec<String> = [
        "-p",
        "--output-format",
        "stream-json",
        "--verbose",
        "--resume",
        session_id,
        "--model",
        &step.model,
        "--effort",
        effort_name(step.effort),
    ]
    .iter()
    .map(|arg| arg.to_string())
    .collect();
    match step.permissions {
        Permissions::Default => {}
        Permissions::Edits => args.extend(["--permission-mode", "acceptEdits"].map(String::from)),
        Permissions::All => {
            args.extend(["--permission-mode", "bypassPermissions"].map(String::from));
        }
    }
    args.extend(["--".to_string(), comment.to_string()]);
    args
}

/// oh-my-pi's arguments to resume the session of a step whose gate was
/// refused: the same JSON print mode, model, thinking level and approval
/// mode as the first run, the comment as the prompt. The session id is
/// attached to the flag (`--resume=<id>`): it is an optional-value flag.
pub fn omp_resume_args(session_id: &str, step: &Step, comment: &str) -> Vec<String> {
    let mut args: Vec<String> = [
        "-p",
        "--mode",
        "json",
        &format!("--resume={session_id}"),
        "--model",
        &step.model,
        "--thinking",
        effort_name(step.effort),
    ]
    .iter()
    .map(|arg| arg.to_string())
    .collect();
    match step.permissions {
        Permissions::Default => {}
        Permissions::Edits => args.extend(["--approval-mode", "write"].map(String::from)),
        Permissions::All => args.extend(["--approval-mode", "yolo"].map(String::from)),
    }
    args.extend(["--".to_string(), comment.to_string()]);
    args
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

#[cfg(test)]
mod tests {
    use vibetrace_core::workflow::{Effort, Permissions, Step, StepSource};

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
            prompt: "unused: the prompt is an argument".to_string(),
            deliverable: None,
            permissions,
            deliverables_from: Vec::new(),
        }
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
}
