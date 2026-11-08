# An agent Trigger check is a session outside any Workflow

An `agent` Trigger (spec #387, milestone 10c, tickets #402 and #403) runs a small autonomous session every `every`, and what the agent finds are the Occurrences (ADR 0043). Each check is a paid session, repeated for as long as the trigger is armed: at `every: 1m` it is more than a thousand sessions a day. Its cost must be visible to the user, who can then decide whether a script (a `command` trigger, ADR 0045) would do, and it must not distort the figures that describe the user's real work: the Workflows list, the Home's Workflows in progress, a template's series and the Workflow statistics.

## Decision

- **One autonomous session per check**, run with the step arguments of the Workflow engine (`workflows/args.rs`, the per-Source rules of ADR 0026 and 0027 for OpenCode), in the project root, with a session id vibetrace chooses where the Source allows it (Claude Code and OpenCode; oh-my-pi names its own on its first output line). The check has no `timeout`: it runs until its process exits, and stopping `serve`, the Trigger pause and disarming kill its process group.
- **vibetrace appends to the prompt** the path of each skill, the deliverable instruction of a step, the format of an `occurrences` block (one fenced block inside the deliverable tags, one JSON line per Occurrence, next to the `items` block of a step) and the declared `values`. The Marked reply of the session carries the block, which is read with the line rules of a structured command. The keys already consumed are never sent to the model: deduplication stays vibetrace's (ADR 0043).
- **The session is linked to its trigger** in the Archive (`trigger_check_sessions`: Source, session id, project, trigger name, check date; user data, ADR 0003), before the process starts when vibetrace chose the id, so the session is never seen in the Archive without its link. Session rows and `SessionDetail` carry `trigger_check: {project_id, name} | null`.
- **The session counts as out of workflow.** It is in no `workflow_sessions` row, so the project's Stats and the Home's Activity count its calls and its cost with the sessions no Workflow ran, it makes no Workflow, and the Workflows list, the Home's Workflows in progress and the template series do not show it. It is neither a Launched session (ADR 0004) nor a step's session.
- **A "trigger check" badge** on the session in every session list and on the session page links to the trigger's page.
- **The trigger's page shows the total cost of its checks and their sessions.** The total follows ADR 0002 and ADR 0017: each session's cost is the Recorded cost when the Source wrote one for every call, else the Estimated cost, and the total adds them as every aggregate does, with the `+?` mark when calls of a model the Price history does not know are missing from it. It is read when the page is, from the Archive, so a session that is still running is counted as far as it was indexed.
- **The Baseline check of an agent is a paid session** (ADR 0043). The arming dialog says so next to "include current occurrences", and the session is linked like any other check.

## Considered Options

1. A one-step Workflow per check: rejected. It would flood the Workflows list, the Home and the template series with a Workflow every `every`, and its Firing history would hold a record per check, while the trigger's Firings are about the Workflows it launched.
2. Hiding these sessions from the lists and the Stats: rejected. It would distort the Stats, where the cost is real, and the user could not see what an agent trigger costs.
3. A native GitHub kind in place of an agent: rejected for now (spec #387, open question). An agent covers the cases that need judgement, and a `command` that calls `gh` covers the others.
4. **Chosen**: a session outside any Workflow, linked to its trigger, counted out of workflow, badged, with its cost on the trigger's page.

## Consequences

- An agent trigger has a running cost proportional to its `every`. It is shown on the trigger's page, and the Stats show it as cost out of workflow.
- The keys already seen are never sent to the model, so the prompt stays short and a model that forgets or repeats cannot launch a Workflow twice.
- The session is a session like another for the indexer, the watch and the session page: no adapter, `parse_session` or common model changes, and `rebuild_derived` does not touch the link, which is user data.
- A check whose session cannot be linked (the writer thread is gone) is a Trigger check failure, so a session is never left without its link.
- Budgets and alerts on this cost are left to V2.
