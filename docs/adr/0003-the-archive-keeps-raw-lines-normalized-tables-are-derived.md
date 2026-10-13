# The archive keeps raw lines; normalized tables are derived

Sources delete their own session files (Claude Code drops transcripts after `cleanupPeriodDays`, 30 days by default), while vibetrace must keep every session without limit. So the SQLite store is an archive, not a rebuildable index: it stores every raw line of every session file it reads, and those raw lines are the source of truth. The normalized tables (sessions, agents, tool calls, parse issues) are derived from the raw lines and can be dropped and rebuilt by re-parsing the archive, without the original files.

## Considered Options

- Derived index only, rebuilt from the files on disk: simpler, but loses every session the source has already deleted.
- A finer normalized schema now (one row per LLM call): rejected for milestone 1. The adapters would have to change, and the raw lines let a later milestone rebuild a finer schema without loss.

## Consequences

The normalized schema mirrors the current model (usage aggregated per agent) and can change freely: a schema change is a rebuild from the raw lines. The estimated cost is never stored: only usage and the recorded cost are, and the estimate is computed at read time from the current price table, so a corrected LiteLLM price fixes past sessions too (ADR 0002 unchanged).

Amended by [ADR 0018](0018-an-llm-call-is-estimated-at-the-price-in-force-on-its-date-from-a-price-history-kept-in-the-archive.md): the estimate is still computed at read time and never stored, but each call is priced at the price in force on its date, from a Price history kept in the Archive, so a later LiteLLM price change no longer rewrites past sessions (the last sentence above no longer holds).

Amended by [ADR 0022](0022-a-source-may-keep-its-sessions-in-a-database-the-source-adapter-is-storage-agnostic-and-a-row-is-a-raw-line.md): the raw lines may come from a database's rows, one record per row, for a Source whose Session store is a database; a Source's files are read through `read_session`, and the Archive compares each file's fingerprint (a size and a version) instead of its size and modification time.
