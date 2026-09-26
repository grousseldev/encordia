# The archive keeps raw lines; normalized tables are derived

Sources delete their own session files (Claude Code drops transcripts after `cleanupPeriodDays`, 30 days by default), while vibetrace must keep every session without limit. So the SQLite store is an archive, not a rebuildable index: it stores every raw line of every session file it reads, and those raw lines are the source of truth. The normalized tables (sessions, agents, tool calls, parse issues) are derived from the raw lines and can be dropped and rebuilt by re-parsing the archive, without the original files.

## Considered Options

- Derived index only, rebuilt from the files on disk: simpler, but loses every session the source has already deleted.
- A finer normalized schema now (one row per LLM call): rejected for milestone 1. The adapters would have to change, and the raw lines let a later milestone rebuild a finer schema without loss.

## Consequences

The normalized schema mirrors the current model (usage aggregated per agent) and can change freely: a schema change is a rebuild from the raw lines. The estimated cost is never stored: only usage and the recorded cost are, and the estimate is computed at read time from the current price table, so a corrected LiteLLM price fixes past sessions too (ADR 0002 unchanged).
