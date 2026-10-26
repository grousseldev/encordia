# The CLI is frozen: new features go through the web interface

OpenCode becomes the third Source (milestone 9a, spec #248, ADRs 0022 and 0023). The command line was the first way to look at a Source (`sessions`, `inspect`), before `serve` and its web interface existed. Retiring those two commands is issue #247; until then they must not grow with every Source.

## Decision

- `sessions` and `inspect` stay as they are for Claude Code and oh-my-pi and gain no Source: `--source opencode` is refused by the command line there (an invalid value), and their `NotASession` hint is unchanged.
- The CLI keeps what runs `serve`: `serve`, `index` (the Archive's other writer, with `--watch`), `template check`, `token rotate` and `prices update`. `index` and `serve` take `--source omp|claude-code|opencode` and index the three Sources by default.
- A feature that needs a new Source's data is seen through the web interface and the API, not through a new `sessions` or `inspect` output.

## Considered Options

- Adding OpenCode to `inspect` as a test seam: rejected, it grows a surface that is meant to go.
- Retiring `sessions` and `inspect` within milestone 9a: rejected, it is its own feature (#247).

## Consequences

- Test seams for a new Source move to model snapshots (the `Session` an adapter builds) and the API seam (what the read routes answer); a new Source has no `inspect` snapshot.
- The CLI's `--source` of `sessions` and `inspect` (the Sources vibetrace can also run: Claude Code and oh-my-pi) and that of `index` and `serve` (every Source it indexes) are two sets, so a Source that is only observed (OpenCode, until milestones 9b and 9c) is refused where it would have nothing to show, and no Terminal, step Terminal or Workflow step is ever offered one.

## Outcome

Issue #247 retired `sessions` and `inspect`, with `CliSource` and the text tree renderer: the CLI is now `serve`, `index`, `template check`, `token rotate` and `prices update`. What `inspect` showed is in the web interface and the API.
