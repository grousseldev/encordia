# A cancelled Workflow is recorded by its own cancellation date, outside its stop reason and its step statuses

A Workflow the user has given up on never goes away: a `stopped` or `failed` Workflow stays "in progress" for ever, can still be resumed, retried or taken over, and the "In progress (N)" count of its template keeps growing (milestone 6g, spec #238). The user can **Cancel** it: it is closed for good, and nothing of it can run again.

- **`workflows.cancelled_at` (Archive schema v13).** One nullable text column, the date of the Cancel, `NULL` for every migrated Workflow. User data: indexing never reads, rebuilds or deletes it. The `cancelled` status is **derived** from it, as `stopped` is from the stop reason, and takes precedence over every other status: cancelled > stopped > waiting > running > failed > done (`execution::workflow_status`).
- **A Stop first for an active Workflow.** Cancelling a `running` or `waiting` Workflow is a Stop (processes killed, step Terminals closed, units marked `stopped` with their `stopped_from`, diffs frozen, `stop_reason = user`, `ended_at`) followed by the cancellation date, recorded in one write. A `stopped` or `failed` Workflow only records `cancelled_at`: its stop reason, failures and end date stay, so "stopped by `serve`, then cancelled" and "failed, then cancelled" keep their history.
- **The step and item statuses are kept** (or `stopped` when the Cancel stopped them): no new `StepStatus`, `UnitState` or `StopReason`.
- **A Cancel is irreversible.** Resume, Retry and Takeover (step and item routes) answer `409` "the workflow is cancelled", checked **before every other check** and before the reload from the Archive (`RetryRefusal::Cancelled`, `TakeoverRefusal::Cancelled`, `can_retry` and `can_take_over` false). Approve, Refuse, Done and Reopen need no change: a cancelled Workflow has no unit waiting, so they keep their `409`s.
- **The Status history is closed, never extended.** Every interval of the Workflow still open is closed at the cancellation time and none is opened, so a cancelled `stopped` Workflow has no `stopped` interval lasting for ever. The figures do not change: the Workflow's window ends at its `ended_at`, which clips what the closed intervals add.
- **The decision is taken on the manager thread** (`Manager::cancel`), so a Cancel never races a Retry or a Takeover that reloads the same `failed` Workflow from the Archive: either the Cancel is written first and they are refused, or they ran first and the Workflow is no longer `failed`. A Cancel sent while the Workflow's Stop is still ending its processes is accepted: it only writes `cancelled_at` and starts nothing.
- **The sessions stay readable and resumable.** `workflow_sessions` is untouched: a session of a cancelled Workflow's step keeps its Workflow badge and resumes through the Terminal routes as a Launched session. The worktrees and branches of parallel items are kept (ADR 0013: vibetrace never forces or discards anything for the user).

## Considered Options

1. **`StopReason::Cancelled`** (no migration): rejected. The original stop reason (`user` or `serve`) would be overwritten, the cancellation date of a `failed` Workflow would be lost, and "stop reason" would have two meanings.
2. **A `cancelled` `StepStatus` written on the units**: rejected. What each unit was doing would be lost, for one more status.
3. **Removing the worktrees and branches at Cancel**: rejected. Against ADR 0013, with a risk of losing unmerged commits.
4. **Cancelling only `stopped` or `failed` Workflows**: rejected. Two clicks for an active Workflow.
5. **Chosen**: its own date column, a derived status, a Stop first for an active Workflow.

## Consequences

- A v13 migration, and one more parameter to the pure status and refusal rules (`workflow_status`, `retry_refusal`, `can_retry`, `takeover_refusal`, `can_take_over`).
- The history is kept: stopped by `serve` then cancelled, failed then cancelled.
- Cost and time still count everywhere (project Stats, template series, the Workflow's header) with the window the Workflow already had.
- "In progress (N)" leaves a cancelled Workflow out with no code change: it only counts `running`, `waiting` and `stopped`.
- Orphan item worktrees of a cancelled Workflow stay an open question (milestone 6's manual cleanup).
