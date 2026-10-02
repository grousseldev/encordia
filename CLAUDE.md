# CLAUDE.md

Guidance for AI coding agents working on vibetrace.

## Project
vibetrace is a local, open-source tool to observe and drive AI-assisted dev
workflows: it reads the session files written by coding agents (Claude Code,
then oh-my-pi), shows agents/subagents as a graph with tokens, duration and
cost, groups sessions by project, (milestone 3 bis b, ADR 0004) launches
and resumes sessions from the browser, (milestone 5, ADRs 0006/0007)
reads and validates workflow Templates versioned in a repository, and
(milestone 6a, ADR 0008) runs their autonomous steps: a Workflow is one
execution of a Template, run inside `serve`. Design
notes (in French): `docs/besoin-fonctionnel.md`, `docs/architecture.md`;
milestones and their status: `docs/roadmap.md`.

## Conventions
- Talk to the maintainer in French. Code, comments, commit messages and README stay in English.
- Keep the Rust simple: owned data (`String`, `Vec`), `.clone()` is fine,
  no lifetimes in structs, no advanced generics or macros, threads + channels
  rather than shared state.

## Commands
- `cargo test`: all tests. Snapshot tests use insta: `cargo insta review`.
- `cargo clippy --all-targets -- -D warnings` and `cargo fmt` must pass (CI).
- `cargo run -- inspect <session.jsonl> --source omp [--prices prices.json] [--json]`
  (default source is `omp`; use `--source claude-code` for Claude Code sessions)
- `cargo run -- sessions --source omp [--root <dir>]` (same default note; `--source claude-code` for Claude Code)
- `cargo run -- prices update`: force a fresh download of the price table now,
  whatever the cached file's age (`inspect` downloads and caches it automatically
  unless `--prices` is given).
- `cargo run -- index [--source omp|claude-code] [--db <path>] [--watch]`: copy
  sessions into the local SQLite Archive (both sources by default, unlike the
  other commands; default archive path is the system data dir). `--watch`
  keeps indexing after the full index, printing each Session change until
  Ctrl-C.
- `cargo run -- serve [--port 4317] [--source omp|claude-code] [--db <path>] [--prices prices.json]`:
  full index then watch (like `index --watch`, both sources by default),
  while serving the Archive on `http://127.0.0.1:<port>` until Ctrl-C:
  `GET /api/sessions`, `GET /api/sessions/{source}/{session_id}`,
  `GET /api/sessions/{source}/{session_id}/agents/{agent_id}`,
  `GET /api/events` SSE (`session-change`, `terminal-change`,
  `workflow-change`, `resync`), the
  project routes `GET/POST /api/projects`, `GET /api/projects/{id|none}`,
  `PATCH /api/projects/{id}` (declare/hide, through the writer thread), and
  the Terminal routes (launch or resume a session in a server-side PTY):
  `POST/GET /api/terminals`, `GET/DELETE /api/terminals/{id}` and the
  WebSocket `GET /api/terminals/{id}/ws` (binary = PTY bytes, JSON text =
  `resize`/`exit`; it also needs an `Origin` header, `403` without). A resume
  (`POST /api/terminals` with `resume`) answers `409` with a message
  naming the Workflow when the session is that of a step that is `running`
  or waiting for the user: a step's session is reopened from its Workflow
  only (a step `pending`, `done`, `failed`, `stopped` or waiting for its
  gate resumes as a Launched session). Launching
  is macOS/Linux only and runs `claude`/`omp` from `serve`'s `PATH`; `serve`
  kills every Terminal's process on shutdown. A `TerminalRow` also carries
  `workflow: {id, name, step_id} | null` (non-null for a Terminal that runs a
  Workflow step, 6b: such a Terminal records no Launched session and tells
  `serve` of its session changes, Source exit and close; nothing opens one
  yet). The two read-only Template
  routes `GET /api/projects/{id}/templates` (`[{name, description,
  step_count, errors}]`, invalid ones included, `[]` when none) and
  `GET /api/projects/{id}/templates/{name}` (`{name, description, steps,
  errors}`, `200` even when invalid; `404` for an unknown project, `none` or
  an unlisted name) read `.vibetrace/workflows/` from the project root at
  each request (no cache, no Archive table, no SSE event). `serve` also
  runs Workflows (ADR 0008) from those templates, through the routes
  `POST /api/projects/{id}/workflows` (`{template, name?, cwd}`: `201
  {id}`; `400` for a bad name or a `cwd` that is neither the project's
  root nor one of its worktrees; `404` for an unknown project, `none` or
  an unlisted template; `422` for an invalid template, a
  step on a Source this `serve` does not index (`--source`), a skill that
  is gone (skill paths are resolved once, at launch) or a directory that is
  gone), `GET /api/projects/{id}/workflows` (`[{id, name, template_name,
  status, started_at, ended_at}]`, newest first), `GET /api/workflows/{id}`
  (`{id, name, project_id, template_name, cwd, status, stop_reason,
  started_at, ended_at, steps: [{step, status, waiting_for, can_take_over,
  session, deliverable, failure, started_at, ended_at, taken_over_at,
  terminal}]}`, steps in the frozen template's order; `waiting_for` is
  `"gate" | "user" | null` (`null` unless the step is `waiting`),
  `can_take_over` the pure rule of `vibetrace_core::execution`,
  `taken_over_at` the date of a Takeover (`null` for a step not taken over)
  and `terminal` `{id, state: "running" |
  "exited"} | null` (the step's open Terminal, `null` otherwise)),
  `POST /api/workflows/{id}/steps/{step_id}/approve` (`204`; `409`
  when the step is not `waiting` or waits for the user
  (`waiting_for: "user"`); `404` for an unknown Workflow or step),
  `POST .../refuse` (`{comment}`: `204`; `400` for an empty comment; `409`
  and `404` as for approve), `POST .../done` (`204`: the step's last
  non-empty Reply, read after `IndexNow`, is its deliverable, the step is
  `done`, its dependants start, then its Terminal is closed; `409` with a
  message when the step is not waiting for the user, another done of it is
  in progress, or it has no session, no session in the Archive or no Reply,
  or, for a step another repeats over, its last Reply holds no valid items
  block (the message lists every error and its line)
  (the step stays `waiting`); `500` when the Archive cannot be indexed or
  read (the step stays `waiting`); `404` as for approve), `POST .../reopen`
  (resumes the session the step follows with the step's flags and no
  prompt in a new Terminal: `201 {terminal_id}`, an exited Terminal the
  step left behind being closed; `200 {terminal_id}` with the Terminal that
  still runs the session, nothing started; `409` when the step is not
  waiting for the user or has no session yet; `422` for a program not on
  `PATH` or a directory that is gone; `404` as for approve),
  `POST .../takeover` (takes over an autonomous step that `failed` with a
  session or waits for its gate: resumes its session, never a fork, in a
  new step Terminal with the step's flags and no prompt: `201
  {terminal_id}`; the step is then `waiting_for: "user"` with
  `taken_over_at` set and its failure reason kept, and a failed Workflow
  is `waiting` again with no end date, all in one write once the Terminal
  is open; approve and refuse then answer `409`, "Step done" approves it
  and accepts the last Reply even without a new one; a Workflow the
  engine no longer holds is reloaded from the Archive, the skill paths of
  its `pending` steps resolved again from the project root; `409` with a
  message when the step is interactive, `pending`/`running`/`done`/
  `stopped`, already taken over, without a session, when its Workflow is
  stopped, when its session is not in the Archive or when a Terminal runs
  it; `422` for a program not on `PATH`, a directory that is gone or a
  skill of a `pending` step that is gone (named);
  `404` as for approve) and
  `POST /api/workflows/{id}/stop` (`204`;
  `409` when the Workflow is already `done`, `failed` or `stopped`; `404`).
  The SSE event `workflow-change` (`{workflow_id, project_id}`) announces
  every change of a Workflow. Session rows and the session detail carry
  `workflow: {id, name, step_id} | null`. An interactive step is not a
  process: the engine opens a step Terminal (Source's own interface, the
  built prompt after `--`, in the Workflow's directory) once its needs are
  done and the step is `waiting` for the user (`waiting_for: "user"`); the
  Source exiting leaves it `waiting` (`terminal.state: "exited"`), a
  Terminal that cannot start (program, directory) fails it with the reason,
  and `workflow-change` is also sent when the Terminal opens, exits or is
  closed. After a `/clear` the Terminal runs a new session: the step
  follows it (`workflow-change` is sent, "Step done" reads that one and
  reopen resumes it). The engine runs each autonomous
  step as its own process: `claude -p --output-format stream-json
  --verbose --session-id/--resume` or `omp -p --mode json [--resume=<id>]`,
  the prompt last after `--`, from `serve`'s `PATH` and environment, in the
  Workflow's directory. It reads the deliverable (last Reply of the main
  agent) from the Archive once the process exited, and **kills every
  running step's process group on shutdown** (`SIGTERM`, then `SIGKILL`
  after 3 s), as it does for Terminals; a Workflow's Stop and `serve`'s
  shutdown also close the Terminals of its interactive steps (`SIGHUP`,
  then `SIGKILL` after 3 s, as `DELETE /api/terminals/{id}`), answer only
  once no Source is left, and mark the `waiting` steps `stopped`; a
  Workflow left in progress by a previous `serve` (a `waiting` step
  included) is marked stopped (reason `serve`) at startup.
  A step with `for_each: <step>` (ADR 0010; it needs that step without
  listing it) runs once per item of the items block (a fenced
  ```` ```items ```` YAML list of `id`, `needs`, `prompt`) that step's
  deliverable must hold: the block is checked when the deliverable is read
  (an invalid or missing one fails an autonomous upstream step with every
  error and its line, before any gate), the items are frozen in the Archive
  (schema v6) when that step is `done`, and the repeated step then runs one
  session per item, one at a time, in an order their `needs` allow, each
  like a step, with an `## Item <id>` section in its prompt; a failed item
  fails the step and leaves the others `pending`; the steps after it get
  every item's deliverable. `WorkflowStepRow` carries `items` (`null` until
  frozen), `current_item`, `can_retry` and `earlier_sessions`, and for a
  repeated step `status` is derived from its items while `waiting_for`,
  `can_take_over`, `session`, `failure`, `taken_over_at` and `terminal` are
  those of its current item; session rows and `TerminalRow.workflow` carry
  `item_id`. A gated repeated step asks one gate per item; an interactive
  one opens one step Terminal per item (linked to the item), ended with
  "Step done", and Reopen terminal and Take over act on the current item
  (a failed item taken over, then ended with "Step done", lets the
  remaining items run on their own). `POST /api/workflows/{id}/steps/{step_id}/retry`
  runs a `failed` step again (for a repeated step, its failed item, the done
  items kept) in a new session built from its prompt, never a resume: the
  failed session becomes an earlier session of the step or item
  (`replaced_by: "retry"`, its failure kept with it), the step is cleared of
  its failure and end date, and a failed Workflow, which a reload from the
  Archive brings back like Takeover's, is running again with no end date;
  other branches may still be running. `204` once it runs again or waits in
  its Terminal (a program missing from `PATH` fails it again, as at launch);
  `409` with a message when the step (item) is not `failed` or the Workflow
  is stopped ("resume the workflow first"); `422` naming a directory that is
  gone, a Source `serve` does not index (for the step or a pending one) or a
  skill that is gone (those of the step and of the pending steps are
  resolved again from the project's root); `404` as for approve; `500` when
  the Archive cannot be read. Every refusal changes nothing.
  `POST /api/workflows/{id}/resume` puts a `stopped` Workflow (by the user,
  or because `serve` stopped, a stop before schema v6 included) back in
  progress: `204`; `409` with a message when it is not stopped or its Stop
  is still ending its processes; `422` naming a directory that is gone, a
  Source `serve` does not index or a skill that is gone, for the steps that
  are neither `done` nor `failed`; `404` for an unknown Workflow; `500`
  when the Archive cannot be read or written. The checks change nothing;
  then, in one write, the stop reason and end date are cleared and each
  `stopped` step (for a repeated step, its current item, the done items
  kept) follows `vibetrace_core::execution::resume_action`: a step that
  waited for its gate waits for it again with its deliverable; a step whose
  process the stop killed runs again in a new session from its prompt (the
  killed session becomes an earlier session, `replaced_by: resume`); a
  step that waited for the user (interactive, or taken over) gets its
  Terminal reopened on its session, or opened on its prompt when it had
  none. Then the `pending` steps whose needs are done start; `failed`
  steps stay failed (Retry and Take over apply). A Terminal or process
  that cannot start fails its step with the reason, as at launch.
  Every `/api` route needs the access token (`vibetrace_token` cookie or
  `Authorization: Bearer`): `401` without it, `403` for a foreign
  `Origin`/`Host`. It prints
  `listening on http://127.0.0.1:<port>/?token=<token>`: open that link once.
- `cargo run -- template check [--project <dir>] [<file>]`: validate
  workflow Templates (`.vibetrace/workflows/<name>.yaml`) and print every
  error with its line. Without `<file>`, every template of the repository
  (`--project <dir>`, else the nearest ancestor of the current directory
  holding `.git`, a worktree's root included; skills are read from
  `.agents/skills/` and `.claude/skills/` there); with `<file>`, only that
  file (its stem is its name). Exit status: non-zero when any template is
  invalid, when `<file>` does not exist or when no template is found.
  A `gate: true` on an `interactive` step is an error on the `gate` line:
  ending an interactive step approves it (ADR 0009), so it has no gate.
  `cargo test` checks this repository's `.vibetrace/workflows/feature.yaml`.
  `for_each: <step>` implies the dependency on that step (ADR 0010): the
  validated step's `needs` holds it, appended after the listed ones, once
  (listing it too stays valid), so every consumer of `needs` (cycles, the
  default `deliverables_from`, its ancestors) sees it. A `for_each` naming a
  step that has a `for_each` itself is an error on the `for_each` line
  (`step "c": "for_each" names "b", which is itself repeated: add a step
  that needs "b" and lists the items`): the items of a step are listed by a
  step that runs once.
  A Step also takes two optional fields (spec #97). `permissions:
  default|edits|all` is what its session may do unattended: `default`
  passes no flag (the Source's own settings apply), `edits` is Claude
  Code's `--permission-mode acceptEdits` / oh-my-pi's `--approval-mode
  write` (which still refuses `bash` in a non-interactive run: a step that
  runs commands needs `all`), `all` is `--permission-mode
  bypassPermissions` / `--approval-mode yolo`. Permissions come from the
  repository, so review templates like code. `deliverables_from: [<step
  id>, …]` names the steps whose deliverables the prompt gets (default the
  direct `needs`, `[]` none, only ancestors by `needs`).
- `cargo run -- token rotate`: replace the access token (file `token` in the
  data dir, next to the Archive). A running `serve` keeps the old token until
  restarted.
- Web: `cd web && npm run dev | build | lint | test`. `npm run dev` proxies
  `/api` (the Terminal WebSocket included) to `serve` and needs
  `VIBETRACE_TOKEN=<token>` in the environment (otherwise every call is
  `401`).
- ts-rs bindings (`web/src/bindings/`) are regenerated by `cargo test` from
  the `#[ts(export)]` types in `vibetrace-core`/`vibetrace`, and must be
  committed: CI fails if they are stale.
- A release build (`cargo build --release`) embeds `web/dist` into the
  binary and refuses to build without one: run `npm ci && npm run build` in
  `web/` first (a debug build serves a placeholder page instead).
- Debug: `RUST_LOG=debug`, `RUST_BACKTRACE=1`.

## Workflow
New features go through `/feature` (see `docs/workflow.md`): grill, spec issue,
tickets, implementation ticket by ticket, review, PR. Stop at every
gate and wait for the maintainer. Never push (any branch) without the
maintainer's explicit go.

## Agent skills

### Issue tracker
GitHub Issues on grousseldev/vibetrace, via `gh`. See `docs/agents/issue-tracker.md`.

### Triage labels
Default vocabulary (needs-triage, needs-info, ready-for-agent, ready-for-human, wontfix). See `docs/agents/triage-labels.md`.

### Domain docs
Single-context: `CONTEXT.md` + `docs/adr/` at the repo root. See `docs/agents/domain.md`.

## Architecture rules
- `crates/vibetrace-core`: library, no I/O besides reading session files.
  Errors with `thiserror`. Every source implements `SourceAdapter`
  (`src/source.rs`) and maps to the common model (`src/model.rs`).
- `crates/vibetrace`: binary. Errors with `anyhow`.
- Session formats are NOT stable APIs. Parsing must stay tolerant: optional
  fields, `#[serde(other)]` for unknown variants, broken lines recorded as
  `ParseIssue` and never fatal.
- vibetrace's own code never hard-codes a model price: estimates always come
  from the LiteLLM table loaded at runtime. A recorded cost read verbatim
  from a session file (e.g. oh-my-pi) is data, not a hard-coded price, and
  is shown as-is (ADR 0002).
- Fixtures in `fixtures/` must be synthetic or anonymized (no real paths,
  prompts, code or secrets).
