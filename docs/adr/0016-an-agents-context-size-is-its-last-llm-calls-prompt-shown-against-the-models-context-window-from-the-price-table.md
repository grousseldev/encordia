# An agent's context size is its last LLM call's prompt, shown against the model's context window from the price table

The Context size of an agent is `input + cache read + cache write` of its last LLM call whose size is not zero, in session file order, whatever the branch. Each adapter computes it from the usage it already reads, and the common model carries it as `Agent.context` (`tokens`, `model`, `provider` of that call).

- It is never summed across calls or agents. This is the opposite of ADR 0001's totals, which measure what was billed and do not change.
- Calls of size 0 (oh-my-pi errored calls) and Claude Code's `<synthetic>` model are skipped. For Claude Code, "last" means the last distinct API response: a response split over several lines keeps the max of each counter, as the existing deduplication does.
- It is shown against the Context window: LiteLLM's `max_input_tokens` for the model and provider of that last call, looked up with the same keys as the price. The window is resolved at read time, like the estimated cost, and never stored.
- The percentage is colored green, orange or red by thirds of the exact ratio.
- Compaction gets no special handling: the Context size drops with the first LLM call that follows it.
- Nothing is stored: no Archive change. The session detail already re-parses the raw lines (ADR 0003).

## Considered Options

1. The sum over calls: rejected, because ADR 0001's totals measure what was billed, not what the model sees.
2. A vector of every call per agent: postponed, because it duplicates `usage` and `llm_calls`, and a curve needs a chart.
3. oh-my-pi's `contextSnapshot.promptTokens`: rejected, because it is specific to one Source and equals the usage sum.
4. The window read from each Source's configuration or from the requested model: rejected, because it is outside the session files and its scope is uncertain.
5. No percentage at all: rejected by the maintainer.
6. **Chosen**: the last non-zero call's prompt, against the last call's LiteLLM window, computed at read time.

## Consequences

- The LiteLLM window is the model's maximum, not the window the Source configured. For example, Claude Code without `[1m]` runs a 200k window while LiteLLM lists 1M for `claude-sonnet-4-5`, so the percentage can be underestimated. This is a known limit.
- After a compaction, the drop shows only with the next call.
- The Price table now also yields windows, and its loader keeps entries with a window but no price.
- No Archive schema change.
- A future per-call curve can be rebuilt from the raw lines without loss (ADR 0003).
