# The OpenCode Source: a Session is a root session with its descendants, and a fork's copied rows are not its LLM calls

OpenCode v2 keeps its sessions in the SQLite database `opencode.db` (milestone 9a, spec #248; ADR 0022 lets a Source keep its sessions in a database). This ADR says what a Session is for OpenCode and how its rows become the common model. It refines [ADR 0001](0001-count-every-llm-call-in-the-session-file.md) and applies [ADR 0002](0002-prefer-the-recorded-cost-over-the-estimated-cost.md).

## Decision

- **v2 tables only.** `OpenCodeAdapter` reads `session_v2` and `session_message`, never OpenCode's v1 tables (`session`, `message`, `part`) nor its legacy JSON `storage/`, and never the rollups of `session_v2` (`cost`, `tokens_*`): every figure is summed per call. A database without `session_v2` is a store error (`SourceError::Store`).
- **A Session is a root row plus its descendants.** A root is a `session_v2` row without `parent_id`; its descendants are found by `parent_id`. A descendant is never a Session of its own, it is a Subagent of the Session (its Agent id is its `ses_…` id; its spawning tool call is found by `metadata.sessionID`). A row whose parent does not exist is a root, so no session is lost. A fork (`fork_session_id`) is its own Session, and its rows dated before its own creation are copies of the original session: neither LLM calls nor Timeline entries.
- **One assistant row is one LLM call** (ADR 0001): `model.id`, `model.providerID`, `time.created` and `time.completed` (no end while it streams), and the usage `input`, `output + reasoning` (OpenCode's `output` excludes the reasoning, which is billed as output: no new counter), `cache.read`, `cache.write`.
- **The Timeline follows the rows in `seq` order.** A `tool` block of an assistant row is a Tool call (`state.input` as its arguments, the block's `time.created` as its date, `time.completed` as its `ended_at`) with a Tool result once it is `completed` (its text content) or `error` (its error text, an error result); a `streaming` or `running` tool has no result yet. A `shell` row, a command the user ran, is a Tool call named `shell` with its output as result once completed. A `compaction` row is a Compaction summary only once `completed` (`running` and `failed` add nothing) and, when it has `tokens`, also an LLM call with its `model` and `cost`: the compaction request is paid for (ADR 0001).
- **Each call's `cost` is a Recorded cost**, total only: OpenCode writes no split by token kind, so the cost by kind of a recorded OpenCode cost is "unsplit". ADR 0002 applies as it is, all or nothing per agent: one call with tokens and no `cost` makes the whole agent estimated from the Price history; a recorded `0` is a recorded cost. OpenCode's possible double counting of reasoning for some OpenAI models (upstream #17566) is its data and is not corrected.
- **The database is opened read only** (`SQLITE_OPEN_READ_ONLY`, `PRAGMA query_only`, a busy timeout of 1 s) and never written. Each read runs in one read transaction. Like any reader of a WAL database, SQLite may create or update the `opencode.db-shm` sidecar.
- **A Session file is one session's rows**, one JSON record per line (the `session_v2` row, then its `session_message` rows in `seq` order, columns as stored and the table name), so `parse_session` stays pure on the Archive's raw lines. Its fingerprint is its number of message rows and the latest `time_updated` of its rows and of its session row, because `session_v2.time_updated` alone is pinned by OpenCode on some internal updates.

## Considered Options

- Each `session_v2` row as its own Session: rejected, a subagent would be a separate session and the Agent graph would lose it.
- Counting a fork's copied rows, the letter of ADR 0001: rejected, every fork would inflate the project's cost and its Stats. Keeping them in the fork's Timeline marked "copied": rejected, that history is in the original session.
- A `reasoning` token counter: rejected, it needs a schema v14 and touches the other Sources.
- Also reading the v1 tables or the v1 JSON: rejected, it would double the sessions OpenCode imported into v2.

## Consequences

- The Agent graph works unchanged; project cost and Stats are not inflated by forks; a fork's Timeline starts at the fork.
- v1-only history is invisible until OpenCode itself imports it into `session_v2`.
- A recorded OpenCode cost has no split by token kind.
- SQLite may touch `opencode.db-shm`; vibetrace never writes `opencode.db` nor its WAL.
