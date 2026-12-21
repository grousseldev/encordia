# The Update check runs at startup of `serve` and `index`, is cached for 24 hours, can be turned off and never updates anything itself

Spec #645 (milestone 14b, ticket #647). Users kept running an old binary until they happened to look at the Releases page.

## Decision

- **When.** `serve` and `index` start a background thread before any other work; it never delays startup and never fails a command. Every error (network, HTTP status, JSON, cache I/O) is logged at `debug` and prints nothing. `template check`, `token rotate` and `prices update` never run it.
- **What.** `GET https://api.github.com/repos/grousseldev/encordia/releases/latest` with `ureq` (3 s, `User-Agent: encordia/<version>`, `Accept: application/vnd.github+json`); `/releases/latest` never returns a pre-release. The `tag_name` loses its leading `v`.
- **Cache.** `update-check.json` in `dirs::cache_dir()/encordia/`, written atomically, holds the time of the check and the published version. Fresh for 24 hours (a write time in the future counts as fresh); a damaged cache is a missing one; a failed request writes a cache with no version, so an offline machine retries once a day.
- **Message.** Only when the published version is strictly newer (semver written by hand, no dependency; a pre-release is below its final version; an unparsable version is never newer): `encordia <latest> is available (you have <current>): <command>`, once per process, on stderr.
- **Command.** From the canonical path of `current_exe()`: a path containing `/Cellar/encordia/` gives `brew upgrade encordia`; exactly `/usr/bin/encordia` gives `sudo apt update && sudo apt install --only-upgrade encordia`; anything else gives the Releases page.
- **Off.** `ENCORDIA_NO_UPDATE_CHECK` non-empty and not `0`, or `--no-update-check` on `serve` and `index`: no thread, no cache read, no request. This adds an option, not a command or an output, so ADR 0024 stands.

## Considered Options

1. Nothing: users stay on old versions.
2. A banner in the web interface: more surface, `serve` only.
3. A check on every command: noisy, and breaks offline `template check` in CI.
4. A self-update: fights the package managers.
5. **Chosen**: a quiet, cached, optional check at startup.

## Consequences

- One more network call, documented in the Privacy section of the guide and off with one variable.
- The proposed command depends on where the binary lives: an unusual install gets the Releases link.
- A short `index` run waits at its end for the check (3 s at most, never at startup), so its line is not lost.
