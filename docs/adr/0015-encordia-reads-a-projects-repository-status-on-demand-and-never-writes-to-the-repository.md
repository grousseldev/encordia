# Encordia reads a project's repository status on demand and never writes to the repository

The Repository status of a project's directories (its root and its worktrees) is read from git each time the project page asks for it, on its own route (`GET /api/projects/{id}/repository`), with no Archive table, no migration, no SSE event and no cache.

- encordia never fetches, neither automatically nor on a button. Ahead and behind are computed against local remote-tracking refs, as of the last fetch, and the compared ref is named in the interface.
- Every read runs `git --no-optional-locks`, so it never takes `index.lock` nor refreshes the index. The repository gets no write: no index, no refs, no objects. This differs from the Step diff's `snapshot_tree` (ADR 0014), which writes objects.
- It never errors and never refuses or delays anything: an unavailable directory carries its reason, and one directory gets at most 5 s.
- Project resolution (`project.rs`) still never runs `git`.

## Considered Options

1. Automatic fetch, or a fetch button: rejected for the network access, the credential prompts, the refs written behind the user's back, and the timing.
2. Plain `git status`: rejected because it takes `index.lock` to refresh the index and can break a session's concurrent commit.
3. Server-side watching of `.git` and the work tree with a new SSE event: rejected as heavy and redundant with the Sources' watcher and the existing events.
4. Git fields in `ProjectDetail`: rejected because a slow git would delay the whole page.
5. The tracked upstream only: rejected because it does not tell how far the branch is from the PR's target.
6. Hard-coded `origin/main`: rejected because of `master` repositories and repositories with no `origin/HEAD`.
7. **Chosen**: read on demand with `--no-optional-locks`, on its own route, against local refs.

## Consequences

- Ahead and behind can be stale until the user fetches in a Terminal.
- Edits made in the IDE show up only at the next read (an event, the window focus, or Refresh).
- A remote not named `origin` has no Default branch.
- A fixed 5 s limit applies per directory.
- A worktree whose directory was deleted leaves the section, as it leaves "New session" and the Run dialog: the section reads the worktrees `project_worktrees` lists, which keeps only the existing ones. `directory <path> does not exist` is the reason of a root that is gone, or of a worktree deleted between the listing and its read.
- encordia cannot interfere with an agent's git operations through this feature.
- Amended by ADR 0061: a fetch is allowed at launch, for the Start ref of a template (`git fetch <remote> <branch>`); reads (Repository status, Start points) still never fetch.
