# Hidden projects count in the Home's totals, not in its lists

The sessions and the Workflows of a hidden project enter every total of the Home's Activity (cost, sessions, Workflow counters, Active time, Waiting time, Rework cost). They enter neither the list of the Workflows in progress (`GET /api/workflows`) nor the top of the projects by cost. The Share of a project is taken over the true total, hidden projects included, so the Shares of the top may not add up to 100 %. Sessions without a project ("No project") count in the totals, and may appear in the top.

Hiding a project stays a choice of display, as on the project list: it takes the project out of what the user browses, not out of what they spent.

## Considered Options

1. **Excluding hidden projects everywhere, as the project list does by default**: rejected. The total would lie about the spending.
2. **Counting them everywhere**: rejected. Hiding a project would no longer take it out of the view.
3. **An "Include hidden projects" checkbox**: rejected. One more setting for a single case.
4. **Chosen**: the split rule, totals with them, lists without them.

## Consequences

- The total says the true spending. The sum of the top is not the total, and the Share is relative to the true total.
- A test guarantees the invariant: the total of a Period that covers everything equals the sum of the `cost` of `GET /api/projects`, hidden projects included.
- "Hide" is a display choice, not an accounting exclusion.
