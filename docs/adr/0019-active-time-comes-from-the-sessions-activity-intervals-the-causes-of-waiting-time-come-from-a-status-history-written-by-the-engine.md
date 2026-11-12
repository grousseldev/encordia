# Active time comes from the sessions' activity intervals; the causes of Waiting time come from a Status history written by the engine

It closes #16.

An agent's **Active time** is the time during which it was working: an LLM call in progress, or a Tool call waiting for its result. It is the length of the union of those intervals, so overlapping ones count once. It is computed from the session files alone, so it also covers old sessions and sessions outside any Workflow, and it replaces the first-to-last span as the duration vibetrace shows for an agent, the span staying next to it.

A unit's (and a Workflow's) **Waiting time** is its **Elapsed time** minus its Active time. Its causes (gate, user, queue, stopped, other) come from the **Status history**: the engine writes, for each step and item, the dated intervals it spent in each state, in the table `workflow_unit_states` (user data, ADR 0003: indexing never reads, rebuilds or deletes it).

- The states are `running`, `gate` (waiting for the user's Approve or Refuse), `user` (an interactive step's Terminal, a Takeover, a Resume back to the user), `queue` (a ready item of a parallel step waiting in `Manager::queue` for a place) and `stopped` (from a Stop or `serve`'s shutdown until a Resume). `execution::UnitState` is the enum and `execution::unit_state` the pure rule that maps a status change to the state it opens: `done`, `failed` and `pending` open none and only close.
- An interval is written in the same Archive write as the status change it records (`StepUpdate::state`, `ResumedUnit::state`, and the stop itself): it closes the unit's open interval at the time of the change and opens the next one, so the history can never disagree with the status.
- `queue` is the one state that follows no status change (a queued item stays `pending`): the engine writes it on its own, once an item still waits for a place after the queue was filled, and the item's start (a status change) closes it. An item that gets its place at once has no `queue` interval.
- A repeated step has no row of its own: its items do. A unit already in the state a change asks for keeps its interval: Reopen terminal and a `/clear` add no row.
- A Stop and the startup stop of Workflows left in progress end every open interval but a `stopped` one and open `stopped` ones for the `running` and `waiting` units, in the same write as the stop. A pending queued item is only closed: it is queued again by a Resume.
- A Workflow launched before the table existed has no row, and its behaviour does not change; the first interval of such a Workflow is the one its first change after the migration writes.

## Considered Options

1. The first-to-last span (status quo): rejected, wrong for an agent woken up several times (#16: `17h05m` for a few minutes of work).
2. An idle threshold between two events: rejected as arbitrary.
3. The engine's statuses alone: rejected, because an interactive step would count all its time as waiting, while its agent works in the Terminal.
4. **Chosen**: the hybrid. Activity from the session files, causes of waiting from the engine's own history.

## Consequences

- Active time also covers old sessions and sessions outside Workflows.
- Waiting causes, gate refusals (a `gate` interval directly followed by a `running` one: only a Refuse does that) and the refusal part of the Rework cost exist only for Workflows launched after the migration ("not recorded" before).
- An agent's displayed duration becomes its Active time, with the span next to it.
- Every status write of the engine goes through one rule, so a new way to change a status needs a state to be recorded.

Supplemented by [ADR 0028](0028-a-parallel-item-whose-merge-conflicts-is-resolved-once-by-its-own-session-in-the-background-then-merged-again.md): a sixth state, `resolving`, for an item whose own session resolves a merge conflict (its time with no activity is `other`, never a gate refusal), and a third starting point of the Rework cost, the start of a Conflict resolution, with a `conflict_resolutions` counter.

Amended by [ADR 0048](0048-the-status-of-a-unit-in-its-step-terminal-follows-its-main-agents-agent-turn-read-from-the-sources-session.md): the Status history of a unit in its Step terminal gets one row per switch between `running` and waiting for the user, so the "user" cause of the Waiting time no longer counts the agent's work; past Workflows keep their single "user" interval.
