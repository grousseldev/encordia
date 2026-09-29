# vibetrace

**Local tool to observe and drive AI-assisted dev workflows.** See your coding
agents and their subagents as a live graph, with tokens, duration and cost for
each of them, grouped by project. The next step (milestone 3 bis b, see
Roadmap) is launching and resuming sessions from a project, in a terminal shown
in the browser next to that graph.

> Status: early work in progress (milestone 3 bis). The CLI and a local web UI
> (project list, sessions, agent graph) are available; launching sessions from
> the browser is not yet.

- **Zero config**: reads the session files your tools already write on disk.
- **Local only**: your session data never leaves your machine; the only network access
  is downloading the public LiteLLM price table (see below).
- **Sources**: Claude Code and oh-my-pi, picked with `--source` (`omp` by default).
- **Projects**: sessions are grouped by the git repository they ran in (worktrees
  count with their main repository), see Serve below.

## Try it

Requires a Rust toolchain ([rustup](https://rustup.rs)).

```sh
# List your oh-my-pi sessions (default source, ~/.omp/agent/sessions)
cargo run -- sessions

# ... or your Claude Code sessions
cargo run -- sessions --source claude-code

# Show the agent tree of one session — costs are shown by default: `$` when
# the source recorded one itself (oh-my-pi), `~$` when it is estimated from
# the LiteLLM price table (Claude Code, or an omp agent with no recorded
# cost). vibetrace downloads and caches that table itself, see below.
cargo run -- inspect --source omp ~/.omp/agent/sessions/<bucket>/<timestamp>_<session-id>.jsonl
cargo run -- inspect --source claude-code ~/.claude/projects/<project>/<session-id>.jsonl

# Try it on the bundled fixtures
cargo run -- inspect --source omp fixtures/omp/sessions/-Users-demo-code-omp-app/2026-09-20T10-00-00-000Z_01a0d900-1a2b-7000-8000-0a0b0c0d0e0f.jsonl
cargo run -- inspect --source claude-code fixtures/claude-code/projects/-Users-demo-code-demo-app/0f6c2a4e-1111-4c2b-9d3e-5a6b7c8d9e0f.jsonl
```

Example output, `--source omp` (default): the session total and each agent show their
resolved cost — `$` for a cost oh-my-pi recorded itself, `$?` when none can be resolved:

```text
session 01a0d900-1a2b-7000-8000-0a0b0c0d0e0f · OhMyPi · /Users/demo/code/omp-app
01a0d900 [main] claude-opus-5-5 · 7 LLM call(s) · 3 tool call(s) (1 failed) · 24s · in 60 · out 233 · cache read 25.5k · cache write 300 · $0.0013
├─ DemoSubagent [explore: DemoSubagent] claude-sonnet-5 · 2 LLM call(s) · 1 tool call(s) · 9s · in 12 · out 38 · cache read 2.4k · cache write 0 · $0.0002
│  └─ DemoSubagent.NestedChild [review: NestedChild] claude-haiku-5 · 2 LLM call(s) · 1 tool call(s) · 5s · in 8 · out 21 · cache read 1.6k · cache write 0 · $0.0000
└─ SmokeOpus [smoke: SmokeOpus] claude-haiku-5 · 2 LLM call(s) · 1 tool call(s) · 3s · in 9 · out 18 · cache read 0 · cache write 0 · $?

total · in 89 · out 310 · cache read 29.5k · cache write 300 · $0.0015
```

Example output, `--source claude-code`: Claude Code never records a cost itself, so
every cost is estimated from the LiteLLM price table, marked `~$`. This is the default
`inspect` output, no `--prices` needed:

```text
session 0f6c2a4e-1111-4c2b-9d3e-5a6b7c8d9e0f · ClaudeCode · /Users/demo/code/demo-app
0f6c2a4e [main] claude-sonnet-4-5-20250929 · 3 LLM call(s) · 2 tool call(s) · 1m20s · in 40 · out 270 · cache read 53.3k · cache write 4.3k · ~$0.0363
└─ a1b2c3d4 [Explore: Find config loading] claude-haiku-4-5-20251001 · 4 LLM call(s) · 3 tool call(s) (1 failed) · 1m02s · in 5.7k · out 295 · cache read 4.8k · cache write 0 · ~$0.0061
   └─ e5f6a7b8 [Explore: Check config tests] claude-haiku-4-5-20251001 · 1 LLM call(s) · 0 tool call(s) · 14s · in 800 · out 40 · cache read 0 · cache write 0 · ~$0.0008

total · in 6.5k · out 605 · cache read 58.1k · cache write 4.3k · ~$0.0432
```

**The price table.** The first time `inspect` needs one, it downloads the LiteLLM
`model_prices_and_context_window.json` and keeps it in your system cache directory
(`~/Library/Caches/vibetrace/` on macOS, `~/.cache/vibetrace/` on Linux), with a
one-line notice on stderr; it refreshes that copy automatically once it is more than
7 days old. Offline, or if a refresh fails, `inspect` warns on stderr and keeps
printing the tree with the previous cached table, or `$?` if there never was one — it
never fails because of the price table. Pass `--prices <file>` to use your own table
instead: it overrides the cache, and `inspect` then touches neither the cache nor the
network. Run `vibetrace prices update` to force a fresh download right now, whatever
the cached file's age: it reports the model count and cache path on success, and
exits with an error — leaving the previous cache untouched — on any failure.

## Archive

`vibetrace index` copies every session it finds into a local SQLite
**Archive**, so your history survives the Sources' own cleanup (Claude Code
drops transcripts after `cleanupPeriodDays`, 30 days by default):

```sh
# Index both sources (oh-my-pi then Claude Code) from their default locations
cargo run -- index

# Restrict to one source
cargo run -- index --source claude-code

# Use another archive file, e.g. for a test run
cargo run -- index --db /tmp/vibetrace-test.db
```

Each run prints one summary line per source (new/updated/unchanged/skipped
counts), then the archive path:

```text
omp: 12 new, 1 updated, 230 unchanged, 0 skipped
claude-code: 3 new, 0 updated, 50 unchanged, 1 skipped
archive: /Users/me/Library/Application Support/vibetrace/vibetrace.db
```

By default the archive lives in your system's data directory
(`~/Library/Application Support/vibetrace/vibetrace.db` on macOS,
`~/.local/share/vibetrace/vibetrace.db` on Linux), created on first use;
pass `--db <path>` to use another file. A source whose default directory
does not exist is reported with zero counts, not an error. Re-running
`index` only re-reads sessions that changed since the last run, and a
session's files stay archived even after the Source deletes them.
`sessions` and `inspect` still read straight from disk; later milestones
(live view, web UI) read from the archive.

**Live indexing.** `vibetrace index --watch` keeps the Archive up to date
while your coding agents run: it starts with the same full index as above
(same count lines and archive path), then watches every selected Source's
session directory and re-indexes it about a second after it stops writing,
printing one line per session it just added or updated, e.g.:

```text
omp: 12 new, 1 updated, 230 unchanged, 0 skipped
claude-code: 3 new, 0 updated, 50 unchanged, 1 skipped
archive: /Users/me/Library/Application Support/vibetrace/vibetrace.db
watching omp (/Users/me/.omp/agent/sessions), claude-code (/Users/me/.claude/projects); press Ctrl-C to stop
omp 7f3a91c2d4e5: updated
claude-code 0f6c2a4e-1111-4c2b-9d3e-5a6b7c8d9e0f: new
```

Both sources are watched by default, same as `index`; `--source` and `--db`
work the same way. It runs until you stop it with Ctrl-C: each session is
written in one transaction, so stopping at any moment never leaves the
Archive half-written.

## Serve

`vibetrace serve` replaces `index`/`index --watch` with one long-running
process: the same full index, then watching, while also serving the
Archive over a local HTTP API (reads, plus two small writes to declare and
hide projects) with a Server-Sent Events stream of Session changes — this
is what the web UI reads from.

```sh
# Full index, then watch, then listen on http://127.0.0.1:4317 (default)
cargo run -- serve

# Same options as `index`/`inspect`: port, source, archive file, price table
cargo run -- serve --port 4400 --source claude-code --db /tmp/vibetrace-test.db --prices prices.json
```

It binds `127.0.0.1` only (never your network), then prints the archive
path and the link to open, which carries the access token (see below):

```text
archive: /Users/me/Library/Application Support/vibetrace/vibetrace.db
listening on http://127.0.0.1:4317/?token=<64 hex characters>
```

While it runs, stdout gets the same per-source count lines as `index` as
the startup full index finishes each source, and stderr gets the
`watching ...; press Ctrl-C to stop` line and every warning, exactly like
`index --watch`. Session changes are not printed: they go to
`GET /api/events` instead.

Open the printed link in a browser for the web UI. `/` is the project
list: one row per project (name, root path, sessions, last activity,
total cost, `~$` as soon as part of it is estimated) that refreshes live as
`serve` indexes new activity; type an absolute directory path in "Add
project" to declare a project before it has any session (a path inside a
repository declares that repository), and tick "Show hidden" (`?hidden=1`)
to list hidden projects. `/projects/:projectId` is a project's page, its
sessions (marked "worktree x" when they ran in a git worktree) with a
"Hide project" / "Unhide project" button, and `/projects/none` groups the
sessions with no working directory. `/sessions` is the flat list of every
session. A session page shows the Agent graph and a detail panel with the
selected agent's model, tokens, cost, and its Timeline — every Prompt,
Reply, thinking block, Tool call (with arguments and result) and
compaction summary, in session order — and links back to its project.

**Access token.** Every `/api` route, read routes included, requires a
token, and refuses a foreign `Origin` or `Host` header (`403`), so no other
web page open in your browser can read your sessions (see Privacy). The
token is 64 hex characters in a file only your user can read
(`~/Library/Application Support/vibetrace/token` on macOS,
`~/.local/share/vibetrace/token` on Linux, whatever `--db` says), created by
the first `serve` and kept across restarts. Opening the link `serve`
printed once stores it in a `vibetrace_token` cookie (`HttpOnly;
SameSite=Strict`) and removes it from the address bar, so later visits to
`http://127.0.0.1:4317/` just work. Without a valid token the UI shows a
"Not authorized" screen and the API answers `401`. Scripts send
`Authorization: Bearer <token>` instead of a cookie:

```sh
curl -H "Authorization: Bearer $(cat ~/.local/share/vibetrace/token)" \
  http://127.0.0.1:4317/api/projects
```

`vibetrace token rotate` replaces the token and prints the token file's path.
A running `serve` keeps the old token until it is restarted, then open the
new link it prints.

**Full content, loopback only.** The UI and every endpoint below return
session content verbatim — prompts, replies and a Tool call's arguments
and result included — with nothing redacted or masked, so it may hold
secrets an agent read, ran or received. `serve` binds `127.0.0.1` only
(see above) and requires the access token: treat that port, the token
and this content like the session files on disk (see Privacy below).

**Endpoints** (all need the token, see above; a foreign `Host` or `Origin`
answers `403`, a missing or wrong token `401`):

- `GET /api/sessions`: every archived session, most recently started
  first; `project` is the session's project (`null` when it has no working
  directory) and `worktree` the worktree's name when it ran in a git
  worktree:

  ```json
  [
    {
      "source": "omp",
      "session_id": "01a0d900-1a2b-7000-8000-0a0b0c0d0e0f",
      "cwd": "/Users/demo/code/omp-app",
      "started_at": "2026-09-20T10:00:02Z",
      "ended_at": "2026-09-20T10:00:36Z",
      "main_agent_model": "claude-opus-5-5",
      "agent_count": 4,
      "llm_calls": 13,
      "usage": { "input": 89, "output": 310, "cache_read": 29500, "cache_write": 300 },
      "cost": { "kind": "recorded", "usd": 0.0014889 },
      "parse_issue_count": 0,
      "project": { "id": 3, "root": "/Users/demo/code/omp-app", "worktree": null }
    }
  ]
  ```

- `GET /api/sessions/{source}/{session_id}` (`{source}` is `omp` or
  `claude-code`): the full session, the same JSON as `inspect --json`,
  plus its `project` (same shape as above, `null` for none), each agent's
  resolved cost and the session's total, with every agent's `timeline`
  sent empty (`[]`) — fetch it from the endpoint below instead; `404` for
  an unknown session or source name:

  ```json
  {
    "session": { "...": "the inspect --json Session" },
    "project": { "id": 3, "root": "/Users/demo/code/omp-app", "worktree": null },
    "agent_costs": {
      "01a0d900-1a2b-7000-8000-0a0b0c0d0e0f": { "kind": "recorded", "usd": 0.001272 },
      "SmokeOpus": { "kind": "unknown", "usd": null },
      "...": "one entry per agent"
    },
    "total_cost": { "kind": "recorded", "usd": 0.0014889 }
  }
  ```

  A cost's `kind` is `recorded`, `estimated` or `unknown` (`usd` is
  `null` only for `unknown`), the JSON counterpart of `inspect`'s `$`,
  `~$` and `$?`.

- `GET /api/sessions/{source}/{session_id}/agents/{agent_id}` (`{agent_id}`
  is percent-encoded, so an oh-my-pi dotted id like
  `DemoSubagent.NestedChild` works unchanged): one agent's full Timeline,
  in session file order, never cut by the server; `404` for an unknown
  source, session or agent id:

  ```json
  {
    "agent_id": "DemoSubagent.NestedChild",
    "timeline": [
      {
        "kind": "prompt",
        "timestamp": "2026-09-20T10:00:31Z",
        "text": "Check test coverage for the --verbose flag."
      },
      {
        "kind": "tool_call",
        "timestamp": "2026-09-20T10:00:33Z",
        "id": "toolu_read2",
        "name": "read",
        "arguments": { "path": "src/config.rs" },
        "result": { "content": "config.rs diff looks fine", "is_error": false }
      },
      {
        "kind": "reply",
        "timestamp": "2026-09-20T10:00:36Z",
        "text": "Coverage looks adequate for the new flag."
      }
    ]
  }
  ```

  `kind` is `prompt`, `reply`, `thinking`, `tool_call` or
  `compaction_summary`; every entry carries an optional `timestamp`
  (local time in the UI, `?` when absent). A `tool_call`'s `arguments`
  is the Source's own JSON, and its `result` is `{"content", "is_error"}`
  or `null` when no result was seen yet (still running or interrupted).

- `GET /api/events`: `text/event-stream`, one `session-change` event per
  Session change, including those the startup full index finds:

  ```text
  event: session-change
  data: {"source":"omp","session_id":"01a0d900-1a2b-7000-8000-0a0b0c0d0e0f","kind":"updated"}
  ```

  A `resync` event (`event: resync`, `data: {}`) means your connection
  fell behind the stream: refetch `/api/sessions` and `/api/projects` instead of trusting
  further changes. Idle connections get axum's default keep-alive
  comments.

- `GET /api/projects`: every project, hidden ones included, most recent
  activity first (a declared project with no session last), plus a "No
  project" row (`id` and `root` `null`) when some session has no working
  directory. `cost` is the sum of the recorded and estimated costs of every
  agent, `estimated` as soon as any part is (`unknown` when none is
  known); `declared` is `true` for a project added by hand:

  ```json
  [
    {
      "id": 3,
      "root": "/Users/demo/code/omp-app",
      "session_count": 12,
      "last_activity": "2026-09-20T10:00:36Z",
      "cost": { "kind": "estimated", "usd": 1.42 },
      "declared": false,
      "hidden": false
    }
  ]
  ```

- `GET /api/projects/{project_id}` (`{project_id}` is the numeric id, or
  `none` for "No project"): `{ "project": <row above>, "sessions": [...] }`,
  the sessions being `GET /api/sessions` rows in the same order; `404` for
  an unknown id.
- `POST /api/projects` with `{"path": "/abs/dir"}` (JSON): declares the
  project of that directory, resolved like a session's working directory
  (its symlinks resolved first, as a Source records working directories),
  so a path inside a repository gives the repository's project. `201` with
  the project row when it was created, `200` when it already existed (its
  id and sessions are kept, and it is shown again if it was hidden); `400`
  with a plain-text message when the path is not absolute, does not exist
  or is not a directory.
- `PATCH /api/projects/{project_id}` with `{"hidden": true|false}` (JSON):
  hides or unhides a project, nothing else changes and its sessions stay in
  the Archive and in `/api/sessions`. `200` with the project row; `404` for
  an unknown id; `400` for `none`, which cannot be hidden.

Ctrl-C shuts `serve` down gracefully, including any open `/api/events`
connection. A real Archive error while indexing or watching makes it
print the error, shut down and exit non-zero, like `index --watch`.

## Roadmap

1. Index all your history in SQLite.
2. Live updates + local web server (`vibetrace serve`).
3. Web UI: sessions, agent graph, detail panel (prompts, tool calls; diffs postponed).
3 bis. Projects and launched sessions: the project list and page (done),
   then launching and resuming sessions in a terminal shown in the browser.
4. Multi-session dashboard and critical path.

Later: workflow templates and their execution, re-run a subagent with an
edited prompt, control a running agent.

## Development

```sh
cargo test              # Rust tests (snapshot tests use insta); also
                         # regenerates the ts-rs bindings in web/src/bindings/
cargo insta review      # accept snapshot changes (cargo install cargo-insta)
cargo clippy --all-targets
```

Front loop: run the server, then Vite's dev server against it (it proxies
`/api` there, see `web/vite.config.ts`), and run the front's own tests. The
proxy adds the access token to what it forwards, from your environment:
export the token `serve` printed in its link (or `vibetrace token rotate`'s
file) as `VIBETRACE_TOKEN` before `npm run dev`, or every `/api` call
answers `401`. It also rewrites `Host` and `Origin` to the server's own and
refuses a request from a foreign `Origin`.

```sh
cargo run -- serve                     # prints http://127.0.0.1:4317/?token=<token>
cd web && npm install
VIBETRACE_TOKEN=<token> npm run dev    # http://127.0.0.1:5173
cd web && npm test                     # Vitest
```

A release build needs a built front first: `npm ci && npm run build` in
`web/`, before `cargo build --release` embeds `web/dist` into the binary
(a debug build works without it, serving a placeholder page instead).

Layout: `crates/vibetrace-core` (model + source adapters), `crates/vibetrace`
(CLI, HTTP API, embedded front), `web/` (React UI), `fixtures/` (test
sessions), `docs/` (design notes, in French).

## Privacy

vibetrace reads your agent transcripts, which may contain code, prompts and
secrets. It never sends them anywhere. `vibetrace index` copies that data
verbatim into the local SQLite Archive (`vibetrace.db`, see above): treat it
like your session files, and be careful before sharing it, fixtures or
exports.

`serve` exposes that content over HTTP on `127.0.0.1` only, so binding
loopback is not the whole protection: any web page open in your browser
could otherwise reach `localhost` (DNS rebinding, cross-site requests).
Every `/api` route therefore checks the `Host` and `Origin` headers and
requires the access token, a `0600` file in the data directory (see Serve).
Keep the token file, and any link `serve` printed, private; if it leaks,
run `vibetrace token rotate` and restart `serve`.

## License

Licensed under either of [Apache License 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option.
