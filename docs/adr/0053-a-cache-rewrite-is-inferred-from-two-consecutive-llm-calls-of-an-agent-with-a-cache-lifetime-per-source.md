# A Cache rewrite is inferred from two consecutive LLM calls of an agent, with a Cache lifetime per Source

When a step costs more than expected, its Usage tab shows the Step cost but not why. A large part can come from the prompt cache being written again: an LLM call that resends nearly all its context as cache write instead of reading it (spec #504, milestone 7d). No Source records that fact, so it is inferred at read time from the `llm_calls`, `tool_calls` and Status history the Archive already holds. No migration, no reparse.

## Decision

- **A Cache rewrite** is an LLM call that, against the previous kept call of the same agent, has the same model, a Context size not smaller, and `cache_read` under 60 % (`CACHE_REWRITE_THRESHOLD`) of that previous Context size. Calls of size zero and `<synthetic>` ones are skipped (the Cache hit rate exclusions). The first call of an agent, a model change and a compaction are never rewrites. Subagents are compared each against their own previous call.
- **Cache lifetime** per Source (`cache_lifetime`): 5 min for OpenCode, 30 min for Copilot CLI (spec #522, a constant, `cacheExpiresAt` is not read), 1 h for Claude Code and oh-my-pi (not verified, no fixture).
- **Rewrite cost** = (previous Context size − `cache_read`) × (`cache_write` price − `cache_read` price) from the Price history at the call's date, always, even for a Source that records its cost. An unknown model adds to the unknown count (`+?`).
- **Rewrite cause**, the gap running from the previous call's start to the rewrite's start, first match wins: `user` (the gap overlaps a `user`, `gate` or `stopped` interval, or its longest tool is a question tool, or the unit is interactive or taken over and that tool is not a shell tool), `tool` (gap and longest tool both exceed the Cache lifetime; the tool is named), `expired` (gap exceeds the Cache lifetime), `unknown` (otherwise). In an interactive or taken-over unit, a gap with no tool is not a `user` cause by itself.
- The rules are pure functions of `encordia-core` stats (`find_cache_rewrites`, `cache_rewrites`, `RewriteStats`); the API reads the unit's sessions' calls and tools from the Archive and adds `cache_rewrites` to `UnitStats`.

## Considered options

1. One 5-minute Cache lifetime for every Source: rejected, it would call every long Claude Code gap an `expired` rewrite.
2. The lifetime read call by call from the usage (Claude Code `ephemeral_5m` / `ephemeral_1h`): needs a migration of `llm_calls`; left for later.
3. A threshold at 50, 80 or 90 %: 60 % chosen from the measures below.
4. The price from the Recorded cost, or a 1-hour cache write price: rejected, a Recorded cost is not comparable across Sources, and the 1-hour price (`cache_creation_input_token_cost_above_1hr`) is not in `model_prices`.

## Consequences

- No migration, no change to the Sources or to the `parse_session` snapshots.
- Measures on the maintainer's Archive that set the threshold: 479 calls under 50 %, 25 between 50 and 90 %, 52,587 at 90 % or more. All 256 OpenCode rewrites have a gap over 5 min; Claude Code writes its cache for 1 h (1,212 calls out of 1,212).
- Claude Code's Rewrite cost is underestimated while the 1-hour cache write price is missing (it also biases its Estimated cost).
- oh-my-pi causes stay approximate until its cache retention is checked.
- The thresholds and lifetimes are named constants in one place.
