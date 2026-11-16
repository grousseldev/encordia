# A Trigger's Last check is kept with its Arming in the Archive, dated by the manager's clock; its Next due time is computed when read by a pure rule and never stored

Spec #387 asked each trigger row for its last check and its next due time, and milestone 10a shipped without them (#404). The manager keeps the start of each `command` or `agent` check in memory only (`last_started`). Nothing at all is kept of a `cron` due time reached, or of a `workflow_end` end looked at, unless it fired. The user cannot tell a trigger that checks and finds nothing from one that does not check.

## Decision

- **The Last check is the latest finished Trigger check of the current Arming**, with the same definition for every kind. For `command` and `agent` it has the check's start, end and result. For `cron` it is the latest due time reached (its `scheduled-at`, not the tick). For `workflow_end` it is the latest end of a Workflow of its template that the trigger looked at, with that Workflow's id. A pure rule of `vibetrace-core` tells an end of its template from one of another template. The result is `found N` (N ≥ 0) or `failed` (the reason stays in the Trigger check failure), with a `baseline` mark for the Baseline check.
- **It is kept in the Archive with the Arming**: new columns of `trigger_armings` (schema v20, user data per ADR 0003). The start of a `command` or `agent` check is also kept there, together with whether it is in progress. Arming again resets them, disarming deletes them with the row, and indexing and `rebuild_derived` never touch them.
- **Its dates come from the manager's `Clock`** and travel in the `WriterRequest`, as the date of a check already does. Every other trigger write keeps `Utc::now()` in the writer.
- **The Next due time is computed when read** by the pure rule `vibetrace_core` `next_due`: `Cron::next_after(now)` on `serve`'s local zone for `cron`; for `command` and `agent`, the start of the latest check plus `every`, or `at_once`, or `after_current_check`; none for `workflow_end`, a paused trigger, or one that needs review, is unarmed, invalid or removed. It is never stored.
- **The manager announces `trigger-change`** at each write: at the start and at the end of a `command` or `agent` check, and once for a `cron` or `workflow_end` check. There is no new event type and no new route.

## Considered Options

1. In memory only, read through a handle to the manager, like the Subscription (ADR 0037). Rejected: the value would be lost at restart, and the latest cron due time would be gone until the next one.
2. A `trigger_last_checks` table independent of the Arming. Rejected: the Last check belongs to the current Arming, like `edge_result` and `baseline_pending`, and the manager already keys its state by `armed_at`.
3. A Last check derived from the Firings for `cron` and `workflow_end`. Rejected: an Occurrence deferred and launched later gives a Firing that is not a check, and the definition would no longer be the same for every kind.
4. Dates taken with `Utc::now()` in the writer. Rejected: the seam tests would be approximate, and the due time shown would not be the one the manager applies.
5. A Next due time computed by the manager and read through a handle. Rejected: the route would have to reach the manager's thread, when a pure rule is enough and is tested on values.
6. **Chosen**: the Last check in the Arming's row, dated by the manager's `Clock`, and the Next due time from a pure rule at read time.

## Consequences

- Archive schema v20.
- Two writes and two `trigger-change` events per `command` or `agent` check. `every` is at least 60 s, so the load stays small.
- Arming again clears the Last check, and disarming deletes it. The Last check of a trigger disarmed then removed is #405's subject.
- Just after a restart, the Next due time of a `command` or `agent` trigger is "at once" for about a second, since a check still does not honour `every` across a restart. If `serve` stopped during a check, its "in progress" flag is still set for that second: the row says "checking since" the old start and, once `every` has passed, "Next after the current check" instead of "at once", until the check `serve` starts at once writes its own start.
- `workflow_end` gains a pure rule that tells "not my template" from "my template", so the end of a Workflow of another template no longer counts as a check of the trigger.

Refined by [ADR 0049](0049-a-manual-check-is-a-trigger-check-the-user-asks-for-a-command-or-agent-trigger-without-every-is-checked-only-by-hand.md): a manual-only trigger has no Next due time, and a Manual check is the base of `every`.
