# Prefer the recorded cost over the estimated cost

vibetrace never hard-codes model prices and estimates cost from the LiteLLM table. oh-my-pi already writes a cost for every LLM call, computed from its own model catalog. For an agent, vibetrace shows the recorded cost when the source wrote one for every billed LLM call, and falls back to the estimated cost otherwise. The source knows which model and tier it actually billed, including mid-session model switches, while LiteLLM keys often don't match the source's model ids.

## Considered Options

- LiteLLM only for every source: one price source, but frequent unknown-model misses and a single model per agent.
- Summing whatever recorded costs are present: rejected, because it silently undercounts when some calls lack a cost.

## Consequences

The recorded cost is never mixed with the estimated cost inside one agent: it is all or nothing per agent. The text output marks estimated costs (`~$`) so the reader can tell the two apart. The recorded cost is data read from the session file, not a price table, so the "no hard-coded prices" rule still holds.
