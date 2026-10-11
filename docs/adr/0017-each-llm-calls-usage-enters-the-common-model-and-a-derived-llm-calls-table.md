# Each LLM call's usage enters the common model and a derived llm_calls table

Every agent carries its `calls`: for each LLM call, its start, end, model, provider, usage and recorded cost (with the Source's own split by token kind when it writes one: oh-my-pi does). Each adapter fills the list with the rules it already had (ADR 0001, Claude Code's deduplication, ADR 0016's exclusions), and the agent's other totals are derived from it.

- Claude Code: one call per distinct API response, after the existing deduplication (a response split over several lines keeps the max of each counter). The call has the response's own model and no recorded cost. It starts at the timestamp of the entry just before the response's first line (its own timestamp when there is none) and ends at the timestamp of its last line.
- oh-my-pi: one call per assistant message, every branch included (ADR 0001), with its own model and provider. It starts at `message.timestamp` (else the entry's timestamp) and ends at `message.completedAt`, else its start plus `message.duration`, else the entry's timestamp. Its recorded cost is `usage.cost.total`, split by kind when all four parts are present.
- Parsing stays tolerant: a missing timestamp leaves `None`, a missing counter counts as 0.
- `llm_calls`, `usage`, `recorded_cost` and `context` are derived from `calls` by one function of the core, the same for both Sources (`Agent::set_calls`):
  - `llm_calls` is the number of calls;
  - `usage` is the sum of the calls' usages;
  - `recorded_cost` is the sum of the calls' recorded totals when at least one call has one and every call that used a token has one (ADR 0002, all or nothing per agent), else `None`;
  - `context` is the last call with a non-zero Context size whose model is not `<synthetic>` (ADR 0016).
  - `model` and `provider` keep their meaning: the agent's first model.
- The Archive keeps one derived row per call in `llm_calls`, rebuilt by indexing (ADR 0003): it lands with the schema migration that follows. `inspect --json` carries each agent's `calls` as soon as the model does.
- This takes up option 2 of ADR 0016 and the per-call row ADR 0003 set aside for milestone 1.

## Considered Options

1. An aggregate per agent and model only: rejected, because it gives neither the price at the call's date, nor the curve, nor the Active time.
2. Re-reading the raw lines at each request: rejected, too slow for a whole project.
3. **Chosen**: `Agent.calls` plus the derived table `llm_calls`.

## Consequences

- The model of every call is known, where only the first one per agent was known: an agent that switches model mid-session can be priced call by call.
- The existing aggregates come from one core rule instead of one per adapter. An agent whose calls all used no token and have no recorded cost has no recorded cost (it had a recorded `0` with oh-my-pi before).
- The Archive schema migration that adds `llm_calls` rebuilds every session's derived rows from the raw layer.
- The session detail carries every agent's calls, which is a few hundred small objects for a long session.
