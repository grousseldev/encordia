# A Source may keep its sessions in a database: `SourceAdapter` is storage-agnostic, and a database row is a raw line

Claude Code and oh-my-pi write one transcript file per agent, so `SourceAdapter` was path-based (`discover` listed main files, `session_files` listed paths, `load_session` read them) and the Archive compared the size and modification time of each file it `stat`ed. OpenCode keeps its sessions in a SQLite database: no file to list, no modification time per session, and its rows are updated in place. Adding it (milestone 9a, spec #248), or any later Source, must not make the Archive, the watcher or the CLI learn how a Source stores its sessions.

## Decision

- **An adapter finds Session references in its Session store.** `discover(root)` returns, for each session, its **Session reference** (what designates it in its Session store: the path of its main file, or the id the Source gives it) and the **fingerprint** (a size and a version, both integers) of each of its Session files, as cheaply as the store allows. Reading nothing, it is how an unchanged session is skipped.
- **An adapter reads one session.** `read_session(root, reference)` returns the session's Session files with their contents, the main file first, each with its fingerprint as of that read, and the issues met reading them. A file-backed Source keeps the handling of a subagent file that fails to read: left out, recorded as a `ParseIssue`. `parse_session(files)` is unchanged: pure, on contents held in memory.
- **A database row is a raw line.** For a Source whose Session store is a database, each session is one Session file of one JSON record per row (its session row, then its message rows in order, columns as stored). The Archive needs no new table.
- **The Archive compares fingerprints.** `raw_files.size` and `raw_files.mtime_ns` hold a file's fingerprint (size and version) and `raw_sessions.main_file_path` the Session reference (the column keeps its name). The Archive never calls `fs::metadata` for change detection. For Claude Code and oh-my-pi the values are exactly what they were (the content's length and the modification time in nanoseconds), so an Archive indexed before this change sees no change and re-reads nothing.
- **The adapter says what watching registers.** `watched_paths(root)` returns the paths to watch and whether each is watched recursively (Claude Code and oh-my-pi: their root, recursively), so `watch` holds no case per Source.
- **A Session store that cannot be read is a `SourceError`** (`SourceError::Store`: the store's path and the reason), not a missing file.
- **`session_files` and `load_session` are removed**, with no parallel path: `index`, `index --watch`, `serve`, the writer's `IndexNow`, `sessions`, `inspect` and the tests all go through `discover`, `read_session` and `parse_session`.
- **Appended or rewritten.** A Session file is **appended** (a transcript the Source only appends to: Claude Code, oh-my-pi; the append fast path with its offset and last-line check) or **rewritten** (rows the Source updates in place: rewritten whole whenever its fingerprint changes, never appended, because an in-place update can keep the content's byte length, which the last-line check cannot see). `SessionFile` carries the kind (`FileKind`, appended by default). A rewritten file whose fingerprint did not change is not touched, even when another file of its session changed.

## Considered Options

- **A path-based trait plus OpenCode special cases in the Archive, the watcher and the CLI**: rejected. Every later Source would add more.
- **A second `DatabaseSource` trait**: rejected. Two paths through indexing and the Archive.
- **A new `raw_rows` table**: rejected. A schema version and a second rebuild path.
- **Reading through `opencode session export` or the service's HTTP API**: rejected. It needs the service, one process per read, and no zero-config watching.

## Consequences

- No Archive migration; `rebuild_derived` is unchanged (it parses the raw layer with `parse_session`).
- Claude Code and oh-my-pi move in one cutover; their stored stats and snapshots do not change.
- `vibetrace-core` reads a Source's Session store, which is no longer always a directory: its I/O rule reads "no I/O besides reading a Source's Session store", and `rusqlite` enters `vibetrace-core` with the first database Source.
- Adding a further Source no longer touches the Archive's change detection.
- `read_session` takes the Source's root next to the reference: a file-backed Source's reference is an absolute path and ignores it, a database Source needs it to find its database.
- A Session file the Source no longer gives (an OpenCode descendant deleted while its root stays) is not a change, as a deleted transcript file was not: it stays archived and its agent stays in the session (ADR 0003).
