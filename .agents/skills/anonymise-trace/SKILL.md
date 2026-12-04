---
name: anonymise-trace
description: Turn a real Claude Code session under ~/.claude/projects/, a real oh-my-pi session under ~/.omp/agent/sessions/, a real OpenCode session of opencode.db or a real Copilot CLI session under ~/.copilot/session-state/ into an anonymized real fixture (fixtures/claude-code/projects/, fixtures/omp/sessions/, fixtures/opencode/ or fixtures/copilot/). Use when asked to add or refresh a real fixture.
disable-model-invocation: true
---

# anonymise-trace

Produces a **real fixture** (see `CONTEXT.md`) from a session actually
written by Claude Code, oh-my-pi, OpenCode or Copilot CLI, so encordia's tests run
against the format each tool really writes, not just a hand-written
approximation.

## Only personal sessions

**Never** run this on a session from a professional / client project. Only
the maintainer's own personal projects may end up in this public repo's
fixtures. If in doubt which project a session belongs to, ask before running
the script.

## Command

The format (Claude Code, oh-my-pi, OpenCode or Copilot CLI) is auto-detected from the
input itself (a SQLite database is OpenCode's, a transcript is read for its
own header); there is no mode flag.

### Claude Code

```bash
python3 .agents/skills/anonymise-trace/anonymise.py <session.jsonl> --out fixtures/claude-code/projects
```

`<session.jsonl>` is the main transcript, e.g.
`~/.claude/projects/-Users-you-code-your-app/91dd56c7-….jsonl`. The script
picks up its sibling `<sessionId>/subagents/agent-*.jsonl` and
`.meta.json` files on its own. Output goes to
`fixtures/claude-code/projects/-Users-demo-code-real-session/`, same
filenames as the input.

### oh-my-pi

```bash
python3 .agents/skills/anonymise-trace/anonymise.py <session.jsonl> --out fixtures/omp/sessions
```

`<session.jsonl>` is the main transcript, e.g.
`~/.omp/agent/sessions/-you-code-your-app/2026-…_01a0d900-….jsonl`. The
script picks up every subagent `.jsonl` file found recursively under
`<sessionId>/` (any depth, dotted ids, e.g.
`<sessionId>/DemoSubagent/DemoSubagent.NestedChild.jsonl`) on its own; every
non-`.jsonl` file (`.md`, `.json`, `.log`, `.tombstone`, `.lock.os`) is
skipped. Output goes to
`fixtures/omp/sessions/-Users-demo-code-real-omp-session/`, same relative
paths as the input — a fresh bucket, kept separate from the existing
synthetic `-Users-demo-code-omp-app/` fixture.

### Copilot CLI

```bash
python3 .agents/skills/anonymise-trace/anonymise.py <events.jsonl> --out fixtures/copilot
```

`<events.jsonl>` is the session file,
`~/.copilot/session-state/<uuid>/events.jsonl` (the only file read, never
`session-store.db`). It is a Copilot CLI session when its first line is a
`session.start` event. Subagents live in the same file (their events carry
a top-level `agentId`), so there is nothing else to pick up. Output goes to
`fixtures/copilot/real-session/events.jsonl`.

Kept verbatim: event `type`, `id`, `parentId`, `timestamp`, `agentId`, every
number, boolean and `null`; per event type, the ids and names the adapter
reads (turn and message ids, models, tool names and call ids, the
`subagent.*` ids, agent names and types, the usage record's model,
provider, initiator and token types). `session.start.context.cwd` becomes
`/Users/demo/code/real-copilot-session`; the repository, branch and commit
are redacted. Everything else (prompts, replies, reasoning, tool arguments
and results, usage ids) is `"<redacted N chars>"`, and an unknown event type
is redacted entirely.

### OpenCode

```bash
python3 .agents/skills/anonymise-trace/anonymise.py <opencode.db> --session <root ses_… id> --out fixtures/opencode
```

`<opencode.db>` is OpenCode's database, `$XDG_DATA_HOME/opencode/opencode.db`
(else `~/.local/share/opencode/opencode.db`). OpenCode keeps its sessions in
a database, not in files, so the input is the database plus `--session`, the
id of one **root** session (`parent_id` null); without `--session`, or with
the id of a child session, the script lists the root sessions and stops. It
opens the database read only (`mode=ro`, `PRAGMA query_only`, never
`immutable=1`: the newest rows live in the WAL file), reads the root and
every descendant by `parent_id` from the two v2 tables encordia reads,
`session_v2` and `session_message`, and writes **SQL text**,
`fixtures/opencode/real-session.sql` (the two `CREATE TABLE`s as OpenCode
creates them, then one `INSERT` per table); no binary `.db` is committed, the
tests load the file into a temporary database. SQLite may create or update
the `opencode.db-shm` sidecar, as for any reader of a WAL database: run the
script on a copy of `opencode.db`, `opencode.db-wal` and `opencode.db-shm`
when the originals must stay byte-for-byte untouched.

Kept verbatim: ids (`id`, `session_id`, `parent_id`, `fork_session_id`,
`fork_boundary`, the message ids and the providers' tool-call ids), the
`type` and `seq` columns, every date, number and boolean (tokens, costs, the
`session_v2` rollups), the OpenCode `version`, the agent type, the model
and provider ids and the variant, tool names and statuses, and, for a
`subagent` tool call only, `state.input.agent` (the Subagent's type) and
`state.metadata.sessionID` (the link to the session it spawned). Rewritten:
`project_id` (a hash of the repository) becomes `prj_demo` and `directory`
`/Users/demo/code/real-opencode-session`. Everything else (prompts, replies,
reasoning and its signature, tool arguments and results, `title`, `slug`,
file attachments, summaries, snapshots) is `"<redacted N chars>"`; an empty
string stays empty in every format (an empty reasoning block, which
Anthropic models write, stays one, so the fixture has no Thinking entry
the real session lacks). A message whose `data` is not JSON stays a
non-JSON redacted string, so the unreadable record stays unreadable.

The script fails with a clear message and writes nothing if the input does
not look like a session of any format (wrong extension, a line that is
not JSON, no line carrying the header each transcript format requires:
`type` + `sessionId` for Claude Code, `{"type":"session","version":<int>,...}`
for oh-my-pi; for OpenCode, a database with no `session_v2` table or a
`--session` that is not a root).

Each format's file layout and allowlist is isolated in `anonymise.py` from
the generic JSON-redaction code (`deep_redact`/`keep_only`), which no
format's section touches.

## What keeps the end of an Agent turn

A fixture must keep the facts each adapter reads as the end of an Agent turn
(ADR 0048), so the allowlist keeps them verbatim: Claude Code's
`message.stop_reason` and the `subtype` of its `system` lines, oh-my-pi's
`stopReason`, and for OpenCode the `idle` message `type` (and its `outcome`)
and the `finish` of an assistant message. Do not remove them from the
allowlist.

## Manual review before committing

The script has no automated tests: it is validated by hand on first use, and
every time you re-run it. Before committing its output:

1. Read the anonymized files. No prompt, code, file content or real path
   should remain; only structural fields (ids, timestamps, model, usage,
   tool names, `type`/`role`) are kept verbatim, and `cwd` (the transcript
   formats), oh-my-pi's `parentSession` and OpenCode's `directory` are
   rewritten to fixed demo paths. Everything else must read as
   `"<redacted N chars>"`. For OpenCode, also search the SQL for your user
   name, your project's name and any `ses_` id you do not want public.
2. Run `cargo test`: the leak test in
   `crates/encordia-core/tests/claude_code.rs` (it walks the whole
   `fixtures/` tree, so it covers every format, the OpenCode `.sql` included)
   fails if any real home path slipped through, and the relevant snapshot
   test shows what encordia makes of the session. A new OpenCode fixture is
   read by `crates/encordia-core/tests/opencode.rs` (model snapshot) and
   `OpenCodeStore` / `fixture_cases` in the API tests
   (`crates/encordia/src/opencode_store.rs`, `crates/encordia/src/api.rs`).

