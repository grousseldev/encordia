# Each workflow step runs in its own session

A template describes a workflow as steps, and each step runs as its own session on its Source, with the model, effort, skills and initial prompt the template gives it; its deliverable (the final message of its session) is handed to the steps that need it. The template is meant to replace orchestrations that run every step as a subagent of one main session, like this repository's `/feature` skill: a dedicated session isolates each step's context, lets it run on its own model and effort, and gives vibetrace an unambiguous cost per step.

## Considered Options

- A step is an agent (the main agent or a subagent of one session): would let today's `/feature` sessions be read as workflows, but keeps every step inside one main session whose context, model and lifetime they share.
- Attach existing sessions to the steps of a template through a marker (task label, first prompt): dropped, an existing `/feature` run is a single session and cannot map to per-session steps. Sessions are linked to a workflow when vibetrace runs it (milestone 6).

## Consequences

- Milestone 5 only describes, validates and shows templates; `/feature` stays in use until milestone 6 runs templates, then the `feature` template replaces it.
- A step's `for_each` repeats it, one session per item of an upstream deliverable (one session per ticket), run in sequence.
