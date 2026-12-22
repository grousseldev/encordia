# Encordia fetches Shared repositories into its cache at explicit moments

Spec #651 (milestone 15a, ticket #653). Encordia never fetched (ADR 0015), but an Include names a Shared repository that Encordia does not own: its texts must come from somewhere.

## Decision

- The **Include cache** lives under `<data dir>/encordia/includes/<hash of the URL>/`: one bare clone (`repo.git`) per Shared repository and one extraction per commit (`extractions/<commit>`). The key is a hash (FNV-1a 64, 16 hex digits) of the URL as written, so two projects that include the same URL share an entry.
- Encordia fetches only at explicit moments: through the "Fetch includes" button (`POST /api/projects/{id}/includes/fetch`), at launch for a branch ref, and when a frozen commit is missing from the cache. The last two come with the launch tickets of milestone 15; this ticket gives the first.
- A fetch takes every branch and tag of the Shared repository (`git fetch <url> +refs/heads/*:refs/heads/* +refs/tags/*:refs/tags/*`), so a ref given as a branch, a tag or a SHA reachable from them resolves in the cache. It uses the user's `git` and credentials (never stored by Encordia), `GIT_TERMINAL_PROMPT=0`, and is killed after 60 s.
- Every read (`GET /api/projects/{id}/includes`, the template list, `template check`) uses the cache only. An Include whose ref resolves to no extracted commit is `not_fetched`: the project page still opens offline.
- `POST .../includes/fetch` fetches every Include and reports an error per Include (git's first stderr line); a failing Include never hides the others.

## Considered Options

1. Fetch on every read: slow, and it breaks offline use.
2. Immutable refs only (SHA): no way to follow a branch.
3. A repository managed by the user: Encordia could not tell what a Workflow ran.
4. **Chosen**: a cache fetched at explicit moments.

## Consequences

- Amends the "never fetch" invariant of ADR 0015 and extends ADR 0061: Encordia now contacts the network for Includes, only at the moments above.
- An offline Relance fails when its frozen commit is missing from the cache.
- A branch ref gives the commit of the last fetch until the next one.
