# vibetrace launches and drives sessions

vibetrace started as a read-only observer of the session files a Source writes. It becomes the place where features are developed: from a project, the user launches a new session (or resumes one) on Claude Code or oh-my-pi with a chosen model, in a terminal shown in the browser, next to the live agent graph of that session. We run the Source's own interactive interface in a server-side PTY relayed over a WebSocket, rather than driving the Source's non-interactive mode (`claude -p --output-format stream-json`, oh-my-pi's NDJSON RPC) behind a chat interface of our own, so the user keeps the exact Source behaviour and vibetrace does not re-implement it.

## Considered Options

- Stay an observer, launch sessions only from a separate terminal: rejected, the goal is to drive the whole feature workflow from vibetrace's interface.
- Non-interactive mode behind a vibetrace chat interface: much more work, and its behaviour drifts from the Source's own interface.
- Rely on binding to `127.0.0.1` for security: rejected. Any web page open in the browser can open a WebSocket to `localhost` (no CORS on WebSocket) or reach it through DNS rebinding, and a launch endpoint is remote code execution.

## Consequences

- Every `/api` route and the WebSocket check the `Origin` and `Host` headers and require a token. The token is persistent (a `0600` file in the data directory, changed with `vibetrace token rotate`), passed once as `?token=` in the URL `serve` prints, then kept in an `HttpOnly; SameSite=Strict` cookie. Read routes are protected too: they expose prompts, code and tool results. Launching is enabled by default.
- Process spawning, the PTY and the WebSocket live in the `vibetrace` binary. `vibetrace-core` keeps its rule: no I/O besides reading session files.
- The SQLite store now holds user data next to the archive: declared and hidden projects, and the record of each launched session (Source, session id, requested model, launch time). Unlike the derived tables of ADR 0003, these rows cannot be rebuilt from raw lines, so a rebuild never touches them.
- Launching is supported on macOS and Linux only.

Supplemented by [ADR 0025](0025-an-opencode-terminal-runs-opencode-mini-on-a-private-server-on-a-session-id-vibetrace-chooses-and-follows-only-that-session.md): for OpenCode the interface launched is `opencode mini --standalone` (its main TUI takes no model), on a private server that dies with the Terminal.
