# A Step terminal shows its unit's Step diff by default, the Directory diff behind a switch; a launched session's Terminal keeps the Directory diff

The Diff tab of a Step terminal (a Terminal whose `TerminalRow.workflow` is set: an interactive step or item, or a Takeover) offers Step · Branch · Uncommitted, Step by default (spec #364).

- Step is the unit's Step diff of ADR 0014: base at its first start, net across its sessions, live or frozen, overlaps warned. It is read through the step or item route, the unit taken from the Terminal's step link, so it shows before the Terminal names a session.
- Branch and Uncommitted are the Directory diff of ADR 0030, unchanged.
- The choice is local state tied to the Terminal: kept across a change of current session (`/clear`), back to Step on another Terminal, never in the URL. Only the chosen view is read.
- Terminals with no step link (a launched session's, or a step's session resumed outside its Workflow) and the session page keep the Directory diff alone.
- Nothing changes on the server or in the Archive.

## Considered Options

1. Replacing the Directory diff by the Step diff outright: rejected, it would lose the branch view, useful to a review step before a PR.
2. Two tabs, "Step diff" and "Directory diff": rejected, two diff tabs for one question.
3. Adding `step` to `DirectoryDiffBase`, on the server: rejected, it would mix two concepts (a view of the unit, frozen in the Archive, and a view of the directory, read on demand).
4. Showing the Step diff on the session page of a step's session: rejected, the unit has several sessions and the Step diff is net across them all; there it would read as a "session diff".
5. The diff of the current session alone, rebuilt from tool calls: rejected, that is milestone 3c, and the user wants the diff since the step first started.
6. **Chosen**: a switch with Step by default in the Step terminal, on the web side only.

## Consequences

- The Terminal of an interactive step or of a Takeover shows the same diff as the step panel of the Workflow page, with the limits of ADR 0014: edits made in the IDE count, overlaps are only warned, ignored files are invisible.
- `live.ts` follows the Workflow of the Terminal on screen, read from its cached detail.
- The session page and a launched session's Terminal do not change.
- No Archive migration, no Rust type changed.
- Amends ADR 0030 on the Terminal's control screen.
