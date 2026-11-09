# A Trigger launches Workflows through Occurrences whose keys vibetrace consumes

A Trigger (spec #387, milestone 10) launches a Workflow when a condition holds, without anyone clicking Run. Whatever the condition (a cron due time, the end of a Workflow, a command's result, what an agent finds), a check yields **Occurrences**: a key that identifies one thing for good, an optional **Subject** (what it is about: a pull request, the Workflow that ended) and values for the markers. Deciding what to launch from them must not depend on the kind, and must not rest on a model, which could forget or repeat.

## Decision

- **Every kind yields `{key, subject?, values}`, and vibetrace deduplicates, never the model.** Once a key is consumed, its Occurrence never launches again. Consumed keys are kept forever (Archive schema v19).
- **A Firing is what vibetrace decided for one Occurrence: `launched`, `deferred` or `refused`.** The decision is the pure `vibetrace_core::firing::decide`: it takes the Occurrences left after the consumed keys are dropped, the Occurrences already pending in the Archive and the Subjects of the trigger's Workflows that are `running` or `waiting`.
- **At most one Workflow of a trigger is running or waiting per Subject.** An Occurrence with no Subject is a group of its own. `stopped`, `failed`, `done` and `cancelled` Workflows do not block: a stopped Workflow is the user's to resume or cancel, and a failed one has its own Retry.
- **A deferral keeps the key unconsumed and the Occurrence pending in the Archive.** A `deferred` Firing is recorded the first time only, not at every check. Pending Occurrences are retried at every Workflow change, so as soon as the blocking Workflow leaves `running` and `waiting`.
- **One launch consumes every pending key of its Subject, with the values of the most recent Occurrence.** The Occurrences that arrived while a Workflow ran are handled by one later Workflow, not one each. The Workflow, its Firing, the consumed keys and the pending entries dropped are written in one transaction.
- **A refusal of the launch path keeps its key and keeps nothing pending.** The launch path is the one the Run box uses (a skill removed, a directory gone, a Start point that is no longer there, a blank input): its message is the reason. A refused Firing is recorded only when its reason differs from the trigger's last recorded refusal, as the warning of an unreadable store is given once while it lasts; a launch or a re-arming forgets that reason, so the same failure after a success is recorded again.
- **A refused Workflow end or cron due time does not come back.** Its sensor never yields it again, so its Firing says it is lost. A refused command or agent Occurrence comes back at the next check, which is its retry.
- **Re-arming keeps the pending Occurrences and disarming drops them**, the keys and the Firings staying either way (ADR 0042).
- **Nothing is caught up** while `serve` is off or the triggers are paused, and the default Subject of a Workflow end is the ended Workflow.
- **Gates and interactive steps are allowed** in the launched template: such a Workflow is `waiting`, and blocks its Subject until the user decides.

## Considered Options

1. Level-triggered firing (launch while a condition holds): rejected, a condition that stays true would launch forever, and it needs a way to tell "already handled" that keys give for free.
2. Dropping a deferred Occurrence: rejected, a comment that arrives during a Workflow would never be handled.
3. One Workflow per accumulated Occurrence: rejected, ten comments would queue ten Workflows that each redo the others' work.
4. Launching in parallel on the same Subject: rejected, two Workflows would edit the same pull request at once.
5. Catching up the due times missed while `serve` was off: rejected, a night of cron due times would launch at once on start.
6. Refusing templates with gates or interactive steps: rejected, a Workflow that waits for the user is a legitimate end of an unattended chain.
7. Recording every refusal: rejected, a failure that lasts would write a Firing at every check.
8. **Chosen**: keys vibetrace consumes, deferral by Subject with a pending queue, one launch per Subject, one refusal record per reason.

## Consequences

- Comments that arrive during a Workflow are handled by one later Workflow, with the latest values.
- Keys and pending Occurrences live in the Archive forever.
- A Workflow that ends during a pause does not chain, and neither does one that ends while its trigger needs review.
- A refused cron due time or Workflow end is lost: the user sees it in the trigger's Firings, with its reason, and fixes the cause for the next one.
