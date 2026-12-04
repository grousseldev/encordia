# A Copilot CLI session has only an Estimated cost; premium requests (`cost`) and AIU (`totalNanoAiu`) are not Recorded costs

Copilot CLI writes, with its events, a number of premium requests (`cost`) and an amount in AIU (`totalNanoAiu`). Neither is a dollar amount, and both depend on the user's Copilot Subscription (milestone 12a, spec #522).

## Decision

- The cost of a Copilot CLI LLM call is an Estimated cost, computed from its model and tokens by the Price history and the `encordia_core::pricing` rule.
- `recorded_cost` is always `None`. `cost` and `totalNanoAiu` are not read as costs.
- A model LiteLLM does not know gives `+?`, never zero.

## Considered options

1. Estimated cost only: chosen.
2. Converting AIU to dollars and storing the result as a Recorded cost: rejected, it needs a hard-coded rate (against ADR 0002) and passes a Subscription unit off as dollars.
3. Showing premium requests or AIU next to the cost: left for later, with the Copilot Subscription (open question 4c).

## Consequences

- ADR 0002 holds: no rate is hard-coded.
- A model specific to Copilot that LiteLLM lacks gives `+?` until the Price history knows it; mapping such names to a base model is out of scope.
- Premium requests stay an open point: turning them into a Recorded cost later needs a new decision.
