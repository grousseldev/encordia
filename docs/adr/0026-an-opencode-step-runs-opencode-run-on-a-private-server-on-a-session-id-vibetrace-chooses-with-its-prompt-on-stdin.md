# An OpenCode step runs `opencode run` on a private server, on a session id vibetrace chooses, with its prompt on stdin

OpenCode becomes the third Source of a workflow step (milestone 9c, spec #270). It does not fit the way the engine drives the other two: `opencode run` alters a prompt given as an argument (it records it between literal quotes, and doubles it after `--`) and only a prompt read on stdin is recorded as written; by default an OpenCode client talks to the user's shared server, so killing the client does not stop the session's turn; and its permissions are poorer (`run --auto` approves everything not explicitly denied, `mini` has no `--auto`, nothing matches the template's `edits`). This ADR supplements [ADR 0008](0008-workflows-run-inside-serve-autonomous-steps-in-the-sources-non-interactive-mode.md) on how an autonomous step runs, and [ADR 0025](0025-an-opencode-terminal-runs-opencode-mini-on-a-private-server-on-a-session-id-vibetrace-chooses-and-follows-only-that-session.md) on the session id and the private server.

## Decision

- Autonomous step: `opencode run --standalone --session <chosen id> --format json --model <provider/model>#<effort> [--auto]`, each value its own argument (no shell, no `--`, no message argument), from `serve`'s `PATH` at each launch, in the Workflow's directory (or the item's worktree). The prompt, and the comment of a refused gate, are written on the process's stdin from a helper thread, which then closes it. `permissions: all` gives `--auto`, `default` gives nothing, `edits` is refused by the template's validation.
- Interactive step, Takeover, Reopen terminal: `opencode mini --standalone --session <id> --model <provider/model>#<effort> [--prompt=<prompt>]`; an interactive OpenCode step takes `permissions: default` only.
- `model` is validated as `provider/model` (a non-empty provider, a `/`, a non-empty model, no `#`): the model variant comes from `effort` only.
- The session id is created by vibetrace, with the rule of ADR 0025 (one function shared by the Terminals and the engine), before the step starts: a new session (first run, Retry, a Resume that runs a killed step again, each item) gets a new id, a refused gate continues the step's current one.
- The failure reason comes from OpenCode's JSON `error` line: the last stdout line that reads as `{"type":"error", …, "error": {"type": …, "message": …}}` (read tolerantly) gives `opencode: <message>` on one line when the process exits non-zero; without such a line the reason is the exit status's, as for the other Sources.
- `PWD` is given to the step processes of every Source (the directory they run in), as ADR 0025 gives it to the Terminals.
- A `/new` in a step Terminal is not followed.

## Considered Options

- Prompt as an argument, or after `--` (rejected: recorded between quotes, or doubled) against stdin (chosen).
- The shared OpenCode server (rejected: killing the client does not stop the session) against `--standalone` (chosen).
- The session id read from stdout against an id vibetrace chooses (chosen, as in 9b).
- `edits` mapped to `--auto` (too many rights) or ignored (too few) against refused (chosen).
- OpenCode's main TUI (no `--model`) against `mini` (chosen).
- Following `/new` by guessing the recent session (rejected, as in 9b).

## Consequences

- The engine opens a piped stdin for OpenCode, and only for it.
- OpenCode's permissions are poorer than the other Sources', and an OpenCode template can fail validation where a Claude Code one passes.
- Several private servers write to the same database, an accepted risk.
- The failure reason depends on OpenCode's JSON format, read tolerantly: a change shows as the exit-status reason, never as a hidden failure.
- A clean exit never reads the error line, so a child that keeps the output open after the client exited holds nothing up; after a failure the engine waits at most 2 s for the output to end.
- The private server of `run --standalone` is a child of the client in its own process group (`opencode serve --stdio`), out of reach of the `SIGTERM` sent to the step's group, as ADR 0025 found for `mini`. The manual check (OpenCode 2.0.28, a turn running `sleep 90`) showed Stop, Cancel and `serve`'s shutdown leave no `opencode` process of the step, its server and its tool command included, and no new message in the session; so did a `SIGKILL` of the client alone, the server exiting with the client's stdin. The engine needs no signal of its own for it.
