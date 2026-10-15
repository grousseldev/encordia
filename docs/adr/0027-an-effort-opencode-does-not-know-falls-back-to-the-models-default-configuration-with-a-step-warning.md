# An Effort OpenCode does not know falls back to the model's default configuration, with a Step warning

OpenCode has no reasoning-effort flag: it has Model variants, `provider/model#variant`, and a model has the variants its provider gives it, which no command lists. A template's Effort (`low`, `medium`, `high`, `xhigh`, `max`) is passed as the variant ([ADR 0026](0026-an-opencode-step-runs-opencode-run-on-a-private-server-on-a-session-id-vibetrace-chooses-with-its-prompt-on-stdin.md)), so some models have no variant for it. `opencode run` refuses an unknown variant before any LLM call (`provider.no-route`, `Variant unavailable for <provider/model>: <variant>`, exit 1), while `opencode mini` silently replaces it with `default`. This ADR supplements [ADR 0007](0007-templates-are-validated-strictly.md): a template whose Effort does not suit its model is not invalid, since vibetrace cannot know it before OpenCode answers.

## Decision

- Autonomous step: `#<effort>` is passed at every launch of the Source (first run, refused gate, Retry, Resume, each item); nothing remembers that a model lacks a variant. When such a run exits non-zero and its last error line's message starts with `Variant unavailable for `, vibetrace runs the same unit again at once, once, on the same `--session <id>`, with the same stdin and no `#<effort>`, and writes a Step warning on the unit, `effort "<effort>" is not a variant of <provider/model>: ran with OpenCode's default`.
- The unit stays `running` through the fallback: no status change, no Status history row, and the Marked replies counted before the run are unchanged. The second process replaces the first as the unit's tracked process in the same run epoch, so Stop, Cancel and `serve`'s shutdown kill it; it carries no fallback, so a second refusal is a plain failure.
- Any other message is a plain failure, `opencode: <message>`: vibetrace never falls back on anything else.
- The Step warning is stored in the Archive (schema v14: `workflow_steps.warning` and `workflow_items.warning`, nullable text, user data), written by the engine through the writer thread (in a write of its own for the fallback, which is no status change), cleared by each new autonomous run of the unit's Source, exposed by the API (`WorkflowStepRow.warning`, `WorkflowItemRow.warning`; `null` on a repeated step, whose items carry theirs) and shown in the step and item panels and as a badge on the Workflow graph's node.
- Interactive step, Takeover, Reopen terminal (`mini`): OpenCode falls back by itself and vibetrace writes no warning (it cannot tell, and neither writes nor clears one).

## Considered Options

- Pass `#<effort>` as is and let the step fail (a Workflow blocked by a model without that variant).
- Never pass an effort (loses the effort the template asked for, wherever the model has it).
- An OpenCode-specific `variant` key in the template, or refusing `effort` for OpenCode (a second place to say the same thing, or a template that differs from the other Sources').
- Check the variants before the launch (impossible: no command lists them).
- Run again on a new session id (leaves an orphan session) against the same id (chosen).
- For interactive steps: add the variant to the common model and to `llm_calls`, with a full rebuild of the Archive (rejected: disproportionate cost, a model shared by three Sources); never pass a variant (loses a known effort).

## Consequences

- A session may keep a failed attempt, with no LLM call, before its real turn, and its user message may be there twice.
- The fallback depends on the text of OpenCode's message: if it changes, the step fails visibly with that message.
- The Step warning is a generic mechanism, reusable by other Sources.
- Interactive steps get no warning from vibetrace.
