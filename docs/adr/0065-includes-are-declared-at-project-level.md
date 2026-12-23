# Includes are declared at project level

Spec #651 (milestone 15a, ticket #652). The same templates, Triggers and skills were copied into each project's `.encordia/` and `.agents/skills/`, and the copies drifted.

## Decision

- One file, `.encordia/includes.yaml`: `version: 1` and `includes`, a list of `{name, repository, ref, templates, triggers}`. `name` (the alias) follows the id rule; `templates` and `triggers` are file names without extension. `name`, `repository` and `ref` are required.
- Selection by name, one level: the Shared repository's own `includes.yaml` is ignored.
- A template or Trigger name taken twice (locally or by another Include) is a `template check` error at the line of the name. An Included template keeps its name.
- Validation is strict (ADR 0007): known keys only, required keys, types, with the line of each error. `encordia_core::includes::check_includes` is pure; `template check` prints an `includes (<path>)` block after the templates and Triggers.

## Considered Options

1. An `include` key in each template (GitLab style): the frozen text of a template would no longer be self-contained.
2. A local path or a git submodule: ties the project to a checkout layout.
3. A YAML `extends` merge: hides what a template really says.
4. **Chosen**: one project-level file, selection by name.

## Consequences

- The frozen text of an Included template stays readable and strict validation holds.
- Names must be listed one by one.
- This ticket validates the file only; the Include cache, fetching and launching come in the next slices (ADR 0066 and 0067).
