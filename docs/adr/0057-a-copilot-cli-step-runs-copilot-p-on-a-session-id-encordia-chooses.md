# A Copilot CLI step runs `copilot --prompt=` on a session id encordia chooses

Milestone 12c makes Copilot CLI a Source a Workflow step can run on, after 12a (observation, [ADR 0054](0054-copilot-cli-is-read-from-its-events-jsonl-never-from-session-store-db-copilot-chat-in-vs-code-is-excluded.md)) and 12b (Terminal, [ADR 0056](0056-a-copilot-cli-terminal-runs-copilot-session-id-on-a-session-id-encordia-chooses-and-follows-only-that-session.md)). Copilot CLI has a non-interactive mode, a `--session-id` flag that gives a new session the id the caller chose, and a `--resume=<id>` flag. Its deliverable, Step diff and Step cost are read from the session's `events.jsonl` through the 12a adapter, so the engine only has to launch it and read how it failed.

## Decision

- An autonomous step runs `copilot --prompt=<prompt> --session-id <uuid> --model <model> --reasoning-effort <effort> --no-ask-user --no-color --output-format json [permissions]` in the unit's directory, one argument per flag and per value, never through a shell, nothing on stdin (`args::copilot_step_args`).
- encordia never passes `--trust-folder`: the folder's configuration is not trusted for the step.
- The session id is a UUID v4 chosen by encordia for every new session (first run, Retry, Resume of a killed step, each item). The step is linked to its session from that id before the process starts. A Conflict resolution keeps the item's session (ADR 0028).
- Permissions: `default` passes no flag, `edits` passes `--allow-tool=write`, `all` passes `--allow-all`. The three are accepted for autonomous and interactive steps.
- A refused gate resumes the same session: `copilot --resume=<id> --prompt=<comment>` with the same model, effort, non-interactive flags and Permissions (`args::copilot_resume_args`). [ADR 0056](0056-a-copilot-cli-terminal-runs-copilot-session-id-on-a-session-id-encordia-chooses-and-follows-only-that-session.md)'s "never `--resume`" does not apply here: `--resume` takes a prefix or a name, but the id passed is the exact UUID encordia chose, never a prefix or a name; the manual ticket #543 is to confirm it on a real Copilot CLI.
- An Effort Copilot CLI refuses follows the [ADR 0027](0027-an-effort-opencode-does-not-know-falls-back-to-the-models-default-configuration-with-a-step-warning.md) rule: when a run exits non-zero and the last line of its stderr (without its `Error: ` prefix) says the reasoning effort is not supported (`args::is_copilot_effort_unsupported`), encordia runs the unit once more on the same session without `--reasoning-effort` and writes a Step warning. Any other failure fails the step, with that line as its reason (`copilot: <message>`), else the exit status. Copilot CLI writes its failure as one `Error: <message>` line on stderr and no error event on stdout (checked by hand with 1.0.120: `Model "auto" does not support reasoning effort configuration (requested: "low").`), so only its stderr is read, line by line, lines over 64 KiB skipped; stdout is still drained.
- An interactive step opens its Terminal on `copilot -i <prompt> --session-id <uuid> --model ... --reasoning-effort ...`; a Takeover and Reopen terminal run `copilot --session-id <id>` on the exact id (the 12b rule of [ADR 0056](0056-a-copilot-cli-terminal-runs-copilot-session-id-on-a-session-id-encordia-chooses-and-follows-only-that-session.md), never `--resume`) with the step's model, effort and Permissions and no prompt.
- `model` is free text (`auto` accepted), `effort` stays required.

## Considered Options

- Prompt on stdin or as an argument: an argument (chosen), as `--prompt=<text>`, never `-p <text>`, so a prompt or a comment that starts with `-` is never read as a flag.
- Session id read afterwards or chosen by encordia: chosen by encordia, so that the step is linked to its own session before the process starts, even when several sessions run in one project.
- `--trust-folder` or not: not passed. It would trust the folder's configuration on an autonomous run, which has nobody to answer Copilot CLI's folder trust prompt, but Copilot CLI 1.0.120 refuses it with `--session-id` and `--resume` (`error: the argument '--session-id <id>' cannot be used with '--trust-folder'`, exit 1), and an untrusted folder does not block a prompt-mode run (checked by hand).
- `--allow-all-tools` alone or `--allow-all`: `--allow-all`, which also allows the paths and URLs a step that runs commands needs.
- `edits` refused (as for OpenCode) or mapped: `--allow-tool=write`, the narrowest flag that lets a step write files.

## Consequences

- No piped stdin for Copilot CLI.
- An autonomous `default` step can neither write a file nor run a shell command, and an autonomous `edits` step cannot run a shell command, since nobody can approve them.
- The folder's own configuration (hooks, MCP servers) is not trusted during an autonomous step (Copilot CLI's own folder trust applies).
- The failure reason and the effort fallback depend on Copilot CLI's last stderr line and its wording: if they change, the effort fallback is not made and the step fails with that line, or the exit status.
- `effort: max` is passed as is; if Copilot CLI refuses it, the fallback applies like for any other Effort.
- The Step warning (ADR 0027) is reused as is.
