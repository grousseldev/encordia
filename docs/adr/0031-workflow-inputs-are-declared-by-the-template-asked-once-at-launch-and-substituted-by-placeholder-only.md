# Workflow inputs are declared by the template, asked once at launch and substituted by placeholder only

A template declares at its top level the **Workflow inputs** it asks for at launch, `inputs:`, a list of entries with an `id` and a `question`. The Run box asks each question once, before the Step inputs. Each text is required and non-blank, and frozen in the Archive with the Workflow (schema v16, `workflows.inputs`): a Retry or a Resume reuses the same texts, a `serve` restart included, and a different text means a new Workflow.

A Workflow input is text, never interpreted by vibetrace: a `branch` input is handed to the agents, never a checkout, a worktree or a `cwd`.

`{{id}}` is replaced in the steps' `prompt`s only, never in `deliverable`, the items' prompts or the skills. The replacement is one pass over the prompt together with `{{input}}` (ADR 0011): an inserted text is never read again, so a text that holds `{{branch}}` stays as typed. A Workflow input has no fallback section: a prompt that does not use it does not get it.

The placeholder keeps ADR 0011's syntax (`{{`, optional spaces or tabs, a name, optional spaces or tabs, `}}`, on one line, case-sensitive) and is recognised only when the name follows the id syntax; any other `{{…}}` stays plain text. `check` reports a `{{identifier}}` in a `prompt` that names neither `input` nor a declared input, and a declared input that no `prompt` uses. `check_frozen` never reports them, because a Workflow archived before this ADR may hold a literal `{{foo}}` and must stay readable, retried and resumed. The structure of `inputs` (keys, id syntax, duplicates, the reserved id `input`, the question) is checked by both.

`input` is a reserved id, so `{{input}}` keeps meaning the Step input. Input ids and step ids are separate namespaces.

The Step input is kept, and deprecated: `template check` and the template page report a **Template warning** on every step that uses it, and the `vibetrace-template` skill moves authors to `inputs`. Nothing is ever refused because of it: a template with warnings only is valid, launches, retries and resumes as before.

This amends ADR 0011 without superseding it.

## Considered Options

1. Several inputs per step: a text that several steps need would be asked once per step.
2. A complete cut-over to `inputs`, with no Step input: the frozen-template read path stays anyway, and every template's series would break.
3. A step `input` as a shorthand for `inputs`: two syntaxes for one concept.
4. Optional inputs, or inputs with a default: they need a rendering of the empty placeholder.
5. Typed inputs, or inputs vibetrace interprets (a branch checkout).
6. A one-line or several-lines field choice declared by the template.
7. An unknown `{{x}}` left as written: a typo would pass silently.
8. An error for every `{{…}}`: no literal would be possible without an escape.
9. Substitution in `deliverable` too: the deliverable describes what a step hands over, not what it was given.
10. A table rather than a JSON column for the texts.
11. Warnings through a separate function that reads the YAML again, or renaming `TemplateError` to `TemplateIssue`.
12. **Chosen**: top-level `inputs`, text only, required, frozen, substituted by placeholder in one pass in `prompt`s, checked by `check` only for placeholders.

## Consequences

- Archive schema v16 (`workflows.inputs`, JSON text, `NULL` for a Workflow with no input and for every migrated Workflow).
- Two mechanisms coexist until the Step input is removed.
- The Step input is deprecated: `template check` and the template page report it as a Template warning, without refusing anything.
- A literal `{{x}}` that looks like an input name is refused in a new template.
- Data that depends on a deliverable still goes through a gate or an interactive step.
- An agent that switches branches in the Workflow's directory because of a `branch` input acts for every step sharing that directory.
- Migrating a template from `input` to `inputs` changes its frozen text, so the next Workflow of its series carries a `template_changed` mark; accepted.
