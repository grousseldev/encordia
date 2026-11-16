# A Manual check is a Trigger check the user asks for; a `command` or `agent` trigger without `every` is checked only by hand

An armed Trigger only checks when it is due (ADRs 0042 to 0047). A user with a `command` trigger checking every 30 minutes cannot ask for a check after pushing a fix; a user who just armed a `cron` trigger waits for its next due time to see whether its template starts; and a user who wants one Workflow per merge request only when they decide has no way to say so, since `every` is required and an `agent` trigger keeps paying for a session at every check (spec #449, milestone 10d).

## Decision

- **A "Check now" button** on an armed `cron`, `command` or `agent` trigger, on its row of the project page and in the header of its page. There is none on a `workflow_end` trigger. `POST /api/projects/{id}/triggers/{name}/check` (no body, `202`) hands a request to the trigger manager, which replies `Accepted` or `Refused(reason)` once the check is decided, before its result: for `cron` before any work, for `command` and `agent` once the check has started, so that the button is already greyed when the `202` arrives. The result arrives through `trigger-change`.
- **Under the rules of a due check.** For `command` and `agent` the same runner, Occurrences, Firing decision, Subjects and consumed keys apply. For `cron` the click makes an Occurrence at once, keyed `manual:<RFC 3339>` (so it never consumes or collides with a real due time), with no Subject and `scheduled-at` set to the time of the click; it follows the rules of a due time (a deferred one lapses) and the Next due time does not move.
- **A Manual check of a `command` or `agent` trigger becomes the base of `every`**: the next due check is `every` after the click. While a Baseline check is pending, the click makes that Baseline check (it consumes the keys and launches nothing).
- **Refused** when the trigger is not armed, needs review, is invalid or removed, during the Trigger pause (no override) and while a check of that trigger runs. The button is greyed with the reason (`manual_check` on `TriggerRow`); the route answers `404`, `409` or `422`.
- **`every` is optional for `command` and `agent`.** Present, it keeps every rule (a duration, one minute at least). Left out, the trigger is **manual only**: the timer never checks it, it has no Next due time (its row says "Manual only", it is not among the Home's upcoming triggers), no Baseline check and no "Include current occurrences" box. Edge mode keeps its rules, comparing with the previous Manual check. `cron` and `workflow_end` do not change.
- **A `manual` boolean** on the Last check and on each Firing (shown as "by hand"), kept in the Archive (schema v21: nullable `last_check_manual` on `trigger_armings` and `manual` on `trigger_firings`, `NULL` read as `false`). Firings made later from pending Occurrences found by a Manual check keep it.

## Considered Options

1. A pure `manual` Trigger kind with no sensor. Rejected: it finds nothing, and one Workflow per merge request needs a sensor to list them.
2. A `manual` kind with `run` or a prompt. Rejected: it duplicates `command` and `agent`.
3. `every: manual`. Rejected: leaving `every` out is enough, and a present `every` stays validated so a typo is not read as "manual only".
4. A button on `workflow_end` triggers. Rejected: there is nothing to check without a Workflow end.
5. A Manual check that overrides the Trigger pause. Rejected: the pause suspends every check.
6. **Chosen**: a Manual check of `cron`, `command` and `agent`, and `every` optional for `command` and `agent`.

## Consequences

- ADR 0044 is refined (`every` is optional for `command` and `agent`). ADR 0047 is refined (no Next due time for a manual-only trigger, and a Manual check is the base of `every`). ADR 0043 is unchanged: one Workflow per Subject.
- Archive schema v21, one migration in one transaction, every row kept.
- No due check rewrites the "in progress" flag of a manual-only trigger after a restart, so the trigger manager ends, with no Last check, every check still in progress when it starts.
- A manual-only trigger never re-handles a consumed key, but its first check handles everything that exists, since it has no Baseline check.
- Clicking "Check now" on an `agent` trigger starts a paid session: the button says so, with no extra confirmation.
