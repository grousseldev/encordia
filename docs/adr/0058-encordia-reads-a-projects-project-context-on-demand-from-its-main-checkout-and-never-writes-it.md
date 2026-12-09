# Encordia reads a project's Project context on demand from its main checkout and never writes it

Milestone 13 (spec #570) shows a project's Project context in the web UI. The Project context lives in `.encordia/context/` of the project's main checkout, excluded from git, and agents write it through the `project-context` skills. Encordia, which already reads git and session files without writing them (ADR 0015), only has to read it.

## Decision

- Encordia reads `state.md`, `tools.md` and the `*.md` files directly under `entries/` of `.encordia/context/`, under the project's root, on every `GET /api/projects/{id}/context` request. Nothing is cached, archived or pushed by an event.
- The read is tolerant: unknown front matter keys are ignored, an entry with no readable front matter is listed with its file name as title and flagged, a missing or unreadable `generated` gives an unknown freshness.
- Encordia never writes into the Project context nor the repository. Agents write the entries and their links, as Markdown built from `refs.md`, a technical file the API does not read.
- Symbolic links inside `.encordia/context/` are skipped, never followed, and a file over 1 MiB is not read.
- Freshness is `generated` (RFC 3339, or a date alone read as midnight UTC) and the count of the project's Workflows that ended `done` after it, one read-only Archive query.
- This cites [ADR 0015](0015-encordia-reads-a-projects-repository-status-on-demand-and-never-writes-to-the-repository.md)'s on-demand, read-only principle without amending it.

## Considered Options

- A `links.yaml` with regexes resolved server-side: rejected, two engines (the skill and the server) to keep in agreement.
- `context-check.sh` rules ported to Rust, with a "Problems" block: rejected, two sources of truth for the format.
- An SSE event on file changes: rejected, heavy; refetching on window focus and on a `workflow-change` of the project is enough.
- A setup button in the UI: rejected, it would write into the repository.
- Read on demand, tolerant, read-only: chosen.

## Consequences

- Existing entries have no links until a refresh rewrites them.
- A wrong URL in `refs.md` is copied into every entry written after it.
- The format is checked only by `context-check.sh`, not by Encordia.
- An armed `journal-refresh` Trigger turns `removed`, and `project-context-refresh` must be armed.
- Symbolic links are skipped and files over 1 MiB are not read.
