# A Markdown preview reads the new blob named by the diff, never the directory nor an archived copy

The full content of a Markdown file of a diff (a Step diff, ADR 0014, or a Directory diff, ADR 0030) is the blob the diff's `index <old>..<new>` line names (`FileDiff.new_blob`, spec #338). The browser asks for it by id: `GET /api/workflows/{workflow_id}/blobs/{sha}` (read in the Workflow's directory, which serves a step and an item, their worktrees sharing the object database) and `GET /api/sessions/{source}/{session_id}/blobs/{sha}` (read in the `cwd` of the session's Archive row, no re-parse). The server runs `git --no-optional-locks cat-file blob <sha>` in `spawn_blocking`, one 5 s budget shared by its commands (git killed at expiry, as the Repository status's reads, ADR 0015), after `-t` (it must be a blob) and `-s` (at most 1 MiB, so a larger blob is never read); an abbreviated id (4 to 64 hexadecimal characters, 4 being git's shortest abbreviation, which a user's `core.abbrev` gives the `index` line) is accepted, so the diff command and its arguments (ADR 0014) do not change. The directory always comes from the Archive: the request gives a blob id, never a path or a ref, so only the repository of that Workflow or session can be read, and only by an id. A blob that cannot be given (directory gone, `git` or repository absent, id unknown or ambiguous, not a blob, over 1 MiB, not UTF-8, git over its budget) is `200 {content: null, reason}`, never an error; `400` is an id that is not 4 to 64 hexadecimal characters, `404` an unknown Workflow, Source or session (the id is checked first). The page falls back, for an added file, on the text rebuilt from its patch; a modified or renamed file shows the reason. The routes only read, with the token, `Origin` and `Host` guard of every `/api` route.

## Considered Options

1. Copying the contents into the Archive when a diff is frozen (a schema v18): rejected because it grows with no cap, needs a migration, and gives nothing git does not already keep.
2. Reading the file from the directory: rejected because the file may have changed since a frozen diff, and an item's worktree is removed once it is merged.
3. `git diff -U<large>` or `--full-index`: rejected because the diffs get bigger, or the arguments fixed by ADR 0014 change.
4. Previewing only the added files, from their patch: rejected because it leaves the modified files out.
5. A path or a ref given by the request: rejected as a way to read any file or revision of the repository (ADR 0030).
6. **Chosen**: the new blob the diff names, read by id in the Archive's directory, an unreadable blob being a reason.

## Consequences

- No migration, and nothing is stored: a frozen diff keeps its preview as long as the blob exists (always when it is committed, until `git gc` otherwise, since a blob only in the index or the tree `snapshot_tree` wrote is unreferenced).
- A deleted repository has no preview, except for the added files, which fall back on their patch.
- Any blob of the repository of a Workflow or of a session is readable by its id, and only of that repository.
- A file over 1 MiB, one that is not UTF-8 and a read over 5 s are not previewed.
