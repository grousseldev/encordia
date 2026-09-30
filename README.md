# vibetrace

**Local tool to observe and drive AI-assisted dev workflows.** See your coding
agents and their subagents as a live graph, with tokens, duration and cost for
each of them, grouped by project, and launch or resume sessions from a project
in a terminal shown in the browser next to that graph.

> Status: early work in progress (milestone 5). The CLI and a local web UI
> (project list, sessions, agent graph, launching and resuming sessions in a
> browser terminal, workflow templates and their step graph) are available.

- **Zero config**: reads the session files your tools already write on disk.
- **Local only**: your session data never leaves your machine; the only network access
  is downloading the public LiteLLM price table (see below).
- **Sources**: Claude Code and oh-my-pi, picked with `--source` (`omp` by default).
- **Projects**: sessions are grouped by the git repository they ran in (worktrees
  count with their main repository), see Serve below.
- **Drive sessions**: launch a new session or resume one in the Source's own
  interface, in a terminal of the web UI (macOS and Linux), see Serve below.
- **Workflow templates**: describe your team's agent workflow in a YAML file
  versioned in the repository, validate it with `vibetrace template check`
  and see it as a graph, see Templates below (describing and showing only:
  vibetrace does not run templates yet).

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

## Templates

A **Template** describes a **Workflow**: the ordered **Steps** of a team's
agent workflow, each with its Source, model, effort, skills, prompt and
**Deliverable**, and the steps it needs. It lives in your repository, next
to the code it is reviewed with: `.vibetrace/workflows/<name>.yaml` at the
repository root. The file name without `.yaml` is the template's name (`a-z`,
`0-9` and `-`, not starting with `-`), a repository may hold several, only
`*.yaml` files directly in that directory count (`.yml` and subdirectories
are ignored). This repository's own `/feature` workflow is the reference
case: `.vibetrace/workflows/feature.yaml`.

```yaml
version: 1                      # required, only 1 is supported
description: Develop one feature from idea to PR   # optional
steps:                          # required, not empty, in the order you want them shown
  - id: grill                   # a-z, 0-9 and "-", not starting with "-", unique
    source: claude-code         # claude-code | omp
    model: claude-opus-5-5      # free text, never checked against a model list
    effort: high                # low | medium | high | xhigh | max
    skills: [grilling]          # optional: skills the repository has
    interactive: true           # required: waits for the user, or runs alone
    gate: true                  # optional, false by default: the user approves the deliverable
    prompt: |                   # required: the step's initial prompt
      Grill the maintainer on the feature idea…
    deliverable: |              # optional: what the step hands over to the next ones
      Every decision taken: milestone, scope, test seams…
  - id: spec
    needs: [grill]              # optional: the steps that must finish first
    source: claude-code
    model: claude-opus-5-5
    effort: high
    interactive: false
    prompt: Write the spec as a GitHub issue.
    deliverable: The spec issue number.
  - id: tickets
    needs: [spec]
    source: omp
    model: claude-sonnet-5-5
    effort: medium
    interactive: false
    prompt: Split the spec into tickets.
    deliverable: One line per ticket.
  - id: branch
    needs: [spec]               # like `tickets`: the two are parallel
    source: omp
    model: claude-sonnet-5-5
    effort: low
    interactive: false
    prompt: Create the feature branch.
  - id: implement
    needs: [tickets, branch]
    for_each: tickets           # optional: once per item of that step's deliverable; must be in `needs`
    source: claude-code
    model: claude-sonnet-5-5
    effort: high
    interactive: false
    prompt: Implement one ticket.
```

Steps that do not need each other are parallel: parallelism follows from
`needs`, it is never declared. `source` is written like the CLI's
`--source`. A skill is a directory holding a `SKILL.md` in
`.agents/skills/<name>/` or `.claude/skills/<name>/` of the repository.

**Strict validation.** Unlike session files, which vibetrace reads
tolerantly (their formats are not stable), a template is written by the team
that runs it, so a silently ignored typo would run a step with the wrong
model, skills or order (ADR 0007). Everything else is an error, reported
with its line: an unknown key (`skils`, `need`), a missing required key
(`version`, `steps`, and per step `id`, `source`, `model`, `effort`,
`interactive`, `prompt`), a value of the wrong type or an empty string (an
unquoted number is not text: write `id: "12"`, since YAML would read
`model: 0x10` as 16), an
unknown `source` or `effort` (the message lists the accepted values), a
malformed or duplicate step id or template name, a duplicate entry in
`needs` or `skills`, a `needs` or `for_each` naming no step, a `for_each`
step not listed in its own `needs`, a dependency cycle (the steps in it are
named), a skill the repository does not have, an unsupported `version`
(reported alone) and a YAML syntax error. Nothing checks that a model
exists.

**`vibetrace template check [--project <dir>] [<file>]`** validates
templates and lists every error in one run:

```sh
# Every template of the repository holding the current directory
# (the nearest ancestor with a .git, a worktree's own root included)
cargo run -- template check

# Another repository, without cd-ing into it
cargo run -- template check --project ~/code/my-app

# One file only, wherever it is (its file name without .yaml is its name);
# its skills are still looked up in the repository
cargo run -- template check --project ~/code/my-app draft.yaml
```

It prints, on stdout, one block per template in name order (its name and
path, then `ok` with its step count, or its errors one per line, `line <n>:
<message>`, or the message alone when it has no line), then a summary line.
This repository's reference template:

```text
feature (/Users/me/code/vibetrace/.vibetrace/workflows/feature.yaml)
  ok (9 steps)
1 template(s) checked, 0 invalid
```

and a template with errors (`fixtures/templates/.vibetrace/workflows/unknown-keys.yaml`):

```text
unknown-keys (fixtures/templates/.vibetrace/workflows/unknown-keys.yaml)
  line 2: unknown key "descripton" at the top level, expected version, description, steps
  line 10: step "first": unknown key "skils", expected id, source, model, effort, interactive, prompt, skills, needs, gate, for_each, deliverable
  line 11: step "first": unknown key "need", expected id, source, model, effort, interactive, prompt, skills, needs, gate, for_each, deliverable
  line 12: step "second": missing required key "model"
  line 12: step "second": missing required key "interactive"
  line 16: step #3: missing required key "id"
1 template(s) checked, 1 invalid
```

The exit status is `0` when every checked template is valid, so the command
fits a CI job. It is non-zero (with a message on stderr) when any template is
invalid, when `<file>` does not exist, when no template is found (the message
names the directory searched: a wrong path in CI is not a green build), and
when the current directory is not in a git working tree and `--project` is
not given.

The web UI shows the same templates without the command: see Serve below
(a project page lists them, a template page draws its steps as a graph).

## Serve

`vibetrace serve` replaces `index`/`index --watch` with one long-running
process: the same full index, then watching, while also serving the
Archive over a local HTTP API (reads, plus small writes to declare and
hide projects and to launch, resume and close Terminals) with a
Server-Sent Events stream of Session and Terminal changes and one
WebSocket per open Terminal — this is what the web UI reads from.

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
"Hide project" / "Unhide project" button, a "New session" button and its
Terminals (see below) and its "Templates" section (see below);
`/projects/none` groups the sessions with no working directory, and has
neither Terminals nor Templates. `/sessions` is the flat list of every
session. A session page shows the Agent graph and a detail panel with the
selected agent's model, tokens, cost, and its Timeline — every Prompt,
Reply, thinking block, Tool call (with arguments and result) and
compaction summary, in session order — links back to its project, and a
"Resume" button. A session that ran in one of vibetrace's Terminals
(launched, resumed, or begun there after `/clear`) is marked "launched" in
every session list and on its page, next to the Session name if you gave
one; that mark and name are kept even if the Source deletes the session
file.

**Templates in the UI.** A project page's "Templates" section lists the
templates found in the project's root (the main repository, even when
the project's sessions ran in worktrees): one row per template with its
name, description and step count, or "invalid · N errors" for a template
that does not validate; when there is none, it says templates go in
`.vibetrace/workflows/<name>.yaml`. A row opens
`/projects/:projectId/templates/:name`, the template's page: its steps as a
graph laid out top-down, like the Agent graph, one node per step showing its
id, Source, model, effort, skills and badges (interactive, gate, "× N" on a
`for_each` step, naming the step it repeats), one edge per `needs` entry,
so parallel steps sit side by side. Clicking a step opens a side panel
(`?step=<id>` in the address) with its fields, its prompt and its
deliverable as plain text. An invalid template shows its errors, with their
lines, instead of the graph; an unknown template shows "template not
found". Templates are read from disk at each request: nothing is
archived, and the page does not refresh by itself (reload it after editing
a file).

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

**Launching and resuming sessions.** On a project page, "New session"
opens a form: Source (Claude Code or oh-my-pi), model (free text, with
suggestions from the models already seen in the Archive for that Source;
empty means the Source's own default), working directory (the project root
or one of the project's worktrees known from its sessions and still on
disk, never a free path) and an optional Session name. Submitting starts
the Source's own interactive interface in a **Terminal** and opens its
control screen. "Resume" on a session page does the same for that
session: `--resume` on the same session (never a fork), in the working
directory it recorded, with an optional model and Session name (an empty
name keeps the name the session already had). It is offered for sessions
that have a project; when the session is already the current session of a
running Terminal, the page shows "Open terminal" instead, and resuming it
through the API starts no second process.

What runs is `claude` or `omp`, found in the `PATH` of the shell that
started `serve` (it is looked up at each launch, so installing it while
`serve` runs is enough), as the direct child of a pseudo-terminal, with
`serve`'s environment plus `TERM=xterm-256color`. There is no shell in
between: the model, name and session id are passed as separate arguments
(Claude Code gets `--session-id <uuid>` for a new session, `--model`, and
`--name` with the Session name; oh-my-pi gets `--model` or `--resume=<id>`,
and has no flag for a name or a session id, so its Session name is only
kept and shown by vibetrace). A model is 1 to 200 characters from letters,
digits and `._-:/@[]`, not starting with `-`; a Session name is at most
100 characters, without control characters. Launching needs a Unix
pseudo-terminal: macOS and Linux only.

**Control screen** (`/terminals/:terminalId`). The Terminal on the left (a
real terminal emulator: colours, cursor, keyboard, paste, resized to its
panel), the live Agent graph of the Terminal's current session on the
right, with its detail panel collapsed until you pick an agent. The header
shows the project link, Source, working directory, state (running, or
exited with its code) and a Close button. The graph shows "waiting for
session" until the Terminal's session is known and archived, and switches
to the new session when you clear the conversation; a strip lists the
Terminal's previous sessions as links to their session pages. A stale link
shows "Terminal not found" with a link back. A project page lists its
Terminals (Source, working directory, current session, state, link to the
control screen, Close), live.

**Terminal lifetime.** A Terminal lives in `serve`, not in the tab: closing
or reloading the tab, or opening the control screen in a second tab,
reattaches to the same Terminal and replays its last 256 KiB of output, and
you can type in any tab (the PTY starts at 80x24 and takes the size of the
last view that resized). When the Source exits, the Terminal stays visible
with its exit code until you click Close, which also kills the Source if it
still runs (`SIGHUP`, then `SIGKILL` 3 seconds later). Stopping `serve`
(Ctrl-C) does the same to every Source it started, so none is left
running. Terminals are never persisted: after a restart of `serve` they are
gone (their sessions stay in the Archive and can be resumed). A view that
cannot keep up with the output is disconnected and reconnects by itself,
getting the replay again, as the browser does after a network hiccup.

**Following sessions.** Which session a Terminal runs is read, about once a
second, from the Source's own runtime state files: Claude Code's
`~/.claude/sessions/<pid>.json` (its process id) and oh-my-pi's
`~/.omp/agent/terminal-sessions/<tty>`. A file last modified before the
Terminal started is ignored (pids and tty names are reused). Every session
a Terminal runs is recorded in the Archive as a **Launched session**: at
launch for Claude Code (it is given its `--session-id`), when the state
file names it for oh-my-pi and for any session begun after `/clear`. The
requested model and the Session name go to the Terminal's first session
only; the requested model is stored but not shown.

**Endpoints** (all need the token, see above; a foreign `Host` or `Origin`
answers `403`, a missing or wrong token `401`):

- `GET /api/sessions`: every archived session, most recently started
  first; `project` is the session's project (`null` when it has no working
  directory) and `worktree` the worktree's name when it ran in a git
  worktree; `launched` says whether the session ran in a Terminal and
  `name` is its Session name (`null` when not launched or launched
  unnamed):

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
      "project": { "id": 3, "root": "/Users/demo/code/omp-app", "worktree": null },
      "launched": true,
      "name": "graph fix"
    }
  ]
  ```

- `GET /api/sessions/{source}/{session_id}` (`{source}` is `omp` or
  `claude-code`): the full session, the same JSON as `inspect --json`,
  plus its `project` (same shape as above, `null` for none), its
  `launched` and `name` (as above), each agent's resolved cost and the
  session's total, with every agent's `timeline` sent empty (`[]`) — fetch
  it from the endpoint below instead; `404` for an unknown session or
  source name:

  ```json
  {
    "session": { "...": "the inspect --json Session" },
    "project": { "id": 3, "root": "/Users/demo/code/omp-app", "worktree": null },
    "launched": true,
    "name": "graph fix",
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

  and one `terminal-change` event whenever a Terminal is opened, closed,
  exits, or its current session changes (once the Launched session is
  recorded when the Terminal opens with a known session or changes
  session):

  ```text
  event: terminal-change
  data: {"terminal_id":"9c1f5e0a7b2d4c6e8a0b1c2d3e4f5a6b","project_id":3}
  ```

  A `resync` event (`event: resync`, `data: {}`) means your connection
  fell behind the stream: refetch `/api/sessions`, `/api/projects` and
  `/api/terminals` instead of trusting further changes. Idle connections
  get axum's default keep-alive comments.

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
  `none` for "No project"): `{ "project": <row above>, "sessions": [...],
  "worktrees": [...] }`, the sessions being `GET /api/sessions` rows in the
  same order and `worktrees` the git worktrees of the project's sessions
  that still exist on disk (each once, sorted by name), the directories a
  Terminal may run in besides the project root (`[]` for "No project"):

  ```json
  "worktrees": [{ "name": "feat-graph", "path": "/Users/demo/code/omp-app-feat-graph" }]
  ```

  `404` for an unknown id.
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
- `GET /api/projects/{project_id}/templates`: the templates of the
  project's repository, in name order (`404` for an unknown id and for
  `none`, which has no repository). They are read from `.vibetrace/workflows/`
  in the project's root at each request, validated like `template check`
  does, with the skills of that root. An invalid template is listed too:
  its `step_count` is `null` and its `errors` are not empty (`line` is
  `null` when the error belongs to no line); its `description` is given
  when it could still be read, `null` otherwise. `[]` when the project has
  no template or its root no longer exists:

  ```json
  [
    {
      "name": "feature",
      "description": "Develop one feature from idea to PR (the /feature workflow)",
      "step_count": 9,
      "errors": []
    },
    {
      "name": "hotfix",
      "description": null,
      "step_count": null,
      "errors": [
        { "line": 12, "message": "step \"second\": missing required key \"model\"" },
        { "line": null, "message": "missing required key \"steps\"" }
      ]
    }
  ]
  ```

- `GET /api/projects/{project_id}/templates/{name}` (`{name}` is a name
  from the listing above): one template with its steps, `{"name",
  "description", "steps": [...] | null, "errors": [...]}`. A valid
  template has `steps` (in template order, defaults applied: `gate` is
  `false`, `skills` and `needs` are `[]`, `for_each` and `deliverable` are
  `null` when absent) and `errors` is `[]`; an invalid one has `steps`
  `null` and its `errors`, and still answers `200`: an invalid template is
  a normal state, not a failure of the request. `404` for an unknown id,
  for `none` and for a name that is not in the listing (the name is only
  compared to the listed names, never turned into a path, so `../x` is
  just an unknown name):

  ```json
  {
    "name": "feature",
    "description": "Develop one feature from idea to PR (the /feature workflow)",
    "steps": [
      {
        "id": "grill",
        "source": "claude-code",
        "model": "claude-opus-5-5",
        "effort": "high",
        "interactive": true,
        "gate": true,
        "skills": ["grilling", "domain-modeling"],
        "needs": ["preflight"],
        "for_each": null,
        "prompt": "Grill the maintainer on the feature idea…\n",
        "deliverable": "Every decision taken: the milestone, the scope…\n"
      }
    ],
    "errors": []
  }
  ```

  `source` is `claude-code` or `omp`, `effort` is `low`, `medium`, `high`,
  `xhigh` or `max`.
- `POST /api/terminals` (JSON, like the other writes): starts a Terminal
  and answers `{"terminal_id": "<32 hex characters>"}`. Two bodies. A
  launch, `{"project_id": 3, "cwd": "/abs/dir", "source": "claude-code" |
  "omp", "model"?: "...", "name"?: "..."}`: `cwd` must be the project's
  root or one of its `worktrees`. A resume, `{"resume": {"source":
  "omp", "session_id": "..."}, "model"?: "...", "name"?: "..."}`: the
  session runs in its recorded working directory. Answers: `201` a
  Terminal started; `200` (resume only) the session is the current
  session of a running Terminal, that Terminal's id is returned, nothing
  is started and the model and name are ignored; `400` invalid model,
  name or source, or a `cwd` outside the project; `404` unknown project,
  or session not archived; `422` the program is not on `serve`'s `PATH`,
  the directory does not exist, or (resume) the session has no recorded
  working directory or no project; `500` the PTY or process could not be
  created. Error messages are plain text.
- `GET /api/terminals[?project_id=3]`: the project's Terminals (every
  Terminal without `project_id`), most recently started first; `GET
  /api/terminals/{terminal_id}` one of them, `404` if unknown:

  ```json
  {
    "id": "9c1f5e0a7b2d4c6e8a0b1c2d3e4f5a6b",
    "project_id": 3,
    "source": "claude-code",
    "cwd": "/Users/demo/code/omp-app",
    "started_at": "2026-09-30T09:12:44Z",
    "state": "running",
    "exit_code": null,
    "current_session": "5b0c6d1e-7f2a-4c3b-8d4e-9f0a1b2c3d4e",
    "previous_sessions": []
  }
  ```

  `state` is `running` or `exited`; `exit_code` is `null` while it runs
  and when a signal killed the Source. `current_session` is `null` until
  the Source's state file names one (at once for Claude Code, which is
  given its session id); `previous_sessions` lists the earlier ones, most
  recent first.
- `DELETE /api/terminals/{terminal_id}`: closes the Terminal (kills the
  Source if it still runs, then forgets the Terminal): `204`, `404` if
  unknown.
- `GET /api/terminals/{terminal_id}/ws`: WebSocket upgrade to attach a view
  to the Terminal (`404` for an unknown Terminal, before upgrading).
  Besides the token, `Host` and `Origin` checks, the request must carry an
  `Origin` header (`403` without): a WebSocket has no CORS, and a browser
  always sends one, so only vibetrace's own page can attach. The browser
  sends the `vibetrace_token` cookie itself; scripts use `Authorization:
  Bearer`. Server to client: binary messages are terminal output (the
  buffered replay first, then live output); a text message
  `{"type": "exit", "exit_code": 3}` says the Source is gone
  (`exit_code` is `null` when a signal killed it). Client to server:
  binary messages are input bytes for the PTY; a text message
  `{"type": "resize", "cols": 120, "rows": 40}` resizes it (non-zero
  sizes). Any other text message is ignored.

Ctrl-C shuts `serve` down gracefully, including any open `/api/events`
connection and Terminal WebSocket, and stops every Terminal's Source (see
Terminal lifetime). A real Archive error while indexing or watching makes
it print the error, shut down and exit non-zero, like `index --watch`.

## Roadmap

1. Index all your history in SQLite.
2. Live updates + local web server (`vibetrace serve`).
3. Web UI: sessions, agent graph, detail panel (prompts, tool calls; diffs postponed).
3 bis. Projects and launched sessions: the project list and page, then
   launching and resuming sessions in a terminal shown in the browser, with a
   control screen (terminal + live agent graph) (done).
4. Multi-session dashboard and critical path (postponed after 5: it will
   use the cost of each workflow step).
5. Workflow templates: the YAML format, its strict validation
   (`vibetrace template check`) and the planned workflow as a graph in the UI
   (done). Running them is milestone 6.

Later: running workflow templates (one session per step), the cost of each
step, re-run a subagent with an edited prompt, control a running agent.

## Development

```sh
cargo test              # Rust tests (snapshot tests use insta); also
                         # regenerates the ts-rs bindings in web/src/bindings/
cargo insta review      # accept snapshot changes (cargo install cargo-insta)
cargo clippy --all-targets
```

Front loop: run the server, then Vite's dev server against it (it proxies
`/api`, and the Terminal WebSocket with it, there, see
`web/vite.config.ts`), and run the front's own tests. The proxy adds the
access token to what it forwards, from your environment: export the token
`serve` printed in its link (or `vibetrace token rotate`'s file) as
`VIBETRACE_TOKEN` before `npm run dev`, or every `/api` call answers `401`.
It also rewrites `Host` and `Origin` to the server's own and refuses a
request from a foreign `Origin`, WebSocket upgrades included.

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
That includes what starts a process: launching a Terminal and typing into
one (its WebSocket) are behind the same checks, and the WebSocket also
requires an `Origin`. Keep the token file, and any link `serve` printed,
private; if it leaks, run `vibetrace token rotate` and restart `serve`.

## License

Licensed under either of [Apache License 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option.
