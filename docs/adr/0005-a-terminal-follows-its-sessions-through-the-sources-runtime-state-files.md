# A terminal follows its sessions through the Sources' runtime state files

A terminal can run several sessions in a row (the user clears the conversation and starts another), so vibetrace must know at any time which session is running in which terminal. We read the runtime state files each Source keeps for its live processes: Claude Code's `~/.claude/sessions/<pid>.json` (current `sessionId` of a process, found by the child's pid) and oh-my-pi's `~/.omp/agent/terminal-sessions/<tty>` (current session file of a terminal, found by the PTY's tty name). For Claude Code we also pass `--session-id` at launch, so the first session is known before the state file is written.

## Considered Options

- Force the session id at launch only (`claude --session-id`) and, for oh-my-pi which has no such flag, take the first new session file in the working directory's bucket: loses the terminal's session after a clear, and guesses wrong when two terminals start in the same project.

## Consequences

- These files are not session files and not a public API. They are read by the `vibetrace` binary, not by `vibetrace-core`, whose rule (no I/O besides reading session files) stays unchanged.
- Parsing is tolerant: a missing, unreadable or unknown-format state file leaves the terminal without an attached session; it is never an error.

Supplemented by [ADR 0025](0025-an-opencode-terminal-runs-opencode-mini-on-a-private-server-on-a-session-id-vibetrace-chooses-and-follows-only-that-session.md): OpenCode keeps no runtime state file, so its Terminal follows only the session it was launched or resumed on, whose id vibetrace chooses.
