# Arming freezes the Include commit and the Trigger manager never fetches

Spec #651 (milestone 15c, ticket #658). An Included trigger, or a local Trigger that launches an Included template, runs texts that live in a Shared repository the maintainer does not own. ADR 0042 and 0060 say nothing runs before the maintainer reviewed it; ADR 0066 lets a launch fetch. The Trigger manager runs in the background, so it must not.

## Decision

- Arming freezes the Include commit (Archive v24: nullable text `trigger_armings.includes`, JSON alias → `{repository, ref, commit}` plus `uses`, a list holding `trigger` when the Trigger itself comes from the Include and `template` for the Include the template comes from) and every text it accepts: the Trigger, the template, each skill directory and the script of a command Trigger (role `script`). The path of a text read in an extraction is prefixed with `<alias>/`, so it does not depend on the commit.
- A local Trigger that launches a local template with a Shared skill `<alias>/<skill>` freezes the cached commit of each such Include too (`uses` empty), and the texts of the template's skills, local ones and Shared ones (path `<alias>/…`). An Include of those that is not fetched makes the Trigger invalid.
- The `template:` of an Included trigger must name a template of the same Include that is in its `templates` list; a local Trigger may name any selected Included template. `trigger::check` gets the templates of the scope it checks.
- A `run` program that contains a `/` resolves in the extraction at the armed commit for an Included trigger, while the process runs at the project root. An agent Trigger reads its skills in the extraction.
- Checks and launches use the armed commit: a launch from a Trigger passes the armed Include commits to the launch path, which freezes them without resolving the ref. The Trigger manager never fetches; only "Fetch includes" and a launch from the Run box do.
- A new commit (after "Fetch includes") that changes an armed text puts the Trigger in `needs_review`; arming again freezes the new commit. A Trigger whose Include disappeared, or whose name is no longer listed, is `removed`. An Included trigger whose Include is not in the cache is invalid.

## Considered Options

1. Resolve the ref at every check: a change in the Shared repository would run without review.
2. **Chosen**: freeze the commit and the texts at Arming, compare the cached texts to them.

## Consequences

- Amends ADR 0042 and 0060: the armed texts include those of a Shared repository.
- Nothing from a Shared repository runs without review, and no background work touches the network for Includes.
- An armed Trigger needs the extraction of its armed commit to stay in the cache (it is never cleaned).
