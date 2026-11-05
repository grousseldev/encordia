# Templates are validated strictly

A template is rejected as a whole when it has any error: unknown key, missing `version: 1` or required field, unknown Source or effort, duplicate or malformed step id, unknown `needs` or `for_each` step, a `for_each` naming a step that is itself repeated, a cycle, or a skill not found in the repository. Every error is reported, with its line when known. This deliberately differs from the tolerant parsing of session files: session formats belong to the Sources and change without notice, so vibetrace must never fail on them, whereas a template is written by the team that runs it, and a typo silently ignored would make a step run with the wrong model, skills or order.

## Consequences

- Validation is pure (in `vibetrace-core`), except the checks that read the repository (skills), which live in the `vibetrace` binary.
- A template that fails validation is still listed, with its errors, so the user sees why it has no graph.

Supplemented by [ADR 0027](0027-an-effort-opencode-does-not-know-falls-back-to-the-models-default-configuration-with-a-step-warning.md): an OpenCode step's model shape and permissions are validated too ([ADR 0026](0026-an-opencode-step-runs-opencode-run-on-a-private-server-on-a-session-id-vibetrace-chooses-with-its-prompt-on-stdin.md)), and an Effort OpenCode does not know as a Model variant is not an error: the autonomous step runs on the model's default configuration, with a Step warning.

Supplemented by [ADR 0044](0044-trigger-kinds-are-an-internal-extension-point-declared-under-one-when-key.md): trigger files are validated strictly too, by `template check`.
