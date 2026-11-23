# A step's input is asked at launch, frozen, and enters the prompt through `{{input}}` or its own section

A step declares `input`, a question. The text answering it is typed when the Workflow is launched, required and non-blank, and frozen in the Archive with the Workflow: a different text means a new Workflow.

The text replaces `{{input}}` in the step's prompt (inner spaces and tabs tolerated: `{{ input }}`). When the prompt holds no placeholder, the text is added in an `## Input` section, between the step's text and the deliverables of previous steps. `input` is the only name recognised: any other `{{…}}` stays as written, and nothing else is ever substituted. A `{{input}}` in the prompt of a step that declares no `input` is a template error, so a placeholder is never sent unfilled.

The frozen text is in every prompt vibetrace builds for the step, so Retry and Resume reuse the same text.

## Considered Options

- An input asked when the step starts, with a new `waiting_for: "input"`: it needs a new state across the whole life cycle (Stop, Resume, Retry, Takeover, Workflow status), and reacting to a deliverable is already the role of a gate or an interactive step.
- A section only: it prevents placing the text inside a sentence of the prompt.
- A mandatory placeholder: it forces touching every prompt.
- `inputs` at the template level, shared between steps: one input per step is enough.
- A general template language with several variables: a language and an escape mechanism to design for a single need.
- An input editable at a Retry: it contradicts the frozen template.

## Consequences

- No new step status.
- A different text needs a new Workflow.
- An input that depends on a deliverable goes through a gate or an interactive step.
- A typo such as `{{inptu}}` is not reported.
- A richer template language will need a new ADR.
- The Archive moves to schema v7.

Amended by [ADR 0031](0031-workflow-inputs-are-declared-by-the-template-asked-once-at-launch-and-substituted-by-placeholder-only.md): a template may also declare Workflow inputs at its top level, shared by every step (its considered options "`inputs` at the template level" and "several variables" no longer hold for them), and a `{{identifier}}` that names no input is an error of `check` (the last consequence, the unreported typo, no longer holds). The step `input` keeps working unchanged, and is deprecated.

Amended by [ADR 0052](0052-a-steps-prompt-inlines-its-skills-and-puts-what-sessions-share-first.md): the prompt starts with the Inlined skills, then the fixed Deliverable instruction, then what varies (the step's prompt with its placeholders replaced, `## Input` when there is no placeholder, and the rest), so the order described above no longer holds.
