# A project's worktrees come from its repository's registry, and vibetrace creates a Session worktree from the Default branch on request

The worktrees of a project are the ones its repository registers (the `worktrees/*/gitdir` files of the main gitdir, read as files, never through `git`, so Project resolution still never runs `git`), merged with those its sessions ran in, one list for "New session", the Run dialog, the accepted `cwd` values and the Repository section. A worktree appears whether or not a session ran in it. Only directories that exist are listed, and Item worktrees (ADR 0013) stay excluded.

"New session" can also start the session in a new Session worktree: vibetrace runs `git worktree add` from the project's root, on a new branch `vibetrace/session/<slug>` that starts at the Default branch (as of the last fetch; never fetched, ADR 0015), in `<data dir>/vibetrace/session-worktrees/<project id>/<slug>`. The slug comes from an optional name, else a short timestamp. A name already taken is refused with `409`, never suffixed. If the Terminal fails to start right after the creation, vibetrace removes the worktree and the branch it just made. Once the session runs, vibetrace never merges, removes or prunes a Session worktree: the user does, with `git`.

## Considered Options

1. `git worktree list --porcelain` for the list: rejected because it runs `git` in Project resolution, which the page reads on every load and live event (ADR 0015).
2. Keep only the session-derived list: rejected because a worktree no session ran in stays invisible and refused by `allowed_cwd`.
3. Show a deleted worktree as "unavailable": rejected because the registry keeps its entry until `git worktree prune`, so the lists would offer directories nothing can launch in.
4. Create from the root's `HEAD`: rejected because the session would inherit whatever the workflows left there; the Default branch is a known clean start.
5. Create next to the repository: rejected for the reasons of ADR 0013 (files written beside the user's repository unasked).
6. Remove the Session worktree when the session ends, like an Item worktree: rejected because vibetrace does not merge it, and its commits may exist nowhere else.
7. A numeric suffix on a name already taken: rejected because the user would find branches they did not name.
8. **Chosen**: registry files merged with sessions, and an on-request Session worktree that vibetrace creates and never removes.

## Consequences

- vibetrace writes one more thing to the user's repository: a worktree and a branch under `refs/heads/vibetrace/session/`. ADR 0015 still holds for the Repository status, which reads only.
- Amends ADR 0015: the Repository section and "New session" read the same registry-based list, and a worktree whose directory is gone leaves them, as before.
- The option needs `git` on `PATH`, a project that is a repository and a Default branch; otherwise it is disabled with the reason.
- A Session worktree has none of the repository's untracked files (build outputs, dependencies, local settings), as an Item worktree.
- Session worktrees live in their own directory, outside the Item worktrees' root, so the listing keeps them.
- Session worktrees pile up on disk until the user removes them.
- Amended by ADR 0041: the user may ask vibetrace to remove this worktree (Worktree removal); vibetrace still never removes it on its own.
- As shipped (tickets #302 to #305), details this decision left open: `POST /api/terminals` takes `new_worktree: {name?}` instead of `cwd` (both or neither: `422`, as for any malformed body) and answers `201 {terminal_id, cwd}`; the name is validated as a slug (letters, digits, `-`, `_`, `.`, starting with a letter or a digit, no `..`, not ending with `.` or `.lock`, at most 60 characters; `400` otherwise) and the path is built by vibetrace, never taken from the request; the refusals come before anything is written, in this order: `422` without `git` on `PATH`, `422` without a repository, `422` for a root that is not a git working tree (a bare repository: out of scope, as the web, which reads the root's Repository status, can never offer it there), `422` without a Default branch, `409` for a taken directory or branch; the worktree is made with `git worktree add --no-track -b vibetrace/session/<slug> <dir> <Default branch ref>`, so the branch tracks nothing; the cleanup after a Terminal that fails to start removes the worktree (`--force`), the branch (`-D`) and the project's directory under the Session worktree root when it is left empty, logs a removal that fails and answers the launch's own error; the web choice is disabled with its reason while the Repository status is not read yet, as well as for the four causes above.
