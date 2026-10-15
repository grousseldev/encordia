# Workflows run inside serve, autonomous steps in the Sources' non-interactive mode

vibetrace runs a workflow inside `serve`, which already owns the terminals, the Archive's single writer and the live events: the user launches and follows it from the interface, and gates are answered there. An autonomous step runs its Source in non-interactive mode (`claude -p --output-format stream-json --session-id <uuid>`, `omp -p --mode json`): the step ends when the process exits (non-zero exit means failure), and its deliverable is read, like an interactive step's, from the last reply of the session's main agent in the Archive. ADR 0004 rejected non-interactive mode behind a vibetrace chat interface; here vibetrace re-implements no interface, it only starts the process, waits for it and reads the session. The user can watch the step through the session's live agent graph, and take it over in a terminal.

## Considered Options

- A CLI command running workflows on its own, next to `serve`: dropped. Interactive steps would run in the user's terminal and end when the process exits (unlike the "step done" action of the interface), two of them could not run in parallel, and the CLI would have to index and write the Archive while `serve` writes it too. A later CLI can be a client of `serve`'s API.
- Run autonomous steps in a terminal too: vibetrace cannot tell when an interactive Source has finished.

## Consequences

- A template can grant a step `permissions: all` (Claude Code's `bypassPermissions`, oh-my-pi's `yolo`): the right to run commands without asking comes from the repository, not from vibetrace, so a team must review its templates like code. Without the field, vibetrace passes no permission flag and the Source's own settings apply.
- Stopping `serve` kills the processes of running steps, as it kills terminals; their workflows become stopped.

Supplemented by [ADR 0026](0026-an-opencode-step-runs-opencode-run-on-a-private-server-on-a-session-id-vibetrace-chooses-with-its-prompt-on-stdin.md): an OpenCode step runs `opencode run --standalone --session <id> --format json` on a session id vibetrace chooses, with its prompt on stdin, and its failure reason comes from OpenCode's JSON error line.
