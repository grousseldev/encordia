# A Subscription measurement is read per Source: from the Source's cache, else, on opt-in, with the Source's own access token, never refreshed, stored or written

A Subscription measurement is read from the Source's own cache when the Source keeps one (Claude Code: `~/.claude.json`; never the macOS Keychain, never `~/.claude/.credentials.json`, never the network). Otherwise, and only if the user tracks the Source and has confirmed, vibetrace reads the Source's access token from its store on each check, read-only (OpenCode: `opencode.db`, the `access` and `expires` fields only), and calls the provider's usage endpoint with it under an honest `User-Agent` (`vibetrace/<version>`, never Claude Code's). The token is never refreshed, stored, logged, returned by the API or written. An expired token triggers no call.

## Considered Options

1. **Zero config, the caches alone**: rejected. The Pro account used through OpenCode would stay invisible.
2. **A vibetrace-owned OAuth login** (PKCE, a token kept in a `0600` file): rejected.
3. **Reusing the Source's token**: chosen.
4. **oh-my-pi's caches**: rejected for 4c.
5. **The macOS Keychain for Claude Code**: rejected.
6. **Refreshing the token**: rejected. The rotation would log the Source out, and it would mean writing into its store.
7. **A spoofed `User-Agent`**: rejected.

## Consequences

- It is the first time vibetrace reads a secret and calls an undocumented endpoint. Anthropic's usage-policy risk on subscription tokens is accepted for the sole reading of the usage, on opt-in with explicit consent.
- OpenCode's measurement is up to date only if OpenCode ran in the last hours, since the token expires.
- An endpoint that changes or refuses makes the Source "unknown", without breaking anything.
- The read-only rule of the Session stores still holds (ADR 0022).
