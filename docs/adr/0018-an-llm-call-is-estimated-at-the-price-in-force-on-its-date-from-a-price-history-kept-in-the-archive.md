# An LLM call is estimated at the price in force on its date, from a Price history kept in the Archive

`model_prices` is user data in the Archive (indexing and rebuilds never read, rebuild or delete it): one row per LiteLLM key and `valid_from`, with the four per-token prices and the Context window (`max_input_tokens`). A row is added only when a model's price or Context window changes. Each time `serve` loads a Price table from the cache, it records it: a key gets a row when it has none, or when its values differ from its newest row's and `valid_from` (the cache file's modification time, that is when the table was downloaded) is later than that row's. A key that disappears from LiteLLM keeps its last row.

The price and the Context window at a call's date are resolved at read time by `PriceHistory` (`price_at`, `context_window_at`). The estimated cost is never stored.

- `serve` records the table on its own write connection at startup, before the writer thread exists, then builds its `PriceHistory` from `model_prices`. The history is complete before the first request, and the writer's full index never delays it. With no table at all (offline, no cache) it uses what the Archive holds.
- A call is priced at its `started_at`, else its `ended_at`. The Context window of an agent is that of the call its Context size comes from (ADR 0016), at that call's date.
- `serve --prices <file>` replaces the history with `PriceHistory::single` of that file: one version valid at every date. It records nothing.
- `index`, `inspect` and `prices update` never touch `model_prices`. `inspect` prices with `PriceHistory::single` of the current table (or `--prices`), so it never needs the Archive. A table `prices update` downloads enters the history at the next `serve` start.

## Considered Options

1. The current prices (status quo): rejected, because a price rise would rewrite the past.
2. Storing the estimated cost at indexing: rejected, because a session indexed late takes the day's price and a model added later stays unknown.
3. Full copies of the table: rejected, at about 3 MB per version, around 150 MB a year.
4. Rebuilding the history from LiteLLM's git history: rejected, because it needs the network and is complex.
5. **Chosen**: rows per model, added only on a change, with the price at the call's date computed at read time.

## Consequences

- A call before every known version, or of a model the table did not know then, takes the model's oldest known version (a documented approximation). The first `serve` after the upgrade starts the history at the cached table's download date, so every older call is priced at that table.
- It amends ADR 0003: the estimated cost no longer follows the current prices, a later LiteLLM change does not rewrite past sessions.
- The recorded cost stays first (ADR 0002, all or nothing per agent).
- An unknown part is flagged, never counted as zero (ADR 0017).
- Offline, the Archive alone prices every call.
