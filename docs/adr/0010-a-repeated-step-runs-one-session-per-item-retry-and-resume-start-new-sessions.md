# A repeated step runs one session per item of an items block; retry and resume start new sessions

A `for_each: <step>` step depends on that step (no need to repeat it in `needs`) and runs once per item listed in that step's deliverable: exactly one fenced ```` ```items ```` block holding a YAML list of items, each with an `id`, optional `needs` on other items and a `prompt`, validated with the template rules (id format, unknown needs, duplicates, cycles, unknown keys). vibetrace itself adds the format to that step's prompt. The block is checked each time that upstream step's deliverable is read (when its session ends, after each refusal of its gate, at "Step done"): an invalid block fails an autonomous step (before its gate) and refuses "Step done" on a step the user ends, so it is fixed where the work happened rather than leaving the repeated step failed with nothing able to unblock it. The items are frozen when the upstream step becomes done (after its gate, if it has one), so the repeated step runs the list that was approved. Each item is one session with the step's prompt, its usual deliverables and an `## Item <id>` section; a gated step has one gate per item, and the step hands downstream every item's deliverable, in run order. A retry runs a failed step (from its failed item) in a new session built from its prompt, and a resume restarts every step a stop killed mid-run the same way; a takeover stays the only way to continue a failed session itself, and every earlier session stays linked to its step.

Until each item gets its own worktree, items share the workflow's directory, so they run one at a time in an order their `needs` allow (line order breaks ties): an item waiting for its gate or the user holds the step, and a failed item stops it.

## Considered Options

- A plain list of lines, or a `{{item}}` substitution in the prompt: the dependencies between items need a structure, and the template's own format and checks already give one.
- Items as complete steps (a sub-template the upstream session writes): its model output would choose the Source, model, skills, permissions and gates, whereas what a session may do unattended must come from the reviewed repository (ADR 0008).
- The repeated step nested under the step it repeats over: a second shape of step, whose other `needs` and downstream references would cross levels anyway; `for_each` implying the dependency gives the same single declaration.
- Items in parallel in the workflow's directory: they would edit the same working tree at once.
- One gate for the whole repeated step: the `/feature` loop approves each ticket before the next one starts.
- A retry or a resume of a killed step that resumes its session with a "continue" prompt: vibetrace would invent a prompt, and a takeover already resumes a session by hand.

## Consequences

- A step has one or more sessions (one per item, one more per retry or killed run), so the Archive moves to schema v6.
- A stop records what each running or waiting step was doing, so a resume puts a step waiting for its gate or for the user back where it was.
- Running independent items in parallel (milestone 6d) needs a worktree per item, several active items per step, and actions addressed to an item rather than to its step.
