# An OpenCode Terminal runs `opencode mini` on a private server, on a session id vibetrace chooses, and follows only that session

OpenCode becomes the third Source a Terminal can run (milestone 9b, spec #263). It does not fit the way vibetrace drives the other two: its main interface (the TUI) takes no model, every OpenCode client talks by default to one server shared by the whole user, so killing a client does not stop a turn in progress, and OpenCode writes no file that tells which session a client process is on. This ADR supplements [ADR 0004](0004-the-terminal-runs-the-sources-own-interface-in-a-server-side-pty.md) on the interface launched and [ADR 0005](0005-a-terminal-follows-its-sessions-through-the-sources-runtime-state-files.md) on following a Terminal's sessions.

## Decision

- An OpenCode Terminal runs `opencode mini --standalone --session <id> [--model <provider/model>]`, from `serve`'s `PATH` at each launch, in the requested directory. Each value is its own argument (no shell), and `-c` / `--continue` is never passed.
- The session id is created by vibetrace, in OpenCode's own format: `ses_`, then 12 lowercase hex characters, then 14 base62 characters (30 in all). The hex part is the one's complement, kept to its low 48 bits, of `ms * 4096 + counter` (`ms` the creation time in Unix milliseconds, `counter` telling apart the ids of one millisecond, starting at 1), so ids decrease as time increases; the base62 part is random. `--session` with an id that does not exist makes it the id of the session OpenCode creates at the first prompt, so the session is known at launch and recorded at once as a Launched session, with the requested model as typed and the Session name.
- A resume (next ticket of milestone 9b) passes `--session` with the session's root id, in the session's recorded directory, never `-c`.
- The Terminal follows only that session: it has no state file, its current session never changes and it has no previous sessions. A session begun there with `/new`, or opened in another tab of `mini`, is not followed and is not a Launched session; it stays an observed session of the project.
- `--standalone` gives each Terminal its own OpenCode server, which dies with the client, so the existing close rule (`SIGHUP`, then `SIGKILL` after 3 s) stops the Source. The user's shared server (`opencode serve --service`) is never used, contacted or signalled.

## Considered Options

- Interface: the main TUI without a model choice (rejected: ADR 0004 promises the model of the user's choice); the main TUI with `OPENCODE_CONFIG_CONTENT` (rejected: its effect is not proven); `mini` (chosen: OpenCode's interface that accepts `--model`).
- Server: the shared server (rejected: a turn survives the Terminal's close and `serve`'s stop, and vibetrace must never kill the user's server); `--standalone` (chosen).
- Session id: discovering afterwards the directory's new root in `session_v2` (rejected: ambiguous with two Terminals, or a user's OpenCode client, in the same directory); `-c` (rejected: it takes the directory's latest session without checking it is free, OpenCode issue #43133).
- Following after `/new` or a tab change: a heuristic on the database (rejected: ambiguous); the private server's HTTP API (`/tui/*`, SSE `/event`) (rejected: unknown port with `--standalone`, a password, a lot of code); `latest/tui/tabs.json` (rejected: shared by every client, undocumented).

## Consequences

- Closing the Terminal or stopping `serve` stops the Source, with no orphan.
- A session created by `/new` in the Terminal is neither followed nor a Launched session, and stays visible in the project.
- The user gets OpenCode's minimal interface, not its main TUI.
- The id format depends on OpenCode: a version that refused it would show at the manual check.
- Resuming a session open elsewhere gives two writers on one session (accepted, as for the other Sources).
- Each Terminal starts its own server, so it starts more slowly.
- The frozen CLI keeps two Sources (`CliSource`), the Terminals have three. (The frozen CLI was retired in #247.)
- OpenCode takes its working directory from the `PWD` it inherits, not from its real directory: the Terminal sets `PWD` to the directory it runs the program in (found at the manual check, where the sessions of a Terminal in a project landed in `serve`'s own directory). It does so for every Source, not only OpenCode: `PWD` is then the program's real directory, which changes nothing for Claude Code and oh-my-pi and keeps the spawn the same for all three.
- The manual check showed that `mini --standalone` starts its private server as a child process (`opencode serve --stdio --port 0`, in its own process group) and ignores `SIGHUP`; the close still leaves nothing behind, a turn in progress included, because the Terminal's close takes the client down and the server exits with its standard input, so no change to the close was needed.

Supplemented by [ADR 0026](0026-an-opencode-step-runs-opencode-run-on-a-private-server-on-a-session-id-vibetrace-chooses-with-its-prompt-on-stdin.md): a workflow step on OpenCode uses the same private server and the same id rule (one function shared by the Terminals and the engine), and an interactive step runs `opencode mini` as an OpenCode Terminal does.
