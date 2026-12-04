# A Copilot CLI Terminal runs `copilot --session-id` on a session id Encordia chooses, and follows only that session

A Terminal can run Copilot CLI (milestone 12b, spec #531). Copilot CLI writes no state file that gives a process its session (`~/.copilot/open-sessions-state.json` has neither pid nor tty), so the Terminal cannot learn the session from the Source as it does for Claude Code and oh-my-pi (ADR 0005). Like OpenCode (ADR 0025), Encordia chooses the session id itself. This completes ADR 0005 and ADR 0025.

## Decision

- Launch: `copilot --session-id <uuid v4> [--model <M>] [--name <N>]`. Encordia generates the UUID v4 (the format of Copilot CLI's own session ids) and uses it on the command line and as the Launched session's id.
- Resume: `copilot --session-id <id> [--model <M>]`, in the session's own directory. Never `--name`, `--resume` or `--continue`.
- Each flag and each value is a separate argument, never through a shell. No other flag.
- No state file is read: the Terminal keeps following the session it was opened on.
- The Launched session is recorded when the Terminal opens, on launch and on resume.
- A live Copilot CLI Terminal that follows the requested session is handed back (`already_running`) instead of a second one.

## Considered options

1. `--session-id` for launch and resume: chosen. It names one exact id and makes the launch deterministic.
2. `--resume <id>`: rejected, it also accepts a prefix or a name, which is ambiguous.
3. Launching without an id, then guessing the session: rejected, two Terminals in one project get confused.
4. Reading `open-sessions-state.json`: rejected, it has neither pid nor tty.
5. `--continue`: rejected, it targets no specific session.

## Consequences

- A session opened inside the Terminal with `/new`, `/fork` or `/resume` is not followed and is not a Launched session; it still appears in the list as any session found on disk.
- Encordia does not detect a session already open in a `copilot` process started outside Encordia.
- Milestone 12c (a step's Terminal) can reuse the same Encordia-chosen id.
