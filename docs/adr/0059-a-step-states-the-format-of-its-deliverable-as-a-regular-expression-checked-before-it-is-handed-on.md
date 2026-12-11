# A step states the format of its Deliverable as a regular expression, checked before it is handed on

Spec #440. A step's `deliverable` key only describes what it hands over. Nothing checks what the agent writes between `<deliverable>` and `</deliverable>`, yet later steps and, through `{{deliverable-<step>}}`, a `workflow_end` Trigger read it. A drifting Deliverable (the `spec-to-impl` Trigger once passed a French paragraph where `#<number> <url>` was expected) fails late and silently.

## Decision

- A step may state `deliverable_format`: a regular expression (`regex` crate) that the whole Deliverable must match. `^` anchors on the start, so `^Statut : OK` checks the first line. `template check` rejects an expression that does not compile, on the key's line.
- The Deliverable format is checked when the Deliverable is read, before its gate and before an `items` block is checked. An autonomous step that does not match fails, with the regular expression and the first 80 characters of the Deliverable as its reason. The Deliverable is kept on the failed step, so the user sees it (as for an invalid `items` block), and is not handed on.
- No automatic retry: Encordia never resumes the session on its own to ask for a matching Deliverable. The user uses Retry or Take over.
- An interactive step, or one taken over, is checked at "Step done": it answers `409` with the same message, the step stays `waiting`, and the user asks the agent for a matching Deliverable in the same session.
- A repeated step has one Deliverable format, checked on each item's Deliverable.
- A Workflow ended by a mismatch is `failed`: a `workflow_end` Trigger with the default `status` (`done`) launches nothing for it. One that watches `failed` still launches, and `{{deliverable-<step>}}` of the failed step holds the Deliverable kept on it, because a Trigger reads each step's stored Deliverable whatever its status: no later step receives it, but that Trigger does.
- A step without the key is never checked. The Archive does not change, and no shipped template or skill uses the key yet.

## Considered Options

- A first-line-only check, or a small vocabulary (`one-line`, `issue-ref`): rejected, less general, and a regular expression covers both.
- One automatic retry in the same session: rejected, it costs an Agent turn the user did not ask for and hides the drift.
- A check on `{{deliverable-<step>}}` in the Trigger: rejected, the template that produces the Deliverable is the one place to state its shape.
- A warning when a Deliverable a Trigger reads has no Deliverable format: not done, left to a later change.
- A regular expression on the whole Deliverable, failing the step, no retry: chosen.

## Consequences

- A hard-to-read expression in a template is the price of one general check.
- A mismatch ends a Workflow's step as `failed`: a too strict regular expression blocks it until the template is fixed.
- A frozen template carries the Deliverable format, so a Retry reuses the one the Workflow started with.
