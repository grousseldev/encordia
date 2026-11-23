# A step's deliverable is the last reply its session marks, not its last reply

The deliverable of every step and every Item is the content, between a line `<deliverable>` and a line `</deliverable>`, of the last Marked reply of the main agent of its current session. The tags are exact (lowercase) and alone on their line; within a Reply the first opening line and the last closing line after it delimit the content, which is kept as written without the tags and without the blank lines at its start and end. An opening tag with no closing one, or a blank content, does not make a deliverable. Unmarked Replies after a Marked reply do not overwrite it.

vibetrace announces the convention in every prompt it builds (first run, each Item, Retry, a Resume that runs a killed step again, an interactive step's Terminal opened on its prompt) and applies the rule with no fallback on the last Reply. The extraction is one pure function of `vibetrace-core` (`execution::deliverable`), used by the engine and the API; the front holds no deliverable rule.

This replaces the "last Reply" rule of ADRs 0008 and 0009, which are left as written. The rest of ADR 0009 holds: an interactive step ends when the user says so and has no gate.

## Considered Options

- The last Reply: Claude Code's intermediate text blocks each become a Reply, the agent's chatter is handed on, and a question asked afterwards overwrites the deliverable.
- A fenced ```` ```deliverable ```` block: nests badly with ```` ```items ```` blocks and code.
- A marker line without a closing one: the chatter after it stays.
- Requiring the last Reply to be marked: a question asked afterwards erases the deliverable.
- A fallback on the last Reply when none is marked: brings the defect back.
- The rule rewritten in TypeScript for the preview: two rules to keep aligned.
- A per-Workflow flag keeping the old rule: a schema v8 for a rare case.

## Consequences

- An autonomous step (or Item) that exits `0` without a Marked reply fails with a "no deliverable: …" reason; Retry and Take over apply.
- "Step done" without a Marked reply answers `409` with a message telling the user to ask the agent for its deliverable between the tags; the step stays `waiting`.
- The resume after a refused gate counts Marked replies: it must add one, otherwise the step fails ("no new marked reply").
- The `items` block lives inside the deliverable and is checked on the extracted text.
- The Archive stores the content without the tags; the next steps receive that text. No migration: deliverables already stored stay as they are.
- `SessionDetail.deliverable` carries the preview (`null` for a session of no Workflow or with no Marked reply); the front no longer has a deliverable rule.
- Workflows launched before the change follow the new rule: on a waiting step the user asks the agent for its deliverable between the tags.

Amended by [ADR 0052](0052-a-steps-prompt-inlines-its-skills-and-puts-what-sessions-share-first.md): the fixed Deliverable instruction no longer comes after the step's prompt; it follows the Inlined skills and comes before everything that varies from step to step.
