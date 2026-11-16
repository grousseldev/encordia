# Trigger kinds are an internal extension point, declared under one `when` key

A Trigger (spec #387, milestone 10) is a versioned file, `.vibetrace/triggers/<name>.yaml`, that launches a Workflow of one Template when a condition holds. Four conditions are planned: a cron due time, the end of a Workflow, the result of a command and what an agent finds. They share a shape (a key, an optional Subject, values) and differ by what they watch and what they do. Each is shipped alone (10a: cron and Workflow end, 10b: command, 10c: agent), so the file format has to name the kind without any kind being assumed.

## Decision

- A kind is Rust code. Its pure rules live in `vibetrace-core` (the `trigger` module) and its sensor does the I/O in the binary, like `SourceAdapter` for the Sources. There is no plugin and no user script acting as a kind.
- A file names exactly one kind, as the only key of its `when` mapping. Zero or several kinds is an error, and so is a kind that is not available yet: it is refused with the list of the available kinds, so a file written for a later release is rejected, never half run.
- Trigger files are validated strictly, by `vibetrace template check` (ADR 0007 extended, ADR 0024 respected: no new command). Every error is reported with its line, and the exit status is non-zero when any template or trigger is invalid. Without a file argument it checks every template, then every trigger under a `trigger <name>:` heading; with a file, the file is a trigger when it has a top-level `when` key, and a template otherwise.
- Value markers keep the single marker rule of ADR 0031 (`{{id}}` with `a-z`, `0-9` and `-`, one pass, an inserted text never read again). A marker names `key`, `subject` or a value of the kind (for a Workflow end: `workflow-id`, `workflow-name`, `workflow-status` and `deliverable-<step>`, which must name a step of the watched template). The kinds with dynamic values declare them in `values`, with the id rule, not repeating and never `key` or `subject`.
- The cron rule is hand-written in `vibetrace-core`, because `croner`'s DST handling differs from the decided rule (a time that does not exist is skipped, a repeated hour fires once), it declares no MSRV and it brings two more dependencies.
- The Workflow ends of a repository must not form a cycle: the edges watched template to launched template of every `workflow_end` trigger, a trigger that launches what it watches included. The triggers are added in file name order, and the first one whose edge closes a cycle gets the error, on its `workflow_end` line.

## Considered Options

1. Plugins, or user scripts as kinds: rejected, a kind needs vibetrace's own rules (deduplication, Subjects, Firings) and a script would have to be trusted at every Arming.
2. Nothing generic until a second kind exists: rejected, the file format and the `when` key would change at the second kind, and the files already written with them.
3. Dotted value names (`{{workflow.id}}`): rejected, they would need a second marker syntax next to ADR 0031's.
4. `croner` for the cron rule: rejected, see above.
5. **Chosen**: kinds as an internal extension point under one `when` key, validated by `template check`.

## Consequences

- Adding a kind is a vibetrace release. A kind that is not available is a validation error, never silently ignored.
- `template check` reads `.vibetrace/triggers/` as well as `.vibetrace/workflows/`; the repository's templates and the other triggers are always read, for the references and the cycle rule.
- A trigger can only launch a template that is valid and that declares Workflow inputs, not a Step input (deprecated since ADR 0031): a trigger cannot give one.
- Version 1 of the file has the top-level keys `version`, `description`, `when`, `template`, `name` and `inputs`, and no others. The Workflow directory is never a field (it is a local choice, made at Arming).

Refined by [ADR 0049](0049-a-manual-check-is-a-trigger-check-the-user-asks-for-a-command-or-agent-trigger-without-every-is-checked-only-by-hand.md): `every` is optional for `command` and `agent` (manual only).
