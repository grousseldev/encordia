# Copilot CLI is read from its `events.jsonl`, never from `session-store.db`; Copilot Chat in VS Code is excluded

Copilot CLI (`copilot`) becomes the fourth Source, in observation only (milestone 12a, spec #522). It keeps each session in `~/.copilot/session-state/<uuid>/events.jsonl` and also keeps a derived search database, `~/.copilot/session-store.db`.

## Decision

- One session is one Session file, `<uuid>/events.jsonl`, append-only. The Session reference is the path of that file. A directory without `events.jsonl` is not a session.
- `session-store.db` is never opened.
- Only Copilot CLI is a Source. Copilot Chat in VS Code and the GitHub cloud agent are excluded.

## Considered options

1. `events.jsonl` only: chosen. It is the primary record, one file per session, and every event the parser needs is in it.
2. `session-store.db` only: rejected, it is derived data built for search, not the record of the session.
3. Both: rejected, two readings of the same session to reconcile, and a database to open read only for no gain.
4. Adding VS Code Copilot Chat: rejected, a different Session store and format, so a separate adapter if ever wanted.
5. Adding the GitHub cloud agent: rejected, its sessions are not on the disk.

## Consequences

- One file per session, appended by the CLI: `discover_files` and `read_files` are reused as for Claude Code, and a session is read again when its file grows.
- No SQLite reading for this Source, so no store error case.
- VS Code Copilot Chat would need its own adapter and its own decision.
