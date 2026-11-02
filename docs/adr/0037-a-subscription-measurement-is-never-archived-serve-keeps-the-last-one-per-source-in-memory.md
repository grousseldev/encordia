# A Subscription measurement is never archived: `serve` keeps the last one per Source in memory, and only the user's tracking choice is Archive data

`serve` keeps in memory the last Subscription measurement of each Tracked Source, or the reason it is missing. Nothing of the measurement enters the Archive. Only the choice of the Tracked Sources is stored there (`subscription_sources`, user data, schema v18).

## Considered Options

1. **A raw history of the measurements in the Archive, for an evolution curve**: dropped, for lack of need, now or later.
2. **The last measurement per Source in the Archive**: rejected.
3. **Memory alone**: chosen.

## Consequences

- No curve and no after-the-fact analysis is possible.
- A restart reads Claude Code's cache again and makes a new call for OpenCode.
- The v18 migration carries only `subscription_sources`.
- The pure parser can evolve without a migration.
