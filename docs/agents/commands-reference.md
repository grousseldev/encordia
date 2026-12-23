# Commands and API reference (detail)

Exhaustive reference for the CLI commands, the `serve` HTTP API, the web UI behaviour and the template check rules. Moved out of `CLAUDE.md` to keep the session context small. Search it (grep a route, a Rust type or a milestone) rather than reading it whole: it is large.

- `cargo test`: all tests. Snapshot tests use insta: `cargo insta review`.
- `cargo clippy --all-targets -- -D warnings` and `cargo fmt` must pass (CI).
- `cargo run -- prices update`: force a fresh download of the price table now,
  whatever the cached file's age (`serve` downloads and caches it automatically
  unless `--prices` is given).
- `cargo run -- index [--source omp|claude-code|opencode|copilot] [--db <path>] [--watch] [--no-update-check]`: copy
  sessions into the local SQLite Archive (all four sources by default; default archive path is the
  system data dir). Copilot CLI (milestone 12a, spec #522, ADRs 0054 and
  0055) is read from `~/.copilot/session-state/<uuid>/events.jsonl` (the
  only Session file, `session-store.db` is never opened; a directory without
  `events.jsonl` is no session, a missing root is no session and no
  warning): Estimated cost only, a 30 min Cache lifetime, Agent turn from
  `assistant.turn_start` / `assistant.turn_end`. OpenCode
  (milestone 9a, ADRs 0022 to 0024) is read from its database,
  `$XDG_DATA_HOME/opencode/opencode.db` (else `~/.local/share/opencode`),
  opened read only and never written, with no `opencode` program needed: no
  database means nothing indexed and no warning, a store error (busy past 1 s,
  unreadable, no `session_v2` table) is a warning on stderr, given once while
  the same error lasts (again after a pass that read the store, or for a new
  error), OpenCode is skipped for that pass and retried at the next, never
  fatal. `--watch`
  keeps indexing after the full index, printing each Session change until
  Ctrl-C (file-system events, plus a rescan of every watched path every
  2 s: FSEvents reports no write to a file held open, as oh-my-pi holds
  its session file, and OpenCode's service holds its database; for OpenCode
  only `opencode.db` and `opencode.db-wal` are watched, never its data
  directory, a path that does not exist at startup is named by the rescan
  only, and an unchanged store costs one fingerprint query and reads no
  session).
- Update check (milestone 14b, ADR 0064, spec #645, ticket #647): `serve` and
  `index` start, before any other work, a background thread that never delays
  startup (`index` waits for it before exiting, 3 s at most). It reads `update-check.json` (`dirs::cache_dir()/encordia/`, JSON
  `{checked_at, version}`, written atomically); a cache written at most 24 h
  ago (or in the future) is fresh and makes no request, a missing, damaged or
  stale one sends `GET https://api.github.com/repos/grousseldev/encordia/releases/latest`
  (`ureq`, 3 s, `User-Agent: encordia/<version>`,
  `Accept: application/vnd.github+json`), whose `tag_name` loses its
  leading `v`; a failed request also writes the cache, with no version. When
  `newer_release` (hand-written semver: pre-release below the final version,
  unparsable gives false) holds, one stderr line is printed:
  `encordia <latest> is available (you have <current>): <command>`, where
  `<command>` comes from the canonical `current_exe()` (`/Cellar/encordia/` in
  the path: `brew upgrade encordia`; exactly `/usr/bin/encordia`:
  `sudo apt update && sudo apt install --only-upgrade encordia`; else
  `https://github.com/grousseldev/encordia/releases/latest`). Every error is
  logged at `debug` only. `--no-update-check` (on `serve` and `index`) or
  `ENCORDIA_NO_UPDATE_CHECK` set to a non-empty value other than `0` means no
  thread, no cache read, no request. `template check`, `token rotate` and
  `prices update` never run it.
- `cargo run -- serve [--port 4317] [--source omp|claude-code|opencode|copilot] [--db <path>] [--prices prices.json] [--max-parallel-items 3] [--no-update-check]`:
  full index then watch (like `index --watch`, all four sources by default),
  while serving the Archive on `http://127.0.0.1:<port>` until Ctrl-C. One
  `serve` per Archive (issue #259): it takes a non-blocking exclusive lock on
  `<db>.lock` next to the Archive before opening it, and a second `serve` on
  the same resolved `--db` path (whatever its port) exits non-zero with
  `another serve is using the archive <path>` before any write, so it never
  stops the first one's Workflows at startup (the lock is released by the OS
  when the process ends, a crash included, so a leftover `.lock` file never
  blocks; `index` takes none). Routes:
  `GET /api/sessions`, `GET /api/sessions/{source}/{session_id}`,
  `GET /api/sessions/{source}/{session_id}/agents/{agent_id}`,
  `GET /api/events` SSE (`session-change`, `terminal-change`,
  `workflow-change`, `subscription-change`, `resync`; the payload of
  `session-change` is `{source, session_id, kind}` and stays so: the writer
  thread also attaches the Agent turn of the session's Main agent and its
  number of turn facts to the Session change it hands to the Workflow
  engine, in memory only, never archived and never serialized, milestone 6o),
  the Subscription routes (milestone 4c, ADRs 0036 to 0038, spec #353, same
  token, `Origin` and `Host` guard as every `/api` route, both in the guard
  tests' `API_ROUTES`): `GET /api/subscriptions[?refresh=1]`
  (`SubscriptionRow[]`: `{source, tracked, channel: "cache" | "token",
  account: {email, organization_name, organization_type} | null, measured_at,
  limits: [{id, label, kind: "window" | "spend", used_fraction, resets_at,
  used_amount, limit_amount, currency, state: "current" | "reset_since"}],
  unavailable: {kind: "stale" | "token_expired" | "refused" | "rate_limited" |
  "no_cache" | "no_credential" | "unreadable", …} | null}`; one row per
  Source this `serve` indexes that has a channel, Claude Code then OpenCode,
  oh-my-pi none; the freshness rules of the pure
  `encordia_core::subscription` (a cache measurement older than 24 h is
  `stale`, a window whose `resets_at` has passed is `reset_since` with null
  figures) apply at the time of the request; an untracked Source has no
  account, no measurement and no limit; `refresh=1`, which the modal sends on
  opening, asks the poller thread to check the token channel's Tracked Source
  again when its last check is older than 2 minutes, without waiting for it
  (the new measurement comes as a `subscription-change`), and does nothing
  for the cache channel or an untracked Source; the token is in no response)
  and `PUT /api/subscriptions/{source}` with `{tracked: boolean}` (`200
  SubscriptionRow`; written by the writer thread,
  `WriterRequest::SetSourceTracked`, then the poller thread is told, which
  measures a Source at once when it is tracked and forgets its measurement
  when it is not; `404` for an unknown name, a Source this `serve` does not
  index or one with no channel (oh-my-pi), `400` for a body that is not
  `{tracked: boolean}`; the same value again changes only `tracked_at`). The
  SSE `subscription-change` (`{source}`, its own `tokio::sync::broadcast`) is
  sent on a new measurement (another `measured_at` or account), a change of
  the reason there is none and a toggle of the tracking, never every 60 s when
  nothing changes. The poller (`crates/encordia/src/subscription.rs`,
  `SubscriptionConfig` injected into `serve`) keeps the last measurement per
  Tracked Source in memory only (ADR 0037); it reads the cache every 60 s and
  the token channel at startup then every 5 min, never an untracked Source.
  The cache channel reads `~/.claude.json` and nothing else (no Keychain, no
  `~/.claude/.credentials.json`, no network). The token channel opens
  `opencode.db` `SQLITE_OPEN_READ_ONLY` with `PRAGMA query_only`, reads only
  `access` and `expires` of the `credential` row whose `label` starts with
  `Claude OAuth`, makes no call once `expires` has passed (`token_expired`),
  and otherwise calls `GET /api/oauth/usage` (and `/api/oauth/profile` once
  per new `expires`) with `Authorization: Bearer`, `anthropic-beta:
  oauth-2025-04-20` and `User-Agent: encordia/<version>`; the token is never
  copied into a lasting structure, stored, logged, put in an error, returned,
  renewed or written. A `429` pauses the channel until its `Retry-After` (the
  last measurement stays shown), a `401` or `403` is `refused` with its status
  and is not retried before the next scheduled check, with no workaround (no
  other `User-Agent`, no renewal). Archive schema v18 (one migration from v17
  in one transaction, every row kept): one new table, `subscription_sources`
  (`source` primary key, `tracked`, `tracked_at`), user data like `projects`
  that indexing and `rebuild_derived` never read, rebuild or delete; no row
  means not tracked; no measurement is ever stored. The web (`Layout`'s
  sidebar: logo and "Encordia", Home · Projects · Sessions with an icon each,
  the Theme switch (milestone 11c, ADR 0051, spec #479: above "Subscriptions",
  System · Light · Dark as three icon buttons when the sidebar is full, one
  cycling button labelled "Theme: <state>" when icons only; the choice is kept
  in `localStorage` `encordia.theme` (`system | light | dark`; absent, corrupt
  or throwing storage gives System); System follows `prefers-color-scheme`
  live; `data-theme="light|dark"` is set on `<html>` before the first paint by
  an inline script of `index.html`; the Terminal stays dark in both Themes),
  the "Subscriptions" button and a collapse toggle at the bottom; the choice
  is kept in `localStorage` (`encordia.sidebar`), and from 800 to 1024 px wide
  the sidebar is icons only whatever the choice, the toggle hidden; the
  Subscriptions button shows the gauge of the most loaded limit among the
  Tracked Sources, none when nothing is measured; the favicon is the PNG logo;
  each routed page sets the browser tab title to `<parts> · Encordia`
  (`pageTitle`, `useDocumentTitle` in `web/src/lib/`, issue #488), `Encordia`
  alone while loading or for an unknown id; the Home blocks and the project
  and session lists are dark cards (Space Grotesk for headings and standalone
  figures, token colours only, `triggerBadge` included) and an empty list
  shows the logo at reduced opacity above its text (`EmptyState`);
  a project's page (header, Overview, Repository, Templates, Workflows,
  Terminals, Triggers and Stats tabs) uses the same dark cards, borders and
  token colours, with no change of text, route or field;
  `SubscriptionsControl`, `SubscriptionsDialog`, `SubscriptionGauges`,
  `HomeSubscriptions` after "Top projects by cost") writes the texts
  ("unknown: <reason>", "measuring…", times in the browser's time zone) with
  the pure rules of `web/src/lib/subscriptions.ts`; turning on OpenCode asks
  for a confirmation first, Claude Code and turning off do not. `lib/api.ts`
  has `fetchSubscriptions(refresh?)`, `setSourceTracked` and
  `subscriptionKeys`, which `live.ts` invalidates (without cancelling a read in
  flight) on `subscription-change`, `resync` and the reconnection, and no other
  event does; there is no timer in the browser. Indication only: no launch
  path (Terminal, step, Workflow, Retry, Resume) reads the Subscription, and
  no alert is sent). Status colours (ADR 0050): the pure
  `web/src/lib/statusTone.ts` is the only table from the seven statuses to a
  tone and a fill, and `StatusBadge` draws it: running `info`, done `success`,
  waiting `warning`, failed `error`, pending `muted`, stopped `pale` outlined,
  cancelled `muted` solid; the accent is never a status colour. In the light
  Theme the tokens take darker shades (`success` `#166534`, `warning`
  `#92400e`, the 700 and 800 shades for the others) so each status stays
  readable on its tint (AA).
  The Workflow and Template pages (headers, Step panel, Gate and deliverable
  areas) and the React Flow graph (its `forceColorMode` follows the applied Theme
  through `useTheme`; tokens for the canvas, edges and controls; a step node's
  border takes its status's tone, as its badge does) use the tokens of the
  applied Theme, with no change of text, route or field.
  The xterm terminal takes its theme from the tokens: `TerminalView` reads
  the computed values of `--color-canvas` (background and cursor accent),
  `--color-text` (foreground) and `--color-accent` (cursor, and the selection
  at 40% opacity) once, at mount, through `terminalTheme` in
  `web/src/lib/terminal.ts`, on the Terminal's frame, which carries
  `data-theme="dark"`: the Terminal stays dark in both Themes. The ANSI
  colours stay xterm's defaults.
  The Recharts charts take their literal colours from
  `web/src/lib/chartPalette.ts`: the series palette and the chart chrome (grid,
  axes at 12 px, tooltip, reference lines); the Template charts' points are
  coloured through `statusTone` (`pointStyle` in `web/src/lib/templateSeries.ts`),
  hollow for a running or waiting Workflow, a target (a pale ring with a pale
  centre dot) for a stopped one. Markdown (`MarkdownText`) is
  rendered with `prose`, plus `prose-invert` in Dark only, and a diff (`DiffTab`) tints an added
  line with `success` and a removed one with `error`, in the mono font.
  The Home's blocks, in order (web only): "Workflows in progress", "Triggers
  needing review" (issue #443: from the same Trigger reads, `triggersNeedingReview`
  in `web/src/lib/triggersNeedingReview.ts` keeps the `needs_review` Triggers of
  the non-hidden projects, by project name then Trigger name; each read-only row
  of `HomeReviewTriggers` has the name (a link to the project
  page, where the Re-arm is), the kind and the template, no Next due time and no
  button; the block uses the amber of the "needs review" badge, is not rendered
  when the list is empty nor during the first load, and stays shown during the
  Trigger pause), "Upcoming
  triggers" (spec #433, no route, no event and no Rust change: `HomePage` reads
  `GET /api/projects`, skips the hidden projects and `none`, then
  `fetchTriggers(id)` for each other project under `triggerKeys.list(id)`, the
  project page's cache, and `fetchTriggerPause()` under `triggerKeys.pause()`,
  so `live.ts` keeps it fresh unchanged; the pure logic of
  `web/src/lib/upcomingTriggers.ts` keep the armed Triggers whose `next_due` is
  not `null` and order them `at_once`, `after_current_check`, then `{at}` by
  ascending time, ties keep the order of `GET /api/projects`, then the
  Triggers' name order; each read-only row of
  `HomeUpcomingTriggers` has the name (link to the Trigger page),
  the kind, the template and `nextDueLine` ("Next 15:32", "Next at once", "Next
  after the current check") with `formatRelative` as `title`; no limit, no
  pagination, no Arm, Re-arm, Disarm or pause switch; the block is always
  shown once the projects are read and each project's first attempt is over
  (it does not wait for the retries of a failing one): during the Trigger
  pause it says "Triggers paused since …", otherwise an empty list says "No
  upcoming trigger."; when N projects fail to read, the Triggers that were
  read are listed and a red line says "Could not read the triggers of N
  project(s)." (a project whose earlier Triggers are still in the cache is
  listed, not counted); when the Trigger pause cannot be read, a red line
  says "Could not read the Trigger pause." and an empty list is not called
  empty), "Activity", "Top
  projects by cost", "Subscriptions".
  Since issue #581, the rows of "Workflows in progress", like those of the two
  Trigger blocks, are grouped by project with the pure `groupByProject` of
  `web/src/lib/groupByProject.ts`, which keeps the first-appearance order of
  the projects and the given order inside a group; each group has a
  heading on `surface-2` (an amber tint in "Triggers needing review"), always
  shown even with one project, holding the project name in the display font
  as a link to the project page (no arrow, underlined on hover), plus a pill
  with the number of the project's Workflows or Triggers in the group, in
  all three blocks (the Trigger counts were added during the review of #581,
  though the issue asked for none); the Workflow rows carry no project link.
  The card clips the heading's tint to its rounded corners. Each group folds
  and unfolds (`ProjectGroup`, added during the review of #581, which listed
  collapsing as out of scope): a click anywhere on the heading line toggles
  it, except on the project name, which opens the project page, and an SVG
  chevron at the end of the line, rotating when the group opens, does the
  same for the keyboard. The "Workflows in progress" groups are open by
  default and, when
  folded, show a summary of their Workflows' statuses as coloured dots with
  counts (`statusSummary` of `web/src/lib/homeWorkflows.ts`: `running`,
  `waiting`, `stopped`, absent statuses left out); the two Trigger blocks'
  groups are folded by default. The state is local to the page: it is not kept
  across reloads.
  The Home's routes (milestone 4a, ADRs 0034 and 0035, spec #344, read only,
  no table, no event, same token, `Origin` and `Host` guard as every `/api`
  route): `GET /api/workflows[?status=<list>]` (`InProgressWorkflowRow[]`:
  `{id, name, template_name, status, project: {id, name}, started_at, waiting:
  [{step_id, item_id, waiting_for}], running: [{step_id, item_id}], stopped:
  {reason, at} | null, elapsed_ms, cost}`, the Workflows of the projects that
  are not hidden, each read through `workflows::view` so that its status,
  Elapsed time and Step cost are the Workflow page's; `status` is a
  comma-separated list of `running`, `waiting`, `failed`, `stopped`, `done`,
  `cancelled`, every status when absent, `400` naming the first unknown one;
  ordered `waiting`, `running`, `stopped`, then the others, newest launch
  first in each group; the web asks `?status=running,waiting,stopped`) and
  `GET /api/stats?from=…&to=…` (`Activity`: `{cost: {total, in_workflow,
  outside}, sessions: {total, by_source, in_workflow, launched, observed},
  top_projects, workflows: {launched, done, failed, cancelled, in_progress,
  active_ms, waiting}, rework: {cost, step_cost, share}}`; the Period is
  `[from, to)`, two RFC 3339 instants with an offset that the browser
  computes as local midnights, `400` with the reason when one is missing or
  malformed, the query is unreadable or `from` is not before `to`; the pure
  `encordia_core::stats::period_activity` sums the LLM calls dated in the
  Period (a call counts when it starts in it) with the common price rule, and
  `period_workflows` the Workflows dated by their launch, counted whole, over
  `archive::read_period_sessions` and `archive::list_every_workflow`; hidden
  projects count in every total, not in the Workflows list or the top, whose
  `share` is relative to the true total; `top_projects` has at most 5 rows,
  "No project" included, ties by root),
  the project routes `GET/POST /api/projects`, `GET /api/projects/{id|none}`
  (`worktrees` is the one list `project_worktrees` builds, ADR 0029, spec
  #200, ticket #299: the worktrees the project's sessions ran in, under the
  Archive's name, plus those its repository registers, the
  `.git/worktrees/*/gitdir` files of the root's git dir (a `.git` directory,
  the directory a `.git` file names, as in a submodule's own checkout, or the
  root itself for a bare repository), read as files, never through `git`,
  named after their registry entry; `locked` and `prunable` worktrees are
  listed, a worktree outside the project's parent directory too, and a git
  dir with no `worktrees/`, a malformed or unreadable entry or an entry whose
  directory is gone give nothing, never an error; only directories that
  exist, one entry per path, sorted by name then path, Item
  worktrees never; the same list feeds "New session", the Run dialog, the
  `cwd` that `POST /api/terminals` and `POST /api/projects/{id}/workflows`
  accept and the Repository section, so a worktree made with `git worktree
  add` appears in all of them before any session ran in it; a plain directory
  or a gitdir with no `worktrees/` gives none; no change to `Worktree`; a
  Workflow worktree (milestone 6j, ADR 0032) is listed like any other
  registry entry, named after its slug and never taken for an Item worktree,
  so it is in all of those lists and in the Repository section with no
  change to `project_worktrees`),
  `GET /api/projects/{id}/start-points` (the Start points of the project,
  milestone 6j, ADR 0032, spec #328, tickets #329 and #330: `StartPoint[]`,
  each `{ref, commit, clean, reason}` (`reason` is `null` when `clean`), the
  Default branch first when the repository has one (`Git::default_branch_ref`,
  the Repository status's rule, `ref` its short name such as `origin/main`,
  always clean), then every local branch sorted by name. A **Clean branch**
  (`encordia_core::repository::start_point`, a pure rule) has an upstream,
  is neither ahead of nor behind it as of the last fetch, and has no
  Uncommitted file (what the Repository status means: staged, modified,
  untracked and not ignored, conflicted) in the directory where it is checked
  out, if any; a branch checked out nowhere, or in a directory that no longer
  exists, is judged on its upstream alone. Not clean, `reason` is the first
  of, in this order: `no upstream`, `upstream <upstream> is gone`,
  `<n> ahead of <upstream>`, `<n> behind <upstream>` or
  `<a> ahead, <b> behind <upstream>`, `uncommitted files in <dir>`; so
  Encordia's own `encordia/session/…` and item branches, which have no
  upstream, are listed as not clean. `parse_local_branches` reads one
  `git for-each-ref` over `refs/heads/` (short name, commit, upstream, `track`
  and `worktreepath`, tolerant: a line it cannot read is skipped). Read from
  git at each request, in `spawn_blocking` (`repository::read_start_points`),
  every command `git --no-optional-locks`, one 5 s budget shared by the
  request's commands (git killed at expiry): one `for-each-ref`, then one
  `status --porcelain=v2` per distinct existing directory a branch is checked
  out in. Never fetches ("clean" is as of the last fetch, ADR 0015), no
  Archive table, no SSE event, no cache; only reads, with the same token,
  `Origin` and `Host` guard as every `/api` route. `404` for an unknown
  project and for `none`; `200 []` when the project has no root, no git
  repository, `git` is not on the `PATH` or the root is not a git working
  tree (the root's Repository status gives the reason the web shows); `500`
  with git's message when a git command fails or the budget expires, and when
  the Archive cannot be read. The same listing serves the launch's check, so
  the page and the server judge a start point by one rule),
  `PATCH /api/projects/{id}` (declare/hide, through the writer thread),
  `GET /api/projects/{id}/context` (the Project context, milestone 13b, ADR
  0058, spec #570: `ProjectContext {installed, state, tools, entries,
  freshness}`, read at each request in `spawn_blocking` from
  `.encordia/context/` under the project's root: `state.md` (served without
  its front matter, by `state_body`; a `state.md` with no readable front
  matter is served whole), `tools.md` (both Markdown text, `null` when
  absent; `refs.md`, which only the `project-context` skill reads, is not
  served) and every `*.md` directly under
  `entries/`, parsed by `encordia_core::project_context`; `ContextEntry
  {file_name, title, date, kind, milestone, refs, areas, body, front_matter,
  too_large}`, sorted by date descending then file name; `freshness
  {generated, workflows_done_since}`: `generated` is `state.md`'s RFC 3339
  timestamp (a date alone is midnight UTC) and `workflows_done_since` counts
  the project's `done` Workflows ended strictly after it, both `null` when
  `generated` is missing or unreadable. `404` for an unknown project and for
  `none`; `200` with `installed: false`, `state` and `tools` `null`, no
  entries and a null freshness when the project has no root or no
  `.encordia/context/` directory; a directory without `state.md` is
  `installed: true` with an unknown freshness. Symbolic links inside the
  directory (files or `entries/`) are skipped, never followed; a file over
  1 MiB is not read (an entry gets its file-name title and `too_large: true`,
  an oversized `state.md` or `tools.md` is treated as absent). One read-only
  Archive query; no table, migration, cache or SSE event; nothing is ever
  written; same token, `Origin` and `Host` guard as every `/api` route),
  `GET /api/projects/{id}/repository` (the Repository status of the project's
  directories, ADR 0015, spec #191: `RepositoryStatus[]`, the project's root
  then each worktree `project_worktrees` lists, in the order of
  `ProjectDetail.worktrees`, Item worktrees never; each `{name, path, state:
  "available" | "unavailable", reason, head: {branch, sha} | null, upstream:
  {ref, gone, ahead, behind} | null, default_branch: {ref, ahead, behind} |
  null, files: [{path, kind: "staged" | "modified" | "untracked" |
  "conflicted"}], operation: "merge" | "rebase" | "cherry-pick" | "revert" |
  "bisect" | null, last_commit: {sha, subject} | null}`; `404` for an unknown
  project and for `none`, `200` otherwise even when every directory is
  `unavailable` (a hidden project included; `500` only when the Archive
  cannot be read); read from git at each request, in `spawn_blocking`, the
  directories one after the other, no Archive table, no SSE event, no cache;
  the route only reads, with the same token, `Origin` and `Host` guard as
  every `/api` route. Every git command runs `git --no-optional-locks` (no
  `index.lock`, no index refresh, no ref or object written), never fetches
  (counts compare `HEAD` with the local remote-tracking refs, as of the last
  fetch, the compared `ref` named), and a directory has a 5 s budget shared by
  its commands (git is then killed: `git timed out after 5 s`). The reasons a
  directory is `unavailable`, in the order they are checked: `directory
  <path> does not exist`; `no git repository` (root only: no git command is
  run, so a plain directory nested in a repository never shows the outer
  one); `git was not found on the PATH`; `not a git working tree` (a bare
  repository, or a worktree whose directory is no longer in git); git's own
  message (`git <args>: <stderr>`); `git timed out
  after 5 s`. An unavailable directory has `files: []` and every field but
  `name`, `path`, `state` and `reason` null. `upstream.gone` is true for an
  upstream ref that no longer exists (its counts null); an unborn `HEAD` has
  `head.sha`, `last_commit` and `default_branch` null and an upstream with no
  counts; a detached `HEAD` has `head.branch` and `upstream` null. The
  Default branch is `origin/HEAD`, else `origin/main`, else `origin/master`,
  else null (only the remote `origin`); `ahead`/`behind` count commits of
  `HEAD` not in the ref / of the ref not in `HEAD`. `operation` is read from
  the directory's own gitdir (first of `rebase-merge/` or `rebase-apply/`,
  `MERGE_HEAD`, `CHERRY_PICK_HEAD`, `REVERT_HEAD`, `BISECT_LOG`). `files` is
  `git status --porcelain=v2 -z --untracked-files=normal` in git's order: a
  file staged then modified is listed under both kinds, a rename under its new
  path, an untracked directory as one entry, ignored files never, no cap.
  Nothing is ever refused, blocked or delayed because of it. The web page
  reads it on its own query (`projectKeys.repository`), refetched on every
  `session-change`, on a `terminal-change` or `workflow-change` of the open
  project, on `resync`/reconnect, on window focus and by the Refresh button,
  a read in flight being neither cancelled nor doubled, an event during it
  scheduling one read after it), the project's Stats
  (milestone 7c, spec #214, tickets #232 and #233) `GET /api/projects/{id}/stats`
  (`{cost_points: [{at, in_workflow, model, provider, cost, cost_by_kind}],
  time_points: [{at, active_ms, waiting}], templates: [{name, workflow_count,
  last_cost, in_repository}]}`:
  the LLM calls of every session of the project, read from `llm_calls`,
  priced per agent by the core cost rule with the server's Price history and
  summed per 15-minute UTC bucket (`at` is its start; every real time-zone
  offset is a multiple of 15 minutes, so the browser groups the buckets by
  local day, ISO week or month exactly), per `in_workflow` (the session is in
  `workflow_sessions`), model and provider (`model` null for a call that names
  none, priced unknown; `<synthetic>` calls and calls with neither a start nor
  an end date left out; empty buckets omitted; sorted by bucket, outside before
  inside a Workflow, model, provider). `time_points` is the Active time and the
  Waiting time by cause (`waiting` is the `WaitingTime` of the Workflow
  figures, in milliseconds) of the project's Workflows per 15-minute UTC
  bucket (`stats::time_points`): each Workflow's window (its start to its end,
  or to the request's `now` while it has not ended) is clipped to the buckets
  it meets and, inside each piece, its Active time and Waiting time are
  computed by the rules of `stats::waiting_time` over all its sessions and its
  whole Status history, so a Workflow's buckets add up to its own figures
  (`WorkflowStats`), several Workflows add up in a shared bucket, a Workflow
  with no Status history (before schema v12) waits entirely `not_recorded`,
  and a bucket with no time at all is omitted; sorted by bucket. `templates`
  lists, sorted by name, the template names recorded in
  `workflows.template_name` within the project (at least one Workflow,
  whatever the `cwd`), each with its number of Workflows, `last_cost` (a
  `Cost`: the `WorkflowStats` cost of the newest Workflow, `unknown` while it
  has no call) and `in_repository` (a file of that name in the project's
  `.encordia/workflows/` now, or a name an Include selects, read from the
  Include cache only and never fetched, as the template list does); `404` for an unknown project and for `none`,
  `200` otherwise, a hidden project included; `500` when the Archive cannot be
  read; only reads, with the same token, `Origin` and `Host` guard). The
  project page
  has the tabs "Overview" (the default), "Workflows", "Stats", "Sessions"
  and "Project context" (`?tab=workflows|stats|sessions|context`, an unknown value is Overview; spec #236,
  web only; "No project" has no tabs and shows its sessions table directly,
  whatever `?tab=` says; the header strip of the session count, last activity
  and cost stays above the tabs). Overview shows Repository, Terminals (with
  "New session") and Templates (with the Run box), Workflows the project's
  Workflows (`ProjectWorkflows`), Sessions its sessions table, Project context
  (milestone 13b, `ProjectContextTab`, read only: `projectKeys.context`, read
  only while the tab is shown, refetched on window focus and invalidated by a
  `workflow-change` of the project, `resync` and reconnection) a freshness
  line (generated date and time, then how long ago, "N Workflows done
  since", or unknown; e.g. "Generated 9 Dec 2026, 09:58 (2 hours ago) · 3
  Workflows done since", the exact instant on hover), a message pointing at the Overview tab to run the refresh Workflow
  (no refresh button), in a main area (that line and message, `state.md`
  as Markdown and `tools.md` in a collapsed "Tools" section) and, on the
  right, a collapsible `ResizablePanel` (`PanelKind` `context`, default
  `w-[28rem]`, minimum 448 px, width kept in `localStorage`) holding the
  entries; a "Hide entries" / "Show entries" button (`aria-expanded`,
  `aria-controls`) toggles it, the choice is kept in `localStorage`
  (`encordia.contextEntriesOpen`), and with nothing stored it is open on a
  wide screen (`min-width: 1024px`, and where there is no `matchMedia`) and
  closed otherwise; collapsed, the state takes the full width. From the `lg`
  breakpoint the main area and the panel scroll on their own. The panel shows the
  entries newest first with, above the list, a text search over title and body
  alone on its row, then a `kind` select and an "Areas" / "Areas (2)"
  multi-select (`MultiSelect`: a button opening a popover of checkboxes, closed
  by Escape or a click outside; AND), then one removable badge per filter in
  force (`activeFilters`: "Kind: <kind>", "Area: <area>", `Search: "<text>"`,
  "Entry: <title>", each with a × button) and a "Clear all" button from two
  filters on (no badge row without a filter); the list shows a "no front
  matter" / "too large" badge and each entry opened as Markdown. A relative link of `state.md` to
  `entries/<file>.md` (`MarkdownText`'s `onLocalLink`: no URL scheme, not an
  anchor; the other links keep opening in a new tab) resets the filters, sets
  the `file` filter (`ContextFilters.file`) to that entry, opens it, shows
  the removable "Entry: <title> ×" badge and opens the entries
  panel if it was hidden; a relative link to a
  file that is not an entry does nothing. With
  `installed: false`, an empty state linking to the guide's Project context
  section. Each template
  row of Overview has an "In progress (N)" button before "Run": N counts the
  project's Workflows recorded under exactly that template name that are
  `running`, `waiting` or `stopped` (`inProgressWorkflows`; `failed`,
  `done` and `cancelled` left out); hidden at 0 (the row keeps its column), shown on an
  invalid template too; it opens a panel (`TemplateInProgress`, local state,
  Escape or a click outside closes it) with one row per Workflow, newest
  first: a status dot (blue running, amber waiting, grey stopped, with a
  `title` and an `aria-label`) and its name linking to its page. The Stats
  tab (`ProjectStatsTab`, Recharts) stacks the cost per
  day, week or month in the browser's local time as "In a workflow / Outside a
  workflow", by model or by token kind, grouped by the pure
  `web/src/lib/costPeriods.ts` (`groupCostPoints`), then draws the Active and
  Waiting time of the Workflows per the same period (`groupTimePoints`, every
  cause of waiting added up) and lists the templates that have Workflows, each
  linking to its Workflows tab (`?tab=workflows`) with its number of
  Workflows, the cost of its last one and a "no longer in the repository" note
  when its file is gone; its query (`projectKeys.stats`) is read only
  while the tab is on screen and refetched on every `session-change`, on a
  `workflow-change` of the open project and on `resync`/reconnect, a read in
  flight being neither cancelled nor doubled, and
  the Terminal routes (launch or resume a session in a server-side PTY):
  `POST/GET /api/terminals`, `GET/DELETE /api/terminals/{id}` and the
  WebSocket `GET /api/terminals/{id}/ws` (binary = PTY bytes, JSON text =
  `resize`/`exit`; it also needs an `Origin` header, `403` without). A resume
  (`POST /api/terminals` with `resume`) answers `409` with a message
  naming the Workflow when the session is the current one of a step (or of
  an item) that is `running` or in its Step terminal (the message says
  "which is in its Step terminal"): it is reopened from
  its Workflow only (a step or item `pending`, `done`, `failed`, `stopped`
  or waiting for its
  gate resumes as a Launched session). A launch in a new Session worktree
  (spec #200 part 2, ADR 0029, tickets #302 to #305) sends, instead of `cwd`,
  `new_worktree: {name?}` (`POST /api/terminals` `{project_id, source,
  new_worktree: {name?}, model?, name?}`; `new_worktree.name` is the
  worktree's, never the Session `name`): a body with both a `cwd` and a
  `new_worktree`, or with neither, is refused like any malformed body (`422`,
  nothing created). The name is a slug (`session_worktree::validate_slug`:
  trimmed, letters, digits, `-`, `_` and `.`, starting with a letter or a
  digit, no `..`, not ending with `.` or `.lock`, at most 60 characters, so
  one path component and a valid branch name; anything else `400`, checked
  with the model, name and Source and before the project is read, so before
  a `404`); blank or absent it is the UTC time, `YYYYMMDD-HHMMSS`. Encordia
  builds the path itself, never from the request: `<data dir>/encordia/
  session-worktrees/<project id>/<slug>` (`AppState.session_worktree_root`,
  a seam for tests, distinct from the Item worktree root `worktree_root`, so
  `project_worktrees` lists it, named after its directory, accepts it as a
  `cwd` and never takes it for an Item worktree), and runs, from the
  project's root and off the async runtime (`session_worktree::create`,
  `Git::add_worktree_from_ref`, one value per argument, never a shell),
  `git worktree add --no-track -b encordia/session/<slug> <dir> <ref>`,
  `<ref>` being the Default branch (`origin/HEAD`, else `origin/main`, else
  `origin/master`, `Git::default_branch_ref`, the Repository status's rule, as
  of the last fetch; nothing is fetched), so the root's `HEAD` and uncommitted
  changes play no part and the branch tracks nothing. Before anything is
  written, in this order: `422` when `git` is not on `serve`'s `PATH`, when
  the project has no git repository (`project::has_repository`; no root
  either), when the root is not a git working tree (a bare repository, the
  Repository status's own reason, so the web refuses it too) and when the
  repository has no Default branch, each with its own
  message; `409` naming the conflict when the directory (any entry, a
  symlink included) or the branch `encordia/session/<slug>` already exists,
  never suffixed, nothing changed; `500` when git cannot read the Default
  branch or `git worktree add` fails (the `<project id>` directory then
  removed when empty). `201` answers `{terminal_id, cwd}` (a
  `cwd` launch answers `{terminal_id}` only): `cwd` is the new directory the
  Terminal runs in. If the Terminal then fails to start (`422` program or
  directory, `500` PTY), `session_worktree::discard` removes what this launch
  just made, the worktree (`--force`), the branch (`-D`) and the empty
  `<project id>` directory, never what a `409` named; a removal that fails
  is logged at `warn` and the launch's own error is still the answer. That is
  the only removal Encordia makes on its own: it never merges, removes or
  prunes a Session worktree once its session runs, and a Terminal started
  leaves its worktree and branch in place; the user may remove one from the
  Repository section (milestone 6n, ADR 0041).
  A Session worktree has none of the repository's untracked files, as an Item
  worktree. A launch with `source: "opencode"`
  (milestone 9b, ADR 0025, spec #263, ticket #265) works as for the other
  Sources: model and name validation `400`, the `cwd` whitelist, `422` for a
  missing `opencode` program or directory, `201` with the Terminal's id; it
  runs `opencode mini --standalone --session <id> [--model <provider/model>]`
  (each value its own argument, never `-c`), `<id>` created by Encordia in
  OpenCode's format (`ses_`, 12 lowercase hex characters decreasing in time,
  14 base62 characters), and records the Launched session at open with that
  id, the model as typed and the Session name. Such a Terminal has no state
  file: it follows only that session (its current session never changes, no
  `previous_sessions`; a session begun there with `/new` is an observed session,
  not a Launched one), and its private `--standalone` server dies with the
  Terminal, so a close (`SIGHUP`, then `SIGKILL` after 3 s) stops the Source;
  the user's shared OpenCode server is never used or signalled (manual check,
  ticket #268: the PTY child gets `PWD=<its cwd>`, as OpenCode trusts the
  inherited `PWD` over its real directory and would otherwise put its sessions
  in `serve`'s directory; `mini` asks for no mouse reporting). A resume of
  an OpenCode session (`resume.source` `opencode`, ticket #266) runs
  `opencode mini --standalone --session <session id> [--model <provider/model>]`
  in the session's recorded directory (same rules as the other Sources: the
  whitelist and missing directory `422`, a step's session `409`, `200` with the
  running Terminal's id when one already runs it, never `-c`, never a fork,
  never "the most recent session of the directory") and records it as a
  Launched session with the model as typed and the Session name; an unknown
  Source stays `404` for a resume and `400` for a
  launch (its message names `claude-code`, `omp`, `opencode` and `copilot`;
  `find_source` knows the four Sources). A launch or resume with `source: "copilot"`
  (milestone 12b, ADR 0056, spec #531) works as for the other Sources (model
  and name validation `400`, the `cwd` whitelist, `422` for a missing `copilot`
  program (`TerminalConfig.copilot_program`) or directory, a step's session
  `409`, `201` or `200` with the Terminal's id). A launch runs
  `copilot --session-id <uuid v4> [--model <M>] [--name <N>]` (`copilot_launch_args`,
  each flag and value its own argument), the UUID chosen by Encordia and
  recorded as the Launched session at open with the model as typed and the
  Session name; a resume runs `copilot --session-id <id> [--model <M>]`
  (`copilot_resume_args`) in the session's recorded directory, never `--name`,
  `--resume` nor `--continue`, and answers `200` `already_running` with the
  running Terminal's id when one follows the session. Such a Terminal has no
  state file (`~/.copilot/open-sessions-state.json` is never read): it follows
  only that session, and a session begun there with `/new`, `/fork` or
  `/resume` is an observed session, not a Launched one. The web
  follows (tickets #254 and #265): the ts-rs overrides of `TerminalRow.source`
  and `WorkflowSession.source` are both
  `"claude-code" | "omp" | "opencode" | "copilot"` (a Copilot CLI step is milestone 12c);
  `sourceLabel` (`web/src/lib/terminal.ts`) is the one display-name rule
  (`claude-code` "Claude Code", `omp` and `oh-my-pi` "oh-my-pi", `opencode`
  "OpenCode", `copilot` "Copilot CLI"), used by the session table (and so the project page), the
  session page and its detail panel and the Terminal views; the launch form
  (`TERMINAL_SOURCES`) offers Claude Code, oh-my-pi, OpenCode and Copilot CLI, in that
  order (model suggestions for Copilot CLI are the distinct main agent models of
  its sessions, with no provider prefix; `auto` is accepted), `isTerminalSource` guarding against a Source name the web does not
  know, and the session page offers Resume (or "Open terminal" while a Terminal
  runs it) for an OpenCode session as for the others. "New session" also
  offers a new Session worktree (ticket #304, `web/src/lib/sessionWorktree.ts`,
  `NewSessionForm`): a last working-directory choice, "New Session worktree
  (from <ref>)" (`CwdSelect` takes it as `children`; the Run dialog and the
  other forms that share `CwdSelect` never pass it), `<ref>` the Default
  branch of the root's Repository status that the page already reads
  (`default_branch.ref`, as of the last fetch), no new route. It is disabled
  ("(unavailable)") with the reason shown under the fields, `New Session
  worktree: <reason>`, while the status is not read yet or could not be, when
  the root is `unavailable` (its reason: no repository, `git` missing, not a
  git working tree for a bare repository, ...) and
  when it has no Default branch; a choice made that then becomes unavailable
  (a refetch) falls back to the root. Choosing it shows an optional "Worktree
  name" field (this choice only) and launching sends `new_worktree: {}` or
  `{name}` instead of a `cwd` (`newSessionRequest`; `LaunchBody` is the body
  without the project, `LaunchRequest` with it), model and Session name as
  before; `launchTerminal` shows the `400`, `409` and `422` messages under the
  form and the page opens the Terminal by its id, as for any launch. The new
  worktree is in the worktree choices and the Repository section once the page
  refetches. Launching
  is macOS/Linux only and runs `claude`/`omp`/`opencode` from `serve`'s
  `PATH`; `serve`
  kills every Terminal's process on shutdown. A `TerminalRow` also carries
  `workflow: {id, name, step_id, item_id} | null` (non-null for a Terminal
  that runs a Workflow step or item: such a Terminal records no Launched
  session and tells `serve` of its session changes, Source exit and close;
  the engine opens one for an interactive step or item, Reopen terminal and
  Take over). The two read-only Template
  routes `GET /api/projects/{id}/templates` (`[{name, description,
  step_count, errors, warnings}]`, invalid ones included, `[]` when none) and
  `GET /api/projects/{id}/templates/{name}` (`{name, description, inputs,
  steps, errors, warnings, in_repository}`, `200` even when invalid; `404` for an unknown
  project, `none` or a name with neither a file nor a Workflow of the project)
  read `.encordia/workflows/` from the project root at
  each request (no cache, no Archive table, no SSE event). A name with no
  file but with Workflows (grouped by `workflows.template_name` within the
  project, whatever the `cwd`) answers `200` with `in_repository: false`:
  `description`, `inputs`, `steps` and `errors` come from the newest Workflow's frozen
  template, read with `workflow::check_frozen`; the page then shows a "no
  longer in the repository" notice, that template and no Run button, and a
  launch of it is still refused (`404`: no file). The template's series
  (milestone 7c, spec #214, ticket #228, ADR 0020) is
  `GET /api/projects/{id}/templates/{name}/workflows`:
  `TemplateWorkflowRow[]` in launch order, `{id, name, status, started_at,
  ended_at, template_changed, cost, cost_by_kind, by_model, rework_cost,
  elapsed_ms, active_ms, waiting, steps: [{id, status, stats, items}]}`; the
  Workflows are those of the project recorded under `workflows.template_name
  = name`, whatever the `cwd` (a renamed template starts a new series),
  `200 []` for a template file with no Workflow, `404` for an unknown
  project, `none` and a name with neither a file nor a Workflow; read from
  the Archive and the template files at each request, no new table, no SSE
  event, the same token, `Origin` and `Host` guard. A Workflow's own
  `cost` (a `Cost`), `cost_by_kind`, `by_model` and `rework_cost` are its
  steps' added up (`rework_cost` is `null`, "not recorded", when a step
  that started has a gate and the Workflow has no Status history), its
  `elapsed_ms`, `active_ms` and `waiting` are those of its own window over
  all its sessions and all its Status history (`stats::waiting_time`);
  `steps` holds one entry per step of *that Workflow's* frozen template, in
  its order (a step the template does not have is absent, so the browser
  matches steps by `id` and draws a gap), `stats` being the step's
  `UnitStats` (`null` until it starts) and `items` each item of a repeated
  step in run order, `{id, stats}` (`null` for a step that does not repeat
  and until its items are frozen). `template_changed` is
  `stats::template_changes`: the Workflow's frozen template text differs,
  exactly, from the previous Workflow's of the series (never for the first).
  The template page has the tabs "Steps" (the default) and "Workflows"
  (`?tab=workflows`, `TemplateWorkflowsTab`, Recharts): "Cost per workflow",
  bars stacked by step, model or token kind on one common scale (the pure
  `web/src/lib/templateSeries.ts`: the range "Last 20 / 50 / All", 20 by
  default, the series of each step by metric with a gap, never a zero, where
  a Workflow has no such step, the template-change marks and the point style
  by status: done plain, failed red, stopped orange, cancelled solid grey,
  in progress hollow); a
  click on a bar or a point opens the Workflow. "Time per workflow" (ticket
  #229, `timeChart`, same range, marks, point styles and click, read from the
  same rows) stacks each Workflow's Active time and Waiting time (`elapsed_ms
  - active_ms`) on one common scale, the point being its Elapsed time; its
  "Waiting time" toggle breaks the Waiting time down by cause (gate, user,
  queue, stopped, other, not recorded, the causes no shown Workflow has left
  out), a Workflow from before 7b showing all of it as "not recorded", with a
  note under the chart. Under it, "Per step"
  (milestone 7c, ticket #230, `TemplateStepRows`, the pure `stepRows` of
  `templateSeries.ts`): one row per step over the Workflows shown, each on its
  own scale (its min to its max, a flat row, one value or all equal, drawn
  mid-height; a gap, never a zero, for a Workflow without the step or without
  a figure), a selector Cost / Active / Waiting / Rework / Peak context /
  Cache hit (Cost by default; Waiting is `elapsed_ms - active_ms`), and at the
  right of each row the step's failures, Retries, Takeovers, gate refusals and
  Conflict resolutions (milestone 6h, ADR 0028; always a number, `0` for a
  Workflow from before them) added up over the Workflows shown ("not recorded"
  when none of them recorded the gate refusals); the range, point styles, template-change marks and
  click are those of "Cost per workflow". The tab's query
  (`templateWorkflowsQuery`, read only while the tab is on screen) is
  refetched on every `session-change`, on a `workflow-change` of its
  project and on `resync`/reconnect, a read in flight being neither
  cancelled nor doubled, as `projectKeys.repository`. `serve` also
  runs Workflows (ADR 0008) from those templates, through the routes
  `POST /api/projects/{id}/workflows` (`{template, name?, inputs?,
  workflow_inputs?, cwd?, new_worktree?: {from}}`, exactly one of `cwd` and
  `new_worktree`: both or neither is `422`, nothing created, as for any
  malformed body; the Workflow worktree is described with Archive schema v17,
  below: `201 {id, cwd}`, `cwd` the Workflow's directory, the one given or the
  new Workflow worktree; `400` for a bad name or a `cwd` that is neither the project's
  root nor one of its worktrees, and, once the template is valid, for
  `inputs` (an object from step id to text, `{}` when absent) that do not
  match the template: a step that declares `input` gets no text or a
  blank one, a text is given to a step that declares none, a key names no
  step; every problem is listed, one per line, in the template's step
  order, and a refusal creates nothing (the Workflow inputs and their `400`
  are described with Archive schema v16, below); `404` for an unknown project,
  `none` or an unlisted template; `422` for an invalid template, a
  step on a Source this `serve` does not index (`--source`), a skill that
  is gone or whose `SKILL.md` cannot be read as UTF-8 text (checked at launch, Retry, Resume and Takeover) or a directory that is
  gone), `GET /api/projects/{id}/workflows` (`[{id, name, template_name,
  status, started_at, ended_at, start}]`, newest first), `GET /api/workflows/{id}`
  (`{id, name, project_id, template_name, cwd, start, status, stop_reason,
  started_at, ended_at, steps: [{step, status, waiting_for, in_step_terminal,
  can_take_over, session, deliverable, failure, started_at, ended_at, taken_over_at,
  terminal}]}`, steps in the frozen template's order; `waiting_for` is
  `"gate" | "user" | null` (`null` unless the step is `waiting`),
  `in_step_terminal` (`bool`, milestone 6o, spec #424) the pure rule
  `execution::in_step_terminal(step, status, taken_over)`: the step is
  interactive or taken over, and `running` or `waiting` (for the user); the
  engine, the API and the web decide what the user may do in a Step terminal
  with it, never with `waiting_for == "user"` (the only change to the shape
  of the row, no new route),
  `can_take_over` the pure rule of `encordia_core::execution`,
  `taken_over_at` the date of a Takeover (`null` for a step not taken over)
  and `terminal` `{id, state: "running" |
  "exited"} | null` (the step's open Terminal, `null` otherwise)),
  `POST /api/workflows/{id}/steps/{step_id}/approve` (`204`; `409`
  when the step is not `waiting` or is in its Step terminal
  (`in_step_terminal`: "the step is in its Step terminal, not waiting for a
  decision"); `404` for an unknown Workflow or step),
  `POST .../refuse` (`{comment}`: `204`; `400` for an empty comment; `409`
  and `404` as for approve), `POST .../done` (`204`: the content of the
  step's last Marked reply, read after `IndexNow`, is its deliverable, the
  step is `done`, its dependants start, then its Terminal is closed; `409`
  with a message when the step is not in its Step terminal ("the step is
  not in its Step terminal"), another done of
  it is in progress, or it has no session, no session in the Archive or no
  Marked reply (the message tells the user to ask the agent for its
  deliverable between a line `<deliverable>` and a line `</deliverable>`),
  or, for a step another repeats over, its marked deliverable holds no valid
  items block (the message lists every error and its line), or its
  deliverable does not match the step's `deliverable_format` (the message
  gives the regular expression and the start of the deliverable)
  (the step stays `waiting`); `500` when the Archive cannot be indexed or
  read (the step stays `waiting`); `404` as for approve), `POST .../reopen`
  (resumes the session the step follows with the step's flags and no
  prompt in a new Terminal: `201 {terminal_id}`, an exited Terminal the
  step left behind being closed; `200 {terminal_id}` with the Terminal that
  still runs the session, nothing started, whether the unit is `running` or
  `waiting`; a new Terminal leaves it `waiting` for the user until the Agent
  turn says otherwise; `409` when the step is not
  in its Step terminal ("the step is not in its Step terminal") or has no
  session yet; `422` for a program not on
  `PATH` or a directory that is gone; `404` as for approve),
  `POST .../takeover` (takes over an autonomous step that `failed` with a
  session or waits for its gate: resumes its session, never a fork, in a
  new step Terminal with the step's flags and no prompt: `201
  {terminal_id}`; the step is then `waiting_for: "user"` with
  `taken_over_at` set and its failure reason kept (no prompt is sent, so it
  follows the Agent turn from there: `gate` then `user` then `running`,
  never `gate` then `running`, hence no gate refusal; a Terminal opened
  without a prompt records the session's turn-fact count and ignores an
  in-progress Agent turn until a Session change reports more facts, so a
  session stopped mid Agent turn does not turn the unit `running`, #431), and a failed Workflow
  is `waiting` again with no end date, all in one write once the Terminal
  is open; approve and refuse then answer `409`, "Step done" approves it
  and accepts the last Marked reply, even one written before the Takeover; a Workflow the
  engine no longer holds is reloaded from the Archive, the skills of
  its `pending` steps resolved and read again from the project root; `409` with a
  message when the step is interactive, `pending`/`running`/`done`/
  `stopped`, already taken over, without a session, when its Workflow is
  stopped, when its session is not in the Archive or when a Terminal runs
  it; `422` for a program not on `PATH`, a directory that is gone or a
  skill of a `pending` step that is gone or whose `SKILL.md` cannot be read
  as UTF-8 text (named, `SkillGone`);
  `404` as for approve) and
  `POST /api/workflows/{id}/stop` (`204`;
  `409` when the Workflow is already `done`, `failed` or `stopped`; `404`).
  A step that lists a Shared skill `<alias>/<skill>` (milestone 15a, ticket
  #655, ADR 0066 and 0067) makes the launch resolve that Include's ref: a
  branch ref (or a commit missing from the cache) is fetched first, a tag or
  a SHA already cached is not; a failed fetch answers `409 include <alias>:
  <git's message>` and creates nothing. The Include commit is frozen with the
  Workflow (Archive schema v23: nullable text `workflows.includes`, JSON alias
  → `{repository, ref, commit, uses?}`, `NULL` without a Shared skill and for every
  migrated Workflow; user data `rebuild_derived` never rebuilds). The `# Skill`
  heading of a Shared skill is the absolute path of its `SKILL.md` in the
  extraction; Claude Code and Copilot CLI steps get `--add-dir <extraction>`
  whatever the Permission, OpenCode and oh-my-pi nothing. A Retry, Resume or
  Takeover reuses the frozen commit (never resolves the ref again) and fetches
  only when its extraction is missing.
  An Included template (milestone 15b, ticket #657) is launched by its name:
  the Include that selects it is resolved as above and frozen with
  `"uses": ["template"]` in its `workflows.includes` entry. Its skills are plain
  names looked up in the Shared repository's extraction only (never in the
  project), each `# Skill` heading and each script of a skill directory being
  an absolute path in the extraction; every step of the Workflow gets
  `--add-dir <extraction>` (Claude Code and Copilot CLI). Retry, Resume and
  Takeover read the same extraction. The agent check of an Included agent
  trigger (read from the Include cache, never fetched) gets `--add-dir <extraction>` on
  Claude Code and Copilot CLI too, whatever the Permission; OpenCode and
  oh-my-pi get nothing.
  `POST /api/workflows/{id}/cancel` (milestone 6g, ADR 0021, spec #238,
  tickets #240 and #241: the user cancels a Workflow that is `running`,
  `waiting`, `stopped` or `failed`; `204`; `409` "the workflow is done" for
  a `done` one and "the workflow is already cancelled" for a cancelled one,
  with nothing written; `404` for an unknown id; `500` when the Archive
  cannot be read or written; same token, `Origin` and `Host` guard). A
  `running` or `waiting` Workflow is stopped first, exactly as Stop does
  (each step's process group gets `SIGTERM` then `SIGKILL` after 3 s, the
  step Terminals are closed with `SIGHUP` then `SIGKILL` after 3 s, the
  Workflow's places are freed for the parallel-items queue, the diffs of the
  units that were working are frozen) and the Stop and the cancellation are
  recorded in the one `CancelWorkflow` write: the request answers `204`
  only once no Source is left. A `stopped` or `failed` Workflow only
  records its cancellation date; nothing is killed. A Cancel sent while the
  Workflow's Stop is still ending its processes is accepted and writes
  `cancelled_at` only.
  The Workflow's `status` becomes `cancelled` (`WorkflowStatus::Cancelled`,
  precedence cancelled > stopped > waiting > running > failed > done) and
  `GET /api/workflows/{id}` carries `cancelled_at` (`string | null`); the
  stop reason, the failures, the step statuses and `ended_at` stay as they
  were (for a Cancel that stopped the Workflow they are the Stop's: reason
  `user`, the units `stopped`), and the header figures do not change (the
  Status history's open intervals are closed at the Cancel, none is opened,
  and the Workflow's window still ends at `ended_at`). `status` can be
  `cancelled` everywhere a `WorkflowStatus` appears. Resume, Retry and Take
  over (step and item routes) answer `409` "the workflow is cancelled",
  checked before every other check and before the reload from the Archive
  (`RetryRefusal::Cancelled`, `TakeoverRefusal::Cancelled`), and every
  step and item row carries `can_retry` and `can_take_over` `false`;
  Approve, Refuse, Done and Reopen keep their own `409`s. The pure rules
  `workflow_status`, `retry_refusal`, `can_retry`, `takeover_refusal` and
  `can_take_over` take whether the Workflow was cancelled. The Cancel is
  decided on the manager thread (`Manager::cancel`), so it never races a
  Retry or a Take over reloading the same `failed` Workflow. `workflow-change`
  is sent once the Cancel is written. The sessions
  of a cancelled Workflow's steps keep their Workflow badge and resume
  through `POST /api/terminals` as Launched sessions; the worktrees and
  branches of parallel items are kept (also after the Stop a Cancel
  implies); a `serve` restart leaves a cancelled Workflow as it is.
  The web Workflow page (ticket #243) shows a "Cancel workflow" button in
  `WorkflowHeader` for a `running`, `waiting`, `stopped` or `failed`
  Workflow (after Stop or Resume, alone for `failed`): it opens a
  `ConfirmDialog` (title "Cancel workflow <name>?", confirm "Cancel
  workflow" in the `danger` tone, dismiss "Keep workflow", "Cancelling…"
  while the request is pending, initial focus on the dismiss button, focus
  back on the button on close); the dialog closes on `204` only, a refusal
  (`409`, `404`) is shown inside it and it stays open, and the page
  refetches on `workflow-change` as before. A cancelled Workflow shows a
  neutral grey `cancelled` `StatusBadge`, "cancelled <date>"
  (`cancelled_at`) in place of the buttons, its earlier stop reason,
  "failed before: <units>" when steps or items had failed (a step by its
  id, an item of a repeated step as `<step> · <item>`), and
  offers no Stop, Resume or Cancel; its step and item panels follow the
  rows' `can_retry` and `can_take_over` (`false`), so they offer no Retry or
  Take over.
  Session rows carry `main_agent_provider` (`string | null`, milestone 9b,
  spec #263, ticket #267) next to `main_agent_model`, for every Source: the
  provider of the main agent, read from the archived `agents.provider`, no
  Archive change. The launch form's model suggestions
  (`modelSuggestions`, `web/src/lib/terminal.ts`) are the distinct main-agent
  models of the Source's sessions, most recent first: for OpenCode
  `provider/model` (a row with a model and no provider gives none, as
  `opencode mini` refuses a bare model), the model id alone for Claude Code
  and oh-my-pi; the form hints `provider/model` next to the Model label when
  OpenCode is selected (`ModelHint`, on the label's line so the fields stay
  aligned).
  The SSE event `workflow-change` (`{workflow_id, project_id}`) announces
  every change of a Workflow. Session rows and the session detail carry
  `workflow: {id, name, step_id, item_id} | null` (an earlier session of a
  step or item too: `item_id` is null for a step that does not repeat); the
  session detail also carries `deliverable` (`string | null`): the marked
  deliverable of the session's main agent, computed by the server with the
  engine's own rule (`encordia_core::execution::deliverable`), `null`
  unless the session belongs to a Workflow and has a Marked reply. The
  session detail also carries `agent_context_windows` (agent id → Context
  window, a number of tokens; milestone 6 bis, spec #206, ADR 0016), next to
  `agent_costs`: the Price history's `max_input_tokens` for the model and
  provider of the agent's last LLM call (`context.model`, `context.provider`)
  at that call's date (ADR 0018), resolved at each read and never stored (no
  Archive change); the key is absent when the agent has no Context size, when
  the Price history is empty or when it does not know the model. Each agent
  carries its `turn` (`"in_progress" | "ended" | null`; milestone 6o, spec #424,
  ADR 0048): whether its Agent turn is in progress or ended by the last fact its
  Source wrote, `null` when unknown. Claude Code gives it from `stop_reason`
  (`end_turn`, `max_tokens`, `stop_sequence` end it, `tool_use` keeps it going),
  a user interruption line (`[Request interrupted…`), a `system` line of subtype
  `turn_duration` and the output of a local command such as `/cost` (a user
  line starting with `<local-command-stdout>` or `<local-command-stderr>`);
  a Prompt or a Tool result keep it in progress, an `isMeta` line or a
  compaction summary is no fact. OpenCode gives it from its rows in session
  order: an `idle` row (`outcome` `succeeded` or `failed`) or an assistant
  message with `finish` of `stop` or `error` end it, an assistant message
  with `finish` of `tool-calls` or with no `time.completed` and a `user`
  message keep it in progress (another `finish`, an unknown `outcome` and the
  `synthetic`, `system`, `skill`, `shell` and `compaction` messages are no
  fact). oh-my-pi gives it from the assistant message's `stopReason` (`stop`, `aborted`, `error` end it, `toolUse` keeps it going; a Prompt or a Tool result keep it in progress, any other value is no fact). Nothing displays it and the Archive does not store it
  (read from the session file, like `context`), `session-change` is unchanged.
  Each agent also carries its `context`
  (`{tokens, model, provider} | null`): the Context size, `input + cache read
  + cache write` of its last LLM call whose size is not zero, in session file
  order (never summed; `null` without such a call). The web UI shows the
  "Context window" gauge for the main agent in the Terminal's Usage tab
  and in the Overview tab of a workflow step or item (`MainContextGauge`,
  spec #283) and for the selected agent in its detail panel. Every cost the
  API gives (session and project rows, `total_cost`, `agent_costs`) is a
  `Cost`: `{kind, usd, unknown_calls}` (ADR 0017), a sum of per-call costs by the core's
  `encordia_core::pricing` rule, the same for the session list (which reads
  the calls from `llm_calls`), the session detail (which re-parses the
  session). When the agent's recorded cost is complete (ADR
  0002, all or nothing) each call costs its recorded total; otherwise it is
  estimated with the price of its own model at its start (its end when it
  has no start). A call with no token costs 0 and is known; a call with no
  model, or a model the Price table does not know, is unknown:
  `unknown_calls` counts them and `usd` leaves them out, never counting them
  as 0. `kind` is `unknown` when no part is known (a sum over no call too),
  else `estimated` when any part is, else `recorded`; `usd` is `null` only
  for `unknown`. `serve` prices with its Price history (below, schema v11;
  an empty history when it has none).
  The session detail also carries `agent_stats` (agent id to `AgentStats`,
  spec #214, ticket #219), next to `agent_costs`: `by_model` (`[{model,
  provider, llm_calls, usage, cost}]`, one entry per model and provider in
  order of first use, `<synthetic>` calls left out, `model` null for calls
  that name none, the entries' `cost`s being the `Cost`s above), `cost_by_kind`
  (`{input, output, cache_read, cache_write, unsplit}` in USD: for a recorded
  cost the split the Source wrote, oh-my-pi's, else the whole call in
  `unsplit` (Encordia never invents a split); for an estimate the price of
  each kind times its tokens; a call that costs 0 or is unknown adds nothing)
  and `cache_hit_rate` (`null` on a zero denominator): `Σ cache read / Σ
  (input + cache read + cache write)` over the agent's calls that are not
  `<synthetic>` and whose size is not zero; and, for every session inside or
  outside a Workflow (old ones included, from the session files alone;
  ADR 0019, spec #214, ticket #222), `active_ms` (the agent's Active time,
  `encordia_core::stats::agent_active_time`) and `span_ms` (first to last
  timestamp, `null` without two), both in milliseconds. The agent panel
  shows `Active <time> (span <time>)` and the graph nodes the Active time.
  `WorkflowStepRow` and
  `WorkflowItemRow` carry `stats: UnitStats | null` (`null` until the unit
  first starts): the Step cost of the unit, `cost` (a `Cost`), `by_model`,
  `cost_by_kind` and `cache_hit_rate` as above, over every session of the
  unit, the current one and the earlier ones (`workflow_sessions`, Retry and
  Resume included), with all their agents, read from `llm_calls` (no
  re-parse); for a repeated step the sums over its items (its Cache hit
  rate recomputed over all their calls, a rate not being summed). The web
  Usage tab of a step or item (`StepCost`) shows them: Step cost, Cache hit
  rate, the by-model and by-token-kind tables (an "Unsplit" row only when a
  recorded cost has some) and, for a repeated step shown without an item, the
  detail per item; every cost display (`formatCost`, `CostText`) ends with
  ` +?` and a tooltip of the number of unknown calls when `unknown_calls > 0`.
  The context curve, Peak context size and
  compactions (milestone 7c, spec #214, ticket #226) add to `AgentStats`
  `peak_context` (the largest Context size, `input + cache read + cache
  write`, among the agent's calls that are not `<synthetic>`; `null` without
  a sized call), `compactions` (the number of `CompactionSummary` entries
  of the agent's Timeline, counted before the detail empties the
  Timelines), `compaction_times` (the dates of the dated ones, the curve's
  vertical marks) and `context_points` (`[{at, tokens, window}]`: one point
  per call with a non-zero Context size that is not `<synthetic>`, in file
  order, `at` its start or else its end, a call with neither date left out;
  `window` the model's Context window at `at` from the Price history, or
  `null`), and to `UnitStats` `peak_context`: the largest among the main
  agents of the unit's sessions (a subagent's context is its own), for a
  repeated step the largest of its items'; a unit's compactions are not
  summed, as the unit figures come from `llm_calls` and the Timelines are
  not stored there (the Usage tab shows the current session's main agent's
  count). The pure rules are `encordia_core::stats::CallsStats`
  (`of_agent`, `merge`, `cache_hit_rate`, `peak_context` merged by
  maximum), `stats::context_points`, `stats::compactions`,
  `stats::compaction_times` and `pricing::call_kind_costs`. The Usage tab
  of a step or item draws the curve with Recharts (`ContextCurve`): the
  Context size per call, the Context window as a stepped line, each
  compaction as a vertical line, a selector for the subagents (the main
  agent by default), the Peak context size and the compaction count; the
  "Context window" gauge (ADR 0016) is in the Overview tab, after the
  Session row (spec #283). An interactive step is not a
  process: the engine opens a step Terminal (Source's own interface, the
  built prompt after `--`, in the Workflow's directory) once its needs are
  done. A unit in its Step terminal on a Source whose adapter reads the
  Agent turn (Claude Code, OpenCode and oh-my-pi; milestone 6o, spec #424, ADR 0048) is
  `running` while the Agent turn of its Main agent is in progress and
  `waiting` for the user (`waiting_for: "user"`) once it has ended, and it
  alternates as the user and the agent talk: opened with the prompt it
  starts `running`, the Source's session then switches it (an unknown turn
  counts as ended, so a unit is never stuck in `running`), and the Source
  exiting or the Terminal closing leaves it `waiting`
  (`terminal.state: "exited"`; a turn its session still shows in progress
  then does not make it `running` again). A Terminal opened without a prompt
  (Takeover, Reopen terminal, the `ReopenTerminal` action of Resume) records
  the session's turn-fact count and ignores an in-progress Agent turn until
  a Session change reports more facts: a session stopped mid Agent turn does
  not turn the unit `running` (#431). A switch is a `set_status` of the
  engine, `workflow-change` is sent as usual, and the delay is that of
  Watching (about 2 s). A Terminal that cannot start (program, directory) fails the step
  with the reason, and `workflow-change` is also sent when the Terminal
  opens, exits or is closed. After a `/clear` the Terminal runs a new session: the step
  follows it (`workflow-change` is sent, "Step done" reads that one and
  reopen resumes it). The engine runs each autonomous
  step as its own process: `claude -p --output-format stream-json
  --verbose --session-id/--resume` or `omp -p --mode json [--resume=<id>]`,
  the prompt last after `--`, from `serve`'s `PATH` and environment, in the
  Workflow's directory. It reads the deliverable (the content of the last
  Marked reply of the main agent, ADR 0012) from the Archive once the
  process exited (an exit `0` without a Marked reply fails the step with
  `no deliverable: …`; a refused gate counts Marked replies, the resumed
  session must add one or the step fails with `no new marked reply`), and **kills every
  running step's process group on shutdown** (`SIGTERM`, then `SIGKILL`
  after 3 s), as it does for Terminals; a Workflow's Stop and `serve`'s
  shutdown also close the Terminals of its interactive steps (`SIGHUP`,
  then `SIGKILL` after 3 s, as `DELETE /api/terminals/{id}`), answer only
  once no Source is left, and mark the `running` and `waiting` steps and
  items `stopped`, each recording what it was doing (`stopped_from`:
  `running` | `waiting`); a Workflow left in progress by a previous `serve`
  (a `waiting` step included) is marked stopped (reason `serve`,
  `stopped_from` too) at startup.
  An autonomous OpenCode step (milestone 9c, ADR 0026, spec #270, ticket
  #274) runs `opencode run --standalone --session <id> --format json --model
  <provider/model>#<effort>` plus `--auto` for `permissions: all` (nothing for
  `default`), each value its own argument, no shell, no `--`, no message
  argument (`args::opencode_run_args`), from `WorkflowConfig.opencode_program`
  (default `opencode`) looked up on `serve`'s `PATH` at each launch (missing:
  `program opencode not found on PATH`). `<id>` is created by Encordia
  before the launch, in OpenCode's format (`terminal::OpenCodeIds`, the
  Terminals' rule, of which the engine's manager owns its own instance), so the step is linked to its
  session from the first second: a first run, a Retry, a Resume that runs a
  killed step again and each item get a new session, a refused gate reuses
  the step's current one (`--session` continues it). The prompt (or the gate's
  comment) is written on a piped stdin from a helper thread, which then
  closes it (a write failing because the process already exited is not a
  failure); Claude Code and oh-my-pi keep a closed stdin. Every step process,
  whatever its Source, gets `PWD=<its working directory>`. The stdout thread
  keeps the last line that reads as `{"type":"error", …, "error": {"type": …,
  "message": …}}` (`args::opencode_error_message`, tolerant: a line that is
  not JSON, of another type, without a string message or longer than 64 KiB
  is ignored): a non-zero exit fails the step with `opencode: <message>` on
  one line, else with the exit-status reason as for the other Sources, and an
  exit `0` never reads it (the Deliverable is read as usual). The Deliverable,
  Takeover and session reads use the OpenCode adapter, and a `serve` that does
  not index OpenCode answers `422`, naming the steps, at launch, Retry and
  Resume of a Workflow with an OpenCode step. The private server `--standalone`
  starts is a child of the client in its own process group, out of the reach
  of the group's `SIGTERM`, and needs no signal of its own (manual check,
  ticket #279, OpenCode 2.0.28): it exits with the client's stdin, so Stop,
  Cancel and `serve`'s shutdown during a turn leave no `opencode` process of
  the step, its tool commands included, and no new message, even after a
  `SIGKILL` of the client alone.
  An Effort OpenCode does not know (milestone 9c, ADR 0027, spec #270,
  ticket #276): an autonomous OpenCode run given `#<effort>` that exits
  non-zero with a last error line whose message starts with `Variant
  unavailable for ` (`args::is_variant_unavailable`) is not a failure: the
  engine runs the same unit again at once, once, with the same `--session
  <id>`, the same stdin (the prompt, or the Gate's comment) and no
  `#<effort>` (`args::opencode_fallback_args`), and records the Step warning
  `effort "<effort>" is not a variant of <provider/model>: ran with
  OpenCode's default` (`args::variant_warning`) on the unit in its own write
  (`Manager::set_warning`), announced by `workflow-change`. The unit stays
  `running`: no status change, no Status history row, the count of Marked
  replies before the run unchanged. The second process replaces the first as
  the unit's tracked process in the same run epoch (`Request::Exited.fallback`,
  `Manager::run_without_variant`), so Stop, Cancel and `serve`'s shutdown
  kill it, and it carries no fallback itself: a second `Variant unavailable`
  is a plain failure. Every autonomous launch tries `#<effort>` first (first
  run, refused Gate, Retry, Resume, each item), nothing remembers that a
  model lacks a variant, and a message in other words is a plain failure
  (`opencode: <message>`), never a silent fallback. Interactive `mini`
  replaces an unknown variant by itself and writes no warning. A repeated
  step's warnings live on its items.
  An autonomous Copilot CLI step (milestone 12c, spec #535, ADR 0057) runs
  `copilot --prompt=<prompt> --session-id <uuid> --model <model>
  --reasoning-effort <effort> --no-ask-user --no-color --output-format json
  [permission flag]` in the unit's directory, nothing on stdin
  (`args::copilot_step_args`), `<uuid>` created by Encordia for every new
  session (first run, Retry, Resume of a killed step, each item). `permissions`:
  `default` no flag, `edits` `--allow-tool=write`, `all` `--allow-all`. A
  refused gate runs `copilot --resume=<id> --prompt=<comment>` with the same
  flags (`args::copilot_resume_args`). A run that exits non-zero with a last
  stderr line saying the reasoning effort is not supported
  (`args::is_copilot_effort_unsupported`) is not a failure: it runs again once
  on the same session without `--reasoning-effort`
  (`args::copilot_fallback_args`) and records the Step warning `effort
  "<effort>" is not supported by <model>: ran with the model's default
  reasoning level`; any other failure has the last non-blank line of the
  step's stderr (`args::copilot_stderr_message`: `Error: ` stripped, lines over
  64 KiB skipped; stderr is piped for Copilot CLI only, stdout stays drained)
  as its reason, `copilot: <message>`, else the exit status. The program is `WorkflowConfig.copilot_program`
  (default `copilot`). A Conflict resolution on a Copilot CLI item resumes the
  item's session, and an `agent` Trigger check runs on Copilot CLI with the
  autonomous arguments.
  An interactive Copilot CLI step (milestone 12c, spec #535, ticket #540)
  opens its step Terminal as `copilot -i <prompt> --session-id <uuid> --model
  <model> --reasoning-effort <effort> [--allow-tool=write | --allow-all]` in the
  unit's directory (`args::copilot_interactive_step_args`: the prompt is one
  argument after `-i`), `<uuid>` created by Encordia
  (`terminal::new_session_id`) and announced to the engine as the step's session
  when the Terminal opens; the program is `TerminalConfig.copilot_program`
  (default `copilot`). No state file: the Terminal's session never changes, and
  the Step status follows the Agent turn of the Main agent read from the
  session. Takeover and Reopen terminal run `copilot --session-id <id> --model ...
  --reasoning-effort ...` (same Permissions flags, the exact id, never
  `--resume`, as `terminal::copilot_resume_args`, ADR 0056) with no prompt
  (`args::copilot_interactive_resume_args`). All three Permissions are accepted.
  An interactive OpenCode step (milestone 9c, ADR 0026, spec #270, ticket #277)
  opens its step Terminal as `opencode mini --standalone --session <id> --model
  <provider/model>#<effort> --prompt=<prompt>` in the unit's directory
  (`args::opencode_interactive_step_args`: `--prompt=` and the prompt in one
  argument, so a prompt starting with `-` is never read as a flag; `mini` sends
  it and records it as written), `<id>` created by Encordia
  (the Terminal manager's `terminal::OpenCodeIds`) and announced to the engine as the
  step's session when the Terminal opens. Takeover and Reopen terminal run
  `opencode mini --standalone --session <session id> --model
  <provider/model>#<effort>` on the unit's session, with no `--prompt`, never a
  fork (`args::opencode_interactive_resume_args`). None of them passes `--auto`
  (`mini` has none: the user approves tool calls by hand, which is why an
  interactive OpenCode step takes `permissions: default` only) and the
  program is `TerminalConfig.opencode_program`, as the user's Terminals. Such a
  Terminal has no state file, as a 9b one: its session never changes, and a
  session begun there with `/new` is an observed session, not the step's, so
  "Step done" reads the Marked reply of the step's session and answers its
  usual `409` (no Marked reply) when the Deliverable was given in the other
  one. A resume of the step's session through `POST /api/terminals` answers
  `409` naming the Workflow while its step runs or is in its Step terminal, and the
  session carries its Workflow badge, as for the other Sources. The error
  `OpenCode cannot run a workflow step yet` no longer exists.
  A step with `for_each: <step>` (ADR 0010; it needs that step without
  listing it) runs once per item of the items block that step's deliverable
  must hold: exactly one fenced ```` ```items ```` block, a YAML list of
  `id`, optional `needs` (other items) and `prompt`, no other key (a step
  key is "not allowed in an item"). `build_prompt` appends the block's
  format (`workflow::ITEMS_FORMAT_INSTRUCTION`, next to `check_items`) to
  the prompt of every step another repeats over, with "The items block goes
  inside the deliverable.": the block must be inside the marked deliverable
  and is checked on the extracted text when that step's deliverable is read: an invalid or missing one fails an
  autonomous upstream step with `invalid items block:` and every error with
  its line (counted inside the block), before any gate (its deliverable is
  kept, shown but not handed on), and refuses "Step
  done" on a step the user ends (`409`, the step stays `waiting`). The items
  are frozen in the Archive (schema v6, all `pending`) in the same write as
  the upstream step's `done`, and the repeated step then runs one session
  per item, one at a time, in `execution::item_order` (needs first, list
  order breaking ties), each like a step (its Source, model, effort,
  permissions, skills, in the Workflow's directory) with its prompt, the
  deliverables of its `deliverables_from` (never the other items') and a
  last `## Item <id>` section holding the item's prompt. A failed item
  does not stop its step (ADR 0013, which amends ADR 0010 on this point):
  the items that do not need it go on, one at a time, and the items that
  need it stay `pending`; the repeated step is `failed` once nothing else
  can start. The pure rules are `execution::ready_items` (the `pending`
  items whose needs are all `done`, in run order; one at a time: none while
  an item runs, waits or is stopped, a failed one not counting as active,
  else only the first) and `execution::repeated_step_status` (`waiting` if
  any item waits, else `running` if any runs or a `pending` one has its
  needs done, else `stopped` if any is stopped, else `failed` if any
  failed, else `done` if all are, else `pending`). When every item is done
  the step is `done` and its deliverable is each item's, in run order, under
  a `#### <item id>` heading, which the steps after it receive. A gated
  repeated step asks one gate per item (a refusal resumes that item's
  session); an interactive one opens one step Terminal per item (its link
  carries the item id), the next one opening when "Step done" ends the
  current. A repeated step has no current item and no action of its own:
  the step routes (`approve`, `refuse`, `done`, `reopen`, `takeover`,
  `retry`) answer `409` `step "<id>" repeats: act on one of its items`
  (after the `404` for an unknown Workflow or step); its items' routes
  below decide the `409`s by the item's own state. A failed item taken
  over, then ended with "Step done", lets the items that needed it run.
  In a step that is not parallel, Retry and Take over of an item answer
  `409` `item "<other>" of step "<id>" is active: the step runs its items
  one at a time` while another item runs, waits or is stopped (the pure
  rule `execution::other_active_item`; the item row's `can_retry` and
  `can_take_over` are then `false`): a second session would share the
  Workflow's directory.
  `WorkflowStepRow` gains `can_retry` (the pure rule `execution::can_retry`),
  `earlier_sessions` (`[{session: {source, session_id}, started_at,
  replaced_at, replaced_by: "retry" | "resume", failure}]`, oldest first)
  and `items` (`null` for a step that does not repeat and until its items
  are frozen, else every item in run order: `{id, needs, prompt, status,
  session, deliverable, failure, started_at, ended_at, taken_over_at,
  earlier_sessions}`); there is no `current_item`. For a repeated step
  `status` is the derived one above and `deliverable` the concatenation
  once the step is `done`, else `null`; `waiting_for`, `session`,
  `taken_over_at` and `terminal` are `null`, `in_step_terminal`,
  `can_take_over` and `can_retry` `false` and `earlier_sessions` `[]` (they live on the items;
  `failure` is only set when the items could not be frozen).
  Actions can name an item (ticket #163, spec #138): `POST
  /api/workflows/{id}/steps/{step_id}/items/{item_id}/{approve|refuse|done|
  reopen|takeover|retry}` answer the same codes and bodies as the step
  routes, decided by that item's own status, takeover and session; `404`
  for an unknown Workflow, step or item, or a step whose items are not
  frozen yet. Each item row carries `waiting_for`, `in_step_terminal`
  (`execution::in_step_terminal`, `false` on a repeated step's own row),
  `can_take_over`
  (`execution::can_take_over`), `can_retry` (`execution::can_retry`) and
  `terminal` (`{id, state} | null`), computed for the item, next to its
  `session`, `failure`, `taken_over_at` and `earlier_sessions`, and its
  `worktree` (absolute path) and `branch` (`string | null`: where an item of
  a parallel step works, `null` for any other item and until it starts; the
  item panel shows them when set, with `(removed)` once the item is
  merged) and its `merge` (`{state: "merged", commit} | {state: "nothing"}
  | null`: how a done item of a parallel step was merged, by its merge
  commit or, for a branch with no commit, not at all; `null` for any other
  item; the item panel shows it under "Merge" and the item node carries a
  "merged" or "nothing to merge" badge).
  `POST /api/workflows/{id}/steps/{step_id}/retry` runs a `failed` step
  again (an interactive one whose Terminal could not start included; for a
  repeated step, its failed item, the done items kept) in a new session
  built from its prompt, never a resume: the failed session becomes an
  earlier session of the step or item (`replaced_by: "retry"`, its failure
  kept with it), the step is cleared of its failure and end date, and a
  failed Workflow, which a reload from the Archive (items and sessions
  included) brings back like Takeover's, is running again with no end date;
  other branches may still be running. `204` once it runs again or waits in
  its Terminal (a program missing from `PATH` fails it again, as at
  launch); `409` with a message when the step (item) is not `failed` or the
  Workflow is stopped ("resume the workflow first"); `422` naming a
  directory that is gone, a Source `serve` does not index (for the step or
  a pending one) or a skill that is gone or cannot be read (those of the step and of the
  pending steps are resolved and read again from the project's root); `404` as for
  approve; `500` when the Archive cannot be read. Every refusal changes
  nothing. `POST /api/workflows/{id}/resume` puts a `stopped` Workflow (by
  the user, or because `serve` stopped) back in progress: `204`; `409` with
  a message when it is not stopped or its Stop is still ending its
  processes; `422` naming a directory that is gone, a Source `serve` does
  not index or a skill that is gone or cannot be read, for the steps that are neither `done`
  nor `failed`; `404` for an unknown Workflow; `500` when the Archive cannot
  be read or written. The checks change nothing; then, in one write, the
  stop reason and end date are cleared and each `stopped` step or item (for
  a repeated step, the stopped items, the done items kept) follows
  `encordia_core::execution::resume_action`: a step that waited for its
  gate waits for it again with its deliverable; a step whose process the
  stop killed (or a stop recorded before schema v6, which has no
  `stopped_from`) runs again in a new session from its prompt, the killed
  session becoming an earlier session (`replaced_by: "resume"`); a step
  that was in its Step terminal (interactive, or taken over; stopped
  `running` or `waiting`, `resume_action` gives the Terminal priority over
  `stopped_from`) gets its Terminal reopened on its session, `waiting` for
  the user, or opened on its prompt when it had none, `running`; an
  item stopped during its Conflict resolution is merged again
  (`ResumeAction::MergeAgain`, see the parallel items below). Then
  the `pending` steps whose needs are done start (a repeated step between
  two items starts its next one); `failed` steps stay failed (Retry and
  Take over apply). A Terminal or process that cannot start fails its step
  with the reason, as at launch. Each run of a Workflow in the engine has an
  epoch, so the late exit of a process an earlier Stop killed never touches
  the run a Resume started. Archive schema v6 (one migration from v5 in one
  transaction, every row kept): `workflow_items` (one row per frozen item:
  Workflow, step, item, position in the block, `needs` as JSON text,
  prompt, status, deliverable, failure, dates, `taken_over_at`,
  `stopped_from`) and `workflow_sessions` (one row per session a step or
  item ran: Workflow, step, item (null for a step that does not repeat),
  Source, session id, `started_at` and, for an earlier session,
  `replaced_at`, `replaced_by` and the failure a Retry replaced; the
  current session is the row not replaced yet, and a `/clear` still replaces
  it in place; indexed by `(source, session_id)`, which serves the session
  badge and the resume `409`). `workflow_steps.session_id` moved into
  `workflow_sessions`; `workflow_steps` gained `stopped_from` (`running` |
  `waiting`, null for every migrated step). User data: indexing never
  reads, rebuilds or deletes these tables.
  Archive schema v7 (one migration from v6 in one transaction, every row
  kept): `workflow_steps` gains `input` (the text the user gave the step at
  launch, stored verbatim in the same write that creates the Workflow and
  never again; null for a step that declares no `input` and for every
  migrated row); `GET /api/workflows/{id}` carries it on each step row
  (`input`, `null` for a step that asks for none); the engine holds the
  texts per step and `active_from` reloads them. User data: indexing never
  reads, rebuilds or deletes it.
  Archive schema v8 (one migration from v7 in one transaction, every row
  kept): `workflow_items` gains `worktree` (absolute path) and `branch`,
  null for the items of a step that is not parallel and for every migrated
  item, written in the same write as the item's start. User data: indexing
  never reads, rebuilds or deletes it.
  Archive schema v9 (one migration from v8 in one transaction, every row
  kept): `workflow_items` gains `merge_result` (`merged` | `nothing`) and
  `merge_commit` (the merge commit's sha), null for any item not merged
  and for every migrated item, written in the same write as the item's
  `done`. User data: indexing never reads, rebuilds or deletes it.
  Archive schema v10 (one migration from v9 in one transaction, every row
  kept; ADR 0014): `workflow_steps` and `workflow_items` each gain three
  nullable text columns: `diff_base` (the Diff base, a git tree sha, null
  until the unit starts), `diff` (the frozen raw `git diff` text, null while
  the diff is live, before the start and without a base) and
  `diff_unavailable` (the reason no diff can be given). All three are null
  for every migrated row. Raw git text is stored, never parsed data, so a
  parser fix repairs old diffs without a migration; no size cap. User data:
  indexing never reads, rebuilds or deletes them.
  Archive schema v11 (one migration from v10 in one transaction, every row
  kept; milestone 7a, ADRs 0017 and 0018, spec #214): two new tables.
  `llm_calls` is derived (ADR 0003): one row per LLM call of an agent, keyed
  by `(source, session_id, agent_id, position)` (`position` is the call's
  place in `Agent.calls`), with `started_at`, `ended_at`, `model`,
  `provider`, the four usage counters, `recorded_cost` and the four nullable
  per-kind recorded costs (`recorded_cost_input`, `_output`, `_cache_read`,
  `_cache_write`, set when the Source splits its cost, as oh-my-pi does).
  `rebuild_derived` writes it with the other derived rows and the migration
  rebuilds the derived rows of **every** archived session from its raw layer
  in the same transaction, so a session whose files are gone gets its calls
  too (a session this build cannot re-parse, or of a Source it does not
  know, is warned about on stderr and keeps its rows: opening never fails on
  it). `model_prices` is user data, the Price history: keyed by `(model,
  valid_from)` (`model` is the LiteLLM key, `valid_from` fixed-width UTC
  text), with `input_cost`, `output_cost`, `cache_read_cost`,
  `cache_write_cost` and `max_input_tokens` (null when the entry has no
  window). Indexing and rebuilds never read, rebuild or delete it. At
  startup, `serve` loads its price table from the cache (cached or just
  downloaded) and records it in one transaction
  (`archive::record_model_prices`, on its own write connection, before the
  writer thread exists and before it serves) with `valid_from` = the cache
  file's modification time: a key gets a row when it has none, or when its
  prices or window differ from its newest row's and `valid_from` is later
  than that row's; a key that disappears keeps its last row; the same table
  twice adds nothing. A failure to record is a warning on stderr, never
  fatal. `serve --prices <file>` records nothing; `index` and
  `prices update` never touch `model_prices` (a table `prices update`
  downloads enters the history at the next `serve` start). Then `serve`
  builds its `PriceHistory` from `model_prices` (`archive::load_price_history`;
  ADR 0018): a call is priced at the price in force on its date, so a later
  LiteLLM price change never rewrites a past session's cost, and offline
  with no cached table the Archive alone still prices every call. A call
  dated before every known version of its model, or of a model the history
  learned later, takes the model's oldest known version (documented
  approximation); the first `serve` after the upgrade starts the history at
  the cached table's download date. `serve --prices <file>` uses
  `PriceHistory::single` of that file instead, one version valid at every
  date. `agent_context_windows` is looked up with `context_window_at` at the
  date of the call the agent's Context size comes from.
  Archive schema v12 (one migration from v11 in one transaction, every row
  kept; ADR 0019, spec #214): `tool_calls` gains `ended_at` (derived: the
  timestamp of the call's Tool result, null without one; the migration
  rebuilds the derived rows of every archived session from its raw layer, so
  a session whose files are gone gets it too, and a session the adapter can
  no longer parse keeps its rows with a warning) and the empty table
  `workflow_unit_states` is created (`workflow_id`, `step_id`, `item_id`
  (null for a step that does not repeat), `state` (`running` | `gate` |
  `user` | `queue` | `stopped`), `started_at`, `ended_at` (null while open);
  indexed by `workflow_id`; written by the engine, see the Status history
  below). User data: indexing never reads, rebuilds or deletes it, and a
  migrated Workflow has no row. `ToolCall.ended_at` is filled by both
  adapters with the Timeline's own pairing (a repeated result gives the
  last one).
  Archive schema v13 (one migration from v12 in one transaction, every row
  kept; ADR 0021, spec #238): `workflows` gains `cancelled_at`, nullable
  text (the date of the Cancel, same UTC text format as the other dates),
  `NULL` for every migrated Workflow. User data: indexing never reads,
  rebuilds or deletes it. The `CancelWorkflow` write (`archive::cancel_workflow`)
  runs in one transaction. For a Workflow that has ended (`stopped` or
  `failed`) it sets `cancelled_at` only (the stop reason, failures, steps
  and `ended_at` are left as they are); for one that has not (`running` or
  `waiting`) it first makes the writes of a user's Stop (the units
  `running` and `waiting` become `stopped` with their `stopped_from`, the
  Step diff of those that were working is frozen, `stop_reason = user`,
  `ended_at` = now) and sets `cancelled_at` to the same instant. It closes
  every open interval of the Workflow's Status history at that time and
  opens none (a Cancel's Stop opens no `stopped` interval, so none is
  zero-length and none lasts for ever); it writes nothing for an unknown
  or already cancelled Workflow. `StopWorkflowsInProgress` at startup never
  touches a cancelled Workflow (it has an end date).
  Archive schema v14 (one migration from v13 in one transaction, every row
  kept; milestone 9c, ADR 0027, spec #270, ticket #272): `workflow_steps`
  and `workflow_items` gain `warning`, nullable text, the Step warning of
  the unit (what Encordia reports on it without failing it; the mechanism
  is generic, the first warning is the Effort fallback below), `NULL` for every
  migrated row. User data: indexing never reads, rebuilds or deletes it.
  `archive::set_unit_warning` (`WriterRequest::SetUnitWarning`) writes or
  clears it in a write of its own (the fallback it records changes no
  status). Each new autonomous run of the unit's Source clears it in the
  same transaction as its start or status change: `StepUpdate::clears_warning`
  (set by the engine's `Change::new_run` for a unit's start, a Retry
  included, and for the `running` of a refused Gate, never for the
  `running` that only records a session the unit announced) and
  `ResumedUnit::run_again` (a Resume that runs the unit again); for an item
  it is the item's, a repeated step's own row never has one. Interactive
  launches (step Terminal, Takeover, Reopen terminal, a Resume back to the
  user) leave it as it is, and the engine's reload of a Workflow from the
  Archive never reads it, so it survives a `serve` restart.
  `GET /api/workflows/{id}` carries `warning` (`string | null`) on every
  step row (`WorkflowStepRow.warning`, `null` for a repeated step) and item
  row (`WorkflowItemRow.warning`); the step and item panels show it as a
  "Warning" field when set and the Workflow graph's step and item nodes
  carry a "warning" badge (the text as its title).
  Archive schema v15 (one migration from v14 in one transaction, every row
  kept; milestone 6h, ADR 0028, spec #285, ticket #287): `workflow_items`
  gains `conflict_commit` (the sha of the commit the item's Conflict
  resolution merges) and `conflict_files` (a JSON list of the conflicting
  paths), nullable text, `NULL` for an item with no recorded conflict and
  for every migrated row. User data: indexing and `rebuild_derived` never
  read, rebuild or delete them. `archive::ItemUpdate.conflict`
  (`ItemConflict {commit, files}`) writes both with the change that opens
  a resolution; a write that gives none keeps them (after `done`, `failed`
  and `stopped` too), a new one overwrites them and the write of a Retry of
  the item (`ItemUpdate::retried`) clears them. `StoredWorkflowItem.conflict`
  reads them back and the engine's reload of a Workflow from the Archive
  (`Manager::active_from`, for Retry, Takeover and Resume) holds them in
  `ActiveWorkflow.conflicts`. The engine records one when a Conflict
  resolution opens (ticket #290, see the merge paragraph below).
  `GET /api/workflows/{id}` carries `conflict_resolution`
  (`WorkflowItemConflictResolution`: `{state: "running" | "resolved" |
  "failed" | "stopped", commit, files}`, `null` when the item has no
  recorded conflict) on every item row (`WorkflowItemRow.conflict_resolution`).
  The state is the pure rule `execution::conflict_resolution_state(step,
  status, taken_over)` (`ConflictResolutionState`): `failed` when the item is
  `failed`, was taken over or is in its Step terminal
  (`execution::in_step_terminal`: a unit in its Step terminal is never in
  resolution, whatever its status, in the engine's in-resolution checks
  too), else `resolved` for a `done` item, `stopped` for a `stopped` one and
  `running` for any other status.
  The web shows it (milestone 6h, tickets #288, #289 and #296): the item
  panel has a "Conflict resolution" field (state, the commit shortened to 7
  characters with the full sha as its `title`, the files; kept once the item
  is `done`), the item node of the Workflow graph a "resolving conflict" badge
  while `state` is `running` and "conflict resolved" when it is `resolved`
  (none for `failed`, `stopped` or `null`), the Usage tab a "Conflict
  resolutions" row and the template's "Per step" rows the counter. A step
  whose permissions do not let its session run `git` unattended does not
  resolve: its item fails, most often with `conflict resolution did not
  merge <sha>` (worktree and branch kept, the Workflow's directory
  untouched), a reason that does not name the permissions.
  Archive schema v16 (one migration from v15 in one transaction, every row
  kept; milestone 6i, ADR 0031, spec #314, ticket #320): `workflows` gains
  `inputs`, nullable text, a JSON object from Workflow input id to the text
  the user gave at launch, `NULL` for every migrated Workflow and for one
  whose template declares no input. Written once, in the `CreateWorkflow`
  transaction (`archive::NewWorkflow.workflow_inputs`), never again; user data:
  indexing and `rebuild_derived` never read, rebuild or delete it.
  `StoredWorkflow.workflow_inputs` reads it back (empty for `NULL`). The launch route
  takes `workflow_inputs` (`{id: text}`, `{}` when absent) next to `inputs`:
  `workflows::invalid_inputs` checks both once the template is valid and its
  `400` lists every problem, one per line, the Workflow inputs first, in the
  template's order (`workflow input "<id>" needs a text`: absent or blank
  after trimming), then `no workflow input "<id>" in the template` for each
  unknown key, then the Step input problems as before; a refusal creates
  nothing. `GET /api/workflows/{id}` carries `inputs` (`WorkflowInputText`:
  `{id, question, text}`, in the frozen template's order, the question from
  the frozen template and the text from the Archive; `[]` for a template
  without inputs and for a Workflow recorded before the texts were stored,
  which keeps working). Encordia never acts on a text. The engine freezes
  the texts with the Workflow, holds them in `ActiveWorkflow.workflow_inputs` (the
  reload from the Archive too, so Retry, Takeover and Resume after a `serve`
  restart carry them) and hands them to `build_prompt` for every prompt it
  builds (below).
  Archive schema v17 (one migration from v16 in one transaction, every row
  kept; milestone 6j, ADR 0032, spec #328, ticket #331): `workflows` gains
  `start_ref` and `start_commit`, nullable text, `NULL` for every migrated
  Workflow and for every Workflow launched in an existing directory. Written
  once, in the `CreateWorkflow` transaction (`archive::NewWorkflow` carries
  them), never again; user data: indexing and `rebuild_derived` never read,
  rebuild or delete them. `StoredWorkflow` reads them back.
  `GET /api/workflows/{id}` (`WorkflowDetail`) and the rows of
  `GET /api/projects/{id}/workflows` carry `start: {ref, commit} | null`,
  `null` for any Workflow not launched in a Workflow worktree, a migrated one
  included (its page keeps working, with no start shown).
  The **Workflow worktree** (milestone 6j, ADR 0032, tickets #332 and #333):
  `POST /api/projects/{id}/workflows` with `new_worktree: {from}` runs the
  Workflow in a detached git worktree of the project's repository; `from` is
  a Start point's `ref` as `GET /api/projects/{id}/start-points` gives it. In
  this order: every check of a launch with a `cwd`, unchanged in order and
  codes (name, project, template, Sources, skills, Workflow inputs, Step
  inputs; `parallel_refusal` and the directory check run on the project's
  root, the worktree not existing yet); then, all before anything is written
  (`workflow_worktree::create`, sharing `session_worktree`'s checks and
  refusal type): `422` when `git` is not on `serve`'s `PATH`, when the project
  has no git repository and when the root is not a git working tree (a bare
  repository), each with its own message; the Start points are read again
  (`repository::read_start_points`, the route's own listing) and `400` when
  `from` names none of them, `409` with the reason when it is listed but not
  clean (`the start point <from> is not clean: <reason>`, so the server's
  check counts, not the page's last read), `409` naming the directory when it
  already exists (any entry, a symlink included); `500` when git cannot read
  or `git worktree add` fails. Then `git worktree add --detach <dir> <commit>`
  from the root (`Git::add_worktree_detached`, one value per argument, never a
  shell), `<commit>` the Start point's commit as just read, so the commit
  recorded is the one checked out, and `CreateWorkflow` with `cwd` = that
  directory and the Start point. No branch is made by Encordia: the
  template's first git step creates the dev branch (`git switch -c …`) and
  the branch is pushed for the PR from that worktree. The path is
  `<data dir>/encordia/workflow-worktrees/<project id>/<YYYYMMDD-HHMMSS>-<4
  random lowercase hex>` (UTC time; `workflow_worktree::slug`; the Workflow id
  cannot name it, a SQLite rowid `CreateWorkflow` assigns once it knows the
  `cwd`), built by Encordia, never from the request
  (`AppState.workflow_worktree_root`, `<data dir>/encordia/workflow-worktrees`
  in `serve` and a temporary directory in the seams, distinct from the Item
  worktree root `worktree_root` and the Session worktree root, so
  `project_worktrees` lists it and accepts it as a `cwd`). Undo: when
  anything fails after the worktree was created and before the Workflow is
  recorded (`git worktree add` itself, `CreateWorkflow`),
  `workflow_worktree::discard` removes what that launch just made
  (`git worktree remove --force`, or `git worktree prune` when the directory
  is already gone, then the `<project id>` directory when empty; no branch to
  delete); a removal that fails is logged at `warn` and the launch's own
  error is the answer. Once the Workflow is recorded, only the
  Worktree cleanup (milestone 6r, ADR 0061, below) removes its worktree
  unasked, at `done` and `cancelled`; a step that cannot start fails as
  today, and Encordia never merges or prunes a Workflow worktree. One that is
  kept (or of a `failed` or `stopped` Workflow) stays on disk until the user
  removes it, from the Repository section (milestone 6n, ADR 0041: refused
  while the Workflow is in progress, `stopped` included, cancel it first) or
  with `git worktree remove`. Every step, item and Terminal runs in it;
  the items of a parallel step keep their Item worktrees
  (`<data dir>/encordia/worktrees/<workflow id>/<item id>`, ADR 0013), which
  start from the `HEAD` of the Workflow's directory (here the Workflow
  worktree) and are merged into it with `--no-ff`, the Conflict resolution
  merging that directory's `HEAD`, so the project's root is never touched.
  Retry, Takeover and Resume of a Workflow whose worktree is gone answer
  `422 directory <path> does not exist` and recreate nothing. A launch in an
  existing directory behaves as before. The repository's templates
  (`.encordia/workflows/`) work in it: the `branch` step of `feature-impl`,
  and `bugfix` creates its branch from the current `HEAD`
  (`git switch -c …`), and the cleanup step of `bugfix`
  detaches then deletes the branch inside a linked worktree (`git rev-parse
  --git-dir` differs from `--git-common-dir`), never `git switch main`,
  which fails while `main` is checked out at the root; `feature-impl`'s
  wrap-up switches no branch, and `feature-spec` is unchanged. Known limits:
  a template that creates no branch commits on a detached `HEAD` (kept,
  since Encordia never removes the worktree on its own, and shown by the
  Repository section);
  while the worktree is on the dev branch that branch cannot be checked out at
  the root; the first build in a fresh worktree starts from scratch (no
  `target/`, `node_modules`, local settings); `--max-parallel-items` stays
  global, the items of Workflows in several Workflow worktrees share its
  places; nothing stops two Workflows from sharing an existing directory.
  The **Worktree removal** (milestone 6n, ADR 0041, spec #372): the user asks
  Encordia to remove one of a project's worktrees, with `git worktree
  remove`, from the "Remove worktree" button of the Repository section's
  worktree blocks (never the root's, never an Item worktree's, which are not
  in the section). The `worktree_removal` module of the binary has the pure
  rule `check` (no I/O: running Terminals in or under the worktree, the
  project's Workflows in progress in it, its lock, and, only when nothing
  blocks and `force` is false, the counts of what would be lost) and
  `remove`; `git::Git` gains `worktree_lock` (from `git worktree list
  --porcelain`, run at the root) and `read_unkept_commits` (`git rev-list
  --count HEAD --not --branches --tags --remotes`, detached `HEAD` only); the
  Uncommitted files are counted with the Repository status's read and rule.
  `POST /api/projects/{id}/worktrees/remove` with `{path, force}` writes
  nothing before every check passed, in this order: `404` unknown project or
  `none`; `400` `path` is not one of `project_worktrees` (path equality, as
  `allowed_cwd`; the list's path is the one used, never the request's); `422`
  no `git` on `serve`'s `PATH` or no repository (a bare root is not refused);
  `409` with the JSON `WorktreeRemovalRefusal` (ts-rs, `kind`): `blocked`
  (`terminal`, `workflow` with `running`, `waiting` or `stopped`, `locked`,
  listed in that order, never forced, even with `force`), then `discardable`
  `{uncommitted_files, unkept_commits}` when `force` is false; `500` git's or
  the Archive's message; `204` once removed (only the `409` is JSON). It runs
  `Git::remove_worktree`, or `remove_worktree_with_changes` (`--force`, with
  no prune fallback, unlike `remove_worktree_force`) when `force` is true,
  from the project's root inside `run_blocking`; never `-f -f` (a lock is
  never lifted), never a deleted branch, never a `git worktree prune`. Then
  `worktree::remove_empty_project_dir` removes the project's folder it leaves
  empty under the Session or Workflow worktree root, those two roots only.
  No Archive table or migration, no SSE event, no CLI command (ADR 0024).
  On the web, `removeWorktree` (`lib/api.ts`), the pure rule
  `lib/worktreeRemoval.ts` (messages of the blockers, the "Discard N
  uncommitted files and M commits on no branch" label, shown only for
  `discardable`), `ConfirmDialog` with its optional content (the checkbox) and
  its disableable confirm button, and `ProjectRepository`'s button, which
  opens `RemoveWorktreeDialog`: the first send is never forced, the second
  carries `force: true` once the checkbox is checked, and every answer
  invalidates `projectKeys.detail`, `projectKeys.repository` and
  `projectKeys.startPoints`.
  The Status history (ADR 0019, spec #214, ticket #223) is what the engine
  writes into `workflow_unit_states`: for each step that does not repeat and
  each item (a repeated step has no row of its own), the dated intervals it
  spent `running`, waiting for its gate (`gate`), waiting for the user
  (`user`: an interactive step's Terminal, a Takeover, a Resume back to the
  user), waiting in `Manager::queue` for a place (`queue`) and `stopped`.
  `encordia_core::execution` has the enum `UnitState` and the pure rule
  `unit_state(status, waiting_for)`: `running`, `waiting` (gate or user) and
  `stopped` open that state, `pending`, `done` and `failed` only close the
  open interval. Since milestone 6o (ADR 0048) a unit in its Step terminal
  has one row per switch between `running` (its agent works) and `user` (its
  Agent turn ended), written with the status change of the switch, so the
  `user` cause of the Waiting time no longer counts the agent's work; a
  Workflow from before keeps its single `user` interval, neither
  recomputed nor marked. Each interval is written in the same transaction as the
  status change it records (`StepUpdate::state`, `ResumedUnit::state`,
  `stop_in`): it ends the unit's open interval at the change's time and
  starts the next, and a unit already in the state keeps its interval, so
  Reopen terminal and a `/clear` add no row. `running` starts with a unit's
  start, a Retry, a Resume that runs it again and a refused gate (the gate
  interval is directly followed by a `running` one: only a Refuse does
  that). A Stop, `serve`'s shutdown and the startup stop of Workflows left
  in progress end every open interval but a `stopped` one and open `stopped`
  ones for the `running` and `waiting` units, in the same write as the stop
  (a queued item is only closed). `queue` follows no status change (a queued
  item stays `pending`): the manager writes it on its own
  (`WriterRequest::QueueUnit`, `archive::queue_unit`) once an item of a
  parallel step still waits for a place after the queue was filled, and its
  start closes it; an item that gets its place at once has no `queue`
  interval. A Workflow launched before schema v12 has no row and behaves as
  before (its Waiting time is "not recorded", below).
  The time of a unit (ADR 0019, spec #214, ticket #224) is in `UnitStats`
  next to the Step cost: `elapsed_ms` (the unit's `started_at` to its
  `ended_at`, or to the request's `now` while it has not ended, so a live
  unit's figure is as of the last read; for a repeated step its own window,
  which holds its items'), `active_ms` (the length of the union of the
  activity intervals of every agent of every session of the unit, current and
  earlier, clipped to the window: an interactive step's agent work in its
  Terminal counts; read from `llm_calls` and `tool_calls` with no re-parse by
  `archive::read_session_activity`, through the rule of
  `encordia_core::stats::activity_intervals`) and `waiting: WaitingTime`
  (`{gate_ms, user_ms, queue_ms, stopped_ms, other_ms, not_recorded_ms}`,
  adding up to `elapsed_ms - active_ms`). The pure rule is
  `stats::waiting_time(window, active, states)`: every instant of the window
  that no activity covers gets a cause from the Status history intervals
  (`archive::read_unit_states`) of the unit, or of all the items of a
  repeated step: `gate`, `user`, `queue` or `stopped` when an interval of that
  state covers it (the first of that order when several do), `other` when a
  `running` interval covers it or when none does after the first recorded
  one, `not_recorded` before the first recorded interval. A unit with no
  Status history (a Workflow from before schema v12) is therefore entirely
  `not_recorded`. An open interval lasts to the window's end. Queue time falls
  in the repeated step's window, not in the item's, which starts when the
  item does. The Usage tab (`StepCost`) shows Elapsed, Active and Waiting
  time, with a row for each cause that has some time.
  The Rework cost and the counters (ADR 0019, spec #214, ticket #225) are in
  `UnitStats` next to the time: `rework_cost` (`Cost | null`), `failures`,
  `retries`, `takeovers` (numbers) and `gate_refusals` (`number | null`).
  The Rework cost of a unit is the Step cost of its earlier sessions
  (`replaced_by` retry or resume) plus the cost of the calls of its current
  session that started after the earliest of the end of a refused gate,
  `taken_over_at` and the start of a `resolving` interval of the unit's
  Status history (a Conflict resolution, milestone 6h, ADR 0028; only those
  that came after the current session started:
  a refusal or Takeover of a session a Retry or Resume replaced is in that
  session's cost already); each call counts once, a call with no date is
  never rework, and a unit with nothing redone costs a known 0. Failures
  are the earlier sessions carrying a failure plus 1 when the unit is
  `failed` now, Retries the earlier sessions replaced by `retry`,
  Takeovers 1 when `taken_over_at` is set, Gate refusals the `gate`
  intervals of the unit's Status history that a `running` interval starts
  right at the end of (only a Refuse does gate to running; an approved gate
  followed later by a Retry, or by `resolving`, is not one) and
  `conflict_resolutions` (a number, ADR 0028) the unit's `resolving`
  intervals, `0` for a unit with none and for a Workflow from before they
  existed, never `null`. The `resolving` state is a sixth `UnitState`,
  stored as `resolving` in `workflow_unit_states.state` (no table rebuild):
  its time with no activity goes to the `other` Waiting time exactly as a
  `running` one's, no new cause. A Workflow with no Status history
  (launched before schema v12) has `gate_refusals: null`, and the
  `rework_cost` of a unit whose step has a `gate` is `null` too (a refusal
  left no trace, so that part is unknown), while one with no gate, which no
  refusal could touch, has its known cost. For a repeated step the figures
  are the sums over its items'. The pure rules are
  `encordia_core::stats::dated_call_costs`, `gate_refusals`,
  `resolution_starts`, `conflict_resolutions`,
  `rework_since`, `rework_cost` and `counters`; the Usage tab shows "not
  recorded" for a `null` figure and a "Conflict resolutions" row.
  `UnitStats.cache_rewrites` (milestone 7d, spec #504, ADR 0053, no
  migration): `{count, tokens, cost, by_cause, by_tool}`, computed at read
  time from the unit's sessions' `llm_calls`, `tool_calls` and Status
  history (every session of the unit, current and replaced, subagents
  included; a repeated step's is its items' summed). `cost` is the Rewrite
  cost (a `Cost`, `+?` for a model the Price history does not know),
  `by_cause` always has the four causes `user`, `tool`, `expired`,
  `unknown` in that order (`count`, `tokens`, `cost` each) and `by_tool`
  the tools of the `tool` cause (`tool`, `count`, `tokens`, `cost`). The
  pure rules are `encordia_core::stats::find_cache_rewrites`,
  `cache_rewrites`, `cache_lifetime` and `RewriteStats`; the Archive read is
  `read_session_tool_spans` next to `read_session_agent_calls`. The Usage
  tab's "Cache rewrites" block shows "No Cache rewrite" for a count of 0,
  else the count, the tokens written again, the Rewrite cost, a row per cause
  that happened and, for `tool`, a row per tool, which the web sorts by
  tokens written again, the most first (a tie keeps the API's order).
  `UnitStats.by_agent_kind` (milestone 7d, spec #504, no migration): one
  `AgentKindStats` row per (Agent kind, model), `{kind, model, agents,
  llm_calls, avg_context, cost, share, cache_rewrites}`, "Main agent" first,
  then each Subagent type as the Source writes it (alphabetical), then
  "untyped"; within a kind, models alphabetical. A nested Subagent counts
  under its own type; an agent with calls on two models counts in each
  model's row; `<synthetic>` calls are left out. `avg_context` is the
  average Context size of the sized calls (`null` without one), `cost` a
  `Cost` (`+?` for a model the Price history does not know), `share` the
  row's cost over the unit's Step cost (`null` when either is zero or
  unknown) and `cache_rewrites` the number of Cache rewrites of the row's
  agents on its model. A repeated step's rows are its items' summed. The pure
  rules are `encordia_core::stats::agent_kind_stats`, `merge_agent_kinds`
  and `AgentKind`; the Archive read is `read_session_agent_kinds`. The Usage
  tab's "By Agent kind" table is always shown: a unit with no archived session
  has one Main agent row with no model, zero agents, zero calls, no average
  Context size, a cost of 0, no share and zero Cache rewrites.
  The Workflow page header figures (milestone 7c, spec #214, ticket #231):
  `GET /api/workflows/{id}` carries `stats: WorkflowStats` next to `steps`
  (`{cost, rework_cost, elapsed_ms, active_ms, waiting}`, read from
  `llm_calls`, `tool_calls` and `workflow_unit_states`, no re-parse).
  `cost` is the sum of the Step costs of the steps that started (a `Cost`:
  `unknown` for a Workflow with no call yet) and `rework_cost` the sum of
  their Rework costs, `null` ("not recorded") when a started step with a
  gate belongs to a Workflow with no Status history (launched before schema
  v12; a Workflow whose steps have no gate has its known sum). The time is
  the Workflow's own window, `started_at` to `ended_at`, or to the request's
  `now` while it has not ended (as of the last read): `active_ms` is the
  length of the union of the activity intervals of every session its units
  ran, clipped to the window, and `waiting` (`WaitingTime`) is
  `stats::waiting_time` over all those intervals and the Status history of
  **all** its units, so an instant that several units wait for counts once,
  by the priority gate, user, queue, stopped, then `other`, and the time
  before the first recorded interval (the whole window of a Workflow from
  before schema v12) is `not_recorded`; the causes add up to `elapsed_ms -
  active_ms`. The Workflow page shows them in its header (Step cost with the
  `+?` mark, Rework cost, Elapsed, Active and Waiting time, then the causes
  that have some time; "not recorded" for a `null` Rework cost); it has no
  Stats view and no series, and refetches on `workflow-change` as before.
  The Directory diff of a session (ADR 0030, spec #298, tickets #307 and
  #308) is the
  changes of the whole git working tree its `cwd` is in, as they are now:
  `GET /api/sessions/{source}/{session_id}/diff?base=branch|head` answers
  `200` with a `DirectoryDiff` `{directory, base: {kind: "branch" | "head",
  ref, commit: string | null} | null, available_bases: ("branch" |
  "head")[], branch_unavailable, reason, files, additions, deletions}`
  (`files` are the `FileDiff`s of the Step diff, parsed by the same
  `encordia_core::diff::parse`, paths relative to the working tree's root;
  `directory` is that root, or the session's `cwd` when there is no diff).
  The `cwd` is the one of the session's row in the Archive (no re-parse):
  `base` is a closed enumeration and nothing in the request names a path or
  a ref (`400` for another `base`, `404` for an unknown Source name or a
  session not archived; an unknown query parameter is ignored). Two bases:
  Branch (`base=branch`, the default when `base` is absent) is the
  merge-base of `HEAD` and the Default branch (`origin/HEAD`, else
  `origin/main`, else `origin/master`, `Git::default_branch_ref`, the
  Repository status's rule, as of the last fetch: nothing is fetched)
  compared with the directory's tree, so the commits ahead of the Default
  branch and the Uncommitted files both show (`base` `{kind: "branch",
  ref: "origin/main", commit: <merge-base sha>}`, `ref` the Default
  branch without `refs/remotes/`); Uncommitted (`base=head`) is the diff
  against `HEAD` (`base` `{kind: "head", ref: "HEAD", commit: <sha of
  HEAD>}`, `commit` `null` for an unborn `HEAD`, which has the empty tree),
  the untracked files and edits only. When Branch is available
  `available_bases` is `["branch", "head"]` and `branch_unavailable` is
  `null`, whichever base was asked. When it is not, `available_bases` is
  `["head"]`, `branch_unavailable` gives the reason and both `base=branch`
  and `base=head` answer the Uncommitted diff: `the repository has no
  Default branch`, `HEAD shares no commit with <ref>` (no merge-base) or
  `HEAD has no commit yet` (an unborn `HEAD`). It is
  computed on each read, in `spawn_blocking` (`directory_diff::read`): the
  directory's root (`rev-parse --show-toplevel`), `HEAD`, the Default
  branch and `Git::read_merge_base` (`git merge-base HEAD <ref>`, exit
  `1` meaning no merge-base), the tree
  `Git::read_snapshot_tree` writes (the Step diff's `snapshot_tree`: a
  temporary index outside the repository, untracked files that are not
  ignored included, only objects written), `Git::read_diff` (the Step
  diff's fixed `git diff`) and `Git::read_untracked` (`git ls-files --others
  --exclude-standard -z` at the root, spec #326: the `untracked` paths,
  never quoted, ignored files never listed, whichever base, `[]` when there
  is no diff; the response gains `untracked: string[]`, no new route), never
  stored and never written to the Archive.
  Every command, the merge-base included, runs `git --no-optional-locks`
  under one 5 s budget shared by all of them (`run_read`'s: git and what
  it started are killed at
  expiry). When no diff can be produced the route still answers `200`:
  `base` is `null`, `available_bases` `[]`, `files` `[]` and `reason` one
  of `directory <path> does not exist`, `git was not found on the PATH`,
  `not a git working tree` (outside git, or a bare repository), `git timed
  out after 5 s`, git's own message, or `the session recorded no
  directory`. The user's index, `HEAD`, refs and files are unchanged by a
  read. Same token, `Origin` and `Host` guard as every `/api` route.
  The session page's side panel has two tabs (ticket #309,
  `web/src/lib/sessionPanelTab.ts`, `?tab=details|diff`, an unknown value is
  Details; choosing an agent on the graph goes back to Details): "Details"
  (the agent's detail or the session summary, as before) and "Diff"
  (`DirectoryDiffTab`), for every session whatever its Source or Workflow.
  The tab reads the route above (`fetchDirectoryDiff`, the default base)
  with `useDirectoryDiff`, whose query (`sessionKeys.diff`, its own key root
  `directory-diff`, so the session detail key's prefix never reaches it) is
  enabled only while the tab is displayed: no request is made otherwise.
  Its header gives the directory (the working tree's root), the base (`Against
  <ref> (<7-character sha>)`, `no commit yet` for an unborn `HEAD`) and says
  it holds the changes of the directory now, not only the session's, then
  the tracked files' count and totals and the tracked files, drawn by the
  Step diff's own `DiffFiles` (a file over 400 changed lines starts
  collapsed; binary files, renames, statuses and the plain-text patch as in
  the Step diff tab). Then an "Untracked (N)" section (spec #326), collapsed
  on every opening of the tab (a native `<details>`, nothing remembered),
  its count and its own `+a −d` totals always visible, the files drawn by
  `DiffFiles` with an `untracked` badge each. `splitUntracked`
  (`web/src/lib/untrackedFiles.ts`) does the split: a file is untracked only
  if its status is `added` and its path is in `DirectoryDiff.untracked`, so
  a rename to an untracked path stays tracked and an untracked binary file
  goes to the section and still says "binary"; it gives each group's
  totals, and the header summary counts the tracked group only. A
  response with no diff (`base` null: directory gone, outside git, `git`
  missing, ...) shows its `reason` in place of the files, never an error;
  only a failed request shows "Could not load the diff". The tab is
  controlled and kept current (ticket #310): a switch of the bases the
  response's `available_bases` lists, "Branch" (the default, asked as
  `?base=branch`) and "Uncommitted" (`?base=head`), the selected one pressed
  (`selectedBase`: the one asked for when offered, else the first offered);
  when only Uncommitted is offered the switch has that one button and
  "Branch is not offered: <branch_unavailable>" shows under it. The base
  chosen is state of `useDirectoryDiff`, per session (another session starts
  on Branch), and each base is its own query (`sessionKeys.diff(source, id,
  base)`), the files of the previous base staying on screen while the new one
  loads (`placeholderData`, the same session only). A Refresh button (the
  Step diff's `RefreshButton`, disabled while a read runs, also shown when
  there is no diff) refetches without cancelling a read in flight; the
  window's focus refetches (TanStack Query's own, joining a read in flight);
  and `live.ts` invalidates `sessionKeys.diffs(source, id)` (every base, a
  prefix) for the open session on every event that concerns it, a
  `session-change` naming it, any `terminal-change` or `workflow-change`,
  `resync` and `reconnect`, a change of another session leaving it alone,
  through `invalidateWithoutCancelling` as the Repository status: a read in
  flight is neither cancelled nor doubled, a burst of events costs it and one
  more read after it. Only the query on screen is read (`enabled` is the
  tab's), so no read happens while another tab is displayed. A diff with no
  change says "No changes against <ref> (<7-character sha>)." naming the base
  used (`DiffFiles`' `empty`); when only untracked files changed it says "No
  tracked changes against <ref> (<7-character sha>)." and the Untracked
  section follows, never "No changes" while untracked files exist.
  The Markdown preview (milestone 6k, ADR 0033, spec #338, ticket #342) works
  here as in the Step diff, for the tracked files and for the Untracked
  section (an untracked `.md` is an `added` file): `DirectoryDiffTab` takes a
  `loadBlob` (`fetchSessionBlob`, the session blob route of the tab's session;
  the session page's `SessionGraphView` and the Terminal screen's
  `TerminalDiff`, whose session is the Terminal's current one, each build it)
  and gives it to every `DiffFiles`, so a Preview button shows on the same
  files (`.md`/`.markdown`, status `added`, `modified` or `renamed`, not
  binary) and the modal is the Step diff's. An untracked file whose blob
  cannot be read, or that has no `new_blob`, falls back on its patch like any
  added file; the Refresh, focus and event refetches of the diff leave an open
  modal as it is, even one that drops the file or moves it between the tracked
  files and the Untracked section.
  On the Terminal control screen (`/terminals/{id}`), apart from the diff, the
  header (`TerminalHeader`) carries a `CopyCommand`
  (`command={cdCommand(terminal.cwd)}`, `label="Copy cd command"`) right
  after the directory path and before the state, whatever the state
  (`running` or `exited`, the directory gone or not), on a Step terminal and
  on a launched session's Terminal; for an item of a parallel step
  `terminal.cwd` is its Item worktree (spec #437). Right after the
  `CopyCommand` the header carries an `OpenInVsCode` icon
  (`path={terminal.cwd}`). Both are `shrink-0`, so the truncated path does not
  squash them.
  The Terminal control screen (`/terminals/{id}`) shows the same Directory
  diff beside the terminal: under the session links, its panel has the tabs
  "Step" (only on a Terminal that runs a Workflow step or item, first and
  its default: the link back to the step, the deliverable and "Step done",
  formerly at the top of the panel), "Usage" (the default otherwise: the
  Usage fields and the "Context window" gauge) and "Diff", each with the
  panel's whole height (`TerminalSessionPanel`,
  `web/src/lib/terminalPanelTab.ts`, `?tab=step|usage|diff`, an unknown
  value, or `step` on a plain Terminal, is the default). Diff is the
  Directory diff of the Terminal's current session,
  through the session's route and `useDirectoryDiff` (same switch, Refresh,
  focus and `live.ts` refetch: `openSessionOnScreen` names that session),
  read only while the tab is displayed; "Waiting for session…" while the
  Terminal names no session, and "The diff shows once the session is
  indexed." while the Archive does not hold it yet (the route's `404`).
  On a Step terminal (`terminal.workflow` not null, ADR 0039, spec #364),
  Diff opens on Step: the unit's Step diff (`useStepDiff` on
  `{workflowId: workflow.id, stepId: workflow.step_id, itemId:
  workflow.item_id}`, `DiffTab`, `fetchWorkflowBlob` for the Markdown
  preview), with no wait for a session. `StepTerminalDiff` (mounted by
  `TerminalSessionPanel` with the step link and the Terminal's id) shows a
  three-button switch Step · Branch · Uncommitted (`aria-pressed`) in place
  of the Directory diff's bases switch (`DirectoryDiffTab` with
  `showBases={false}`, `useDirectoryDiff` given its base by the caller);
  Branch and Uncommitted are the Directory diff above, with its waiting
  messages, and a Branch the server does not offer shows Uncommitted
  pressed (`selectedBase`). Only the chosen view is mounted, so only its
  query runs. The choice is `useTerminalDiffChoice(terminalId)`
  (`'step' | DirectoryDiffBase`, state holding the Terminal id it was made
  for): Step by default and for any other id even when React keeps the
  component mounted from one `/terminals/:id` to the next, untouched by a
  change of current session (`/clear`), never in the URL nor the browser's
  storage. `live.ts` follows the Workflow of the Terminal on screen
  (`openWorkflowOnScreen`: the Workflow page's, else the Terminal's step
  link read from `terminalKeys.detail`): a `workflow-change` that names it
  and a `session-change` that names the Terminal's current session
  invalidate its Step diffs, `resync` and the reconnection through
  `workflowKeys.all()`. A Terminal with no step link (a launched session's,
  or a step's session resumed outside its Workflow) keeps what is described
  above: the Directory diff alone, with its bases switch. The session page
  keeps the Directory diff too. Nothing changes on the server or in the
  Archive.
  The two blob routes (milestone 6k, ADR 0033, spec #338, ticket #340) give the
  full content of a file a diff names, for the Markdown preview:
  `GET /api/workflows/{workflow_id}/blobs/{sha}` (read in the Workflow's
  directory, `stored.cwd`; a step and an item share it, an item's worktree
  sharing the object database) and `GET
  /api/sessions/{source}/{session_id}/blobs/{sha}` (read in the `cwd` of the
  session's Archive row, no re-parse; no `cwd` gives the reason `the session
  recorded no directory`). The directory always comes from the Archive and the
  request names a blob id only, never a path or a ref: `sha` is 4 to 64
  hexadecimal characters (`blob::is_blob_id`; 4 is git's shortest
  abbreviation, which a user's `core.abbrev` gives the `index` line), an
  abbreviated id being accepted. `200 BlobContent` `{content: string | null,
  reason: string | null}` (ts-rs `BlobContent`); `400` for an id that is not
  4 to 64 hexadecimal characters, checked first, so before a `404`; `404` for an
  unknown or non-numeric Workflow id, an unknown Source name and a session not
  archived under that Source. A blob that cannot be given is `200` with
  `content: null` and a `reason`, never an error (`blob::read`, `Git::read_blob`,
  in `spawn_blocking`, one 5 s budget shared by its commands, git killed at
  expiry; every command `git --no-optional-locks`): `directory <path> does not
  exist`, `git was not found on the PATH`, `not a git working tree`, git's own
  message (`git cat-file -t <sha>: …`, which says "ambiguous" for an
  ambiguous abbreviated id and names the id for an unknown one), `<sha> is a
  tree, not a blob` (`-t`: commit, tree, tag), `the file is larger than 1 MiB`
  (`-s`, so a larger blob is never read; exactly 1 MiB is given), `the file is
  not UTF-8` and `git timed out after 5 s`. Nothing is written (no index
  refresh, no ref, no object), nothing is stored or cached, no SSE event; the
  same token, `Origin` and `Host` guard as every `/api` route (both are in the
  security tests' route list).
  The Step diff of a unit (ADR 0014, spec #177; a unit is a step that does
  not repeat, or one item) is what it changed in its working directory
  (the Workflow's, or the item's worktree for an item of a parallel step):
  `GET /api/workflows/{id}/steps/{step_id}/diff` and
  `GET /api/workflows/{id}/steps/{step_id}/items/{item_id}/diff` answer `200`
  with a `StepDiff` `{state, reason, files, additions, deletions,
  overlaps}` (`state`: `"live" | "frozen" | "unavailable"`, `reason`: `string
  | null`, set for `unavailable`; `files`: `[{path, old_path, status:
  "added" | "modified" | "deleted" | "renamed", binary, additions,
  deletions, patch}]`, `path` the new path (the old one for a deletion),
  `old_path` set for a rename only, `patch` the hunks from the first `@@`,
  empty for a binary file, a pure rename or a mode change; `additions` and
  `deletions` of the diff are the sums of the files'; `overlaps`:
  `[{step_id, item_id}]`, see below). The state is derived next to the
  route (`api::diff_source`): a stored `diff` is `frozen`; else a recorded
  `diff_unavailable` is `unavailable` with it; else a unit `running` or
  waiting with a `diff_base` is `live`; else `unavailable` with `the step
  has not started yet` (`pending`) or `no diff was recorded for this step`
  (started with no base: a Workflow from before schema v10, never
  recomputed). Frozen is `diff::parse` of the stored text; live is
  computed in the handler, in `spawn_blocking`, off the engine's manager
  thread: `git::Git::snapshot_tree` of the directory now, then
  `git::Git::diff(base, now)`, then `diff::parse`; a live computation that
  fails answers `200` `unavailable` with git's message and writes nothing.
  `404` as for approve (unknown Workflow, step or item, or items not frozen
  yet), `409` `step "<id>" repeats: act on one of its items` on the step
  route of a repeated step (`api::find_unit`); same token, `Origin` and
  `Host` guard as every `/api` route; the routes only read.
  `snapshot_tree` writes the git tree of the directory as it is (uncommitted
  changes and untracked files that are not ignored included) through a
  temporary index outside the repository (`read-tree HEAD`, or an empty
  index for an unborn `HEAD`, `add -A`, `write-tree`, index deleted): only
  objects are written, never the user's index, `HEAD`, refs, stash or
  files. `diff` is one fixed command (`git -c core.quotepath=off diff
  --no-color --no-ext-diff --no-textconv -M --src-prefix=a/ --dst-prefix=b/
  <base> <end>`), whatever the user's git configuration says; its text is
  parsed by the pure `encordia_core::diff::parse` (tolerant: an unknown
  header line never fails the parse). The engine records the Diff base just
  before a unit first starts (its process launched or its Terminal opened;
  for an item of a parallel step, after its worktree is created), in the
  same write as the start, and again only when the unit's work is thrown
  away: `Manager::renew_worktree` (the Resume of a killed parallel item)
  and the Retry of a parallel item (a new worktree). A refused gate, a
  Takeover, Reopen terminal, a Retry or a Resume in the Workflow's
  directory and a `/clear` keep it. The diff is frozen on the manager
  thread, in the same write as the status change, when a unit's process
  exits (to its gate wait, `done` or `failed`, the "invalid items block",
  "no deliverable" and "uncommitted changes" failures included), when
  "Step done" is accepted (a `409` writes nothing and the diff stays live),
  at a Stop and at `serve`'s shutdown (for the units `running` or waiting
  for the user; one waiting for its gate keeps its text), at the startup
  stop of Workflows left in progress (the directory as it is then), and for
  an item of a parallel step before `merge_item` runs, from its worktree,
  so a failed merge still leaves the item's own diff. It is live again on
  the same base, the frozen text and reason cleared in the write of the
  transition, on a refused gate, a Takeover, a Retry in the Workflow's
  directory and a Resume that puts the unit back to `running` or waiting
  for the user; Approve keeps the frozen text, and so does a Resume back to
  a gate wait. The diff only observes: no repository, `git` missing from
  the `PATH`, a directory that is not a work tree, an unborn or corrupt
  repository, a base pruned by `git gc` never fail, refuse or delay a unit,
  a launch, a Retry or a Resume, and add no `409` or `422`: the reason is
  logged at `warn` and recorded in `diff_unavailable` (a base that cannot
  be written leaves the unit without a base and without a freeze). The
  diff is net per unit across its sessions. `overlaps` comes from the pure
  `execution::diff_overlaps`: the other started units of the Workflow, in
  the template's order then run order, whose window `[started_at,
  ended_at or now]` meets the unit's, when neither is an item of a parallel
  step (those work in separate directories); it never misses a real
  overlap and may report one that did not happen, as windows include gate
  waits. The Diff tab of the step and item panels, and of a Step terminal
  (ADR 0039), shows all this.
  The Preview button (milestone 6k, ADR 0033, spec #338, tickets #339 to
  #341): `FileDiff.new_blob` is the id of the file's new blob, read by
  `diff::parse` from the `index <old>..<new>` line (`null` for a deleted
  file and without an `index` line). `DiffFiles` takes an optional
  `loadBlob`; with it, a file that `canPreview` (`web/src/lib/markdownPreview.ts`:
  `.md` or `.markdown`, whatever the case, never `.mdx`; status `added`,
  `modified` or `renamed`; not binary; a `modified` or `renamed` one with a
  `new_blob`, so a pure rename or a mode-only change has none) shows a
  "Preview" button in its summary row, between its path and its `+a −d`
  totals. A click opens
  `MarkdownPreviewDialog`, a large modal titled by the file's path whose
  Close button and title stay in place while the rendering scrolls, and
  which reads `new_blob` through `loadBlob` when it opens (the Workflow's
  blob route here, `fetchWorkflowBlob`); the file and `loadBlob` are those of
  the click, held for the whole tab (`web/src/lib/useMarkdownPreview.ts`), not
  in the file's block, so a refresh of the diff changes nothing in an open
  modal, even one that drops the file or makes the diff unavailable. When
  the blob cannot be given (a `reason`, a failed request, no `new_blob`) an
  added file shows the content rebuilt from its patch (`addedFileText`, the
  `+` lines) and any other file the reason, never an error. Nothing is
  stored: the preview is the file as the diff names it, not the directory's
  file now.
  The deliverable of a step or an item (ADR 0012, spec #151) is the
  content of the last Marked reply of its current session's main agent: a
  Reply holding a line `<deliverable>` then a line `</deliverable>` (exact
  lowercase, each alone on its line, surrounding spaces ignored; within a
  Reply the first opening line and the last closing line after it delimit
  the content, kept as written without the tags and the blank lines at its
  start and end; an unclosed or blank one is no Marked reply). Unmarked
  Replies after it do not overwrite it and there is no fallback on the
  last Reply. The rule is one pure function, `execution::deliverable`, used
  by the engine and the API; the Archive stores the content without the
  tags (no migration, stored deliverables stay as they are).
  `execution::build_prompt` announces it in every prompt: "Give this
  session's deliverable in one reply, between a line `<deliverable>` and a
  line `</deliverable>`; the last reply holding one is handed to the steps
  that come next." (an interactive step's adds "when the user ends this
  step"), right after the Inlined skills; the step's `deliverable`
  description comes later, after the step's `prompt`.
  Order of the prompt (milestone 6p, spec #497, ADR 0052, which amends the
  order of ADR 0011 and 0012): what several sessions share first, then what
  varies (no prompt cache gain was measured on OpenCode or Claude Code: ADR 0052).
  (1) Each skill of the step, in Template order, as an **Inlined skill**: a
  line ``# Skill `<path>` `` (path of its `SKILL.md` from the repository
  root), a blank line, the text of the `SKILL.md` without its YAML front
  matter (a first line exactly `---` up to the next line exactly `---`; a
  text not starting with `---`, or with no closing `---`, is kept whole),
  trimmed of blank lines at both ends, skills separated by a blank line;
  annex files stay paths. (2) When the step has a skill, a `# Step` line
  (none for a step with no skill). (3) The fixed deliverable note.
  (4) The step's `prompt` with its placeholders replaced, its `deliverable`
  description, the items format and "The items block goes inside the
  deliverable." for an upstream step, `## Input`, `## Deliverables of
  previous steps`, the worktree instruction, `## Item <id>` last.
  `PromptContext` carries each skill as a value (path and raw text). The
  texts are read from the project's root, where the paths are resolved, every
  time a prompt is built (`unit_prompt`: first run, each item, Retry, Resume
  that runs the step again, an interactive step's Terminal), so a skill
  edited during a Workflow is taken as it is then. A read that fails there
  fails the unit at once with the reason ``skill <name>: cannot read <path>:
  <error>``; the user fixes the file and retries. Launch, Retry, Resume and
  the Takeover of a reloaded Workflow read the skills too and answer `422`
  naming the step, the skill and the read error (a missing skill keeps its
  "not found" message). The Trigger's `agent_prompt` keeps its own path
  lines. No Archive, API, SSE or ts-rs change.
  A step's input (deprecated since milestone 6i, ADR 0031: a new template
  declares Workflow inputs, below) reaches the prompt `execution::build_prompt` builds
  (ADR 0011, spec #141): every `{{input}}` of the step's own `prompt` is
  replaced by the frozen text (`workflow::placeholders` defines the
  placeholder once, for the validation and the substitution) and nothing is
  added; a `prompt` with no `{{input}}` gets the text in an `## Input`
  section, the first `##` section, after the step's `prompt`, the
  `deliverable` description and the items format and before
  `## Deliverables of previous steps` and `## Item <id>`.
  Any other `{{name}}` stays as written, unless it names a Workflow input
  (below), and nothing else is substituted
  (not a deliverable, an item's prompt or the text itself). The text is in
  every prompt Encordia builds for the step: its first run, each item's
  session, a Retry, a Resume that runs a killed step again and the Terminal
  an interactive step opens on its prompt (after a `serve` restart too); a
  refused gate, Reopen terminal and Take over send no prompt.
  Workflow inputs reach the same prompts (milestone 6i, ADR 0031, spec #314,
  tickets #319 and #321): `execution::build_prompt` takes the frozen texts (id
  to text) and makes one pass over the step's own `prompt` with
  `workflow::placeholders`: each `{{input}}` gets the Step input, each
  `{{<id>}}` the text of that Workflow input, and an inserted text is never
  read again, so a text that holds `{{branch}}` or `{{input}}` reaches the
  agent as typed. A Workflow input adds no section (no fallback: the `## Input`
  section still depends on `{{input}}` alone). A placeholder that names no text
  at build time (only a template frozen before 6i can hold one) stays as
  written. The substitution is in step `prompt`s only, never `deliverable`,
  the items' prompts or the skills. The texts are in the same prompts as the
  Step input: first run, each item, Retry, a Resume that runs a unit again and
  an interactive step's Terminal opened on its prompt, after a `serve`
  restart too.
  Every `/api` route needs the access token (`encordia_token` cookie or
  `Authorization: Bearer`): `401` without it, `403` for a foreign
  `Origin`/`Host`. It prints
  `listening on http://127.0.0.1:<port>/?token=<token>`: open that link once.
- `cargo run -- template check [--project <dir>] [<file>]`: validate
  workflow Templates (`.encordia/workflows/<name>.yaml`) and print every
  error with its line. Without `<file>`, every template of the repository
  (`--project <dir>`, else the nearest ancestor of the current directory
  holding `.git`, a worktree's root included; skills are read from
  `.agents/skills/` and `.claude/skills/` there); with `<file>`, only that
  file (its stem is its name). Exit status: non-zero when any template is
  invalid, when `<file>` does not exist or when no template is found.
  A step may list a Shared skill as `<alias>/<skill>` in `skills`
  (milestone 15a, ticket #654): `template check` accepts it when the skill
  is in the Include cache for that alias, and reports an unknown alias, an
  unknown skill, or (when the Include is not fetched) that the skill cannot
  be checked because the Include is not fetched. It reads the cache only.
  `template check` also validates `.encordia/includes.yaml` (milestone 15a,
  spec #651, ADR 0065) when it exists, or when it is given as `<file>`
  (file name `includes.yaml`): `version: 1`, `includes` a list of `name`
  (alias, id rule, unique), `repository`, `ref` (strings, not empty),
  optional `templates` and `triggers` (lists of file names without
  extension, id rule). Unknown keys are errors; a template or trigger name
  already taken by the project or by an earlier Include is an error at the
  line of the name. Output: an `includes (<path>)` block, `ok (N includes)`
  or one `line <n>: <message>` per error, after the template and trigger
  blocks. Pinned by the `fixtures/includes/` snapshot.
  Include cache (milestone 15a, ADR 0066 and 0067): `GET
  /api/projects/{id}/includes` gives `{includes: [{name, repository, ref,
  state: "fetched" | "not_fetched", commit, error}], errors}` (`errors` are
  those of an invalid `includes.yaml`, then no Include; `[]` for none; `404`
  for an unknown project or `none`), read from the cache only, never
  fetching. `POST /api/projects/{id}/includes/fetch` fetches every Include
  (all branches and tags, the user's git credentials,
  `GIT_TERMINAL_PROMPT=0`, 60 s each) and answers the same body, each failing
  Include carrying git's first stderr line in `error` without hiding the
  others. The project page shows the Includes (alias, repository, ref, short
  commit or "not fetched") with a "Fetch includes" button; the cache is under
  `<data dir>/encordia/includes/<hash of the URL>/`.
  Included templates (milestone 15b, spec #651, ticket #656): the templates an
  Include's `templates` list selects appear in `GET
  /api/projects/{id}/templates` (and its detail route) under their own name,
  read from the cached extraction and validated against the skills of their
  Shared repository only. Each `TemplateRow` has an `origin`: `{kind:
  "local"}`, `{kind: "included", include, commit}` or `{kind: "not_fetched",
  include}` (an invalid row with one error). A selected name the Shared
  repository does not have is an invalid row, and a `template check` error at
  the line of the name in the `includes` block; an Include with selected
  templates that is not in the cache gives a note under `ok` (`not fetched,
  its templates are not checked`) and does not fail `check`. Without
  `<file>`, `template check` also prints one block per Included template of a
  fetched Include, after the local templates, headed `<name> (<alias> @ <short
  commit>)`: it is validated as the list validates it (the skills of its
  Shared repository only), counted in `N template(s) checked, M invalid`, and
  an invalid one makes the exit status non-zero (a missing name is left to the
  `includes` block). The Shared repository's own `includes.yaml` is ignored. The
  web list shows the origin next to the description.
  A `gate: true` on an `interactive` step is an error on the `gate` line:
  ending an interactive step approves it (ADR 0009), so it has no gate.
  `source: opencode` is a valid step Source (milestone 9c, spec #270, ticket
  #273; `unknown source` lists `claude-code, omp, opencode`) with three rules
  checked by `check` and `check_frozen`, so by `template check`, the template
  routes and the launch's `422`: its `model` is `provider/model` (a non-empty
  provider, a `/`, a non-empty model that may hold more `/`, no `#` anywhere,
  else an error on the `model` line), an autonomous step takes `permissions:
  default|all` (`edits` is an error on the `permissions` line naming both) and
  an interactive one `default` only (one error, also for `edits`); `effort`
  stays required. `source: copilot` is a valid step Source too (milestone 12c,
  spec #535, ADR 0057; `unknown source` lists `claude-code, omp, opencode,
  copilot`): its `model` is any non-empty text (`auto` included, no provider
  format; an empty one is an error on the `model` line, the only rule specific
  to Copilot CLI), `effort` stays required with its five values, and the three
  `permissions` are accepted for an autonomous and an interactive step. A
  launch whose Template has a Copilot CLI step is refused with `422` when
  `serve` does not index Copilot CLI (`--source`), with the message shape of the
  other Sources (`Copilot CLI (steps a, b)`). The web names the
  Source with `sourceLabel` in the step panel and on the nodes of both graphs.
  A step may state `deliverable_format` (milestone 6, ADR 0059, spec #440),
  a non-empty text that must compile as a regular expression (`regex` crate,
  an error on the key's line: `step "<id>": "deliverable_format" is not a valid
  regular expression: <reason>`); it is kept in `Step.deliverable_format`
  (`string | null`, also in the frozen template and the ts-rs binding).
  `Step::check_deliverable_format` matches it against the whole deliverable
  (`^` anchors the start, so `^Statut : OK` checks the first line). It is
  checked once a deliverable is read: an autonomous step, or the item of a
  repeated step, fails with `deliverable does not match deliverable_format
  "<regular expression>": starts with "<first 80 characters>"` before its gate and before
  the `items` block is checked, the deliverable kept on the failed step (shown,
  not handed on; `fail_with`) as for an invalid `items` block (Retry and Take
  over apply, no automatic resume); "Step done" answers `409` with the same message
  (`DoneOutcome::FormatMismatch`) and the step stays `waiting`. One Deliverable format per
  step, applied to every item's deliverable. A step without the key is never
  checked, and no shipped template or skill uses it yet.
  `cargo test` checks every template of this repository's
  `.encordia/workflows/` (`feature-spec.yaml`, `feature-impl.yaml`,
  `bugfix.yaml`).
  `template check` also validates Triggers (milestone 10, ADR 0044, spec #387,
  ticket #390): without `<file>` it checks every template, then every
  `.encordia/triggers/<name>.yaml` (directly in that directory, `.yaml` only)
  under a `trigger <name>:` heading, with `ok (<kind>, launches <template>)` or
  one `line <n>: <message>` per error, then a `<n> trigger(s) checked, <m>
  invalid` line (printed only when there are triggers; a repository with
  triggers and no template is no longer "no template found"); with `<file>`,
  the file is a trigger when it has a top-level `when` key and a template
  otherwise, and the repository's templates and other triggers are still read.
  The exit status is non-zero when any template or trigger is invalid. The
  rules are pure, in `encordia_core::trigger` (`check(name, text, templates,
  edges)`, `TemplateFacts`, `Edge`): `version: 1`, the top-level keys
  `version`, `description`, `when`, `template`, `name`, `inputs` and no others,
  exactly one kind under `when` (`cron`, `workflow_end` and `command` are
  available: `agent` is refused with the list of available kinds, and a
  refused kind's `values` still follow the id rule), the launched template
  valid, of the same repository and with no Step input, every one of its
  Workflow input ids given as a string and none unknown, markers in `name` and
  the inputs (`{{key}}`, `{{subject}}`, `{{workflow-id}}`, `{{workflow-name}}`,
  `{{workflow-status}}`, and `{{deliverable-<step>}}` naming a step of the
  watched template; a `cron` trigger has `{{scheduled-at}}` only, a `command`
  one `{{stdout}}` and `{{exit-code}}`), `status`
  (`[done]` by default, `done` and `failed`, never
  `cancelled`, no repeat, not empty) and the cycle rule between `workflow_end`
  triggers (X to X included, file name order, error on the `workflow_end`
  line). The module also holds the pure `sanitize_name`, `cap_value` (64 KiB),
  `substitute` (one pass) and `parse_duration`.
  The `command` kind (milestone 10b, ADR 0045, ticket #400, edge mode):
  `when: {command: {run: [program, arg...], every?, timeout?, mode?, on}}`,
  `run` a non-empty list of strings (argv, never a shell), `every` optional
  (milestone 10d, ADR 0049: left out, the trigger is manual only; present it
  is a duration of 1 min at least, and `agent` has the same rule), `timeout` 1 s to 10 min (60 s by default), `mode: edge` (the default)
  with `on: failure | success` required, or `mode: structured` with `values:
  [...]` (ticket #401, below). `serve` (`command_check.rs`, a thread per check, reported to the
  trigger manager, `Manager::command_tick` and `command_done`) runs the command
  in the project root with `serve`'s environment, stdin closed and its own
  process group, stdout and stderr read up to 64 KiB each, the program looked
  up on `serve`'s `PATH` or relative to the root when it holds a `/`; past
  `timeout`, and when the trigger is disarmed or armed again, the pause is on
  or `serve` stops, the process group gets `SIGTERM` then `SIGKILL` after 3 s.
  The first check starts at once after the Arming, then every `every` since
  the last one started on the manager's `Clock`; a check due while the
  previous one runs is skipped, a trigger that needs review or is paused runs
  none. Edge mode (`encordia_core::trigger::edge_occurrence`) fires once on
  the transition into `on`, or on the first result after the Arming that
  matches; the last result is kept with the Arming (`SetTriggerEdgeResult`,
  not kept when the launch was refused); key `exit:<n>@<check date, RFC 3339>`,
  no Subject. A missing program or a timeout is a Trigger check failure
  (`RecordTriggerCheckFailure`, on the trigger page, the trigger stays armed).
  A script of the repository named in `run` (the program when it holds a `/`,
  any other word naming a file inside the repository) is an Arming text of
  role `script`.
  Structured mode (ticket #401, ADR 0045): `mode: structured` and `values:
  [<id>, ...]` (required, `[]` for none; the id rule, never `key` or
  `subject`, no repeat) in place of `on` (an `on` is an error on its line); the
  markers of the name and the inputs are `{{key}}`, `{{subject}}` and the
  declared values (no `{{stdout}}` nor `{{exit-code}}`). The command prints one
  JSON line `{"key", "subject"?, "values"}` per Occurrence: the pure
  `encordia_core::trigger::parse_structured(output, cut, declared)` reads a
  `StructuredOutput {occurrences, problems}`. `key` is a non-empty one-line
  string, `subject` an optional (or `null`) non-empty one-line string, `values`
  an object with a string for each declared value (an undeclared one is
  ignored); blank lines are ignored; a bad line is a `StructuredProblem {line,
  reason}` with its line number (blank lines counted) and the other lines still
  count; `cut` (`CommandOutput::stdout_cut`: the command printed more than 64
  KiB, the rest dropped) adds a problem after the last line.
  `StructuredOutput::failure` is the one Trigger check failure of a check (the
  first problem, `(and n more bad lines)`). A non-zero exit is a failure
  `exited with code <n>: <stderr's last line>` and the output is not read.
  The Occurrences of the good lines go through `firing::unconsumed` and
  `firing::decide` as for any kind, so one Workflow is launched per Subject
  and a Subject's pending keys are all consumed by its launch.
  The `agent` kind (milestone 10c, ADR 0046, ticket #402):
  `when: {agent: {every, source, model, effort, permissions?, skills?, values,
  prompt}}`, `every` 1 min at least, **no `timeout`** (a check runs until its
  process exits; stopping `serve`, the pause and disarming kill its process
  group, `SIGTERM` then `SIGKILL`), `values` required (`[]` for none, the id
  rule), `permissions` `default` and `skills` `[]` when absent. `source`,
  `model`, `effort` and `permissions` follow the rules of a step with the
  same errors (`workflow::opencode_model_problem` and
  `opencode_permissions_problem` are shared; the session is autonomous, so
  OpenCode takes no `edits`), each `skills` name must be in
  `.agents/skills/` or `.claude/skills/` and be listed once
  (`trigger::check` gets the repository's skill names as a fifth argument).
  The markers of the name and the inputs are `{{key}}`, `{{subject}}` and the
  declared values. The pure `Trigger::agent_step()` is the session as a
  `Step` (id `trigger-check`, never interactive, no gate), so the argument
  builders of `workflows/args.rs` serve it; `Trigger::agent_prompt(skill_paths)`
  is the prompt of `execution::build_prompt` (the file's `prompt`, a line per
  skill, the deliverable instruction), then
  `trigger::occurrences_format_instruction(declared)` (next to
  `ITEMS_FORMAT_INSTRUCTION`, its example is a block `parse_occurrences`
  accepts), `The occurrences block goes inside the deliverable.` and the
  declared values; the consumed keys are never part of it. The binary's
  `agent_check.rs` runs it (`AgentSpec`, `agent_check::run`): in the project
  root, a session id Encordia chose for Claude Code and OpenCode (oh-my-pi
  names its own on its first line), OpenCode's prompt on stdin and its Model
  variant fallback (ADR 0027), the Source's program and delays those of the
  Workflow engine (`Workflows::config()`); when the process exits the Source
  is indexed and `workflows::read_deliverable` reads the last Marked reply of
  the main agent, whose one `occurrences` fenced block
  (`trigger::parse_occurrences(deliverable, declared)`, built on
  `workflow::fenced_block`, the reader of the items block) is read with the
  line rules of a structured command, an empty block meaning no Occurrence.
  A non-zero exit (`exit code <n>`, or the last error line of OpenCode, or the last stderr line of Copilot CLI), no Marked
  reply, no block, several blocks, a Source this `serve` does not index and a
  bad line are Trigger check failures; the good lines still count. The manager
  (`Manager::check_tick`, `check_done`, `found_done`) runs command and agent
  checks alike: same `every`, overlap and kill rules, and an agent has a
  Baseline check. The `SKILL.md` of its skills are Arming texts of role
  `skill`, and the other text files of their directories of role `skill-file`
  (ADR 0060). Each check's session is an agent check session (ticket #403, ADR
  0046): `agent_check::run` sends `WriterRequest::RecordTriggerCheckSession`
  (`AgentSpec` carries the trigger's `project_id` and `name`) before the
  process starts for Claude Code and OpenCode, whose id Encordia chose, and as
  soon as oh-my-pi's first line names it, so the session is never archived
  without its link; a link that cannot be written is a Trigger check failure.
  The session is in no `workflow_sessions` row, so it is counted out of
  workflow by the project's Stats (`cost_points` with `in_workflow: false`)
  and the Home's Activity (`observed`), makes no Workflow and is in no
  Workflows list, no Home block and no template series. `SessionRow` and
  `SessionDetail` gain `trigger_check: {project_id, name} | null`
  (`SessionTriggerCheck`, read by `archive::session_trigger_check` from
  `trigger_check_sessions`, whether or not the session is archived), and
  `TriggerDetail` gains `check_sessions` (`TriggerCheckSession {source,
  session_id, at, cost}`, newest first) and `check_cost` (the sum of their
  costs by the core's `CostSum`, Recorded before Estimated and the `+?`
  count, ADR 0002 and 0017; `null` for a trigger that is no agent, read at
  each detail request by `read_check_sessions` from `llm_calls`, with the
  server's Price history). The web: the `TriggerCheckBadge` ("trigger check",
  a link to `triggerPath`) in `SessionTable` and on the session page, and an
  "Agent checks" section of the trigger page (the total with `CostText`, and
  the sessions linked to their page) for a trigger whose `check_cost` is not
  `null`.
  `Trigger::has_baseline_check()` (a structured command or an agent) says
  that arming runs a **Baseline check**: the Arming has `baseline_pending`
  unless the arm request has `include_current: true`, the arm route answers as
  soon as it is recorded, and each check of that Arming consumes its keys with
  no Firing (`ConsumeTriggerKeys`, which also drops those keys from the pending
  Occurrences) and launches nothing, whatever the manager's other events
  (`Manager::check` returns first while `baseline_pending`, so even the
  Occurrences an earlier Arming left pending wait). The first check with no
  failure (exit 0, no bad line) sets `ends_baseline`; a failed one, or one with
  a bad line (its good keys are still consumed), keeps it pending and the next
  check consumes again. The `trigger-change` the end of the Baseline check
  announces lets the manager look at the pending Occurrences. An edge command,
  `cron` and `workflow_end` have no Baseline check (`baseline_pending` is
  never set for them).
  Archive schema v19 (milestone 10, spec #387, ticket #389, ADRs 0042 and
  0043; one migration from v18 in one transaction, every row kept) holds the
  user data of Triggers, which indexing and `rebuild_derived` never read,
  rebuild or delete. A trigger is identified by (`project_id`, `name`).
  Included triggers (milestone 15c, ticket #658, ADR 0068): the `triggers` list
  of an Include brings Triggers read in the Include cache (never fetched), listed
  with the project's own and checked by `template check` (`trigger <name>:`
  block) against the templates that Include selects only (a selected trigger
  the Shared repository does not have is also an error at the line of its
  name in the `includes` block); a local Trigger may
  also name a selected Included template. The texts of such a Trigger (the
  Trigger, the template, the skill directories, the `script` of a command
  Trigger) have the path `<alias>/<path in the Shared repository>`. A local
  Trigger of a local template that lists Shared skills `<alias>/<skill>`
  freezes the cached commit of each such Include (`uses` left out) and arms
  the texts of all the template's skills, local ones and Shared ones (path
  `<alias>/…`); an Include of those that is not fetched makes the Trigger
  invalid ("the Include … is not fetched"), and its launches never resolve a
  ref. Arming
  freezes the Include commit (Archive schema v24: nullable text
  `trigger_armings.includes`, JSON alias → `{repository, ref, commit}` plus
  `"uses"`, a list of `"template"` (the template comes from that Include) and
  `"trigger"` (the Trigger is an Included trigger), left out when empty;
  `NULL` for a Trigger with no Include and every migrated Arming; user
  data `rebuild_derived` never rebuilds). Checks and launches use the armed
  commit and never fetch: a `run` program with a `/` of an Included trigger
  resolves in the extraction of the armed commit while the process runs at the
  project root, an Included agent trigger reads its skills there, and a launch
  freezes the armed commits as they are. A new cached commit that changes an
  armed text gives `needs_review`; a vanished Include or name gives `removed`.
  New tables: `trigger_armings` (the current Arming only: kind, `armed_at`,
  the local choice as `place_cwd` or `place_from`, `baseline_pending`, the
  edge mode's `edge_result`, `last_refusal`, `removed`), `trigger_texts` (the
  accepted texts in order: role, path, text), `trigger_consumed_keys` (kept
  forever, with the Firing that consumed them, NULL for a Baseline check),
  `trigger_pending`, `trigger_firings` (outcome `launched | deferred |
  refused`, reason, Workflow id, `lapsed`, consumed keys),
  `trigger_check_failures`, `trigger_missed` (the Workflow ends a trigger
  did not fire for, once per Workflow, with the cause and the date; added
  to v19 by ticket #397), `trigger_pause` (one row means paused, with its
  `since`) and `trigger_check_sessions` (the link from an agent check's
  session to its trigger, 10c); `workflows` gains the nullable `firing_id`
  (NULL for every migrated row and every Run box launch). The module
  `trigger_store` holds the types and the reads and writes; every write goes
  through the writer thread's `WriterRequest::ArmTrigger`, `DisarmTrigger`
  (drops the texts and the pending Occurrences, keeps keys and Firings;
  `removed` keeps the flagged row), `RecordFiring` (the Firing, its consumed
  keys and its pending changes in one transaction; a refusal becomes the
  last refusal, a launch forgets it), `ConsumeTriggerKeys` (a Baseline
  check's keys, `ends_baseline`), `UpdateTriggerPending`,
  `RecordTriggerCheckFailure`, `SetTriggerEdgeResult`, `RecordTriggerMissed`
  (once per Workflow: a retried one keeps its first record), `SetTriggerPause`
  and `RecordTriggerCheckSession`. `ArmTrigger` and `DisarmTrigger` are sent by
  the Arming routes below; `CreateWorkflow` carries an optional `firing` (a
  `NewFiring`) that the trigger manager's launches fill: the Workflow, its
  `launched` Firing (with the Workflow's id), its consumed keys and its
  pending drops are one transaction (`archive::create_triggered_workflow`)
  and `workflows.firing_id` links the Workflow to the Firing.
  Arming (milestone 10, ADR 0042, spec #387, ticket #392) is per machine and
  from the web only; a Trigger does nothing until armed. The routes (token,
  `Origin` and `Host` guard as every `/api` route, all four in the security
  tests' route list; `api/triggers.rs`; the files are read at each request,
  the name only compared to the listed names, never joined to a path):
  `GET /api/projects/{id}/triggers` gives `TriggerRow[]` in name order
  (`{name, description, kind, template, state, errors, latest_failure}`: the
  `*.yaml` files of `.encordia/triggers/`, invalid ones with their errors,
  `kind` and `template` read from the file even then, plus every trigger that
  has an Arming and no file, `removed`, and every one that has only history
  (a Firing, consumed key, check failure, missed end or check session) and
  neither file nor Arming, also `removed`:
  `trigger_store::read_names_with_history`); `GET .../triggers/{name}` gives
  `TriggerDetail` (the row's fields flattened, `texts`, `fingerprint`,
  `armed_at`, `place`, `missed`, and, for its page (ticket #398), `firings`
  (`Firing {id, at, key, subject, values, outcome: launched | deferred |
  refused, reason, workflow_id, lapsed}`, newest first), `pending`
  (`PendingOccurrence {key, subject, values, found_at}`, in the order found)
  and `failures` (`{at, reason}`, newest first)). `texts` lists the trigger file, the launched template
  and the `SKILL.md` of each skill of its steps, once each, each followed by
  the other text files of that skill's directory, recursively, in path order
  (role `skill-file`, ADR 0060; a file that is not UTF-8 text or that resolves
  outside the repository is left out, a changed, added or removed one makes
  the trigger `needs_review`), then the armed
  texts that are no longer there, each as `TriggerText {role, path, current,
  armed, diff}`: `diff` is `encordia_core::diff::line_diff(path, armed,
  current)` (a missing text is `None`) in the `FileDiff` shape (unified patch,
  3 lines of context, a first Arming shows every file `added`, a text gone is
  `deleted`) or `null` when equal. Past 100 KB of texts in total (counted in
  order, each text weighing its current text, its armed text and its diff
  patch; a `skill-file` that would push the total past it does not count and
  the next ones are judged the same way, the texts of other roles are always
  sent in full and count), each such `skill-file` text is only referred to
  (`content_omitted: true`, `current` and `armed` `null`, `diff` kept with its
  status and line counts but an empty `patch`, `null` when the text did not
  change) in the detail and in the `arm` answer;
  `GET .../triggers/{name}/text?path=<path>` answers the whole `TriggerText`
  of one listed path (`404` for any other, the path is never joined to a file
  path).
  The arming dialog lists a referred-to file by its path and its status
  (added, changed, removed or unchanged) with a "Load content" button that
  calls that route and then shows its content diff. `fingerprint` still covers
  the full content.
  `fingerprint` is `encordia_core::arming::fingerprint` of the current
  texts: FNV-1a 64 as 16 hexadecimal digits over (role, path, text) in order,
  each field ended by byte `0xff`. `place` is `{"cwd": path}`, `{"new_worktree":
  {"from": ref}}` or `null`. `TriggerState` (`unarmed | armed | needs_review |
  invalid | removed`) is the pure `arming::trigger_state`: any difference
  between the armed texts and the current ones, a skill added or removed
  included, is `needs_review`; an armed trigger whose file has errors is
  `invalid` and, once fixed, `armed` only if the texts are exactly the armed
  ones, else `needs_review`; a trigger never armed or disarmed is `unarmed`,
  `invalid` when its file has errors; a file that is gone is `removed`, and
  one written again under that name is a new `unarmed` trigger. A trigger
  whose file vanished is disarmed by the listing or detail that sees it
  (`DisarmTrigger{removed: true}`: texts and pending dropped, the flagged row,
  keys and Firings kept), unless the project's root cannot be read at all
  (then the listing shows them `removed` and writes nothing). A trigger
  disarmed while its file exists has no row left: if the file is deleted
  later it is listed and readable as `removed` from its history alone (no
  write, no Last check, no next due time, not armable, no Manual check); one
  written again under that name is `unarmed`, its history kept.
  `latest_failure` is the newest Trigger check failure (`{at, reason}`).
  `POST .../triggers/{name}/arm` `{fingerprint, cwd | new_worktree: {from},
  include_current?}` answers `200 TriggerDetail`, in this order: `404`
  (unknown project, `none`, a name with no file); `422` for an invalid file
  (its errors, one per line; a `SKILL.md` that is there and cannot be read is
  one), a body with both places or neither, a `cwd` that is not the project's
  root or one of its worktrees (the Run box's `400`, here `422`) or is gone,
  and, for `new_worktree`, a `from` that is none of the Start points, a
  project with no git working tree or `git` missing; then `409` when the
  Start point is not clean (`workflow_worktree::check_start`, which `create`
  also calls), then `409` when the fingerprint is not that of the files now
  (nothing is armed): every `422` comes before any `409`. No Workflow
  worktree is made: each launch makes its own. Re-arming replaces the armed
  version and keeps keys, Firings and pending Occurrences.
  `include_current` only matters for a structured command or an agent
  (`Trigger::has_baseline_check`): without it
  such an Arming has a pending Baseline check (above), for any other trigger
  it is ignored. `TriggerRow` has `baseline_check` (whether arming runs a
  Baseline check; `false` for an invalid or gone file) for the dialog.
  Manual check (milestone 10d, spec #449, ADR 0049): `POST
  /api/projects/{id}/triggers/{name}/check`, no body, the same token, `Origin`
  and `Host` guard as every `/api` route (in the security tests' route list,
  now 45), asks the trigger manager (`Triggers` handle in `AppState`, request
  with a reply channel) for a Trigger check now. `404` for an unknown project
  or a name with no file and no Arming; `422` for an invalid file or a
  `workflow_end` trigger; `409` for a trigger not armed, needing review,
  removed, with the Trigger pause on or already checking (also the manager's
  own refusal, replied once the check is decided: before any work for
  `cron`, once the check started for `command` and `agent`); `202` with an
  empty body once the manager accepted, the result coming through `trigger-change`. `cron`: one
  Occurrence at once, key `manual:<RFC 3339>` (`trigger::cron_manual_occurrence`),
  no Subject, `scheduled-at` of the click, the Firing decision of a due time
  (a deferred one lapses), the Next due time unchanged. `command` and `agent`:
  the usual runner, Occurrences, Firing decision and consumed keys, the start
  becoming the base of `every`, and the pending Baseline check made when there
  is one. `TriggerRow` has `manual_only` (a valid `command` or `agent` with no
  `every`: no Next due time, no Baseline check, so `baseline_check` is `false`)
  and `manual_check` (`null` for `workflow_end`, else `{available, reason}`
  with `reason` `null` exactly when available, else `not_armed`,
  `needs_review`, `invalid`, `removed`, `paused` or `checking`: the same state
  as the route). `LastCheck.manual` and `Firing.manual` say a Manual check made
  them (a Firing made later from pending Occurrences keeps it). Archive schema
  v21 (one migration from v20 in one transaction, every row kept): nullable
  `last_check_manual` on `trigger_armings` (cleared by Arming) and `manual` on
  `trigger_firings`, `NULL` read as `false`, user data `rebuild_derived` never
  rebuilds. In the web, `CheckNowButton` ("Check now", greyed with the reason
  as its tooltip and accessible label, "starts a paid agent session" for an
  `agent`; a `409`/`422` shows inline, a `202` waits for `trigger-change`) is
  on the row and in the header of the trigger's page, "Manual only" replaces
  the Next due time line, " · by hand" follows the Last check and each Firing
  (`lib/triggerState.ts`), and the arming dialog has no "Include current
  occurrences" box when `baseline_check` is `false`. The Home is unchanged.
  `POST .../triggers/{name}/disarm` answers `204` (also for a trigger that is
  not armed), `404` for an unknown project or a name that is neither a file
  nor an Arming: texts and pending Occurrences dropped, keys and Firings
  kept. `GET /api/events` sends `trigger-change {project_id, name}`
  (`trigger_store::TriggerChange`, `AppState.trigger_changes`) on every
  Arming, disarming, removal, launch, deferral and recorded refusal seen; a
  read, or a refusal repeated for a reason already recorded, sends none.
  `TriggerDetail` also gives `missed: MissedEnd[]` (`{workflow_id, cause:
  "paused" | "needs_review", at}`, newest first). Not built yet: the last
  check and the next due time of a row.
  Trigger pause (ticket #397, ADR 0043): `GET /api/trigger-pause` and `PUT`
  `{paused}` give `{paused, since}` (`TriggerPause`; `since` is `null` when
  not paused, and pausing again keeps the date it began), outside the project
  prefix since the switch is global, with the same token, `Origin` and `Host`
  checks (both in the security tests' route list). A body without a boolean
  `paused` is `422`. The state is the `trigger_pause` table, so it survives a
  restart of `serve`. When the pause changes, a `trigger-change` is sent for
  every trigger that has an Arming (so open pages refresh and the manager
  looks at each one again).
  The trigger manager (ticket #394, ADR 0042; `triggers.rs`) is one thread
  `serve` starts (`Triggers::start`, kept alive by its handle), with threads
  and channels and no shared lock: a listener thread forwards the Workflow
  engine's `workflow-change` broadcast to the manager's channel, and the
  manager handles one event at a time, running the launch path on the
  Tokio runtime it was started in (`Handle::block_on`). Its `Clock` is
  injectable (`Clock::system()`; a test gives its own, `Clock::from_fn`) and
  names the default Workflow name `<trigger> <YYYY-MM-DD HH:MM>` in local
  time. The `cron` and `workflow_end` kinds are built. The cron timer (ticket
  #396) is the manager's own loop: it waits on its channel for at most the
  clock's tick (1 s; 10 ms for a test clock) and then, for each armed `cron`
  trigger of every project, looks at the due times in `(looked until, now]`,
  where the window starts at the later of the Arming's `armed_at` and the
  manager's start (so a due time before the Arming, or while `serve` was off,
  never fires and nothing is caught up) and moves on to `now` whatever the
  check does. The latest due time of the window
  (`Cron::latest_due_between`, in the machine's local time) is the one
  Occurrence (`trigger::cron_occurrence`: key `cron::due_key`, no Subject,
  value `scheduled-at`), so a clock that jumped past several due times gives
  one check. A cron due time deferred because a Workflow of the trigger is
  `running` or `waiting` lapses (`firing::deferral_record`): a `deferred`
  Firing with `lapsed` set, nothing kept pending, its key unconsumed. On every `workflow-change`, each armed trigger
  of the project runs one check, in order: the files are read again and the
  trigger runs no check unless its state is `armed` (`needs_review`,
  `invalid` and `removed` fire nothing); for a `workflow_end` trigger and a
  Workflow that has ended `done` or `failed`, the pure
  `encordia_core::trigger::workflow_end_occurrence` yields the Occurrence
  (the Workflow is of the watched template, its status is listed and it ended
  strictly after the Arming: the Baseline of this kind; key and Subject are
  its id; values `workflow-id`, `workflow-name`, `workflow-status` and
  `deliverable-<step>` of each step, `""` for a step with none or that is not
  `done`, as `triggers::ended_workflow` hands on only the deliverables of `done`
  steps);
  `firing::unconsumed` drops the keys already consumed (so a Workflow that
  fails, is retried and ends `done` has one key); and `firing::decide` (ticket
  #395, ADR 0043) takes those remaining Occurrences, the trigger's pending
  Occurrences (`trigger_pending`) and the Subjects of the trigger's Workflows
  that are `running` or `waiting` (`firing::blocking_subjects` over the
  Workflows whose Firing names the trigger: `stopped`, `failed`, `done` and
  `cancelled` do not block). It works per Subject, no Subject being a group of
  its own, pending ones before new ones: a blocked group is `Defer` (each
  Occurrence stays pending, its key unconsumed, and a Firing `deferred` is
  recorded the first time only), any other group is one `Launch` that takes
  the values of its most recent Occurrence and consumes the keys of the whole
  group, dropping those that were pending. A check with no new Occurrence and
  nothing pending does nothing, so a pending Occurrence is retried on the next
  `workflow-change`, which is the blocking Workflow leaving `running` and
  `waiting`; pending ones stay pending while the trigger is not `armed`
  or the Trigger pause is on (ticket #397, below). The launch fills the name and
  the Workflow inputs of the file with `trigger::launch_texts` (markers in one
  pass, the name cleaned and cut to 100 characters, a blank name giving the
  default one), then calls `launch::launch_workflow` with the Arming's place
  (`cwd`, or a new Workflow worktree from the armed ref) and a `NewFiring`, so
  the Workflow, its Firing, its consumed keys and its pending drops are one
  write; the manager then sends `trigger-change`. A refusal of the launch path
  (any `LaunchRefusal`, its message the reason) is a `refused` Firing that
  keeps its key unconsumed and keeps nothing pending, written by the manager
  through `WriterRequest::RecordFiring` only when `firing::refusal_record`
  says the reason differs from the Arming's `last_refusal` (the same reason
  over several checks is one Firing; a launch or a re-arming forgets it, so
  the next refusal is recorded again); for a `cron` or `workflow_end` trigger
  the Firing has `lapsed` set, "lost", as its sensor never gives that
  Occurrence again, for a `command` or `agent` one it does not (a blank input,
  such as `{{deliverable-<step>}}` of a step with no deliverable or that is not `done`, is a
  refusal). `Triggers::start` takes the writer's sender. While the Trigger
  pause is on, or the trigger needs review, a check launches nothing and the
  pending Occurrences stay pending (ticket #397): the Workflow end that would
  have given an Occurrence (not already consumed) is recorded as missed
  (`trigger_missed`, `MissedCause` `paused` or `needs_review`; the pause wins
  when both hold; an `invalid` or `removed` trigger records nothing) and is
  not replayed once the pause is lifted or the trigger armed again, and a cron
  due time then is lost, as `serve` being off loses it. A second listener
  thread forwards `trigger-change` to the manager, which (`retry_pending`)
  runs a check with no new Occurrence for that trigger when it has pending
  ones, so they launch, or defer again, once nothing holds the trigger back.
  The arming and pause routes send that event, as the manager does after a
  Firing; the manager also does it for every armed trigger when it starts
  (`retry_every_pending`), as the blocking Workflow may have ended while
  `serve` was off. Triggered Workflows
  are ordinary Workflows: they cost and count in the Stats like any other.
  `WorkflowRow` and `WorkflowDetail` gain `trigger: {name, key, subject,
  firing_id} | null` (`WorkflowTriggerLink`, read from `workflows.firing_id`).
  The web (ticket #393): the project page's Overview has a "Triggers" section
  (`ProjectTriggers`, not for "No project") with one row per trigger (kind,
  template, state badge from `lib/triggerState.ts`, latest check failure,
  only while the Last check failed, the file's errors) and Arm / Re-arm /
  Disarm (none for `invalid` and `removed`).
  Arm and Re-arm open `ArmTriggerDialog` on the `Dialog` shell, whose title
  sits above a `<form>` in three parts so a long diff never pushes the buttons
  off the window (issue #422): the "Launches Workflows of the template …" line,
  the errors and the "Files you accept" heading stay in place; only the per-file
  diff through `DiffFiles` scrolls (`max-h-[45vh] overflow-y-auto`); the
  footer under a `border-t` (the unchanged-files count, the place, the
  "Include current occurrences" box, the team warning, the Arm / Cancel
  buttons and the server's refusal) stays put, so a long diff no longer
  pushes it off the window. Arm is off while there are errors or while a
  request is on its way. The place is `CwdSelect`, `StartFromSelect` and
  `workflowWorktreeChoice` (a new Workflow worktree from the Default branch by
  default). The box is unticked and shown when the detail's `baseline_check`
  is set (a structured command; the request then carries `includeCurrent`,
  sent as `include_current`). The section's header holds the "Pause all
  triggers" switch (`PauseSwitch`, there even when the project has no trigger;
  `fetchTriggerPause`, `setTriggerPause`, `triggerKeys.pause()`), with "Paused
  since …" when on. The request (`armTrigger`) sends the
  detail's `fingerprint` and one place (`lib/triggerArming.ts`); a `409` is
  shown as a stale-files message and the detail is read again. `live.ts`
  invalidates the `triggers` queries (`triggerKeys`) on `trigger-change`
  (that project's, and the pause), on a `workflow-change` (that project's), and on `resync`
  and reconnecting (all). The next due time and last check wait for the
  server fields.
  The trigger page (ticket #398, `/projects/:projectId/triggers/:name`,
  `TriggerPage` and `TriggerView`, each trigger name of the section links to
  it) shows the header (kind, template, state badge, description, armed date,
  place, the file's errors) and, each with an empty state, the Firings table
  (date, key, Subject, outcome, reason, a link to the Workflow; `lapsed` reads
  "due time lapsed" or, for a refusal, "lost"), the pending Occurrences, the
  Trigger check failures and the missed ends ("missed: Workflow <id> ended
  while paused / needing review"). A Workflow a trigger launched says
  "Launched by trigger <name>" under its title (`WorkflowHeader`) with its key
  and Subject, linking to the trigger page; for a Workflow-end trigger the
  Subject links to the ended Workflow (`endedWorkflowId`, read from the
  `workflow-id` value of the Firing that launched it, in the trigger detail the
  Workflow page reads). The trigger queries are under `triggerKeys.project`, so
  the page refreshes with the section.
  The `cron` kind (ticket #391, `when: {cron: "<5 fields>"}`) is read by the
  hand-written `encordia_core::cron` (no new dependency): `parse(text)` gives
  a `Cron` or the reason, reported as `cron: <reason>` on the `cron` line, and
  `Cron::next_after(&DateTime<Tz>)` is the next due time, generic over
  `chrono::TimeZone`. Numbers only (day of week 0 to 7, both Sunday), `*`,
  `a-b`, lists, steps `*/n` and `a-b/n`; names, macros, `L`, `W`, `#`, `?`,
  a backwards range, a step on a lone number and an expression that is never
  due (31 February) are refused. Vixie's day rule: a day matches if either day
  field does, unless one of them starts with a star, then both must. A due
  time that does not exist at a DST change is skipped and a repeated hour
  fires once, at its first pass. `due_key` (RFC 3339 with offset, no Subject)
  and `scheduled_at` (`YYYY-MM-DD HH:MM`, local) give the Occurrence key and
  `{{scheduled-at}}`.
  A Template warning (milestone 6i, spec #314, ticket #317; `TemplateWarning
  {line, message}`, `Template.warnings` in line order) is what `check` reports
  on a valid template without refusing it, never `check_frozen` and never an
  invalid template: one per step that declares the deprecated Step `input`, on
  its `input` line (`step "<id>": "input" is deprecated: declare it in
  "inputs" and use {{<id>}} in the prompt`). `template check` prints each under
  its template's `ok (<n> steps)` line as `  line <n>: warning: <message>`; the
  summary line and the exit status do not change (a template with warnings
  only exits `0`). `TemplateRow` and `TemplateDetail` carry `warnings` (`[]`
  for an invalid and a frozen template), and the template page's Steps tab
  shows an amber notice above the steps (`TemplateWarnings`); the Overview
  and the Run box show none.
  Placeholders by name (milestone 6i, spec #314, ticket #316):
  `workflow::placeholders` is the one search of `{{name}}` in a text and
  returns each `Placeholder {range, name}` (`{{`, optional spaces or tabs, a
  name that follows the id syntax, optional spaces or tabs, `}}`, one line,
  case-sensitive; `{{ x y }}`, `{{Branch}}`, JSON-like braces stay text);
  validation and `build_prompt`'s substitution both read it (`build_prompt`
  substitutes `{{input}}` and the Workflow inputs, below). Two rules of `check` only, never of
  `check_frozen` (an archived Workflow may hold a literal `{{foo}}`): a
  placeholder in a step's `prompt` that is neither `input` nor a declared input
  id is an error on the `prompt` line, once per name (`step "<id>": "prompt"
  uses {{<name>}}, which names no input`), and a declared input that no step's
  `prompt` uses is an error on its entry's line (`input "<id>" is used by no
  step prompt`); a placeholder in `deliverable` is neither checked nor a use.
  The `{{input}}` without a Step input rule keeps its message and applies to
  both.
  A Template declares its **Workflow inputs** with a top-level `inputs` list
  (milestone 6i, spec #314, ticket #315; `Template.inputs`, `WorkflowInput
  {id, question}`, in declaration order; the template stays `version: 1`, and
  no `inputs` or `inputs: []` is valid). Each entry is a mapping with exactly
  the keys `id` and `question`, both required. `check` and `check_frozen`
  apply the structure rules, each an error on its line: an `inputs` that is
  not a list, an entry that is not a mapping, an unknown key (`input "<id>":
  unknown key "<key>", expected id, question`), a missing key (`input "<id>":
  missing required key "question"`), an `id` that is not `a-z`, `0-9`, `-`
  (not starting with `-`), a duplicate id (`duplicate input id, already used
  at line <n>`, on the second's line), the reserved id `input` (`{{input}}`
  keeps meaning the Step input) and a `question` that is blank or not a
  string (an entry with no usable id is labelled by its position). Input ids
  and step ids are separate namespaces. The placeholder rules above are
  `check` only. `fixtures/templates/.encordia/workflows/bad-inputs.yaml` shows
  every error in the `template check` snapshot.
  The web shows Workflow inputs in three places (milestone 6i, tickets #318,
  #322 and #323): the Run box (`RunWorkflowForm`, `workflowRun.ts`) asks each
  one first, in the template's order, labelled with its `question`, in a
  `textarea` with the Step inputs' required and blank handling, and sends
  `workflow_inputs` only when the template declares inputs; the template
  page's Steps tab lists them (`TemplateInputs`: id and question; for a
  template whose file is gone, those of the newest Workflow's frozen
  template); the Workflow page has an "Inputs" section under its header
  (`WorkflowInputs`: each question with its text in a `<pre>`, never
  Markdown, absent for `[]`). The step panel keeps showing the step's own
  Step input only.
  The web shows the Workflow worktree in two places (milestone 6j, ADR 0032,
  ticket #334): the Run box (`RunWorkflowForm`, `CwdSelect` with the
  option passed as `children`, as "New Session worktree" in `NewSessionForm`)
  has a last working-directory choice, "New Workflow worktree"; when chosen, a
  "Start from" select (`StartFromSelect`) lists the Start points in the
  server's order, each not-clean one disabled and labelled with its reason,
  the first clean one (the Default branch when there is one) selected by
  default. The pure `workflowWorktreeChoice` (`web/src/lib/workflowWorktree.ts`,
  Vitest-tested, on the model of `sessionWorktreeChoice`) decides, from the
  root's Repository status, the Start points and their read error, whether
  the choice is available and why not (`New Workflow worktree: <reason>`,
  "(unavailable)" in the select): the root's reason when it is `unavailable`,
  "Reading the start points…" before the first read, the read's error (so a
  timeout is not mistaken for "no clean branch"), "no start point is clean"
  when none is; it also gives the default selection and the fallback (the
  first clean start point when the selected one is no longer clean after a
  refetch, the root when the choice becomes unavailable). Launching sends
  `new_worktree: {from}` instead of `cwd` (`workflowRun`, `WorkflowPlace`);
  the `400`, `409` and `422` messages show under the form as today.
  `projectKeys.startPoints(projectId)` is its own query
  (`startPointsQuery`), read only while the Run box is on screen and
  refetched on the events of `projectKeys.repository` (every
  `session-change`, a `terminal-change` or `workflow-change` of the open
  project, `resync`/reconnect, window focus) through
  `invalidateWithoutCancelling`: a read in flight is neither cancelled nor
  doubled. The Workflow page's `WorkflowHeader` shows "Workflow worktree from
  <ref> (<sha7>)" when `start` is set, the full sha as its `title`, and
  nothing otherwise. Its "Directory" line carries `CopyCommand`
  (`command={cdCommand(workflow.cwd)}`, `label="Copy cd command"`), always
  shown (whatever the status, the directory gone or not). `cdCommand` leaves
  the path bare when it only holds `A-Za-z0-9/._-+@%:,=`, else puts it in
  POSIX single quotes (`'` written `'\''`), with no `--` and no trailing
  newline; the popover (non-modal `role="dialog"`) copies it with
  `navigator.clipboard.writeText` ("Copied" for 2 s, a failure message, no
  `execCommand` fallback), closes on Escape, an outside click or a second
  click on the button, and stays open after a copy (ADR 0040, spec #371).
  The Terminal screen's header (`TerminalHeader`) carries the same
  `CopyCommand` for `terminal.cwd` (spec #437), its second place; the project
  page's Repository cards are the third (below). Next to the `CopyCommand`
  button, both headers (`WorkflowHeader`, `TerminalHeader`) show an
  `OpenInVsCode` icon link (inline VS Code logo, `aria-hidden`, tooltip and
  accessible name "Open in VS Code", outside the popover) for `workflow.cwd` /
  `terminal.cwd`. The Repository cards (`DirectoryBlock` of
  `ProjectRepository`: the root and every worktree, an `unavailable` one too)
  show the same pair right after the path, for `status.path`, labels unchanged
  (issue #493). The Repository section hides the worktree blocks by default
  (spec #566): only the root shows, with a "Show worktrees (n)" /
  "Hide worktrees (n)" button (`aria-expanded`, absent without a worktree);
  the choice is kept in `ProjectRepository` (across a refresh, reset on
  reload), and an open "Remove worktree" confirmation stays open
  when the list is hidden. In all three, the link's `href` is `vscodeUrl(path)`
  (`web/src/lib/vscodeUrl.ts`), `vscode://file/<path>` with each segment
  encoded by `encodeURIComponent` (and `'` as `%27`), the `/` kept. The
  browser hands it to the OS: the server launches nothing (spec #491, ADR
  0040).
  The server never runs a shell and never opens an application.
  `for_each: <step>` implies the dependency on that step (ADR 0010): the
  validated step's `needs` holds it, appended after the listed ones, once
  (listing it too stays valid), so every consumer of `needs` (cycles, the
  default `deliverables_from`, its ancestors) sees it. A `for_each` naming a
  step that has a `for_each` itself is an error on the `for_each` line
  (`step "c": "for_each" names "b", which is itself repeated: add a step
  that needs "b" and lists the items`): the items of a step are listed by a
  step that runs once.
  A Step also takes `parallel: true|false` (ADR 0013, spec #138; `false`
  when absent, so templates frozen before 6d read unchanged): allowed
  only on a step with `for_each`, interactive ones included. On any other
  step, whatever its value, it is an error on the `parallel` line (`step
  "x": "parallel" is only allowed on a step with "for_each"`); a
  non-boolean value is an error on its line. `Step.parallel` is in the
  bindings and a parallel step carries a "parallel" badge on the planned
  graph and on the Workflow graph.
  The items of an autonomous parallel step (ADR 0013, ticket #168) run at
  once, each in its own Item worktree: when an item becomes ready the engine
  creates, with `git::Git`, the worktree
  `<data dir>/encordia/worktrees/<workflow id>/<item id>` (the root is
  `WorkflowConfig::worktree_root`, a temporary directory in the seam) on the
  branch `encordia/<workflow id>/<item id>`, started from the `HEAD` of the
  Workflow's directory (a detached one included), and the item's session
  runs there; a worktree or branch that cannot be created (a leftover
  directory, an existing branch) fails the item with git's message. Its
  prompt gets `workflow::worktree_instruction` (next to
  `ITEMS_FORMAT_INSTRUCTION`: its own worktree and branch, commit all its
  work, no branch switch, no push, Encordia merges it) just before the final
  `## Item <id>` section (`build_prompt` takes the item's branch, `None`
  outside a parallel step). When the item becomes `done` (its process exits
  for a step without a gate, or its gate is approved) the engine merges its
  branch into the Workflow's directory with `git merge --no-ff` (message
  `Merge item <item id> of step <step id> (Encordia workflow <name>)`, no
  merge for a branch with no new commit), then removes the worktree and
  deletes the branch (a removal that fails is logged, the item stays
  `done`), then starts what needs the item: git runs on the manager thread,
  so the git operations of a Workflow never overlap. Encordia never
  stashes, commits or forces anything for the user, so an item that cannot
  be merged cleanly fails (ADR 0013, ticket #170; a plain conflict of an
  autonomous item is first resolved by its own session, below): when its session ends
  with uncommitted changes in its worktree (anything `git status
  --porcelain` reports, untracked files not ignored included) it fails
  before its gate with `uncommitted changes in the item's worktree: <files>`,
  its deliverable kept, shown but not handed on; the worktree is checked
  again when the item is done (an Approve included), then, for an item with
  a commit to merge, the Workflow's directory is checked for tracked
  uncommitted changes (`the workflow's directory has uncommitted changes:
  <files>`). A merge that conflicts is aborted (`git merge --abort`); the
  Workflow's directory is left as it was and the worktree kept (an abort
  that fails adds `; the merge could not be aborted: <git's message>`,
  the directory then being left mid-merge, and fails the item with
  `merge conflict: <files>`). Any other git error during the merge (no
  identity, a hook, an untracked file the merge would overwrite) aborts the
  merge and fails the item with git's message.
  A conflict of an autonomous item (end of its process with no Gate, or
  Approve of a gated one, which still answers `204`) is a Conflict
  resolution (milestone 6h, ADR 0028, spec #285, ticket #290), not a
  failure: the sha of the Workflow directory's `HEAD` at that moment (a
  detached one included) and the conflicting files are read after the abort
  (`MergeRefusal::Conflict`), and the engine resumes the item's current
  session, never a fork, in its kept worktree, with the step's own Source,
  model, Effort and Permissions (`Run::Resume`, the path of a refused
  Gate; OpenCode gets it on stdin with `--session <current id>` and the
  Effort fallback of ADR 0027, the unit staying `running`). The whole
  message the session receives is `workflow::conflict_instruction(commit,
  files)` (next to `worktree_instruction`): merge the sha into your
  branch, resolve the conflicts in the files keeping the intent of both
  sides, commit the merge, do not switch branches and do not push, no
  deliverable is needed. The process is tracked like any item process, in
  the same run epoch, so Stop, Cancel and `serve`'s shutdown reach it. In
  one write the item stays `running` (it keeps its place among the
  `--max-parallel-items` and never goes back through the queue; Takeover
  and Retry are refused while it runs, by the current rules), its
  `running` Status history interval closes and a `resolving` one opens,
  `conflict_commit` and `conflict_files` are recorded, the Deliverable read
  at its process's exit is recorded as before, the frozen Step diff and the
  Step warning are left as they are; `workflow-change` is sent. No
  resolution for uncommitted changes in the item's worktree or in the
  Workflow's directory, any other git error, or a conflict whose abort
  failed (they fail the item as above), nor for an interactive or
  taken-over item ("Step done" keeps its `409 merge conflict`); there is no
  template field and no `serve` option. A process that cannot start
  (program not on `PATH`, no session) fails the item with
  `conflict resolution failed: <reason>`, the conflict recorded. When the
  process exits, in this order, the first failure decides: an exit code
  other than `0` (`conflict resolution failed: <exit reason>`, or
  `opencode: <message>` for an OpenCode last error line); uncommitted
  changes in the worktree (`uncommitted changes in the item's worktree:
  <files>`); the recorded sha not an ancestor of the item's branch
  (`git::Git::is_ancestor`, `git merge-base --is-ancestor`: exit `0` yes,
  `1` no, anything else an error whose git message is the reason;
  `conflict resolution did not merge <sha>`); then the merge runs again with all its checks and the same
  `--no-ff` message: a conflict fails the item with `merge conflict after a
  conflict resolution: <files>` (aborted as above, the abort-failure suffix
  kept), never a second resolution, and any other refusal keeps its usual
  reason. On success the item is `done` with its merge commit, its
  worktree is removed and its branch deleted, what needs it starts, no
  Marked reply is read or required and its Deliverable does not change; on
  failure it is `failed` with its worktree, branch and `conflict_*` kept,
  so Takeover and Retry apply as below. Encordia never commits, stashes
  or forces anything. A failed item
  leaves its dependants `pending` and the independent items go on; an
  Approve whose merge fails still answers `204`. A Refuse resumes
  the item's session in its worktree. The way out of a merge failure is
  the one of a failed step (ADR 0013, ticket #171): Take over resumes the
  item's session, never a fork, in its own worktree, where the user fixes
  things (commits, resolves the conflict); "Step done" then merges the
  branch again and counts as the item's approval (the worktree and the
  branch are removed, what needs the item starts). When that merge finds a
  problem (uncommitted changes in the item's worktree or in the Workflow's
  directory, a conflict) "Step done" answers `409` with the reason (the
  conflicting files named), the repository is left as it was and the item
  keeps `waiting` in its Terminal. Retry of a `failed` item of a parallel
  step removes its worktree with `--force` and deletes its branch with
  `-D` (the failed attempt's commits are on no branch any more: Take over
  is the way to keep them; a worktree or branch already gone is no error),
  then starts a new session, built from the prompt, in a new worktree
  started from the current `HEAD` of the Workflow's directory, recorded on
  the item; the done items and the items still running are untouched. A
  git failure while removing answers `500` and starts nothing. Items of a
  step that is not parallel get no worktree and no instruction. An
  interactive parallel step (ADR 0013, ticket #172) opens one step Terminal
  per active item, as many at once as items are ready: each runs the
  Source's own interface on the item's prompt (the worktree instruction
  included) with the item's worktree as working directory, and the item
  is in its Step terminal (`running` or `waiting_for: "user"`, as above)
  with its own `terminal`: a switch neither takes nor frees a place of the
  parallel queue. "Step done" of one item
  merges it (with the refusals above) and leaves the others untouched;
  Reopen terminal and a `/clear` follow the item's session, resumed in the
  item's worktree; a Terminal that cannot start fails the item with the
  reason, its worktree kept and recorded. `serve --max-parallel-items <N>`
  (integer, at least 1, default 3, a lower value or a non-integer refused
  by the command line at startup; ticket #173) caps the items of parallel
  steps that are active at once, all Workflows together: an item `running`
  or `waiting` for the user takes a place, one waiting for its gate, done,
  failed or stopped holds none. The ready items of parallel steps enter one
  queue for the whole `serve` (`Manager::queue`), first ready first
  served, the run order of a step's items breaking ties; each freed place
  (`Manager::fill_places`, run after every status change and a Stop)
  starts the head, announced as `workflow-change`. Steps parallel through
  `needs` and the items of a one-at-a-time step are not limited, and the
  user's own actions (Refuse, Take over, Retry, Reopen terminal, Resume)
  are never queued nor refused: the place they take only delays the next
  automatic start. A Stop (and `serve`'s shutdown) kills the processes
  and closes the Terminals of every step and item and keeps the worktrees
  and branches of the items (ADR 0013, ticket #174). That includes an item
  in Conflict resolution (ticket #293, ADR 0028; Stop, `serve`'s shutdown,
  the startup stop and Cancel alike): its resolution's process is killed
  like any item's, the item becomes `stopped` with `stopped_from: running`,
  its `conflict_*` kept (`conflict_resolution.state` `stopped`), its
  `resolving` interval closed and a `stopped` one opened (none for a
  Cancel), and its Step diff stays the text frozen before the failed merge:
  the stop's freezing of working units skips an item that is `running` with
  a recorded conflict, a new freeze would mix in the other items' work. A
  Resume puts each
  stopped item of a parallel step back where it was: one that waited for
  its gate waits again in its kept worktree, one that waited for the user
  gets its Terminal reopened on its session in that worktree, one stopped
  during its Conflict resolution (not taken over, stopped from `running`,
  with a recorded `conflict_commit`: `ResumeAction::MergeAgain`, ticket
  #294) is merged again in its kept worktree, never renewed (it is back
  `running` with its Step diff still the frozen text, then the merge runs
  as at the end of an item's process: it passes and the item is `done` as
  after a resolution that succeeded, what its session committed being
  kept; it conflicts, and a new Conflict resolution starts against the
  `HEAD` of that moment, with new `conflict_commit` and `conflict_files`
  and a new `resolving` interval, so `conflict_resolutions` counts it
  again and it is not a second attempt of the same conflict; any other
  refusal fails the item with its usual reason), and one
  whose process the Stop killed runs again in a new session in a **new**
  worktree (`Manager::renew_worktree`: the old one removed with
  `--force`, even when it is already gone, its branch with `-D`, a new one
  created from the current `HEAD`, at the same path and on the same branch
  name); the `pending` items whose needs are done start through the global
  limit, so a Resume never bypasses it. Refuse, Reopen terminal and Take
  over of an item, and Resume of a Workflow, answer `422` naming the
  directory (`directory <path> does not exist`) when the recorded worktree
  of an item that waited for its gate or the user, or that is to be merged
  again, is gone, and change
  nothing: a session never resumes somewhere else than where its work is.
  The directories the Run
  dialog offers (`project_worktrees`) and `cwd` accepts never include
  anything under the worktree root.
  A launch, a Retry and a Resume of a Workflow whose template has a
  parallel step answer `422` before anything changes (ADR 0013, ticket
  #167): `git` is not on the `PATH` given to `serve` (looked up at each
  request in `git::Git`, which runs the user's `git` with one value per
  argument, never through a shell, a non-zero exit being an error carrying
  git's stderr), the project is a plain directory with no repository
  (`project::has_repository`), or the Workflow's directory is not a git
  working tree, each with its own message, in that order
  (`workflows::parallel_refusal`, after the skills check at launch, Retry
  and Resume). A template without a parallel step never meets these checks,
  and Encordia never falls back to running the items one at a time.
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
  A Step also takes `input: <question>` (ADR 0011, spec #141; deprecated since
  milestone 6i, ADR 0031: it still works unchanged and a Template warning
  reports it, a new template declares `inputs` instead): a non-empty
  string, allowed on any step (a repeated step shares its text between its
  items), asked at launch. A blank, non-string or mapping `input` is an
  error on its line, as for the other text keys, and `input` is a step key
  an item of an items block refuses ("not allowed in an item"). A
  `{{input}}` in the `prompt` of a step without `input` (`{{`, optional
  spaces or tabs, `input`, optional spaces or tabs, `}}`, case-sensitive,
  one line; any other `{{name}}` is plain text) is an error on the
  `prompt` line: `step "grill": "prompt" uses {{input}} but the step has no
  "input"`. `check` and `check_frozen` apply both rules; the template
  routes and the launch refuse such a template (`422`).
- **Start ref** (milestone 6r, spec #636, ADR 0061). A template may have a
  top-level `start_from` string (`Template.start_from`, `TemplateDetail.
  start_from`, `null` when none or invalid). `template check` rules: only
  `{{id}}` markers of the template's `inputs` are allowed, an unknown marker
  is an error on the line of the `start_from` key, and a marker counts as a
  use of its input for the unused-input rule. `POST /api/projects/{id}/
  workflows` for such a template takes no place: a `cwd`, a `new_worktree` or
  a Start point in the body is `400`, as is a body with neither for a template
  with no `start_from`. After the usual checks and before anything is written
  (`workflow_worktree::create_at_ref`): the Start ref is substituted once with
  the Workflow inputs; empty or starting with `-` is `400`; when it is
  `<remote>/<branch>` with `<remote>` a name of `git remote` (longest match
  wins), `Git::fetch_branch` runs `git fetch <remote> <branch>` with `serve`'s
  environment plus `GIT_TERMINAL_PROMPT=0`, killed after 60 s, and a failure is
  `409 fetch <remote> <branch> failed: <first line of git's stderr, or "timed
  out after 60s">`; no fetch for anything else. `Git::rev_parse_commit` runs
  `git rev-parse --verify --end-of-options <ref>^{commit}`, no Clean branch
  check, and an unresolved ref is `409 unknown ref <ref>`. Then `git worktree
  add --detach` as above, the Start point being `{ref: <substituted ref>,
  commit}` (`start_ref`, `start_commit`). A refused launch leaves no worktree,
  no Workflow and no Archive row. Repository status and Start points reads keep
  `--no-optional-locks` and never fetch. In a Trigger, the armed place may be
  none (`ArmedPlace::StartRef`, `TriggerPlace` with neither `cwd` nor `from`);
  a launch refused with `fetch … failed` or `unknown ref` records a `refused`
  Firing with its reason only when that reason differs from the last one
  recorded for the Trigger (`firing::refusal_record`), and does not consume
  the Occurrence key, so every Trigger check retries it. A template that gains
  `start_from` changes its text, so an armed Trigger becomes `needs_review`.
  Web: the Run form and the Arming dialog show "Workflow worktree from
  `<start_from>`" (`WorktreeFromLine`) instead of the directory choice.
- **Worktree cleanup** (milestone 6r, ADR 0061). When a Workflow that has a
  Workflow worktree (`start_ref` set) becomes `done`, or is cancelled once its
  running step has stopped, the workflow engine calls `worktree_removal::
  cleanup` (in a thread of its own, once per Workflow): it reuses the checks of
  Worktree removal (ADR 0041: a running Terminal or another Workflow in
  progress, a lock, Uncommitted files untracked included, commits no branch
  keeps), never passes `--force`, never deletes a branch and runs `git worktree
  remove`, then removes the empty `<project id>` directory. The result is
  `removed` or `kept: <reason>` (a git error is `kept: <first line>`, it never
  changes the Workflow's status); never at `failed` or `stopped`. Archive
  schema v22 (one migration from v21 in one transaction, every row kept):
  nullable text `workflows.worktree_cleanup`, `NULL` for a Workflow without a
  Workflow worktree, for one that ended before v22 and until the cleanup ran;
  user data `rebuild_derived` never rebuilds. `WorkflowDetail` and `WorkflowRow`
  gain `worktree_cleanup: string | null` (ts-rs bindings regenerated), and a
  `workflow-change` is sent once recorded. The Workflow header shows "Workflow
  worktree removed" or "kept: <reason>", nothing when `null`. A Retry,
  Takeover or Resume of a cleaned-up Workflow answers `422 directory <path>
  does not exist`.
- `cargo run -- token rotate`: replace the access token (file `token` in the
  data dir, next to the Archive). A running `serve` keeps the old token until
  restarted.
- Web: `cd web && npm run dev | build | lint | test`. `npm run dev` proxies
  `/api` (the Terminal WebSocket included) to `serve` and needs
  `ENCORDIA_TOKEN=<token>` in the environment (otherwise every call is
  `401`).
- ts-rs bindings (`web/src/bindings/`) are regenerated by `cargo test` from
  the `#[ts(export)]` types in `encordia-core`/`encordia`, and must be
  committed: CI fails if they are stale. `.cargo/config.toml` sets
  `TS_RS_EXPORT_DIR` with `force = true`, so they are always written into
  the checkout `cargo` runs in (a worktree included), whatever
  `TS_RS_EXPORT_DIR` the environment holds (a `serve` started from another
  checkout exports its own).
- A release build (`cargo build --release`) embeds `web/dist` into the
  binary and refuses to build without one: run `npm ci && npm run build` in
  `web/` first (a debug build serves a placeholder page instead).
- Debug: `RUST_LOG=debug`, `RUST_BACKTRACE=1`.
