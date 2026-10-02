# Templates are validated strictly

A template is rejected as a whole when it has any error: unknown key, missing `version: 1` or required field, unknown Source or effort, duplicate or malformed step id, unknown `needs` or `for_each` step, a `for_each` naming a step that is itself repeated, a cycle, or a skill not found in the repository. Every error is reported, with its line when known. This deliberately differs from the tolerant parsing of session files: session formats belong to the Sources and change without notice, so vibetrace must never fail on them, whereas a template is written by the team that runs it, and a typo silently ignored would make a step run with the wrong model, skills or order.

## Consequences

- Validation is pure (in `vibetrace-core`), except the checks that read the repository (skills), which live in the `vibetrace` binary.
- A template that fails validation is still listed, with its errors, so the user sees why it has no graph.
