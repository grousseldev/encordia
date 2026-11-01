# The Activity of a Period dates cost by LLM call and Workflows by launch; the browser gives the bounds, the server does the sums

The Home (milestone 4a, spec #344) shows the Activity of a Period, every project together. Two rules attach a figure to a Period, and one rule says who computes.

- **Cost, the top of the projects and the sessions are dated by the LLM calls.** A call counts when it starts in `[from, to)`: a call exactly on `from` counts, a call exactly on `to` does not. A session counts in the Sessions card when it has at least one LLM call in the Period. The cost follows the common price rule (the Recorded cost if there is one, else the Estimated cost at the price in force on the call's date; a sum is estimated as soon as one of its parts is; a call of an unknown model adds to `+?` and is never counted as zero). A project's "last" activity is its last LLM call in the Period.
- **The Workflow counters, the Active time, the Waiting time and the Rework cost are dated by the launch of the Workflow**, counted whole, with its current status. A Workflow launched before the Period that costs inside it counts in the cost, not in the counters. The share of the Rework cost is taken over the Step cost of the Workflows launched in the Period, not over the Cost card.
- **The browser gives the bounds, the server does the sums.** The browser computes `from` (local midnight of day D − (N − 1)) and `to` (local midnight of the day after today) in its own time zone, N being 7 or 30, and sends them as RFC 3339 instants: `GET /api/stats?from=…&to=…` (`400` when one is missing or malformed, or when `from` is not before `to`). The server computes every figure in a pure function of `vibetrace-core::stats` that reuses `CallsStats` and the rules of milestone 7b, and the web carries no rule of computation or attachment. `GET /api/workflows[?status=…]` lists the Workflows in progress of the non-hidden projects, each read through `workflows::view` so that its status, Elapsed time and Step cost are the Workflow page's.

## Considered Options

1. **Everything dated by LLM call**: rejected. The Status history and the counters of milestone 7b would have to be cut by date.
2. **Everything dated by launch**: rejected. The cost of a long Workflow would sit at the wrong place in time.
3. **A single `GET /api/home` route**: rejected. The Workflows in progress and the Activity do not share a parameter, and the first one is useful on its own.
4. **Generalizing `GET /api/projects/{id}/stats` to every project, with 15-minute buckets that the browser sums** (the model of the Stats tab, milestone 7c, ADR 0020): rejected. The browser would carry rules of computation, and the Workflows would not be covered.
5. **Chosen**: two routes, `GET /api/workflows` and `GET /api/stats` with bounds; cost dated by call, Workflows by launch.

## Consequences

- A Workflow that straddles two Periods counts in the cost of both, but in the counters of one only. Each card says its rule in its subtitle (LLM calls dated in the Period, or Workflows launched in the Period), so two cards need not add up.
- The share of the Rework cost is relative to the Workflows launched in the Period, not to the Cost card.
- The web carries no rule of computation, but every change of Period costs one more request.
- This is not the model of a project's Stats tab (ADR 0020), where the browser groups the buckets.
- No migration, no new SSE event, no write.
