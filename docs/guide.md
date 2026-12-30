# Encordia guide

Full user guide and reference (install, archive, templates, triggers, workflows,
serve). The short introduction is the [README](../README.md); the exhaustive
internals are in [`agents/commands-reference.md`](agents/commands-reference.md).

**Local tool to observe and drive AI-assisted dev workflows.** See your coding
agents and their subagents as a live graph, with tokens, duration and cost for
each of them, grouped by project, and launch or resume sessions from a project
in a terminal shown in the browser, with its live usage.

> Status: early work in progress. Every milestone of the [Roadmap](#roadmap)
> is done except 4b (critical path of sessions) and 7d (subagent statistics):
> the CLI and a local web UI with a Home (workflows in progress, the
> activity of all projects and the Subscription limits of the Sources you
> track), the project list, sessions and their agent graph,
> launching and resuming sessions in a browser terminal, workflow templates,
> running them (autonomous and interactive steps, items in parallel, retry,
> resume, cancel) with each step's diff, the repository status and the cost,
> time and context figures.

![A session's Agent graph and its Timeline](images/session.png)

Contents: [Install](#install) · [Quick start](#quick-start) ·
[Try it](#try-it) · [Archive](#archive) · [Templates](#templates) ·
[Triggers](#triggers) · [Workflows](#workflows) · [Serve](#serve) ·
[Project context](#project-context) · [Roadmap](#roadmap) ·
[Development](#development) · [Privacy](#privacy) · [License](#license)

- **Zero config**: reads the session data your tools already write on disk.
- **Local only**: your session data never leaves your machine; the only network access
  is downloading the public LiteLLM price table (see below).
- **Sources**: Claude Code, oh-my-pi, OpenCode (v2) and Copilot CLI. `index` and `serve`
  read all four by default and take `--source omp|claude-code|opencode|copilot`.
  Copilot CLI (observation only) keeps one `events.jsonl` per session in
  `~/.copilot/session-state/<uuid>/`; Encordia reads only that file, never
  `session-store.db`, and a missing directory is no session and no warning.
  A Copilot CLI session shows an Estimated cost only (a model LiteLLM does not
  know shows `+?`), never premium requests or AIU as dollars, can be
  launched and resumed in a Terminal (see Serve below) and used as a workflow
  step's Source (`source: copilot`, see Templates). OpenCode
  keeps its sessions in a SQLite database, `$XDG_DATA_HOME/opencode/opencode.db`
  (else `~/.local/share/opencode/opencode.db`, on macOS too): Encordia opens
  it read only and never writes it, though SQLite may create or update its
  `opencode.db-shm` sidecar, as for any reader of a WAL database. A session
  with its subagents is one session; a fork's copied messages are not counted
  twice; OpenCode's v1 history shows once OpenCode has imported it.
- **Projects**: sessions are grouped by the git repository they ran in (worktrees
  count with their main repository), see Serve below.
- **Context window**: each agent's context size (the prompt of its last LLM
  call) against its model's context window from the price table, as a colored
  gauge in the web UI (terminal usage, a workflow step's or item's Overview
  tab, agent detail).
- **Cost per LLM call**: every call is priced with its own model (an agent that
  switches model is priced right) at the price in force on its date, from a
  price history that `serve` keeps in the archive, so a later LiteLLM price
  change never rewrites a past cost; calls of a model no price is known for
  are flagged `+?`, never counted as zero. A step's Usage tab shows its step
  cost by model and by token kind, with its cache hit rate.
- **Time per step**: an agent's duration is its active time (`active … / span …`
  on the session pages and on the graph nodes). `serve` records
  when each workflow step and item was running, waiting for its gate, for you,
  for a place in the parallel queue, resolving a merge conflict or stopped, so a step's Usage tab shows its
  elapsed time, its active time and its waiting time by cause, its rework cost
  (what failed attempts, refused gates, takeovers and conflict resolutions cost) and its counts of
  failures, retries, takeovers, gate refusals and conflict resolutions. A workflow launched before
  this was recorded shows its waiting time, its gate refusals and the rework
  cost of its gated steps as "not recorded".
- **Statistics over time**: a project's Stats tab shows what all its sessions
  cost per day, week or month in your local time (in or outside a workflow, by
  model or by token kind), the active and waiting time of its workflows, and
  the templates that have workflows with the cost of the last one. A
  template's Workflows tab follows its workflows in launch order: cost per
  workflow (by step, model or token kind), time per workflow (active and
  waiting time, the waiting broken down by cause on request) and, per step,
  one row on its own scale for the chosen figure (cost, active, waiting,
  rework, peak context or cache hit) with the step's failures, retries,
  takeovers and gate refusals, flagging the workflows where the frozen
  template changed. A workflow's page header carries its cost, rework cost
  and time, and a step's Usage tab draws the context curve with its peak
  size and compactions.
- **Repository status**: a project's page shows where the repository stands in
  its root and each worktree (branch, ahead and behind, uncommitted files),
  read from git, never written, see Serve below.
- **Drive sessions**: launch a new session in the Source's own interface
  (OpenCode through its minimal one, `opencode mini`, a model as
  `provider/model`), in a terminal of the web UI (macOS and Linux), see Serve
  below. Resuming is offered for all four Sources.
- **Workflow templates**: describe your team's agent workflow in a YAML file
  versioned in the repository, validate it with `encordia template check`
  and see it as a graph, see Templates below.
- **Run workflows**: run a template from its page in the web UI, one session
  per step, each step's marked deliverable handed to the next ones, with
  approval gates; see Workflows below (autonomous steps only for now).

## Install

**With Homebrew (macOS, Linux).** The tap `grousseldev/homebrew-tap` installs
the prebuilt binary of the latest final Release (no Rust or Node needed, no
dependency pulled), on macOS (Apple Silicon and Intel) and on Linux (`x86_64`
and `aarch64`, Linuxbrew):

```sh
brew install grousseldev/tap/encordia
encordia --version
```

Homebrew checks the archive against the SHA-256 published with the Release.
`brew info encordia` reminds you that the Sources (Claude Code, oh-my-pi,
OpenCode, Copilot CLI) are installed separately and that `git` is
recommended. A pre-release is never published to the tap. The Linux binaries
are built on Ubuntu 22.04, so they need glibc 2.35 at most.

**With APT (Ubuntu 22.04+, Debian 12+).** The signed repository
`grousseldev/apt` serves a `.deb` for `amd64` and `arm64`. Add the key and the
source once, then install:

```sh
sudo mkdir -p /etc/apt/keyrings
curl -fsSL https://grousseldev.github.io/apt/encordia.gpg | sudo tee /etc/apt/keyrings/encordia.gpg >/dev/null
echo "deb [signed-by=/etc/apt/keyrings/encordia.gpg] https://grousseldev.github.io/apt stable main" | sudo tee /etc/apt/sources.list.d/encordia.list
sudo apt update
sudo apt install encordia
encordia --version
```

The key is only trusted for this repository (`signed-by=`). The package
depends on glibc only and recommends `git`. Every version stays in the
repository (`sudo apt install encordia=<version>` to pin or downgrade); a
pre-release is never published there. If the signing key is ever rotated,
download the new `encordia.gpg` the same way.

**From a GitHub Release** (no Rust or Node needed; macOS and Linux, the
archive is built for the machine that cut the release). Download
`encordia-v<version>-<target>.tar.gz` and its `.sha256` from the
[Releases](https://github.com/grousseldev/encordia/releases) page, then:

```sh
shasum -a 256 -c encordia-v<version>-<target>.tar.gz.sha256
tar -xzf encordia-v<version>-<target>.tar.gz
mkdir -p ~/.local/bin
mv encordia-v<version>-<target>/encordia ~/.local/bin/   # a directory on your PATH
xattr -d com.apple.quarantine ~/.local/bin/encordia 2>/dev/null || true   # macOS only
encordia --version
```

**From source.** Prerequisites:

- Rust stable, 1.89 or later ([rustup](https://rustup.rs));
- Node 22 and npm: the web front is built first, then embedded in the binary;
- `git`: projects, the Repository status, Step diffs and parallel items;
- `claude` (Claude Code), `omp` (oh-my-pi), `opencode` (OpenCode) and/or `copilot` (Copilot CLI) on the
  `PATH` to launch sessions and run workflow steps. A step on OpenCode needs `opencode` on `serve`'s `PATH`, a step on Copilot CLI `copilot`.
  Reading the sessions they already wrote needs none of them, and reading
  OpenCode's sessions needs no `opencode` program or running service either.
  Launching is macOS and Linux only.

From a checkout:

```sh
git clone https://github.com/grousseldev/encordia.git
cd encordia
scripts/install.sh
```

The script fails when `cargo`, `npm` or Node 22 is missing and only warns
when `git`, `claude` or `omp` is. It builds the front, installs the binary and
prints where it went: `$CARGO_INSTALL_ROOT/bin` when that variable is set,
else `$CARGO_HOME/bin`, else `~/.cargo/bin`, which must be on your `PATH`.
It does not install `claude` or `omp`. The two commands it runs, to do it by
hand from the root of the checkout:

```sh
(cd web && npm ci && npm run build)
cargo install --path crates/encordia --locked
```

`cargo install` alone refuses the build until `web/dist` exists, so the front
always comes first. Check it with `encordia --version`.

**Releasing from GitHub.** The `Release` workflow (`.github/workflows/release.yml`)
is started by hand from the Actions tab, on `main`, with a `bump` (`patch`,
`minor` or `major`) or an exact `version`. It computes the next version from
`[workspace.package]` of `Cargo.toml`, refuses a tag that already exists or a
commit whose checks failed, and builds the front and the binary with that
version for macOS (arm64, x86_64) and Linux (x86_64, arm64). Only when every
build succeeded does it commit `chore(release): v<version>` (the bump of
`Cargo.toml` and `Cargo.lock`) on `main`, tag that commit and publish the four
`encordia-v<version>-<target>.tar.gz` and their `.sha256` in a GitHub Release.
If `main` moved on since the run started, nothing is committed or published:
run it again. A version with a suffix (`1.2.0-rc.1`) is a pre-release. The
commit is pushed with the `RELEASE_TOKEN` repository secret (a fine-grained
token with `Contents: Read and write`, or a GitHub App token), so that a branch
protection requiring pull requests on `main` can let its owner bypass it.

**Publishing to the Package channels.** After `publish`, the `Release`
workflow calls the reusable workflow `.github/workflows/packages.yml` for a
final version (never for a pre-release). Its `homebrew` job writes the formula
with `scripts/homebrew-formula.sh <tag> <dir with the four .sha256 files>`,
pushes it to `grousseldev/homebrew-tap` with the `HOMEBREW_TAP_TOKEN`
repository secret (a fine-grained token with `Contents: Read and write` on the
tap only), then runs `brew install grousseldev/tap/encordia` and
`encordia --version` on macOS. Its `apt` job builds the `.deb` files with
`cargo-deb` from the Linux binaries of the Release, adds them to
`grousseldev/apt`, rebuilds `Packages` and `Release` with `apt-ftparchive`
(suite `stable`, component `main`), signs `InRelease` and `Release.gpg` with
the `APT_SIGNING_KEY` repository secret (an armored GPG private key with no
passphrase), pushes with the `APT_REPO_TOKEN` secret (a fine-grained token
with `Contents: Read and write` on `grousseldev/apt` only; the repository is
served by GitHub Pages from `main`), then installs the package in
`ubuntu:22.04` and `debian:12` containers and runs `encordia --version`. The Release is already published by then: a
failure there only turns the run red. To redo it, start the `Publish packages`
workflow from the Actions tab with the `tag` of the Release (for example
`v1.4.0`); it refuses a pre-release and a tag with no Release.

**Update.** With Homebrew: `brew update && brew upgrade encordia`. With APT:
`sudo apt update && sudo apt install --only-upgrade encordia` (`apt upgrade`
does it with your other packages). From a
checkout: `git pull`, then run `scripts/install.sh` again. From a Release
archive: download the new one and replace the binary. Your Archive and access
token are kept. When `serve` or `index` starts, Encordia tells you on stderr
if a newer version exists (see Privacy); it never updates itself.

**Uninstall.** With Homebrew:

```sh
brew uninstall encordia
```

With APT (removing the source and the key is optional):

```sh
sudo apt remove encordia
sudo rm /etc/apt/sources.list.d/encordia.list /etc/apt/keyrings/encordia.gpg
```

From source:

```sh
cargo uninstall Encordia          # add --root "$CARGO_INSTALL_ROOT" if you set it
```

Each removes the binary only. What Encordia wrote stays until you delete it
by hand:

| | macOS | Linux |
| --- | --- | --- |
| Data directory: the Archive `encordia.db`, the access token `token` | `~/Library/Application Support/encordia/` | `~/.local/share/encordia/` |
| Cache directory: the LiteLLM price table | `~/Library/Caches/encordia/` | `~/.cache/encordia/` |
| Item worktrees of parallel steps, `<data dir>/encordia/worktrees/` | `~/Library/Application Support/encordia/worktrees/` | `~/.local/share/encordia/worktrees/` |
| Session worktrees ("New session" in a new worktree), `<data dir>/encordia/session-worktrees/<project id>/<name>` | `~/Library/Application Support/encordia/session-worktrees/` | `~/.local/share/encordia/session-worktrees/` |
| Workflow worktrees ("New Workflow worktree" in the Run box), `<data dir>/encordia/workflow-worktrees/<project id>/<timestamp>-<hex>` | `~/Library/Application Support/encordia/workflow-worktrees/` | `~/.local/share/encordia/workflow-worktrees/` |

The worktrees are inside the data directory, so deleting it removes them; the
branches `encordia/<workflow id>/<item id>` and `encordia/session/<name>`
they used stay in your repositories until you delete them with git (and
`git worktree prune` forgets the entries of the directories that are gone).
Unlike an item's, a Session worktree is yours: Encordia never merges, prunes
or removes it on its own. A Workflow worktree is Encordia's to clean up when
its Workflow becomes `done` or `cancelled` (see Worktree cleanup, below); it
keeps it whenever something could be lost. What you did not commit in a
worktree is lost with the directory. Remove one with "Remove
worktree" in the project page's Repository section, or with `git worktree
remove <path>`, when its work is safe to drop. The
Archive keeps sessions that
Claude Code, oh-my-pi or OpenCode have since deleted: deleting it loses them.

### Switching over from vibetrace

The project was called vibetrace before Encordia. The rename is a clean
break: Encordia reads nothing from the old names (no `.vibetrace/` fallback,
no automatic migration of your data). To keep your Archive and your
repositories working, switch over by hand:

1. Finish or stop every Workflow in progress, then stop `vibetrace serve`.
2. Install the `encordia` binary ([Install](#install)) and remove the old
   one with `cargo uninstall vibetrace`.
3. Move the Archive: `<data dir>/vibetrace/vibetrace.db` to
   `<data dir>/encordia/encordia.db` (create the directory), or leave it
   where it is and run `encordia serve --db <old path>`. Move the access
   token `<data dir>/vibetrace/token` to `<data dir>/encordia/token` too.
4. Leave the old `workflow-worktrees/`, `worktrees/` and `session-worktrees/`
   directories and the `vibetrace/*` branches in place: Encordia does not
   know them. The Archive keeps their paths and branch names as history.
5. In each repository, rename `.vibetrace/` to `.encordia/` (`git mv
   .vibetrace .encordia`), and the skills that mention it. A Trigger armed
   before the switch-over then needs review, since its Arming holds the old
   `.vibetrace/` paths: arm it again.
6. Open the `?token=` link `encordia serve` prints again: the cookie is now
   named `encordia_token`, so your browser has to receive it anew. A
   script that sets `VIBETRACE_TOKEN` must set `ENCORDIA_TOKEN`.
7. Do not rename the local clone folder of a project: the project's `root`
   in the Archive is that path, and it would change.

## Quick start

1. **Start the server.** Run `encordia serve`. It indexes your sessions, keeps
   watching them, and prints the link to open, which carries the access token:

   ```text
   listening on http://127.0.0.1:4317/?token=<64 hex characters>
   ```

   Open that link once: the browser keeps the token in a cookie. Leave `serve`
   running; Ctrl-C stops it. See [Serve](#serve).

2. **Find your projects.** `/projects` lists your projects, most recently
   active first, with their sessions, last activity and cost: the git
   repository each session ran in, or its directory when it ran outside git.
   Type a directory in "Add project" to declare one that has no session yet.
   `/` opens the Home instead: the workflows in progress and the activity of
   all your projects over the last 7 or 30 days. See [Serve](#serve).

   ![The project list](images/project-list.png)

3. **Open a session.** A project's "Sessions" tab lists its sessions. A session
   page shows its Agent graph (the screenshot at the top): each agent and
   subagent with its model, active time, tokens and cost. Click an agent to
   see its detail panel: model, tokens, cost, Context window gauge and its
   Timeline of Prompts, Replies, Tool calls and compaction summaries.

4. **Start a session.** On a project's Overview tab, "New session" opens the
   Source's own interface (Claude Code, oh-my-pi, OpenCode or Copilot CLI) in a terminal
   in the browser, with the live agent graph and usage next to it. The same
   tab shows the Repository status of the project's directories (the
   worktrees stay hidden behind a "Show worktrees (n)" button until you press
   it) and its templates. See "Launching and resuming sessions" in [Serve](#serve).

   ![A project's Overview tab](images/project-overview.png)

5. **Run a template.** A template is a YAML file of your repository,
   `.encordia/workflows/<name>.yaml`: the steps of a workflow, each its own
   session. Validate it, from inside the repository, with
   `encordia template check` (every error with its line; `--project <dir>`
   from elsewhere), and see its planned steps on the template's page:

   ![A template's planned step graph](images/template.png)

   "Run" (on that page or on the project's Overview tab) asks for a name, the
   directory, the **Workflow inputs** the template declares (once each), and
   the input some steps ask for, then opens the Workflow page.
   Autonomous steps run on their own; a step with a gate waits for you to read
   its deliverable and **Approve** it, or **Refuse** it with a comment that
   resumes its session; an interactive step opens a terminal and ends when you
   click **Step done**. Review a template like code: `permissions: all` lets
   a step run any command unattended. See [Templates](#templates) and
   [Workflows](#workflows).

   ![A Workflow waiting on the gate of its last step](images/workflow.png)

6. **Follow the figures.** A project's "Stats" tab shows what its sessions cost
   per day, week or month, the time of its workflows and its templates; a
   template's "Workflows" tab follows its workflows run after run. See
   [Serve](#serve).

**Troubleshooting.**

- *"Not authorized" or `401`:* open the link `serve` printed again (the token
  is kept across restarts). If you lost it, it is the content of the `token`
  file of the data directory (the table under Uninstall above), used as
  `http://127.0.0.1:4317/?token=<token>`. `encordia token rotate` replaces it
  if it leaked: restart `serve` and open the new link.
- *`cannot listen on 127.0.0.1:4317`:* the port is taken; start with another,
  `encordia serve --port 4400`.
- *Launching a session or a step answers `422`:* `claude`, `omp`, `opencode` or `copilot`
  is not on the `PATH` of the shell that started `serve`; fix it there and
  start `serve` again.
- *A placeholder page instead of the UI, or `cargo build --release` refused:*
  `web/dist` is missing. Run `(cd web && npm ci && npm run build)`, then build
  again, or run `scripts/install.sh`.

## Try it

Requires a Rust toolchain ([rustup](https://rustup.rs)). From a checkout,
`cargo run --` is the `encordia` binary of [Install](#install): every
`cargo run -- <command>` below is `encordia <command>` once installed.

```sh
# Index your sessions, then browse them (see Serve below)
cargo run -- serve
```

Each agent's cost is `$` when the source recorded one itself (oh-my-pi), `~$`
when it is estimated from the LiteLLM price table (Claude Code, or an omp agent
with no recorded cost), `$?` when none can be resolved. An agent's duration is
its **active time**: the time an LLM call or a tool call was in progress,
overlaps counted once, next to its **span**, the time between its first and
last timestamps. A subagent woken up hours apart shows minutes of active time,
not hours.

**The price table.** The first time `serve` needs one, it downloads the LiteLLM
`model_prices_and_context_window.json` and keeps it in your system cache directory
(`~/Library/Caches/encordia/` on macOS, `~/.cache/encordia/` on Linux), with a
one-line notice on stderr; it refreshes that copy automatically once it is more than
7 days old. Offline, or if a refresh fails, `serve` warns on stderr and keeps
the previous cached table, or shows `$?` if there never was one — it
never fails because of the price table. Pass `--prices <file>` to use your own table
instead: it overrides the cache, and `serve` then touches neither the cache nor the
network. Run `encordia prices update` to force a fresh download right now, whatever
the cached file's age: it reports the model count and cache path on success, and
exits with an error — leaving the previous cache untouched — on any failure.
`serve` records the table it loads in the archive's **price history** (one
row per model each time its price or context window changed) and prices each
call at the price in force on its date, so a LiteLLM price change never
rewrites a past session's cost and the archive alone still prices sessions
offline; `serve --prices <file>` records nothing and uses that file at every
date. A call dated before every known version of its model takes the model's
oldest version.

## Archive

`encordia index` copies every session it finds into a local SQLite
**Archive**, so your history survives the Sources' own cleanup (Claude Code
drops transcripts after `cleanupPeriodDays`, 30 days by default):

```sh
# Index all four sources (oh-my-pi, Claude Code, OpenCode, then Copilot CLI) from their
# default locations
cargo run -- index

# Restrict to one source: omp, claude-code, opencode or copilot
cargo run -- index --source opencode

# Use another archive file, e.g. for a test run
cargo run -- index --db /tmp/encordia-test.db
```

Each run prints one summary line per source (new/updated/unchanged/skipped
counts), then the archive path:

```text
omp: 12 new, 1 updated, 230 unchanged, 0 skipped
claude-code: 3 new, 0 updated, 50 unchanged, 1 skipped
archive: /Users/me/Library/Application Support/encordia/encordia.db
```

By default the archive lives in your system's data directory
(`~/Library/Application Support/encordia/encordia.db` on macOS,
`~/.local/share/encordia/encordia.db` on Linux), created on first use;
pass `--db <path>` to use another file. A source whose default directory
does not exist is reported with zero counts, not an error (no
`opencode.db` is no OpenCode session and no warning at all). A database
OpenCode has locked past a second, that cannot be opened or that has no
`session_v2` table (an OpenCode too old to have one) is a warning on
stderr, given once while the same error lasts: OpenCode is skipped for
that pass, tried again at the next, and `index` and `serve` go on with the
other Sources. Re-running
`index` only re-reads sessions that changed since the last run, and a
session's files stay archived even after the Source deletes them.
The web interface reads from the archive.

**Live indexing.** `encordia index --watch` keeps the Archive up to date
while your coding agents run: it starts with the same full index as above
(same count lines and archive path), then watches every selected Source's
session directory and re-indexes it about a second after it stops writing,
printing one line per session it just added or updated, e.g.:

```text
omp: 12 new, 1 updated, 230 unchanged, 0 skipped
claude-code: 3 new, 0 updated, 50 unchanged, 1 skipped
archive: /Users/me/Library/Application Support/encordia/encordia.db
watching omp (/Users/me/.omp/agent/sessions), claude-code (/Users/me/.claude/projects); press Ctrl-C to stop
omp 7f3a91c2d4e5: updated
claude-code 0f6c2a4e-1111-4c2b-9d3e-5a6b7c8d9e0f: new
```

All three sources are watched by default, same as `index`; `--source` and
`--db` work the same way. OpenCode's database is not a directory of files:
only `opencode.db` and its write-ahead log are watched (never OpenCode's
whole data directory, whose logs and snapshot repositories never stop
changing), and, since OpenCode's background service keeps the database open
and macOS reports none of its writes, the rescan `index --watch` and `serve`
run every 2 seconds is what picks up an OpenCode session while it runs: a
store nothing changed in costs one query and reads no session. It runs until
you stop it with Ctrl-C: each session is written in one transaction, so
stopping at any moment never leaves the Archive half-written.

## Templates

A **Template** describes a **Workflow**: the ordered **Steps** of a team's
agent workflow, each with its Source (`claude-code`, `omp`, `opencode` or `copilot`),
model, effort, skills, prompt and **Deliverable**, and the steps it needs. It
lives in your repository, next to the code it is reviewed with:
`.encordia/workflows/<name>.yaml` at the repository root. The file name
without `.yaml` is the template's name; only `*.yaml` files directly in that
directory count. This repository's own templates are the reference cases:
`feature-spec.yaml` (idea to spec issue), `feature-impl.yaml` (spec to PR)
and `bugfix.yaml` (a bug report to a PR).

A template may name where its Workflow starts with a top-level `start_from`
(the **Start ref**), for example `start_from: "origin/{{source}}"`. Only
`{{id}}` markers of the template's `inputs` are allowed, and `template check`
reports an unknown marker on the line of the key. A Workflow of such a template
always runs in a Workflow worktree that Encordia creates at that ref (a local
branch, a remote branch, a tag or a SHA). The Run box and the Arming dialog show
the fixed line "Workflow worktree from `<start_from>`" and offer no directory
choice. When the ref is `<remote>/<branch>` (a remote of `git remote`),
Encordia first runs `git fetch <remote> <branch>` (no credential prompt, 60 s
at most); a tag or a SHA needs no network. A launch whose fetch fails is
refused with `409 fetch <remote> <branch> failed: …`, one whose ref does not
resolve with `409 unknown ref <ref>`, and nothing is created. The resolved
commit is the Workflow's Start point.

**Worktree cleanup.** When a Workflow that runs in a Workflow worktree becomes
`done` or `cancelled`, Encordia removes the worktree, without force, unless
something could be lost: Uncommitted files (untracked ones included), commits
no branch keeps, a running Terminal or another Workflow in progress in it, or a
lock. It never deletes a branch and never cleans up a `failed` or `stopped`
Workflow. The Workflow header shows "Workflow worktree removed" or "kept:
<reason>"; a kept worktree stays removable from the Repository section. The
steps' sessions of a cleaned-up Workflow can no longer be resumed (`directory
<path> does not exist`).

A template is written by the team that runs it, so it is validated strictly
(ADR 0007): a typo, a missing key or a forbidden combination is an error
reported with its line, never silently ignored. The complete format (every
key, the cross-field rules, what Encordia adds to each prompt by itself, and
the cases that pass the check but are refused at launch) is in
[`.agents/skills/encordia-template/REFERENCE.md`](../.agents/skills/encordia-template/REFERENCE.md),
which the `encordia-template` skill (same directory) uses to write or review
a template; copy that directory into another repository to take it along.

**Workflow inputs.** A template can declare, at its top level, what it asks
the user once at launch (ADR 0031): the branch to start from, the feature to
build, the issue to fix.

```yaml
inputs:
  - id: branch
    question: The branch to start from
  - id: idea
    question: The feature to build
```

Each entry has exactly an `id` (`a-z`, `0-9` and `-`, not starting with `-`,
unique, never `input`) and a `question` (a non-empty text). The Run box asks
each question, in this order, before the steps' own inputs, and every text is
required. A `{{branch}}` in the `prompt` of any step (as many times as you
like, `{{ branch }}` with spaces too) is replaced by the text the user gave,
in all the steps that write it, and only in `prompt`: `deliverable`, the items'
prompts and the skills are never substituted. Encordia does not interpret a
text (a `branch` is text handed to the agents, never a checkout), a text that
itself holds `{{branch}}` is inserted as typed, and the texts are frozen with
the Workflow, so a Retry or a Resume after a restart reuses them. `template
check` refuses a `{{name}}` in a prompt that names no input (a typo such as
`{{brnach}}`) and an input no prompt uses; anything between braces that is not
an identifier (`{{ x y }}`, JSON) stays text. The **step input** (`input:` on
a step) still works but is deprecated: `template check` prints a `warning:`
line under the template, and its page shows an amber notice, without ever
refusing anything; declare the question in `inputs` and write its `{{id}}` in
the prompt instead.

**Shared templates.** A project can take templates, triggers and skills from
another git repository instead of copying them: see Includes, below.

**`encordia template check [--project <dir>] [<file>]`** validates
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
path, then `ok` with its step count, then one `warning:` line for each
deprecated use, or its errors one per line, `line <n>:
<message>`, or the message alone when it has no line), then a summary line.
This repository's reference template:

```text
feature-impl (/Users/me/code/encordia/.encordia/workflows/feature-impl.yaml)
  ok (7 steps)
1 template(s) checked, 0 invalid
```

and a valid template that still uses a step `input`
(`fixtures/templates/.encordia/workflows/valid.yaml`), whose warning does not
make it invalid:

```text
valid (fixtures/templates/.encordia/workflows/valid.yaml)
  ok (6 steps)
  line 10: warning: step "grill": "input" is deprecated: declare it in "inputs" and use {{<id>}} in the prompt
1 template(s) checked, 0 invalid
```

and a template with errors (`fixtures/templates/.encordia/workflows/unknown-keys.yaml`):

```text
unknown-keys (fixtures/templates/.encordia/workflows/unknown-keys.yaml)
  line 2: unknown key "descripton" at the top level, expected version, description, inputs, steps
  line 10: step "first": unknown key "skils", expected id, source, model, effort, interactive, input, prompt, skills, needs, gate, for_each, parallel, deliverable, deliverable_format, permissions, deliverables_from
  line 11: step "first": unknown key "need", expected id, source, model, effort, interactive, input, prompt, skills, needs, gate, for_each, parallel, deliverable, deliverable_format, permissions, deliverables_from
  line 12: step "second": missing required key "model"
  line 12: step "second": missing required key "interactive"
  line 16: step #3: missing required key "id"
1 template(s) checked, 1 invalid
```

The exit status is `0` when every checked template is valid (warnings do not
count), so the command
fits a CI job. It is non-zero (with a message on stderr) when any template is
invalid, when `<file>` does not exist, when no template is found (the message
names the directory searched: a wrong path in CI is not a green build), and
when the current directory is not in a git working tree and `--project` is
not given.

The web UI shows the same templates without the command: see Serve below
(a project page lists them, a template page draws its steps as a graph and
runs the template).

`template check` validates **Triggers** too, see below: without `<file>` it
checks every template, then every trigger of
`.encordia/triggers/`, and with `<file>` a file with a top-level `when` key
is checked as a trigger and any other file as a template.

### Includes

**`.encordia/includes.yaml`** declares the **Includes** of a project, the
shared templates, triggers and skills taken from another git repository (a
**Shared repository**, organised like an Encordia project: `.encordia/workflows/`,
`.encordia/triggers/`, `.agents/skills/`):

```yaml
version: 1
includes:
  - name: team                       # the alias: a-z, 0-9 and "-"
    repository: git@github.com:acme/encordia-shared.git
    ref: main                        # a branch, a tag or a SHA
    templates: [feature-spec]        # optional, taken by file name
    triggers: [weekly-deps]          # optional, taken by file name
```

`template check` validates the file strictly, with the line of each error: only
the keys above, `version: 1`, an alias that follows the id rule, and a template
or trigger name that the project (or another Include) does not already have.
A selected name the Shared repository does not have is an error at the line of
the name, so a rename upstream does not go unnoticed. The Shared repository's
own `includes.yaml` is ignored (no nested Includes).

**Fetching.** Encordia keeps an **Include cache** under
`<data dir>/encordia/includes/` (one bare clone per Shared repository, one
read-only extraction per commit) and fetches it only at explicit moments, with
your own git credentials (never a prompt, 60 s at most per repository):

- the **Fetch includes** button of the project page, which fetches every
  Include and shows each one's short commit, or "not fetched" with git's
  message when it failed (the others are not affected);
- the launch of a Workflow that uses an Include, when its ref is a branch (so
  that it runs the latest texts), or when the commit it froze is missing from
  the cache. A tag or a SHA already in the cache is not fetched again, and a
  failed fetch refuses the launch with git's message (`409`), never falling back
  on an older commit.

Everything else works offline from the cache: the template list, the template
page, `template check`, the Triggers list and every Trigger check. An Include
never fetched is shown as "not fetched", not as an error, and
`template check` says so when it cannot check what the Include brings.

**Included templates.** The templates an Include lists appear in the template
list under their own name, with their origin next to the description (the
alias and short commit, or "not fetched"), and launch like any other. Their
skills (and the scripts in a skill's directory) are those of the Shared
repository only, never of the project. `template check` validates them too,
from the cache, after the local templates (`feature-spec (team @ 1a2b3c4)`),
and a skill they use that only your project has makes them invalid.

**Shared skills.** A step of a local template may list a skill of a Shared
repository as `<alias>/<skill>` in `skills`, for instance `team/tdd`.
`template check` looks for it in the cache and reports an unknown alias, an
unknown skill, or that the Include is not fetched yet. The skill's `SKILL.md`
is put in the prompt as for a local skill, under its absolute path in the
cache, and Claude Code and Copilot CLI steps may read the rest of the skill's
directory there (`--add-dir`). The agent check of an Included trigger gets the
same access to its Include's extraction.

**What a Workflow freezes.** A Workflow that uses an Include freezes its
commit at launch. A Retry, a Resume or a Takeover reads the frozen commit,
never the ref again, and fetches only if that commit is no longer in the cache.

**Included triggers.** The triggers an Include lists appear in the Triggers
list with the project's own and are armed like them. A local trigger may also
launch a template an Include brings, or a local template that lists Shared
skills. **Arming freezes the Include commit** and shows, as texts to review,
the trigger, the template, every skill and the script of a command trigger,
the ones of the Shared repository with the path `<alias>/…`. The Trigger
manager only reads the cache: its checks and launches use the armed commit and
never fetch, so a Trigger runs nothing you have not read. After a new commit
(fetched through the button) that changes one of those texts, the trigger is
**needs review** until you arm it again; when the Include or the trigger's name
disappears from `includes.yaml` it is **removed**. An Include that is not
fetched makes the triggers that need it invalid until you fetch it.

## Triggers

A **Trigger** launches a Workflow by itself when a condition is met: a cron due
time, the end of another Workflow, the result of a command, what an agent
finds. It
is a versioned file of your repository, like a template:
`.encordia/triggers/<name>.yaml` at the repository root, the file name
without `.yaml` being the trigger's name (`.yaml` only, directly in that
directory). It launches only a Workflow of **one template of the same
repository**, never a bare session or any other action, and it does
nothing on a machine until a user **arms** it there (ADR 0042). Design notes
and sequence diagrams (in French):
[`docs/triggers-design.md`](triggers-design.md).

### File format

```yaml
version: 1                  # required
description: ...            # optional
when:                       # exactly one kind
  cron: "0 3 * * 1-5"
template: deps-update       # the template to launch, of the same repository
name: "deps {{scheduled-at}}"   # optional, may hold markers
inputs:                     # a text for each Workflow input of the template
  scope: Cargo.lock and web/package-lock.json
```

The top-level keys are `version`, `description`, `when`, `template`, `name`
and `inputs`, and no others. `inputs` gives, as a fixed text or one with
markers, **every** Workflow input id the template declares and no other
(`inputs: {}` or no `inputs` for a template with none). The target template
must be valid and must not use the deprecated step `input`, since a trigger
can only give Workflow inputs. Gates and interactive steps are allowed: the
Workflow then waits for the user. The Workflow's directory is never in the
file: it is a local choice made when arming. `name` defaults to
`<trigger> <YYYY-MM-DD HH:MM>` at the launch's local time; a name's control
characters become spaces and it is cut to 100 characters, never refused.

**Markers.** `{{name}}`, with the id syntax of Workflow inputs (`a-z`, `0-9`,
`-`), is replaced in `name` and in the `inputs` values only, in one pass (an
inserted text is never read again) and is capped at 64 KiB. Every Occurrence
(below) provides `{{key}}` and `{{subject}}` (empty without a Subject), and
each kind adds its own values.

**`cron`**: a five-field expression `minute hour day-of-month month
day-of-week`, in the local time of the machine that runs `serve`. It takes
numbers only (day of week `0` to `7`, both Sunday), `*`, ranges `a-b`, lists
`a,b` and steps `*/n` and `a-b/n`; names (`MON`), macros (`@daily`) and `L`,
`W`, `#`, `?` are refused. When both day fields are restricted, a day matches
if either does (Vixie's rule). A due time that does not exist at a
daylight-saving change is skipped, and a repeated hour fires once, at its
first pass. Key: the due time in RFC 3339 with its offset. No Subject. Value:
`{{scheduled-at}}` (`YYYY-MM-DD HH:MM`, local time).

```yaml
# .encordia/triggers/nightly-deps.yaml
version: 1
description: Update the Rust and npm dependencies every weeknight
when:
  cron: "0 3 * * 1-5"
template: deps-update
name: "deps {{scheduled-at}}"
inputs:
  scope: Cargo.lock and web/package-lock.json, within the declared ranges
```

**`workflow_end`**: `template: <name>`, the watched template of the same
repository, and `status:` (a non-empty list of `done` and `failed`, `[done]`
by default; a cancelled Workflow never triggers, so `cancelled` is an error).
Key and default Subject: the ended Workflow's id. Values: `{{workflow-id}}`,
`{{workflow-name}}`, `{{workflow-status}}` and `{{deliverable-<step>}}` for each
step of the watched template (validation checks the step exists; a step with
no deliverable, or that is not `done`, gives an empty text: a failed step's
deliverable is never handed on). A Workflow that fails, is retried and ends
`done` has one key: with `status: [failed, done]`, only its first matching end
fires. Two triggers whose `workflow_end` edges form a cycle (a template that
launches itself included) are refused on the first one that closes it.

```yaml
# .encordia/triggers/spec-to-impl.yaml
version: 1
description: Implement each spec as soon as feature-spec has published it
when:
  workflow_end:
    template: feature-spec
    status: [done]
template: feature-impl
name: "impl — {{workflow-name}}"
inputs:
  spec-issue: "{{deliverable-spec}}"
```

**`command`**: `serve` runs a program every `every` and turns what it prints
into Occurrences, so a free script detects what needs doing and the Workflow
spends tokens only then.

```yaml
when:
  command:
    run: [./scripts/check.sh, --quiet]   # argv, never a shell
    every: 5m                            # optional, 1 minute at least; left out: manual only
    timeout: 2m                          # optional, 1 s to 10 min, 60 s by default
    mode: edge                           # optional: edge (the default) or structured
    on: failure                          # edge mode only: failure or success
```

`run` is the program and its arguments, one per value: Encordia never runs a
shell (write `sh -c` yourself when you want one, and it is armed too). The
program is looked up on `serve`'s `PATH`, or taken relative to the project root
when it holds a `/`. It runs in the project root with `serve`'s environment,
its stdin closed and a process group of its own, and its stdout and stderr are
read up to 64 KiB each. Past `timeout`, and when the trigger is disarmed or
armed again, the pause turns on or `serve` stops, the process group gets
`SIGTERM`, then `SIGKILL` 3 seconds later. The first check starts at once after
the Arming, then every `every` since the last one started; a check that falls
due while the previous one still runs is skipped. A script of your repository
that `run` names (the program when it holds a `/`, or any other word naming a
file inside it) is one of the armed texts: changing it makes the trigger
"needs review". The files it reads or runs in turn are not covered. A missing
program or a timeout is a **Trigger check failure**: it is recorded on the
trigger's page and the trigger stays armed.

- **Edge mode** (`mode: edge`, the default, with `on: failure | success`)
  fires once on the transition into the result `on` names, or on the first
  result after the Arming when it matches (there is no Baseline check: the
  previous result is unknown). Key: `exit:<n>@<check date, RFC 3339>`. No
  Subject. Values: `{{stdout}}` and `{{exit-code}}`.
- **Structured mode** (`mode: structured`, with `values: [...]`, required and
  possibly empty, in place of `on`) reads the command's stdout: one JSON line
  `{"key", "subject"?, "values"}` per Occurrence. `key` is a non-empty one-line
  string, `subject` an optional one-line string, and `values` an object of
  strings that holds every declared value (an undeclared value is ignored).
  Blank lines are ignored. A non-zero exit is a Trigger check failure with
  stderr's last line, and the output is then not read; a bad line is a failure
  with its line number, while the other lines still count; so is an output
  longer than 64 KiB, which loses its end. The values are the markers
  `{{key}}`, `{{subject}}` and each declared value.

```yaml
# .encordia/triggers/rebase-my-prs.yaml
version: 1
description: Rebase my pull requests that are behind their base
when:
  command:
    run: [./scripts/prs-behind.sh]   # prints one JSON line per pull request
    every: 15m
    mode: structured
    values: [title, base]
template: rebase-pr
name: "rebase #{{subject}} {{title}}"
inputs:
  pr: "{{subject}}"
  base: "{{base}}"
```

```json
{"key": "7@3f9c2ab", "subject": "7", "values": {"title": "Fix the cache", "base": "main"}}
```

Here the key names the pull request and its head commit, so a new push is a
new Occurrence, and the Subject is the pull request, so one Workflow runs per
pull request at a time (the next pushes wait, then one Workflow takes the most
recent). A script such as `gh pr list --json ... | jq -c ...` does the job.

**`agent`**: when judgement is needed (drafts, labels, ambiguous cases), `serve`
runs a short autonomous session every `every`, and what the agent finds are
the Occurrences. It costs tokens at each check, so use a `command` when a
script can tell.

```yaml
when:
  agent:
    every: 30m                                # optional, 1 minute at least; left out: manual only
    source: opencode                          # claude-code, omp or opencode
    model: anthropic/claude-haiku-5-5
    effort: low
    permissions: all                          # optional, default: default
    skills: []                                # optional
    values: [pr, branch, base]                # required, possibly empty
    prompt: |
      List the open pull requests authored by the gh user that are behind
      their base... Change nothing.
```

`source`, `model`, `effort`, `permissions` and `skills` follow the rules of a
step, errors included (OpenCode's `provider/model` and no `edits`, a skill that
is in neither `.agents/skills/` nor `.claude/skills/`), and the session is
always autonomous, in the project root. There is **no `timeout`**: a check
runs until its process exits, and stopping `serve`, the pause and disarming
kill it. The directory of each of its skills (`SKILL.md` and every other text
file) is armed with the trigger. Encordia appends to your `prompt` the path of
each skill, the deliverable instruction of a step, the format of an
`occurrences` block (next to the `items` block of a step that others repeat
over) and the declared `values`; the keys already consumed are never sent,
deduplication stays Encordia's. The agent gives its Occurrences in one fenced
block inside its deliverable, one JSON line each, with the lines of a
structured command:

````text
```occurrences
{"key": "pr-7@3f9c2ab", "subject": "pr-7", "values": {"pr": "7", "branch": "fix-cache", "base": "main"}}
```
````

When the process exits, Encordia indexes the Source and reads the last
Marked reply of the session's main agent. An empty block means nothing was
found. A non-zero exit, no Marked reply, no block, several blocks and a bad
line are Trigger check failures (the good lines still count).

Each check is a session **outside any Workflow**. It is linked to its trigger
and counted in the project's Stats (and in the Home's Activity) as out of
workflow, so its cost shows without polluting the Workflows list, the Home's
Workflows in progress or a template's series. In the session lists and on the
session page it carries a "trigger check" badge that links to the trigger's
page, and the trigger's page shows the total cost of its checks (Recorded
cost before Estimated, with a `+?` when calls of an unpriced model are missing
from it) and their sessions, so you can decide whether a script would do. The
Baseline check at arming is such a session too, and it is paid.

Examples above pass `encordia template check` in a repository that has
`feature-spec`, `feature-impl` and the templates they launch (one Workflow
input, `scope`, for `deps-update`). A trigger file is validated strictly like a
template (ADR 0007, supplemented by ADR 0044): an unknown key, a `when` with
zero or several kinds, an unknown template, a missing or unknown input, a
marker that names no value, a bad cron expression and a cycle are errors with
their line, listed under `trigger <name>:` by `template check`, and an
invalid trigger cannot be armed:

```text
trigger nightly-deps:
  ok (cron, launches deps-update)
trigger spec-to-impl:
  ok (workflow_end, launches feature-impl)
2 trigger(s) checked, 0 invalid
```

### Arming and needs review

Arming is done per machine, from the project page of the web UI only (a
"Triggers" section with Arm, Re-arm and Disarm on each row). The dialog shows,
for each text, the diff between what was armed and what is there now (a first
Arming shows every file as added), the file's errors (Arm is off while there
are any) and the local choice: the project root or one of its worktrees, or a
**new Workflow worktree** from a Start point (the Default branch by default),
made at each launch from the armed ref, which must then be clean. When the
template has a `start_from` (see Start ref, below), the dialog shows the fixed
line "Workflow worktree from `<start_from>`" instead of that choice. A launch
of such a trigger that is refused because the fetch fails or the ref does not
resolve is recorded as a `refused` Firing (once per reason, not at every check) and
keeps its Occurrence key, so every Trigger check retries it. For a
structured command or an agent, the dialog also has an "Include current
occurrences" box (see Baseline check below).

What you accept is the trigger file, the launched template and every text file
of the directory of each skill of its steps (and of its agent: `SKILL.md`,
scripts, reference files), as they are now. When the texts pass 100 KB in
total, the dialog lists the later skill files by path and status only, with a
"Load content" button that shows their diff; they are armed in full all the
same. Before every check and every launch, Encordia reads them again: **any
difference**, a skill added or removed included, makes the trigger **needs
review**. No check runs and nothing launches until it is armed again, so a
`git pull` never runs unread work. Only the current armed version is kept, and
re-arming keeps the consumed keys, the Firings and the pending Occurrences. A
request to arm sends the fingerprint of the files it displayed, and the server
answers `409` without arming anything when they changed in the meantime. A
trigger whose file is deleted is disarmed (state `removed`, its history stays
readable, also when it was disarmed by hand before), a renamed file is a new,
unarmed trigger, and an armed trigger whose file becomes invalid stops being
checked until it is fixed and reviewed again.

> **Team warning.** A trigger is shared through git but armed on each machine.
> If two teammates arm the same trigger, each one's `serve` launches its own
> Workflow: duplicates are accepted and the dialog warns about them.

### Occurrences, Subjects and Firings

Each **Trigger check** (a cron due time is reached, a Workflow ends) yields
**Occurrences**: a key, an optional **Subject** (what it is about: here, the
ended Workflow) and values. Encordia, never a model, deduplicates them: a key
that was **consumed** never launches again, and keys are kept forever. Each
Occurrence gets one **Firing** with an outcome:

- **launched**: a Workflow was created through the same launch path as the Run
  box. Its key and every pending key of its Subject are consumed, with the
  values of the most recent one. The Workflow, its Firing and the keys are
  written in one transaction, and the Workflow's page says "Launched by
  trigger `<name>`" with its key and Subject.
- **deferred**: a Workflow of the same trigger and Subject is `running` or
  `waiting` (`stopped`, `failed`, `done` and `cancelled` do not block). The key
  stays unconsumed and the Occurrence pending, and it is retried when the
  blocking Workflow leaves `running` and `waiting`. Two ended Workflows have
  two Subjects, so they give two Workflows in parallel. **A deferred cron due
  time lapses**: it is not kept, and its Firing says so.
- **refused**: the launch path refused it (an invalid template, a removed
  skill, an unindexed Source, a missing directory, a blank input...). The key is
  not consumed and nothing stays pending. A refusal is recorded once per reason
  (the same reason over several checks is one Firing; a launch or a re-arming
  resets it), and for a cron due time or a Workflow end, which never come back,
  the Firing says it is lost.

The trigger's page (`/projects/:projectId/triggers/:name`) shows the Firings,
the pending Occurrences, the Trigger check failures and the missed ends (and,
for an agent, the cost and the sessions of its checks). A
triggered Workflow is an ordinary Workflow: it costs and counts in the Stats
like any other.

### Check now, and manual-only triggers

An armed `cron`, `command` or `agent` trigger has a **Check now** button, on
its row of the project's Triggers section and in the header of its page. It
makes a **Manual check**: for `cron`, one Occurrence at once (key
`manual:<time>`, `scheduled-at` set to the time of the click) while the next
due time stays where it was; for `command` and `agent`, the same check as a
due one (same Occurrences, same rules on Subjects and consumed keys), and
its start becomes the base of `every`. While a Baseline check is pending, the
click makes that Baseline check. The button is greyed, with the reason, when the
trigger is not armed, needs review, is invalid or removed, the Trigger pause is
on or a check of that trigger is running; on an `agent` trigger it says that it
starts a paid session. The Last check and each Firing say "by hand" when a
Manual check made them. The API is `POST
/api/projects/{id}/triggers/{name}/check` (`202`, then `trigger-change`; `404`,
`409`, `422`).

Leave `every` out of a `command` or `agent` trigger and it is **manual only**:
it is checked only by Check now, its row says "Manual only", it has no Next due
time, no Baseline check and no "Include current occurrences" box, and the first
check handles everything that exists then. A `gh` script in structured mode
that prints one Occurrence per review comment to handle, with the pull request
as Subject, then gives one Workflow per pull request when you press the
button. A present `every` is still validated.

### Baseline check

Arming a structured command or an agent runs a **Baseline check**: the
Occurrences present at that moment are consumed without launching anything, so that arming a
"rebase my PRs" trigger does not launch ten Workflows at once. Tick "Include
current occurrences" in the dialog to launch them instead. The Arming is
recorded at once and the first check starts straight away; every check of that
Arming consumes its keys and launches nothing until one succeeds (exit 0 and no
bad line): a failed one is a Trigger check failure like any other, and the
Occurrences already pending wait for it too. For an agent, the Baseline check
is a **paid session** (the dialog says so next to the box). Re-arming runs it
again, unless the box is ticked. `cron` and `workflow_end` need none (only due times and
Workflow ends after the Arming count), nor does edge mode.

### The pause, and no catch-up

The **Trigger pause** ("Pause all triggers" on the project page, global to
every project and kept across restarts of `serve`) suspends every Trigger
check. While it is on, or while a trigger needs review, nothing launches and
pending Occurrences stay pending until it is lifted or the trigger armed
again. A Workflow that ends meanwhile gives no Occurrence: the trigger's page
says "missed: Workflow `<id>` ended while paused" (or "needing review"), and it
does not chain later. **Nothing is caught up** while `serve` is off or the
triggers are paused: a cron due time that passed then is lost, and a cron due
time only counts if it falls after the Arming. Likewise only Workflows that
ended after the Arming count for a `workflow_end` trigger.

Known limits: teammates who arm the same trigger launch duplicate Workflows;
a Workflow end during a pause does not chain; `gh pr checkout` fails in a
Workflow worktree when the PR's branch is checked out elsewhere (the root
included), so that Workflow fails at its first step with git's message; and
Firings and keys are kept forever.

## Workflows

A **Workflow** is one execution of a Template, run by `serve` (ADR 0008).
This version runs **autonomous** and **interactive** steps, steps that
**repeat** over a list of items (one at a time, or at once in git worktrees
for a **parallel** step), and can **retry** a failed step and
**resume** a stopped Workflow (this repository's own `feature-impl.yaml`
launches).

**Repeated steps.** A step with `for_each: <step>` needs that step (no need
to list it in `needs`) and runs once per **item** listed in that step's
deliverable, one session per item. The deliverable must hold exactly one
fenced ```` ```items ```` block, a YAML list of items. An item has an `id`
(the step id rule), optional `needs` on other items of the block and a
`prompt`, and no other key: a step key such as `model` or `permissions` is
"not allowed in an item", since what a session may do comes from the
repository, never from a model's output. Encordia adds the format, with
an example, to the prompt of every step another step repeats over, so the
template only says what the items are (one per ticket, say):

````text
```items
- id: t101
  prompt: Implement ticket #101, "Parse the items block".
- id: t102
  needs: [t101]
  prompt: Implement ticket #102, "Run one session per item".
```
````

The block goes inside the step's marked deliverable (between the
`<deliverable>` lines, see Deliverables below; a block left outside the tags
is a missing block) and is checked strictly, like a template, when that
step's deliverable is read, and every error is reported at once with its line
(counted inside the block): no `items` block or several, an empty list, a
missing or empty `prompt`, a missing or duplicate `id`, an unknown need, a
cycle, an unknown key. An autonomous step whose block is invalid fails with
`invalid items block:` and the errors, before its gate if it has one (its
deliverable is kept, so you see the block the errors are about; a
refused gate checks the corrected deliverable again). **Step done** on a
step you end yourself (interactive, or taken over) whose marked deliverable
holds no valid block is refused (`409`) with the errors and the step keeps
waiting, so you ask the agent to fix the block in the same session. Once
the step is `done`, its items are frozen with the Workflow: the repeated
step runs the list that was approved, whatever the session writes later.

The repeated step starts when its needs are done and runs its items one at
a time (they share the Workflow's directory; a parallel step, below, does
otherwise), in an order their `needs`
allow (list order breaks ties), each exactly like a step (its Source,
model, effort, permissions and skills). An item's prompt is the step's,
with the deliverables of the step's `deliverables_from` (never the other
items' deliverables), then a last `## Item <id>` section holding the item's
prompt verbatim. An item has the step statuses; the step's status follows
its items: `waiting` if one waits, else `running` if one runs or a pending
one has its needs done, else `stopped` if one is stopped, else `failed` if
one failed (nothing else can start), else `done` when all are, else
`pending`. A failed item does not stop the step: the items that do not need
it go on, one at a time, and the items that need it stay `pending`. When
every item is done the step is `done` and the steps after it receive every
item's deliverable, in run order, each under a `#### <item id>` heading
inside the step's `### <step id>` block. A gated repeated step asks one
gate per item, and a refusal resumes that item's session. An interactive
one opens one Terminal per item (the Source's own interface, with the
step's prompt and the item's section), ended with **Step done**, which opens
the next item's Terminal. A repeated step has no action of its own:
**Approve**, **Refuse**, **Step done**, **Reopen terminal**, **Take over**
and **Retry** go through the item (`.../steps/{step}/items/{item}/...`),
and the step routes answer `409` (`step "<id>" repeats: act on one of its
items`). A failed item taken over and ended with **Step done** lets the
items that needed it run.

**Parallel steps.** A `for_each` step marked `parallel: true` (ADR 0013)
runs its independent items at the same time, each in its own **item
worktree**, instead of one by one in the Workflow's directory. It needs
`git` in the `PATH` of `serve`, a git repository and a Workflow directory
that is a git working tree: a launch, a Retry or a Resume of a template
with a parallel step answers `422` otherwise, with a message for each of
these three, and Encordia never falls back to running the items one at a
time. When an item becomes ready, Encordia creates, with your `git` (one
value per argument, never a shell), the worktree `<data dir>/encordia/worktrees/<workflow id>/<item id>`
(the data directory is the Archive's) on a new branch
`encordia/<workflow id>/<item id>` started from the `HEAD` of the
Workflow's directory (a detached one included), and the item's session runs
there; a worktree or branch that cannot be created (a leftover directory,
an existing branch) fails the item with git's message. The item's prompt
gets, just before its `## Item <id>` section, an instruction: it works in
its own worktree and branch, must commit all its work, must not switch
branch nor push, and Encordia merges the branch.

`serve --max-parallel-items <N>` (an integer, at least 1, default 3; a lower
value or a non-integer is refused at startup) caps the items of parallel
steps that are active at once, all Workflows together: an item `running` or
`waiting` for you takes a place, one waiting for its gate, done, failed or
stopped holds none. The ready items of parallel steps wait in one queue for
the whole `serve`, first ready first served (the run order of a step's items
breaks ties), and each freed place starts the head. Steps that are parallel
through `needs` and the items of a step that is not parallel are not
limited, and your own actions (Refuse, Take over, Retry, Reopen terminal,
Resume) are never queued nor refused: the place they take only delays the
next automatic start.

When an item becomes `done` (its process exits for a step without a gate,
its gate is approved, or **Step done** ends it), Encordia merges its branch
into the Workflow's directory with `git merge --no-ff` (message `Merge item
<item id> of step <step id> (Encordia workflow <name>)`; nothing is merged
for a branch with no new commit), removes the worktree and deletes the
branch (a removal that fails is logged, the item stays `done`), then starts
what needs the item. The git operations of a Workflow never overlap.
The item's panel then says how it was merged under **Merge** ("Merged as"
and the short sha of its merge commit, the full one in the tooltip, or
"Nothing to merge (no commit)"), its Branch and Worktree marked
`(removed)`, and its node on the graph carries a **merged** or **nothing
to merge** badge.
Encordia never stashes, commits or forces anything for you, so an item that
cannot be merged cleanly **fails**, a conflict of an autonomous item aside
(below): when its session ends with uncommitted
changes in its worktree (anything `git status --porcelain` reports,
untracked files not ignored included) it fails before its gate with
`uncommitted changes in the item's worktree: <files>`, its deliverable kept
but not handed on; the worktree is checked again when the item is done, and
then, for an item with a commit to merge, the Workflow's directory is
checked for tracked uncommitted changes (`the workflow's directory has
uncommitted changes: <files>`). A merge that conflicts is aborted (`git
merge --abort`), the Workflow's directory left as it was and the worktree
kept. For an autonomous item that is a Conflict resolution, not a failure
(below); for an interactive or taken-over item "Step done" answers `409`
with `merge conflict: <files>` and the item keeps waiting in its Terminal.
An abort that fails adds `; the merge could not be aborted:` and git's
message (the directory is then left mid-merge for you to abort) and fails
an autonomous item instead of resolving it. Any other git
error during the merge (no identity, a hook, an untracked file the merge
would overwrite) aborts it and fails the item with git's message. A failed
item leaves the items that need it `pending` and the independent ones go on.

**Conflict resolution** (ADR 0028). Items that run at the same time often
touch the same files, so when the merge of an autonomous item conflicts (at
the end of its process for a step without a gate, or after you approved its
gate, which still answers `204`) Encordia resolves it once, in the
background, instead of failing the item. It resumes the item's own session,
never a fork, in the item's kept worktree, with the step's own Source,
model, effort and permissions, and sends it one fixed instruction: merge the
commit the Workflow directory's `HEAD` was at when the merge conflicted
(named by its sha, a detached `HEAD` included) into your branch, resolve
the conflicts in the listed files keeping the intent of both sides, commit
the merge, do not switch branches and do not push; no deliverable is
needed. The item stays `running`, keeps its place among the
`--max-parallel-items` and is not asked for a second gate. When the session
ends Encordia checks, in this order, that it exited with code `0`, that
its worktree has nothing uncommitted and that the sha is now an ancestor of
the item's branch, then merges the item again with `--no-ff`: if that
passes the item is `done` like any merged item, with nothing left for you
to do. Otherwise it fails, with its worktree and branch kept, as
`conflict resolution failed: <reason>` (`opencode: <message>` for an
OpenCode step's own error), `uncommitted changes in the item's worktree:
<files>`, `conflict resolution did not merge <sha>` or, when the merge
conflicts again, `merge conflict after a conflict resolution: <files>`:
one resolution per conflict, never a second. The resolution uses the step's
own permissions and never more: **a step whose permissions do not let its
session run `git` unattended (oh-my-pi's `edits`, which refuses `bash` in a
non-interactive run, or `default` under restrictive settings of the Source)
will not resolve**, and its item fails with one of those reasons
(usually `conflict resolution did not merge <sha>`; its session says why).
What you see: the item's panel has a **Conflict resolution** field (its
state, the short sha and the files, kept after the item is done), its node
on the graph a **resolving conflict** badge while it runs and **conflict
resolved** afterwards, the Usage tab and the template's "Per step" rows a
**Conflict resolutions** counter, and the resolution's LLM calls are part
of the Rework cost (its time without activity counts as other waiting
time). The item's Step diff stays what it was before the failed merge. Only
a conflict triggers it: uncommitted changes, any other git error, and the
items you hold (interactive or taken over) are unchanged. There is no
template field or option to turn it off, and Encordia itself still never
commits anything: the commits are git's merge and the session's.

The way out is the one of any failed item. **Refuse** resumes the item's
session in its worktree. **Take over** resumes it, never a fork, in its own
worktree, where you fix things (commit, resolve the conflict); **Step done**
then merges the branch again and counts as the item's approval (the
worktree and the branch are removed, what needs the item starts). When that
merge finds a problem, "Step done" answers `409` with the reason (the
conflicting files named), the repository is left as it was and the item
keeps waiting in its Terminal. **Retry** of a failed item removes its
worktree with `--force` and deletes its branch with `-D` (the failed
attempt's commits are on no branch any more: Take over is the way to keep
them), then starts a new session, built from the prompt, in a new worktree
started from the current `HEAD` of the Workflow's directory; the done items
and the running ones are untouched, and a git failure while removing
answers `500` and starts nothing.

An interactive parallel step opens one Terminal per active item, as many
at once as items are ready, each in the item's worktree (Reopen terminal and
a `/clear` follow the item's session, resumed there); **Step done** merges
that item and leaves the others untouched. **Stop**, and the end of
`serve`, kill the processes and close the Terminals of every step and
item and keep the worktrees and branches. **Resume** puts each stopped item
back where it was: one that waited for its gate waits again in its kept
worktree, one that waited for you gets its Terminal back on its session in
that worktree, one stopped during its Conflict resolution is merged again
in that worktree (what its session already committed is kept; if the merge
conflicts again a new resolution starts against the `HEAD` of that moment),
and one whose process the stop killed runs again in a new
session in a **new** worktree (the old one removed with `--force`, even
when it is already gone, its branch with `-D`, a new one created from the
current `HEAD` at the same path and branch name); the `pending` items whose
needs are done start through the limit, so a Resume never bypasses it.
Refuse, Reopen terminal and Take over of an item, and Resume of a Workflow,
answer `422` (`directory <path> does not exist`) when the recorded worktree
of an item that waited for its gate or for you, or is to be merged again, is gone, and change nothing:
a session never resumes somewhere else than where its work is. Items of a
step that is not parallel get no worktree and no instruction, and the
directories the Run dialog offers never include anything under the
worktree root.

**Interactive steps.** An `interactive: true` step starts like any other
once its `needs` are done, but instead of a background process it opens the
Source's own interface in a **Terminal** of `serve`, in the Workflow's
directory, with the step's prompt as the first message (the same prompt as
an autonomous step; its deliverable note adds "when the user ends this
step"). The step and the
Workflow are then `waiting` for you: the step row shows its Terminal
(`terminal: {id, state}`) and `waiting_for: user`. Approve and Refuse do not
apply to it. If the Source's process ends (you quit it, it crashes), the
step stays `waiting` and its Terminal reads `exited` until it is closed. A
Terminal that cannot start (program not in the `PATH` of `serve`, directory
gone) fails the step with that reason. Its session is the step's session,
not a Session you launched. **Step done** ends the step: Encordia reads the
last Marked reply of its session as of that click (it asks the writer to
index the Source first, so the deliverable you just saw is the one handed
on; it cannot know whether the agent is still answering, in which case the
last Marked reply already written is; a question asked after the
deliverable does not overwrite it), the step is `done` (ending it is its approval: no gate), the steps that
need it start, then its Terminal is closed. It works whether the Terminal
is running, exited or already closed. Without a Marked reply (yet) it
answers `409` and the step stays `waiting`: ask the agent for its
deliverable between a line `<deliverable>` and a line `</deliverable>`, in
the same Terminal, and try again. If you closed the
Terminal or quit the Source, **Reopen terminal** resumes the step's session
in a new Terminal, with the step's own flags (model, effort, permissions)
and no prompt: the session does not get its first message twice. While the
Source still runs, reopening hands back that Terminal and starts nothing,
so a session never has two processes. A `/clear` in the Terminal starts a
new session: the step follows it (**Step done** reads that conversation,
Reopen resumes it) and the earlier sessions are no longer linked to the
step. The Workflow page has the buttons for all this (see below).

**Takeover.** You can take over an autonomous step that `failed` with a
session, or that is `waiting` for its gate, to finish it by hand. Encordia
resumes its session (never a fork: the conversation goes on) in a step
Terminal, in the Workflow's directory, with the step's own flags (model,
effort, permissions) and no prompt. Once the Terminal is open the step is
`waiting` for you (`waiting_for: user`) and records the date of the
Takeover (`taken_over_at`); a failed step keeps its failure reason, and a
failed Workflow is `waiting` again, with no end date. A taken-over step
ends like an interactive one: **Step done** approves it (a gated step needs
no second approval) and hands on its last Marked reply, even one written
before the Takeover;
Approve and Refuse answer `409`, and Reopen terminal works as for an
interactive step. A Workflow `serve` no longer holds (it failed, or `serve`
was restarted since) is loaded back from the Archive, the skills of its
`pending` steps (the ones that may still start with a prompt) looked up
and read again in the project's root. Not possible (`409`) for an interactive step,
one that is `pending`, `running`, `done` or `stopped`, a step already taken
over or with no session, a stopped Workflow (resume it first), a
session the Archive does not hold, or one a Terminal already runs. `422`
when the program is not in the `PATH` of `serve`, the directory is gone or
a skill of a `pending` step is gone or cannot be read. A launch error changes nothing.

**Running one.** A valid template's page in the web UI has a "Run" button.
It opens a form: an optional **Workflow name** (left empty, it becomes
`<template> <YYYY-MM-DD HH:MM>` in the local time of `serve`; names need not
be unique), the working directory (the project's root, one of its worktrees or
a **New Workflow worktree**, below), then one required multi-line field per **Workflow input** the
template declares, in its order, labelled with its question, then one required
multi-line field per step that declares an
`input`, in the template's order, labelled with the step's question (no
field for a template whose steps ask for nothing). Submitting records the
Workflow in the Archive, with the template's text and the input texts (the
Workflow inputs included)
**frozen** as they were (editing the file later changes nothing for that
Workflow; a different text means a new Workflow), starts every step whose
`needs` are done and opens the Workflow's page. A refusal (a blank text,
named by its step, for instance) shows under the form and creates nothing.
Several Workflows can run at once. Every step runs in that one directory,
except the items of a parallel step, which each run in their own worktree
(see Parallel steps).

**New Workflow worktree.** The working-directory choice "New Workflow
worktree" runs the Workflow apart from the project's other directories, so the
root's `HEAD` is never moved under your feet and two Workflows can run side by
side. It shows a **Start from** select: the **Start points** Encordia reads
from git when the form opens (and again when the repository changes), never
fetching. The Default branch (`origin/HEAD`, else `origin/main`, else
`origin/master`) comes first, selected, and always counts; then every local
branch, which is a **Clean branch** (selectable) only when it has an upstream,
is neither ahead of nor behind it as of your last fetch, and the directory
where it is checked out, if any, has no uncommitted file. A branch that is not
clean stays in the list, greyed out with its reason (`2 behind origin/main`,
`1 ahead of origin/feat-x`, `uncommitted files in <dir>`, `no upstream`,
`upstream origin/x is gone`). The choice is disabled, with its reason, when no
start point is clean, the project has no git repository, `git` is missing or
the root is a bare repository. Submitting runs every check of a launch in an
existing directory first, then checks the start point again (it must still
exist and be clean: `400` or `409` otherwise, the server's check being the one
that counts) and creates the worktree with `git worktree add --detach` at its
commit, under `<data dir>/encordia/workflow-worktrees/<project id>/<UTC
timestamp>-<4 hex>`; a launch that fails right after that removes it. No
branch is created by Encordia: your template's first git step creates the dev
branch (`git switch -c …`), which you push for the PR from that worktree. The
items of a parallel step keep their own worktrees, start from the Workflow
worktree's `HEAD` and are merged back into it, so the root is never touched.
The Workflow's page says "Workflow worktree from <ref> (<sha7>)", and the
worktree is listed with the project's worktrees (Repository section, "New
session", Run box). Encordia never merges it and never removes it on its
own, whatever the Workflow becomes: you remove it from the Repository section
("Remove worktree", once the Workflow is no longer in progress: cancel a
stopped one first) or with `git worktree remove`. If it is removed
while its Workflow can still be retried, taken over or resumed, those answer
`422` (`directory <path> does not exist`) and nothing is recreated.

**What a step runs.** Each step is its own session (ADR 0006), started as
a non-interactive process of its Source, in the Workflow's directory
(`PWD` is set to it, for every Source: OpenCode files its session under
the directory it inherits), with `serve`'s environment, in its own process
group, without input (OpenCode's prompt is written on its input, below).
`claude`, `omp`, `opencode` or `copilot` is looked up in the `PATH` of `serve` at each
launch. For Claude Code and oh-my-pi the prompt is always the last
argument, after `--`, and every value is its own argument (no shell):

| Source | New step | Resume (refused gate) |
|---|---|---|
| `claude-code` | `claude -p --output-format stream-json --verbose --session-id <uuid> --model <model> --effort <effort> [permission flag] -- <prompt>` | `claude -p --output-format stream-json --verbose --resume <id> --model … --effort … [permission flag] -- <comment>` |
| `omp` | `omp -p --mode json --model <model> --thinking <effort> [permission flag] -- <prompt>` | `omp -p --mode json --resume=<id> --model … --thinking … [permission flag] -- <comment>` |
| `opencode` | `opencode run --standalone --session <new id> --format json --model <provider/model>#<effort> [--auto]`, prompt on stdin | the same command on the step's current session id, comment on stdin |
| `copilot` | `copilot --prompt=<prompt> --session-id <new id> --model <model> --reasoning-effort <effort> --no-ask-user --no-color --output-format json [permission flag]` | `copilot --resume=<id> --prompt=<comment>` with the same model, effort and flags |

`<effort>` is the template's level as written (`low` to `max`). oh-my-pi
has no flag to choose a session id: it prints `{"type":"session","id":…}`
as its first output line, and Encordia reads the id there (a process that
exits without printing it fails the step).

**OpenCode steps** (ADR 0026 and 0027). `opencode run` records a prompt
given as an argument between literal quotes (and twice after `--`), so the
prompt, or a refused gate's comment, is written on the process's standard
input instead, then the input is closed: the session reads it as written.
Encordia chooses the session id before the launch, in OpenCode's format,
so the step is linked to its session from the first second; a first run, a
Retry, a Resume that runs a killed step again and each item get a new id,
a refused gate continues the current one. `--standalone` gives the step
its own private OpenCode server: your shared OpenCode server is never
used or signalled, and Stop, Cancel and `serve`'s shutdown end the step's
session, a turn in progress and its tool commands included (checked by hand
with OpenCode 2.0.28: no `opencode` process of the step is left, even after
a `SIGKILL` of the client). A failed OpenCode step shows OpenCode's own
message, `opencode: <message>`, read from the last `{"type":"error"}` line
of its output, or the exit status when there is none.

**Copilot CLI steps** (ADR 0057). `model` is free text (`auto` lets Copilot CLI
pick its own model), `effort` is passed as `--reasoning-effort`. The prompt, or
a refused gate's comment, is one `--prompt=<text>` argument (so a text that
starts with `-` is never read as a flag), nothing goes on the standard input.
Encordia chooses the session id (a UUID) before the launch, so the step is
linked to its session at once; a first run, a Retry, a Resume that runs a
killed step again and each item get a new id, a refused gate continues the
current one. Encordia never passes `--trust-folder` (Copilot CLI refuses it with
`--session-id` and `--resume`): an untrusted folder does not block a prompt-mode
run, but its configuration (hooks, MCP servers) is not trusted for the step. When Copilot CLI
refuses the Effort for the model, Encordia runs the step again at once, once,
on the same session without `--reasoning-effort`, and the step (or item)
carries a **Step warning**, `effort "<effort>" is not supported by <model>: ran
with the model's default reasoning level`. Any other failure shows the message
of the last line of Copilot CLI's standard error (`Error: ` stripped) as its
reason, or the exit status when there is none. An interactive step opens `copilot -i <prompt>`
with the same session id, and a Takeover or a Reopen terminal runs
`copilot --session-id <id>` (the exact id, never `--resume`) with the step's
model, effort and Permissions flags and without a prompt.

**Effort on OpenCode.** OpenCode has no reasoning-effort flag but Model
variants: the step's `effort` is passed as `#<effort>` after the model.
When OpenCode answers that the model has no such variant (`Variant
unavailable for …`), Encordia runs the step again at once, once, on the
same session without a variant, and the step (or item) carries a **Step
warning**, `effort "<effort>" is not a variant of <provider/model>: ran
with OpenCode's default`, shown in its panel and as a "warning" badge on
its node of the Workflow graph. Every new autonomous run tries
`#<effort>` first and replaces or clears the warning; any other error
message fails the step. An interactive step, a Takeover and a Reopen
terminal run `opencode mini`, which replaces an unknown variant by itself:
no warning there.

**Permissions per Source.** With nobody to answer a permission prompt, the
step's `permissions` decide what it may do. They come from the repository,
not from Encordia: `permissions: all` lets a step run any command
unattended, so review templates like code.

| `permissions` | Claude Code | oh-my-pi | OpenCode | Copilot CLI |
|---|---|---|---|---|
| `default` (absent) | no flag: the Source's own settings apply (in print mode, what they do not allow is denied) | no flag: its own default approval mode applies | no flag | no flag: an autonomous step can neither write a file nor run a shell command |
| `edits` | `--permission-mode acceptEdits` | `--approval-mode write` | no equivalent: the template is invalid | `--allow-tool=write`: it writes files but cannot run a shell command |
| `all` | `--permission-mode bypassPermissions` | `--approval-mode yolo` | `--auto` (everything OpenCode's configuration does not explicitly deny is approved) | `--allow-all` |

On oh-my-pi, `--approval-mode write` does not approve a `bash` call of a
non-interactive run (the tool answers that it needs approval and no
interactive UI is available, and the run goes on without the command), so a
step that must run commands needs `permissions: all`.

**The prompt** of a step is, in this order: first what several sessions have
in common, then what varies (the expected gain from the provider's prompt cache
was not measured on OpenCode or Claude Code, see ADR 0052).

1. Each skill of the step, in the order of the Template (an **Inlined
   skill**): a line ``# Skill `<path>` `` (the path of its `SKILL.md`,
   relative to the repository root, looked up in `.agents/skills/` then
   `.claude/skills/` of the project's root), then the text of the `SKILL.md`
   without its YAML front matter (a first line `---` up to the next line
   `---`; a text with no front matter, or whose `---` is never closed, is
   kept whole). The other files of a skill (`REFERENCE.md`...) stay paths,
   read from the skill's directory. When the step has a skill, a `# Step`
   line follows the last one, so that what comes next is not read as part of
   that skill.
2. A note that the session must give its deliverable in one reply, between a
   line `<deliverable>` and a line `</deliverable>`, and that the last reply
   holding one is handed to the steps that come next (an interactive step's
   note adds "when the user ends this step").
3. The step's `prompt`, in which, in one pass, every `{{input}}` is replaced
   by the step's input when it has one and every `{{<id>}}` by the text of
   that Workflow input (nothing else is substituted: not a deliverable, an
   item's prompt or the text itself, a text inserted is never read again,
   and any other `{{name}}` stays as written; a Workflow input adds no
   section of its own).
4. The step's `deliverable` description; for a step another step repeats
   over, the items format instruction and "The items block goes inside the
   deliverable."; then, when the step has an `input` and its `prompt` holds
   no `{{input}}`, an `## Input` section with the text (the first `##`
   section, so the text is never sent twice); then, if the step receives
   any, `## Deliverables of previous steps` with one `### <step id>` heading
   per step of `deliverables_from`, in that order, holding that step's
   deliverable; for an item of a parallel step, the worktree instruction
   (its own worktree and branch, commit all its work, no branch switch, no
   push, Encordia merges it); for an item of a repeated step, a last
   `## Item <id>` section with the item's prompt.

A skill found in neither directory, or whose `SKILL.md` cannot be read as
UTF-8 text, refuses the launch, a Retry, a Resume and the Takeover of a
reloaded Workflow (`422` naming the skill). The texts of the skills are read
from the project's root each time a prompt is built, not once at launch: a
skill edited during a Workflow is taken as it is then, and one that became
unreadable makes the step (or item) that starts next fail with a reason
naming the skill; fix it and Retry. The frozen texts of the Workflow are in
every prompt built for the step: its first run, each item, a Retry, a Resume
that runs a killed step again and the Terminal an interactive step opens on
its prompt (after a `serve` restart too).

**Deliverables.** A step ends when its process exits. After a clean exit,
Encordia asks the writer thread to index the step's Source right away and
reads the session from the Archive (never from an earlier index): the step's
**Deliverable** is the content of the last **Marked reply** of the session's
main agent: a Reply that holds a line `<deliverable>`, the deliverable, then
a line `</deliverable>` (lowercase, each tag alone on its line, spaces
around it ignored; within a Reply the first opening line and the last
closing line after it delimit the content, which is kept as written without
the tags and the blank lines at its start and end). Replies after it do not
overwrite it, a newer Marked reply replaces it, a tag in the middle of a
sentence does not count, and an opening tag with no closing one, or a blank
content, is not a deliverable. There is no fallback on the last Reply. The
content is copied into the Workflow's record (without the tags), so it
stays visible even if the Source deletes the session file. A session still
missing from the Archive after 10 seconds fails the step, and so does one
with no Marked reply ("no deliverable: …"): Retry and Take over apply.
Deliverables stored before this rule stay as they are.

**Deliverable format.** A step may state `deliverable_format`, a regular
expression the whole deliverable must match (`^Statut : OK` checks the first
line, `^#[0-9]+ https://\S+$` a one-line value a Trigger passes on as an
input). `template check` rejects an expression that does not compile, on the
key's line. When an autonomous step's deliverable is read, before its gate and
before an `items` block is checked, a mismatch fails the step with
`deliverable does not match deliverable_format "<regular expression>": starts with "<start>"`
(Retry and Take over apply; the mismatching deliverable stays visible on the
failed step and is handed to no other step); Encordia never resumes the session on its own to
fix it. **Step done** on a step you end yourself (interactive, or taken over)
is refused with `409` and the same message, and the step keeps waiting, so you
ask the agent for a matching deliverable in the same session. A repeated step
has one Deliverable format, checked against each item's deliverable. A step with no
`deliverable_format` is not checked.

**Gates.** A step with `gate: true` is `waiting` once its deliverable is
read; nothing that needs it starts. On the Workflow's page, you read the
deliverable and **approve** it (the step is `done`, the steps that need it
start) or **refuse** it with a comment: the same session is resumed
non-interactively (same flags, see the table) with the comment as its
prompt, the step is `running` again, and the new deliverable replaces the
old one and is gated again. A resume that ends without adding a Marked reply fails
the step ("no deliverable: the session has no new marked reply"). An empty comment is rejected. A
repeated step has one gate per item.

**Status.** A step is `pending`, `running`, `waiting` (for its gate),
`done`, `failed` or `stopped`. The Workflow's status is derived from its
steps, never stored, with this precedence: `stopped` (it has a stop reason),
`waiting` (a gate waits for you), `running` (a step runs or can start),
`failed` (a step failed and nothing else can start), `done`.

**Failure.** A step fails, with a one-line reason shown on its page, when
its process exits non-zero (`exit code N`) or is killed (`killed by signal
N`), when its program is not on `serve`'s `PATH`, when oh-my-pi prints no
session id, when its session is not found in the Archive, or when it has no
Marked reply (no new Marked reply after a refused gate), or, for a step another step
repeats over, when its items block is invalid. The steps that need a failed
step stay `pending`; branches that do not need it keep running.

**Retry.** A `failed` step (autonomous, or interactive whose Terminal could
not start) has a "Retry" button next to "Take over" in its panel
(`POST /api/workflows/{id}/steps/{step}/retry`). Encordia runs it again in
a **new session** built from its prompt, never a resume of the failed one
(**Take over** stays the way to continue the failed session itself). The
failed session stays linked to the step as an **earlier session**, listed in
its panel with the failure it ended on. A repeated step starts again from
its failed item, the done items kept (the item has its own button and
earlier sessions). It works while other branches still run, and on a failed
Workflow, which is loaded back from the Archive and runs again with no end
date. Not possible: `409` when the item (or the step) is not
`failed`, or the Workflow is stopped (the message says to resume it first);
`422` naming a directory that is gone, a Source of the step or of a
`pending` step that this `serve` does not index, or a skill that is gone
or cannot be read (the skills of the step and of the `pending` steps are
looked up and read again in the project's root). A refusal changes nothing. A program missing from
`PATH` is not a refusal: the step fails again, as at launch.

**Resume.** A stopped Workflow (by Stop, or by a `serve` that ended) shows a
"Resume" button in place of Stop (`POST /api/workflows/{id}/resume`). It
clears the stop reason and the end date, and puts every `stopped` step back
where the stop left it: a step that waited for its gate waits for it again,
its deliverable intact; a step whose process the stop killed runs again in a
new session, the killed one staying linked as an earlier session; a step
that waited for you (interactive, or taken over) gets its Terminal back,
resuming its session, or opened with its prompt when it had none yet. Then
the `pending` steps whose needs are done start; `done` steps stay done and
`failed` steps stay failed (Retry and Take over apply). A repeated step
keeps its done items and puts its stopped items back the same way. A
Workflow stopped by an earlier version, which did not record what its steps
were doing, resumes too: its autonomous steps run again in a new session.
`409` when the Workflow is not stopped, or while its Stop is still ending
its processes; `422` as for Retry, for the steps that are neither `done`
nor `failed`. A refusal changes nothing; a Terminal or process that cannot
start fails its step with the reason, as at launch.

**Stop.** The "Stop" button of a running or waiting Workflow sends `SIGTERM`
to the process group of each running step (`SIGKILL` 3 seconds later if it
is still there), closes the Terminal of each interactive step (`SIGHUP`,
then `SIGKILL` 3 seconds later, like closing a Terminal by hand), marks the
running and waiting steps (and items) `stopped`, noting what each was doing
(pending ones stay pending) and records
the stop reason `user`. Stopping `serve` (Ctrl-C) does the same to every
Workflow, with the reason `serve`, so no step runs unattended once
Encordia is gone. A Workflow still in progress when `serve` starts (a
crash, a `kill -9`), one with a step waiting for you in its Terminal
included, is marked stopped with the reason `serve` before any request is
served: no step Terminal survives a restart, and **Resume** puts the
Workflow back in progress.

**Cancel.** The "Cancel workflow" button of a running, waiting, stopped or
failed Workflow (`POST /api/workflows/{id}/cancel`) closes it for good,
after a confirmation ("Keep workflow" backs out). A running or waiting
Workflow is stopped first, exactly as by Stop (reason `user`), and the
request answers once no step process or Terminal is left; a stopped or
failed one only records the cancellation date and keeps its stop reason,
failures and end date. Its status is then `cancelled`, which wins over every
other: Resume, Retry and Take over are refused ("the workflow is
cancelled"), and the page shows "cancelled <date>" in place of the buttons.
Its cost and time still count in the project's Stats and its template's
series (solid grey points), "In progress (N)" no longer counts it, its
sessions keep their Workflow badge and can be resumed from a Terminal as
ordinary sessions, and the worktrees and branches of its parallel items are
kept. A Cancel cannot be undone.

**Storage.** Workflows live in the Archive (schema version 8, migrated in
place from version 7 without losing a row): `workflows` (id, project,
template name and frozen text, name, directory, start and end dates, stop
reason), `workflow_steps` (one row per step: Source, status, deliverable,
failure reason, dates, the date the step was taken over, empty until a step
is, and what it was doing when its Workflow was stopped, `running` or
`waiting`, empty before a stop, and the text the user gave the step at
launch when its template asks for one), `workflow_items` (one row per frozen item
of a repeated step: its position in the block, needs, prompt, and the same
status, deliverable, failure, dates and stop note as a step, and, for an
item of a parallel step, the absolute path of its worktree and its branch,
empty for any other item) and
`workflow_sessions` (one row per session a step or item ran; the current
one is the row not replaced yet, an earlier one carries the date it was
replaced, `retry` or `resume`, and the failure a Retry replaced). Like
projects and launched sessions they are user data: `index` and the live
indexing never read, rebuild or delete them. The session of a step is an
ordinary archived session, not a launched one (no Terminal ran it); its
rows carry a `workflow` field (see Endpoints), earlier sessions included.

**Known limits.** Steps that do not need each other share one directory, so
they can collide on the same files, and the items of a repeated step that
is not parallel run one at a time in it; only the items of a parallel step
get their own worktree. A fresh worktree has none of the repository's
untracked files (build outputs, dependencies, local settings), so each item
builds from scratch unless its prompt says otherwise; an item's session can
no longer be resumed outside its Workflow once its worktree is removed (the
Sources file sessions by working directory), and a stopped Workflow that is
never resumed leaves its worktrees on disk (a Workflow worktree always does). A `serve`
started with `--source <one>` only indexes that Source, so it refuses to
launch a template with a step on the other one (`422`, naming that Source
and its steps): run Workflows with the default (both Sources).

## Serve

`encordia serve` replaces `index`/`index --watch` with one long-running
process: the same full index, then watching, while also serving the
Archive over a local HTTP API (reads, plus small writes to declare and
hide projects, to launch, resume and close Terminals and to launch, stop
and gate Workflows) with a Server-Sent Events stream of Session, Terminal
and Workflow changes and one WebSocket per open Terminal — this is what the
web UI reads from. It also runs the Workflows (see above): their step
processes are children of `serve`.

```sh
# Full index, then watch, then listen on http://127.0.0.1:4317 (default)
cargo run -- serve

# Same options as `index`: port, source, archive file, price table
cargo run -- serve --port 4400 --source claude-code --db /tmp/encordia-test.db --prices prices.json

# Cap the items of parallel steps active at once, all Workflows together (default 3, at least 1)
cargo run -- serve --max-parallel-items 2
```

It binds `127.0.0.1` only (never your network), then prints the archive
path and the link to open, which carries the access token (see below):

```text
archive: /Users/me/Library/Application Support/encordia/encordia.db
listening on http://127.0.0.1:4317/?token=<64 hex characters>
```

While it runs, stdout gets the same per-source count lines as `index` as
the startup full index finishes each source, and stderr gets the
`watching ...; press Ctrl-C to stop` line and every warning, exactly like
`index --watch`. Session changes are not printed: they go to
`GET /api/events` instead.

Open the printed link in a browser for the web UI. A menu at the top of
every page links its three entry points: **Home** (`/`), **Projects**
(`/projects`, also active on a project's pages) and **Sessions** (`/sessions`).

`/` is the **Home**, which covers every project together. Its "Workflows in
progress (N)" block lists the workflows that are `running`, `waiting` or
`stopped`, of the projects that are not hidden, waiting ones first (they need
you), then running, then stopped, the most recently launched first in each
group. A row gives the status, the workflow (a link to its page), its project
and template, a line saying what is happening (what it waits for, which steps
run, or when and why it was stopped), its Elapsed time and its Step cost; the
Home has no button, you act on the workflow's page. Below, the **Activity**
adds up the **Period** you pick, "7 days" (default) or "30 days" (`?period=30d`),
the calendar days of your time zone, today included, in four cards, each
saying in its subtitle what dates it: **Cost** (the LLM calls that started in
the Period, split into those of workflow steps and the others) and
**Sessions** (the sessions that made one, by Source and by kind: in a
workflow, launched from Encordia, or only observed) are dated by LLM call;
**Workflows** (launched, done, failed, cancelled, in progress, with their
Active time and Waiting time) and **Rework cost** (with its share of the Step
cost of those workflows) are dated by the workflow's launch, so a workflow
launched before the Period that costs inside it is in Cost, not in the
Workflows counters. "Top projects by cost" ranks the five projects that cost
the most in the Period, with their cost, their share of the Period's cost,
their sessions and their last activity; a project links to its Stats tab. The
sessions and workflows of a hidden project count in every total but are listed
nowhere on the Home, so the shares of the top may not add up to 100 %. The
Home refreshes live as sessions and workflows change.

The **Subscriptions** button, at the right of the menu on every page, opens a
modal (closing it leaves the page as it was) that shows, as an **indication
only**, the state of the Subscription each Source consumes. It has one row per
Source your `serve` indexes and whose Subscription Encordia can read, Claude
Code and OpenCode (oh-my-pi has none), with the connected account (email,
organization, account type), how the measurement was obtained (its channel,
`cache` or `token`), "as of" the time it was measured, a gauge per
**Subscription limit** (the "5-hour window", "Weekly", "Weekly (Opus)" and
"Weekly (Sonnet)" limits as a percentage used and the time they reset, and an
Enterprise account's "Monthly spend" as an amount over its limit, such as
`$352.63 / $400.00`; a limit the account does not have is not listed), coloured
green, orange and red by thirds like the "Context window" gauge, and a **Track
subscription** switch. Nothing is tracked by default: a Source that is not
tracked is never read. Turning a Source on measures it at once; turning it off
stops reading it and forgets its measurement; your choice survives a restart of
`serve`. Claude Code is read from the cache Claude Code keeps itself
(`~/.claude.json`), with no confirmation; OpenCode keeps no such state, so
turning it on first asks you to confirm what Encordia will do (it reads
OpenCode's Claude OAuth access token from `opencode.db` on each check and
sends it to Anthropic, and never stores, refreshes or writes it). When there is
no measurement, it is too old (a Claude Code cache that Claude Code has not
refreshed for over 24 hours) or Anthropic refuses the call, the row says
"unknown: <reason>", never 0 %; a window whose reset time has passed since the
measurement is greyed out with "reset since <time>, no newer measurement", and
no figure. Times are in your browser's time zone. Opening the modal asks for a
new OpenCode measurement when the last one is more than 2 minutes old; the
cache is read again every minute and OpenCode is measured at startup, then
every 5 minutes. The Home shows the same gauges in a **Subscriptions** block,
after "Top projects by cost", for the tracked Sources only; it is absent when
you track none. Both refresh live. Measurements are kept in memory by `serve`,
never archived (only your choice of tracked Sources is), and nothing is
blocked, delayed or alerted because of them.

`/projects` is the project list: one row per project (name, root path,
sessions, last activity, total cost, `~$` as soon as part of it is estimated)
that refreshes live as `serve` indexes new activity; type an absolute
directory path in "Add project" to declare a project before it has any session
(a path inside a repository declares that repository), and tick "Show hidden"
(`?hidden=1`) to list hidden projects.
`/projects/:projectId` is a project's page, with a
"Hide project" / "Unhide project" button, the session count, last activity
and cost, and four tabs (`?tab=workflows`, `?tab=stats`, `?tab=sessions`;
Overview is the default): **Overview** (a "New session" button and its
Terminals (see below), its "Repository" section and its "Templates" section),
**Workflows** (see below), **Stats** and **Sessions** (its sessions, marked
"worktree x" when they ran in a git worktree);
`/projects/none` groups the sessions with no working directory, and has
neither tabs, Repository, Terminals, Templates nor Workflows. `/sessions` is the flat list of every
session. A session page shows the Agent graph and a detail panel with the
selected agent's model, tokens, cost, and its Timeline — every Prompt,
Reply, thinking block, Tool call (with arguments and result) and
compaction summary, in session order, laid out as a chat view: Prompts
(right) and Replies (left) are bubbles rendered as Markdown (GitHub
flavour; raw HTML is shown as text), labelled by main agent or Subagent and
cut at 8 lines or 800 characters with "Show all" / "Show less"; thinking is
shown open in a lighter style; a Tool call is one line with a key argument
summary, expanded on click to its arguments and result; a compaction
summary sits under a separator — links back to its
project, and a "Resume" button. Its **Diff** tab shows the changes of the
session's whole git working tree as they are now, against the Default
branch or `HEAD`: the tracked files first (the header counts these only),
then a collapsed "Untracked (N)" section, with its own totals, that lists
the untracked files that are not ignored, each marked `untracked` (with only
untracked files changed, the tab says "No tracked changes against <base>").
A session that ran in one of Encordia's Terminals
(launched, resumed, or begun there after `/clear`) is marked "launched" in
every session list and on its page, next to the Session name if you gave
one; that mark and name are kept even if the Source deletes the session
file.

**Repository in the UI.** A project page's "Repository" section, under its
header and before its Terminals, shows one block per directory: the
project's root, then each worktree "New session" offers (never the worktrees
of a Workflow's items). A block gives the directory's name and path, then:
its HEAD (the branch, "detached at `abc1234`", or the branch with "no commit
yet"); a badge when a merge, rebase, cherry-pick, revert or bisect is under
way; a summary of the Uncommitted files ("clean", or `2 staged · 3 modified
· 1 untracked · 1 conflicted`, the kinds with none left out); how far the
branch is from its upstream ("vs `origin/feat`: +2 −1", "no upstream", or
"upstream `origin/feat` is gone") and from the Default branch (`origin/HEAD`,
else `origin/main`, else `origin/master`: "vs `origin/main`: +5 −3", or "no
default branch known"; one line when the upstream is the Default branch); the
last commit (short sha and subject); and the list of the files, collapsed,
grouped as staged, modified, untracked and conflicted (a file staged then
modified again is under both; an untracked directory is one entry; ignored
files never appear). The counts are as of your last fetch: Encordia never
fetches nor writes to your repository (it runs `git --no-optional-locks`, so
not even an `index.lock` or an index refresh), so fetch in a Terminal when
you want fresh ones. A directory that cannot be read (no git repository, a
root that no longer exists, `git` not on the `PATH` of `serve`, a bare
repository, a git that takes more than 5 s) shows "unavailable" and the
reason, and the other blocks still show; nothing is ever refused or delayed
because of it. A worktree you deleted is no longer listed, as in "New
session" and the Run dialog.
The section is read when the page opens, again when a session of any
project, or a Terminal or Workflow of this project, changes, when the browser
window gets the focus back, and when you click "Refresh".

**Worktree removal in the UI.** Each worktree block of the Repository
section, never the project's root, has a "Remove worktree" button, also on an
"unavailable" block (the Item worktrees are not in the section). It opens a
confirmation naming the worktree and its path, and saying that its branch is
kept with its commits: Encordia runs `git worktree remove` from the project's
root and never deletes a branch. The focus starts on "Keep worktree", which
removes nothing; Escape and a click outside do the same. The server decides
when you confirm, so the page reads nothing ahead:

- a running Terminal in the worktree (or under it), a Workflow in progress
  there (`running`, `waiting` or `stopped`: cancel it first) and a locked
  worktree (`git worktree lock`) refuse the removal, all at once, with a link
  to the Terminal or the Workflow. These are never forced: close the
  Terminal, cancel the Workflow, or unlock the worktree yourself;
- Uncommitted files, or commits no branch, tag or remote keeps (only on a
  detached `HEAD`), refuse it first and are counted. The dialog then shows an
  unchecked "Discard N uncommitted files and M commits on no branch" checkbox,
  and "Remove worktree" stays disabled until it is checked; the second send
  runs `git worktree remove --force`. Ignored files (`target/`,
  `node_modules`) leave with the directory without being counted, and the
  commits of a detached `HEAD` that you discard stay only in the reflog;
- a clean worktree is removed in one confirmation.

Once removed, the worktree leaves the Repository section, "New session", the
Run dialog and the accepted directories, and the Archive is unchanged: its
sessions and Workflows keep their page (a Retry, Resume or Takeover of such a
Workflow answers `directory <path> does not exist`). The CLI has no such
command.

**Templates in the UI.** A project page's "Templates" section lists the
templates found in the project's root (the main repository, even when
the project's sessions ran in worktrees): one row per template with its
name, description and step count, or "invalid · N errors" for a template
that does not validate; a template with workflows still `running`, `waiting`
or `stopped` also has an "In progress (N)" button before "Run", which opens a
small panel listing them (a coloured status dot and the name linking to the
workflow; Escape or a click outside closes it); when there is none, it says templates go in
`.encordia/workflows/<name>.yaml`. A row opens
`/projects/:projectId/templates/:name`, the template's page: its steps as a
graph laid out left to right (a step's dependants on its right, unlike the
top-down Agent graph), one node per step showing its
id, Source, model, effort, skills and badges (interactive, gate, `× <step>`
on a `for_each` step, naming the step it repeats, and `parallel`), one edge per `needs`
entry (a `for_each` step has the one from the step it repeats over),
so parallel steps sit one above the other. Clicking a step opens a side panel
(`?step=<id>` in the address) with its fields, its prompt and its
deliverable as plain text. An invalid template shows its errors, with their
lines, instead of the graph; an unknown template shows "template not
found". Templates are read from disk at each request: nothing is
archived, and the page does not refresh by itself (reload it after editing
a file).

The Steps tab also lists the Workflow inputs the template declares (id and
question; for a template whose file is gone, those of its newest Workflow's
frozen template) and, above the steps, an amber notice with one line per
warning (its line number and the deprecated step `input` it is about).

**Running and following Workflows in the UI.** A valid template's page has a
"Run" button (name and directory form, see Workflows above), and so does its
row in the project page's "Templates" section, where the same form opens in
a modal; on success you land on `/workflows/:workflowId`, and a refusal
shows the server's message (the template's errors, a Source this `serve`
does not index, a skill or a directory that is gone). That page shows the
frozen template's graph with a status badge on each step node, and a
header with the name, the template (link to its page), the project, the
directory (a button next to it opens a popover with its `cd` command, the
path in single quotes when it needs them, for example a Workflow worktree
under `~/Library/Application Support` on macOS, and a "Copy" button: you
paste the command in your own terminal, it has no trailing newline so it
does not run, and Encordia opens no terminal), the status (with the stop
reason when stopped), the dates, a "Stop" button while it runs or waits
and a "Resume" button in its place once it is stopped (the server's `409`
or `422` message shows next to it),
and a "Cancel workflow" button next to them (alone once it failed) that asks
for confirmation first (see Cancel above; a refusal shows in the
confirmation); a cancelled Workflow shows "cancelled <date>" instead, and
"failed before: <steps>" naming the steps (or items) that had failed.

Under the header, an **Inputs** section shows each Workflow input the Workflow
was launched with: its question and the text given, as plain text, never as
Markdown (nothing for a template without inputs or a Workflow launched before
they existed); a step's panel still shows only the step's own input.

A repeated step is one node, with its `× <step>` badge, until its items are
frozen; it is then replaced by one node per item (`implement · t42`) with
the item's status, linked by the items' `needs` (items without `needs` are
linked from the steps the repeated step needs, items no other item needs to
the steps after it). Clicking a step opens a panel: its status and dates, a
link to its session page (the live Agent graph, so you can watch the step
while it runs), its failure reason, its
deliverable rendered as Markdown (raw HTML is shown as text; "No deliverable yet" without one), "Approve" and "Refuse
with a comment" for a step waiting for its gate, and the step's Terminal
actions, each shown from the step row alone: **Open terminal** (a link to
the step's Terminal page) when the step's Terminal runs, **Reopen terminal**
when it waits for you and its Terminal is gone or exited, **Take over** when
the step can be taken over, and **Step done**, with the collapsible
"Deliverable" block above it (the session's marked deliverable, as the
server computes it: the text Step done would hand on, refreshed live, or
"No deliverable yet" with a hint to ask the agent for it), when it waits
for you. A step you took over carries a
"taken over" badge, in the panel and on its graph node; if it had failed,
the panel shows its reason as history ("Failed before takeover: ..."), not
as an error. The server's message for a refusal (the step moved on, a
Terminal already runs the session, a program or skill that is gone...) shows
next to the buttons. Reopen terminal and Take over land on the Terminal
page; Step done keeps you on the Workflow page. **Retry** appears next to
Take over when the step can be retried, and the panel lists the step's
**earlier sessions** (replaced by a Retry or a Resume), each a link to its
session page with the failure a Retry replaced. A step that asks for an input
shows it in full, as plain text, under **Input** in its Overview (nothing is
shown for a step that asks for none). Right after its **Session** link, the
Overview shows the **Context window** gauge of the main agent of the step's
(or item's) current session, as the Terminal's Usage section does: the
agent's Context size against its model's window (`<pct>% <size>/<window>`,
the bar green, orange or red by third), or the size alone when the window is
unknown; it shows whatever the step's status, updates live, and is absent
until the session is in the Archive, while the session loads or cannot be
read, when its main agent has no Context size and for a repeated step shown
without an item. Clicking an item opens its
own panel (`?step=<id>&item=<item>`): its status and dates, its prompt in
full (plain text), its step's input when the step asks for one, its session,
failure, deliverable and earlier sessions and, for an item of a parallel step
that has started, its **Branch** and **Worktree** (the branch name and the
absolute path of its worktree) and, once it is done, its **Merge**;
the gate and the actions above appear on the panel of each item, from the
item's own row. Clicking a step or item whose
Terminal is running goes straight to that Terminal's page; any other click
opens the panel. The panel has four tabs: **Overview** (everything above),
**Session**, the thread (Timeline) of the main agent of the step's or
item's current session, as its session page shows it, updated live while
it runs, autonomous steps included, with a link to the full session page
for its Agent graph and subagents, **Usage**: first the **Step cost** of the
step or item over every session it ran (the current one and those a Retry
or a Resume replaced, subagents included), with its Cache hit rate, the cost
by model, the cost by token kind (input, output, cache read, cache write,
and "unsplit" when oh-my-pi's recorded cost has no split) and, for a repeated
step shown without an item, the detail per item; a cost with calls of a model
the price history does not know ends with `+?` and a tooltip giving how many
calls are missing. The same tab gives the unit's **Elapsed time**, its **Active
time** and its **Waiting time** by cause (gate, user, queue, stopped, other), its
**Rework cost** (the cost of the sessions a Retry or a Resume replaced, plus that
of the calls made after a refused gate or a Takeover) and its counts of failures,
Retries, Takeovers and gate refusals; what a workflow launched before this was
recorded cannot tell reads "not recorded". The **Cache rewrites** block tells
why a step cost more than expected: the LLM calls that read less than 60 % of
the previous context of their agent (the prompt cache had been lost), how many
tokens they wrote again and what that cost, by cause: `user` (you took time to
answer or approve a tool), `tool` (a long tool outlived the Source's cache, with
the tool named), `expired` (the gap outlived it: 5 minutes for OpenCode, 1
hour for Claude Code and oh-my-pi) or `unknown`. A step with none says so. The **By Agent kind** table tells who
spent it: one row per kind of agent and model, the Main agent first, then each
Subagent type as the Source writes it, then the untyped ones, with the number of
agents and of LLM calls, their average context size, their cost, their share of
the Step cost and their Cache rewrites. Then **Current session**: what that session used so far,
summed over its agents (cost, elapsed time, input, output, cache read and
cache write tokens, LLM calls, agents), as the Terminal's Usage section shows
it, updated live; the elapsed time ticks while the step or item, or its
Terminal, runs, and **Diff**: what the step (or the item, for a repeated
step) changed in its working directory, read from git: every changed file
as a collapsible unified diff (a status glyph: `+` added, `●` modified, `−`
deleted, `→` renamed shown `old → new`; the path; `+a −d`; "binary" for a
binary file; a file of more than 400 changed lines starts collapsed), under
a header saying whether the diff is **Live** (the step still works, or waits
for you in its Terminal: it follows its work, refreshed when its session or
the Workflow changes) or **Frozen** (it stopped working: kept in the
Archive, so it survives a `git gc`, the removal of an item's worktree and
the repository itself), the number of files, the total `+x −y`, a
**Refresh** button (an edit made in your IDE sends no event) and a warning
naming any other step (and item) that worked in the same directory during
this step, whose changes may then appear here. The diff is everything git
sees between the state of the directory when the step first started and its
state now (or when it stopped): commits, uncommitted changes, untracked
files that are not ignored, changes made through Bash and your own edits;
what was already in the directory before the step started is left out, and
Encordia never touches your index, `HEAD`, refs or files to compute it. It
is frozen when the step's process exits (so at its gate you read exactly
what the session left), at "Step done", at a Stop and, for an item of a
parallel step, before its merge; a refused gate, a Take over or a Resume
makes it live again on the same base, and a Retry in the Workflow's
directory keeps it (the failed attempt's leftovers count), where a Retry of
an item of a parallel step starts over in its new worktree. A diff that
cannot be computed (no repository, `git` missing, a base pruned by `git gc`)
never fails or delays a step: the tab shows the reason instead, and a
Workflow launched before this feature says no diff was recorded. A repeated
step shown without an item says "Select an item". The same diff shows in the
Diff tab of the Terminal of the step or the item. (`?tab=session`,
`?tab=usage` and `?tab=diff` keep the tab open while you
click from node to node; the diff loads only while its tab is open.)
The project page's "Workflows" tab lists the project's
Workflows, newest first (name, template, status, launch date); when there is
none it invites you to run a template from the Overview tab. A session that ran a step shows
"Workflow <name> · step <id>" (and " · item <item>" for an item), a link to
its Workflow, in the session lists and on its page, earlier sessions
included. Every view updates live, from the `workflow-change` event.

**Access token.** Every `/api` route, read routes included, requires a
token, and refuses a foreign `Origin` or `Host` header (`403`), so no other
web page open in your browser can read your sessions (see Privacy). The
token is 64 hex characters in a file only your user can read
(`~/Library/Application Support/encordia/token` on macOS,
`~/.local/share/encordia/token` on Linux, whatever `--db` says), created by
the first `serve` and kept across restarts. Opening the link `serve`
printed once stores it in a `encordia_token` cookie (`HttpOnly;
SameSite=Strict`) and removes it from the address bar, so later visits to
`http://127.0.0.1:4317/` just work. Without a valid token the UI shows a
"Not authorized" screen and the API answers `401`. Scripts send
`Authorization: Bearer <token>` instead of a cookie:

```sh
curl -H "Authorization: Bearer $(cat ~/.local/share/encordia/token)" \
  http://127.0.0.1:4317/api/projects
```

`encordia token rotate` replaces the token and prints the token file's path.
A running `serve` keeps the old token until it is restarted, then open the
new link it prints.

**Full content, loopback only.** The UI and every endpoint below return
session content verbatim — prompts, replies and a Tool call's arguments
and result included — with nothing redacted or masked, so it may hold
secrets an agent read, ran or received. `serve` binds `127.0.0.1` only
(see above) and requires the access token: treat that port, the token
and this content like the session files on disk (see Privacy below).

**Launching and resuming sessions.** On a project page, "New session"
opens a form: Source (Claude Code, oh-my-pi, OpenCode or Copilot CLI), model (free text, with
suggestions from the models already seen in the Archive for that Source (OpenCode's as `provider/model`, the form `opencode mini` expects, hinted next to the field's label);
empty means the Source's own default), working directory (the project root,
one of the project's worktrees, or a new Session worktree, never a free
path) and an optional Session name. The worktrees offered are the ones the
project's repository registers (`git worktree add` makes one appear before
any session ran in it) and those its sessions ran in, as long as their
directory exists, never an item's. Submitting starts
the Source's own interactive interface in a **Terminal** and opens its
control screen. "Resume" on a session page does the same for that
session: `--resume` on the same session (Claude Code and oh-my-pi;
OpenCode's `--session`, below), never a fork, in the working
directory it recorded, with an optional model and Session name (an empty
name keeps the name the session already had). It is offered for sessions
that have a project; when the session is already the current session of a
running Terminal, the page shows "Open terminal" instead, and resuming it
through the API starts no second process. A session that a Workflow step
(or item) is running, or that an interactive step or item waits on, cannot
be resumed from its page: the API answers `409` and the page shows a
message naming the Workflow (and the item), where "Reopen terminal"
resumes it. The sessions of the steps
that are pending, done, failed, stopped or waiting for their gate resume
like any other.

**New Session worktree.** The working-directory choice "New Session worktree
(from `origin/main`)" starts the session apart from your other directories:
Encordia runs `git worktree add` from the project's root (one argument per
value, never a shell), on a new branch `encordia/session/<name>` that starts
at the project's Default branch (`origin/HEAD`, else `origin/main`, else
`origin/master`, as of your last fetch: Encordia never fetches, so fetch in
a Terminal first if you want it fresh), in
`<data dir>/encordia/session-worktrees/<project id>/<name>`, then runs the
Terminal there. The root's current `HEAD` and uncommitted changes play no
part, and like an item's, the new worktree has none of the repository's
untracked files (build outputs, dependencies, local settings). The "Worktree
name" field, shown for this choice only, is optional: letters, digits, `-`,
`_` and `.`, starting with a letter or a digit, at most 60 characters; left
empty, the name is the UTC time (`20261027-101530`). It is the worktree's name, not
the Session name. A name already taken, as a directory or as the branch, is
refused with its message under the form, never made unique with a suffix, and
nothing is changed. The choice is disabled, with the reason under the
fields, when the project is not a git repository, is a bare repository (not a
git working tree), `git` is not on the `PATH`
of `serve`, the repository has no Default branch, or the Repository status
is not read yet; it is offered in "New session" only, not in the Run
dialog. If the Terminal fails to start right after the worktree is made
(the program is not on the `PATH`, say), Encordia removes the worktree and
the branch it just made, so a failed launch leaves nothing. Once the session
runs, the worktree is yours: Encordia never merges, removes or prunes it on
its own, and it stays, listed in "New session", the Run dialog and the
Repository section, until you remove it with "Remove worktree" in the
Repository section or with `git worktree remove`; the branch stays until you
delete it with git.

What runs is `claude`, `omp` or `opencode`, found in the `PATH` of the shell that
started `serve` (it is looked up at each launch, so installing it while
`serve` runs is enough), as the direct child of a pseudo-terminal, with
`serve`'s environment plus `TERM=xterm-256color`, `PWD=<its directory>`
(OpenCode trusts the inherited `PWD` over its real directory, so a stale
one, that of the shell `serve` was started in, would put its sessions in
the wrong project) and `PI_FORCE_IMAGE_PROTOCOL=sixel` (oh-my-pi then
draws images, a WebP screenshot for instance, in Sixel, which the
browser's terminal shows, whatever terminal `serve` was started in). There
is no shell in
between: the model, name and session id are passed as separate arguments
(Claude Code gets `--session-id <uuid>` for a new session, `--model`, and
`--name` with the Session name; oh-my-pi gets `--model` or `--resume=<id>`,
and has no flag for a name or a session id, so its Session name is only
kept and shown by Encordia). A model is 1 to 200 characters from letters,
digits and `._-:/@[]`, not starting with `-`; a Session name is at most
100 characters, without control characters. Launching needs a Unix
pseudo-terminal: macOS and Linux only.

OpenCode (ADR 0025) runs through its minimal interface:
`opencode mini --standalone --session <id> [--model <provider/model>]`
(`mini` is the interface of OpenCode that takes a model; the model is
written `provider/model`, and one OpenCode does not know is reported by
`mini` inside the Terminal). Encordia creates the session id itself, in
OpenCode's format, so the session is a launched session, with its model and
Session name, from the moment the Terminal opens (it has no flag for a name,
so, as for oh-my-pi, the name is only kept and shown by Encordia).
`--standalone` gives each Terminal its own OpenCode server: closing the
Terminal, or stopping `serve`, stops OpenCode with it, a turn in progress
included, and your own shared OpenCode server is never used nor touched. The
Terminal follows only the session it was launched or resumed on: a session
begun there with `/new`, or in another tab of `mini`, stays an ordinary
observed session of the project. Resuming an OpenCode session from its page
runs the same command on the session's own id (`--session <session id>`,
never `-c`, which would take the directory's latest session without checking
it is free), in the directory the session recorded, and `mini` shows its
history again; the model can be changed, the Session name is Encordia's.

Copilot CLI (ADR 0056) runs `copilot --session-id <id> [--model <model>]
[--name <Session name>]`. Encordia chooses the session id (a UUID v4), so the
session is a launched session from the moment the Terminal opens. The model
suggestions are the models your Copilot CLI sessions already used, without a
provider prefix, and the field accepts `auto`. The Session name is given to
Copilot CLI with `--name`, so both show the same name. "Resume" on a Copilot
CLI session runs `copilot --session-id <session id> [--model <model>]` in the
directory the session recorded (never `--resume` or `--continue`, which could
pick another session); if a Terminal already follows that session, Encordia
opens it instead of starting another. The Terminal follows only the session it
was launched or resumed on: a session you open there with `/new`, `/fork` or
`/resume` is not followed and not marked as launched; it still appears in the
list as any session found on disk. Encordia does not detect a session already
open in a `copilot` you started yourself.

**Control screen** (`/terminals/:terminalId`). The Terminal on the left (a
real terminal emulator: colours, cursor, keyboard, paste, resized to its
panel), a side panel on the right. The header shows the project link,
Source, working directory, state (running, or exited with its code) and a
Close button. The side panel links the Terminal's current session to its
session page, where its Agent graph is, once the Source names it, lists the
Terminal's previous sessions (after a clear) as links to their session
pages, and has a **Usage** section, open by default and collapsible
("waiting for session" until the session is known and archived): the current
session's cost, time elapsed (counting up while the Terminal runs), input,
output and cache tokens, LLM calls and agents, summed over the main agent
and its subagents and refreshed as the session changes. A stale link shows
"Terminal not found" with a link back. A project page lists its Terminals
(Source, working directory, current session and, for a Terminal that runs a
Workflow step or item, a "Workflow <name> · step <id>[ · item <item>]" link to the Workflow page,
state, link to the control screen, Close), live.

The control screen of a **step Terminal** (one that runs a Workflow step)
puts its step at the top of the side panel: "Workflow <name> · step <id>",
or "Workflow <name> · step <id> · item <item>" for the Terminal of an item,
a link back to that step on the Workflow page
(`/workflows/<id>?step=<step id>`, plus `&item=<item>` for an item), the
"Deliverable" in full, rendered as Markdown,
and a **Step done** button. The deliverable is the content of the last
Marked reply of the session's main agent (the text Step done would hand
on), computed by the server (the `deliverable` of the session detail) and
refreshed as the session changes; "No deliverable yet" with a hint to ask
the agent for its deliverable until it has marked one. Step done stays
enabled and ends the step: on success you land on the Workflow
page with the step selected, otherwise the server's message (the step is
not waiting for you, the session has no Marked reply yet…) shows under the
button. The click is not guarded against the agent being mid-turn:
Encordia reads the last Marked reply at the moment of the click, so check
the deliverable first.

The **Diff** tab of a step Terminal shows, by default, the **Step diff** of
the step or the item: the same as the Diff tab of the step panel on the
Workflow page (Live or Frozen, the files, the overlap warnings, Refresh and
the Markdown Preview), even before the Terminal names a session. A switch
**Step · Branch · Uncommitted** picks the view: Branch and Uncommitted are
the Directory diff of the session page, the changes of the whole working
directory against the Default branch or `HEAD`. Your choice stays on that
Terminal, a `/clear` included, and only the chosen view is read from git.
The Terminal of a launched session has no step: its Diff tab keeps the
Directory diff alone.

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

**Step Terminals.** A Terminal can also run a step of a Workflow (milestone
6b, 6c): the Workflow engine opens one for an interactive step or item, for **Reopen
terminal**, and for a Takeover. It is an ordinary Terminal (same
views, replay, session following and Close) with three differences. It is
linked to its step, and to its item for a repeated step (the `workflow` field of the Terminal row). Its sessions
are not **Launched sessions**, because a step's session belongs to its
Workflow: no `launched_sessions` row is written, at launch or after a
`/clear`. And it tells `serve` (not the browser) when its current session
changes, when its Source exits and when it is closed. Its command line is
built from the step: Claude Code gets `--session-id <uuid> --model <model>
--effort <effort> [--permission-mode acceptEdits|bypassPermissions] --
<prompt>`, oh-my-pi `--model <model> --thinking <effort> [--approval-mode
write|yolo] -- <prompt>` (a step with `permissions: default` passes no
permission flag); resuming a step's session passes `--resume <id>` (oh-my-pi:
`--resume=<id>`) and the same flags, no prompt and no `--`. The prompt is
always the last argument after `--`, so a prompt that starts with `-` is
never read as a flag; this was checked by hand on Claude Code 2.1.286 and
oh-my-pi 18.4.8, whose interactive mode shows a prompt such as
`--model=bogus Reply with …` as the first message and keeps the model.

An interactive OpenCode step opens `opencode mini --standalone --session <id>
--model <provider/model>#<effort> --prompt=<prompt>` (`--prompt=` and the
prompt are one argument, so a prompt that starts with `-` is never read as a
flag; `mini` sends it and records it as written; checked by hand on OpenCode
2.0.28). `<id>` is chosen by Encordia and is the step's session from the
Terminal's opening. A Takeover and a Reopen terminal run the same command on
the step's session without `--prompt`, never a fork. `mini` has no `--auto`:
in these Terminals you approve OpenCode's tool calls by hand. The Terminal
follows only the step's session (it has no state file, as the Terminal of
the user's own OpenCode sessions): a session begun there with `/new` is an
observed session, not the step's, and "Step done" answers `409` (no marked
reply) when the deliverable was given in it. Closing the Terminal stops its
private server with it.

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
      "main_agent_provider": "anthropic",
      "agent_count": 4,
      "llm_calls": 13,
      "usage": { "input": 89, "output": 310, "cache_read": 29500, "cache_write": 300 },
      "cost": { "kind": "recorded", "usd": 0.0014889 },
      "parse_issue_count": 0,
      "project": { "id": 3, "root": "/Users/demo/code/omp-app", "worktree": null },
      "launched": true,
      "name": "graph fix",
      "workflow": null
    }
  ]
  ```

  `workflow` is `{"id": 7, "name": "feature 2026-09-30 09:12", "step_id":
  "spec", "item_id": null}` when the session was run by a step of a Workflow
  (`item_id` names the item for a session run by an item of a repeated step; an earlier session of a step or item,
  replaced by a Retry or a Resume, carries it too; the latest
  Workflow when several name it), `null` for every other session. It is
  read when the list is served, from the Workflow tables, and is also on
  the session detail below and on a project's session rows.

- `GET /api/sessions/{source}/{session_id}` (`{source}` is `omp` or
  `claude-code`): the full parsed session,
  plus its `project` (same shape as above, `null` for none), its
  `launched` and `name` (as above), each agent's resolved cost and the
  session's total, with every agent's `timeline` sent empty (`[]`) — fetch
  it from the endpoint below instead; `404` for an unknown session or
  source name:

  ```json
  {
    "session": { "...": "the parsed Session" },
    "project": { "id": 3, "root": "/Users/demo/code/omp-app", "worktree": null },
    "launched": true,
    "name": "graph fix",
    "workflow": null,
    "deliverable": null,
    "agent_costs": {
      "01a0d900-1a2b-7000-8000-0a0b0c0d0e0f": { "kind": "recorded", "usd": 0.001272 },
      "SmokeOpus": { "kind": "unknown", "usd": null },
      "...": "one entry per agent"
    },
    "total_cost": { "kind": "recorded", "usd": 0.0014889 }
  }
  ```

  A cost is `{kind, usd, unknown_calls}`: `kind` is `recorded`, `estimated`
  or `unknown` (`usd` is `null` only for `unknown`), the JSON counterpart of
  the `$`, `~$` and `$?` displays; `unknown_calls` is the number of LLM calls
  of a model the price history does not know, missing from `usd` (the UI's
  ` +?` mark). The examples below leave it out for brevity. Every
  cost is a sum of per-call costs, each estimated with its own model at the
  price in force on its date.

  `deliverable` is the session's marked deliverable (the content of the
  last Marked reply of its main agent, the rule of Workflow steps, see
  Deliverables), computed by the server: what "Step done" would hand on.
  It is `null` for a session that belongs to no Workflow (a step, an item
  or an earlier session of one) and for one with no Marked reply.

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

- `GET /api/sessions/{source}/{session_id}/diff[?base=branch|head]`: the
  Directory diff, the changes of the whole git working tree the session's
  directory is in, as they are now (read from git on each request, never
  stored). Besides `directory`, `base`, `available_bases`,
  `branch_unavailable`, `reason`, `files`, `additions` and `deletions`, it
  holds `untracked`: the paths of the untracked files that are not ignored
  (`git ls-files --others --exclude-standard`), for both bases, `[]` when
  there is no diff. They are also in `files`, as `added`. If that command
  fails or runs over the 5 s budget, the diff is unavailable with git's
  message, like the other commands:

  ```json
  { "untracked": ["untracked.txt"], "...": "the other fields" }
  ```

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

  and one `workflow-change` event whenever a Workflow is launched, or one
  of its steps or items changes (starts, gets its session, is read, waits,
  is decided, fails, is retried), it is stopped or it is resumed:

  ```text
  event: workflow-change
  data: {"workflow_id":7,"project_id":3}
  ```

  and one `subscription-change` event whenever the Subscription shown for a
  Source changes: a new measurement (another time or account), a change of the
  reason there is none, or you turn its tracking on or off. It is not sent every
  minute when nothing changed:

  ```text
  event: subscription-change
  data: {"source":"claude-code"}
  ```

  A `resync` event (`event: resync`, `data: {}`) means your connection
  fell behind the stream (of sessions, Terminals or Workflows): refetch
  `/api/sessions`, `/api/projects`, `/api/terminals` and the Workflows you
  show instead of trusting further changes. Idle connections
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
  same order and `worktrees` the git worktrees of the project, each once,
  sorted by name then path, that still exist on disk: those its sessions ran
  in plus those its repository registers (the `.git/worktrees/*/gitdir` files,
  read as files, locked and prunable ones included, whether or not a session
  ran in them; never the worktrees of a Workflow's items), the directories a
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
- `POST /api/projects/{project_id}/worktrees/remove` (JSON `{"path": "...",
  "force": false}`): removes the worktree `path` of the project with `git
  worktree remove`, run from its root, and keeps its branch. `path` must be one
  of the project's `worktrees` (never the root or an Item worktree). All the
  checks come before anything is written: `404` for an unknown id and for
  `none`; `400` when `path` is not one of the project's worktrees; `422`
  without `git` on the `PATH` of `serve` or without a git repository; `409`
  with a JSON body when the removal is refused, `{"kind": "blocked",
  "blockers": [...]}` (a running Terminal, a Workflow in progress, a locked
  worktree: never forced, even with `force`) or `{"kind": "discardable",
  "uncommitted_files": 3, "unkept_commits": 0}` (work the removal would throw
  away; `force: true` removes anyway, with `--force`); `500` with git's
  message when git fails; `204` once removed. Only the `409` is JSON.
- `GET /api/projects/{project_id}/start-points`: the refs a Workflow worktree
  can start from, read from git at each request, never fetching (`404` for an
  unknown id and for `none`; `200 []` when the project has no git repository,
  `git` is missing or the root is a bare repository; `500` with git's
  message when git fails or takes more than 5 s). The Default branch first
  (always clean), then every local branch by name; a branch is clean when it
  has an upstream, is neither ahead nor behind it and has no uncommitted file
  where it is checked out, else `reason` says why:

  ```json
  [
    { "ref": "origin/main", "commit": "9f1c2d3e4a5b6c7d8e9f0a1b2c3d4e5f6a7b8c9d", "clean": true, "reason": null },
    { "ref": "feat/graph", "commit": "1a2b3c4d5e6f708192a3b4c5d6e7f8091a2b3c4d", "clean": false, "reason": "2 behind origin/feat/graph" }
  ]
  ```
- `GET /api/projects/{project_id}/repository`: the Repository status of the
  project's directories, read from git at each request (`404` for an unknown
  id and for `none`; `200` otherwise, even when no directory can be read, a
  hidden project included). One element per directory, the project's root
  first, then its worktrees in the order of `worktrees` above:

  ```json
  [
    {
      "name": "omp-app", "path": "/Users/demo/code/omp-app",
      "state": "available", "reason": null,
      "head": { "branch": "feat/graph", "sha": "9f1c2d3e4a5b6c7d8e9f0a1b2c3d4e5f6a7b8c9d" },
      "upstream": { "ref": "origin/feat/graph", "gone": false, "ahead": 2, "behind": 1 },
      "default_branch": { "ref": "origin/main", "ahead": 5, "behind": 3 },
      "files": [{ "path": "src/graph.rs", "kind": "modified" }],
      "operation": null,
      "last_commit": { "sha": "9f1c2d3e4a5b6c7d8e9f0a1b2c3d4e5f6a7b8c9d", "subject": "Draw the graph" }
    },
    {
      "name": "omp-app-review", "path": "/Users/demo/code/omp-app-review",
      "state": "unavailable", "reason": "git timed out after 5 s",
      "head": null, "upstream": null, "default_branch": null,
      "files": [], "operation": null, "last_commit": null
    }
  ]
  ```

  `kind` is `staged`, `modified`, `untracked` or `conflicted`, `operation`
  `merge`, `rebase`, `cherry-pick`, `revert` or `bisect`. `ahead` is the
  number of commits of `HEAD` the ref does not have, `behind` the number of
  commits of the ref `HEAD` does not have, both against the local
  remote-tracking ref as of the last fetch (nothing is fetched). `upstream` is
  `null` for a detached `HEAD` and for a branch that tracks nothing, its
  counts are `null` and `gone` is `true` when the upstream ref no longer
  exists, and `default_branch` is `null` when the repository knows none
  (only the remote `origin` is considered). An unborn `HEAD` has a `branch`
  and no `sha`, no `last_commit` and no `default_branch`. The reasons an
  unavailable directory gives, in the order they are checked: `directory
  <path> does not exist`, `no git repository` (the root only), `git was not
  found on the PATH`, `not a git working tree` (a bare repository), git's own
  message, `git timed out after 5 s`. Directories are read one after the
  other, each within 5 s.
- `GET /api/projects/{project_id}/templates`: the templates of the
  project's repository, in name order (`404` for an unknown id and for
  `none`, which has no repository). They are read from `.encordia/workflows/`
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
      "errors": [],
      "warnings": []
    },
    {
      "name": "hotfix",
      "description": null,
      "step_count": null,
      "errors": [
        { "line": 12, "message": "step \"second\": missing required key \"model\"" },
        { "line": null, "message": "missing required key \"steps\"" }
      ],
      "warnings": []
    }
  ]
  ```

- `GET /api/projects/{project_id}/templates/{name}` (`{name}` is a name
  from the listing above): one template with its steps, `{"name",
  "description", "steps": [...] | null, "errors": [...]}`. A valid
  template has `steps` (in template order, defaults applied: `gate` is
  `false`, `skills` and `needs` are `[]`, `for_each` and `deliverable` are
  `null` when absent; `needs` also lists the step `for_each` names, after
  the listed ones, once) and `errors` is `[]`; an invalid one has `steps`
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
        "deliverable": "Every decision taken: the milestone, the scope…\n",
        "permissions": "default",
        "deliverables_from": ["preflight"]
      }
    ],
    "errors": [],
    "warnings": [],
    "inputs": [{ "id": "branch", "question": "The branch to start from" }]
  }
  ```

  `source` is `claude-code` or `omp`, `effort` is `low`, `medium`, `high`,
  `xhigh` or `max`.

  A template's `warnings` (`[{line, message}]`, the shape of `errors`) are
  what `template check` prints as `warning:` lines: one per step that still
  declares the deprecated `input`; they are `[]` for an invalid template and
  for a frozen one, and never refuse anything. `inputs` (`[{id, question}]`)
  lists the Workflow inputs the template declares. The answer also carries
  `in_repository`. A name that has Workflows of the
  project but no file any more answers `200` with `in_repository: false` and
  the `description`, `inputs`, `steps` and `errors` of its newest Workflow's frozen
  template; a name with neither a file nor a Workflow is `404`.
- `GET /api/projects/{project_id}/templates/{name}/workflows`: the Workflows
  of the template `name` in launch order, whatever their directory (a
  renamed template starts a new series), one object each with its status,
  dates, `template_changed` (its frozen template differs from the previous
  Workflow's), its cost, `rework_cost`, `elapsed_ms`, `active_ms` and
  `waiting` and one entry per step of its own frozen template (`stats`, and
  the items of a repeated step). `[]` for a template file with no Workflow;
  `404` for an unknown id, `none` and a name with neither a file nor a
  Workflow. The template page's Workflows tab charts it.
- `GET /api/projects/{project_id}/stats`: the project's figures over time,
  `{"cost_points": [...], "time_points": [...], "templates": [...]}`, in
  15-minute UTC buckets (`at` is the start of one; empty buckets are
  omitted) so the browser can group them by local day, week or month.
  `cost_points` sums the LLM calls of every session of the project per
  bucket, in or outside a Workflow, model and provider, with `cost` and
  `cost_by_kind`; `time_points` is the Active time (`active_ms`) and the
  Waiting time by cause (`waiting`) of the project's Workflows, each one's
  window cut at the buckets (one that has not ended counts up to now);
  `templates` lists the template names that have Workflows, by name, each
  with `workflow_count`, `last_cost` (the cost of the newest Workflow) and
  `in_repository` (its file is still there). `404` for `none` and an
  unknown id; a hidden project is served.
- `POST /api/projects/{project_id}/workflows` (JSON, like the other writes):
  runs a template of the project's repository as a Workflow, body
  `{"template": "feature", "name"?: "…", "workflow_inputs"?: {"<input id>": "…"}, "inputs"?: {"<step id>": "…"}, "cwd": "/abs/dir"}` or, with `"new_worktree": {"from": "<ref>"}` (a start point's `ref`) in place of `cwd` (both or neither: `422`, nothing created), answer `201`
  `{"id": 7, "cwd": "/abs/dir"}`, `cwd` being the Workflow's directory (the new Workflow worktree, or the one given). `name` follows the Session name rule (at most 100
  characters, no control character); empty or absent, it becomes
  `<template> <YYYY-MM-DD HH:MM>` in `serve`'s local time. `cwd` must be the
  project's root or one of its `worktrees` (as for `POST /api/terminals`).
  The template is read and frozen at that moment, and the paths of its
  steps' skills resolved; the first steps are started before the answer,
  the rest go on by themselves. `workflow_inputs` maps the id of each Workflow
  input the template declares to the text the user gives it (absent means
  `{}`) and `inputs` maps the id of each step that
  declares an `input` to the text the user gives it (absent means `{}`); both
  are checked once the template is valid, and the texts are stored as given
  (only the blank check trims). Answers: `400` invalid name, a `cwd`
  outside the project, or texts that do not match the template (a Workflow
  input or a step input without a text or with a blank one, a text for an id
  the template does not declare, a key that names no step; the body lists every
  problem, one per line, the Workflow inputs first in the template's order
  (`workflow input "<id>" needs a text`), then the unknown ones (`no workflow
  input "<id>" in the template`), then the step inputs, and nothing is
  created); `404` unknown project, `none`, or a template not in
  the project's listing; `422` the directory is gone, the template is
  invalid (the body lists its errors, one per line with its line number),
  a step runs on a Source this `serve` does
  not index (`--source`; the body names the Source and its steps) or one
  of its skills is gone (the body names the step and the skill), or the
  template has a parallel step and `git` is not on `serve`'s `PATH`, the
  project has no git repository or the directory is not a git working tree
  (each with its own message, in that order). A Source
  program missing from `PATH` is not a launch error: the step fails.
  Messages are plain text.
- `GET /api/projects/{project_id}/workflows`: the project's Workflows,
  newest first, `[]` when it has none; `404` for an unknown id and for
  `none`. `status` is `running`, `waiting`, `failed`, `stopped`, `done` or
  `cancelled` (which wins over the others):

  ```json
  [
    {
      "id": 7,
      "name": "feature 2026-09-30 09:12",
      "template_name": "feature",
      "status": "waiting",
      "started_at": "2026-09-30T09:12:44Z",
      "ended_at": null,
      "start": null
    }
  ]
  ```

- `GET /api/workflows[?status=<list>]`: the Workflows of every project that
  is not hidden, with the figures of the Workflow page's header. `status` is
  a comma-separated list of `running`, `waiting`, `failed`, `stopped`, `done`
  and `cancelled` (the Home asks for `running,waiting,stopped`); without it,
  every status is returned. `400` naming the first unknown status. Ordered
  `waiting`, `running`, `stopped`, then the others, the most recently launched
  first inside each group; `[]` when none matches. `status` is the derived
  status, `cancelled` winning over the others. `waiting` lists the units
  (a step, or one item of a repeated step: `item_id` is `null` for a step that
  does not repeat) that wait, and for what (`"gate"` or `"user"`), `running`
  the units that run, and `stopped` is `{reason: "user" | "serve", at}` for a
  `stopped` Workflow and `null` otherwise; `elapsed_ms` and `cost` are the
  Elapsed time and the Step cost of the Workflow's page:

  ```json
  [
    {
      "id": 7,
      "name": "feature 2026-09-30 09:12",
      "template_name": "feature",
      "status": "waiting",
      "project": { "id": 3, "name": "omp-app" },
      "started_at": "2026-09-30T09:12:44Z",
      "waiting": [{ "step_id": "spec", "item_id": null, "waiting_for": "gate" }],
      "running": [],
      "stopped": null,
      "elapsed_ms": 754000,
      "cost": { "kind": "estimated", "usd": 0.84, "unknown_calls": 0 }
    }
  ]
  ```

- `GET /api/stats?from=<instant>&to=<instant>`: the Activity of the Period
  `[from, to)`, every project together, hidden ones and "No project" included
  in the totals. Both bounds are required RFC 3339 instants with an offset
  (`2026-09-28T00:00:00+02:00`), and `from` must be before `to`: `400` with
  the reason otherwise. The browser gives the bounds (its own local
  midnights); the server does every sum. An LLM call counts when it starts in
  the Period (on `from` yes, on `to` no), priced like everywhere else; the
  Workflows are counted whole by their launch date. `cost` is the cost of the
  calls, `total`, of `in_workflow` sessions and `outside`; `sessions` counts
  the sessions that made a call, `total`, `by_source` and by kind
  (`in_workflow`, else `launched`, else `observed`, each session in one);
  `workflows` counts the Workflows launched in the Period by their current
  status (`done`, `failed`, `cancelled`, `in_progress` for `running`,
  `waiting` and `stopped`) with their `active_ms` and `waiting` time by cause;
  `rework` is their Rework cost, `cost` and `share` of their Step cost
  (`step_cost`), both `null` when one of them has no recorded Rework cost
  (`share` also with no Step cost); `top_projects` is the five projects of
  the Period that cost the most, the hidden ones left out, with their `share`
  of the whole cost of the Period, hidden ones included (`0.25` is 25 %), and
  `project` `null` for "No project":

  ```json
  {
    "cost": {
      "total": { "kind": "estimated", "usd": 12.4, "unknown_calls": 0 },
      "in_workflow": { "kind": "estimated", "usd": 8.1, "unknown_calls": 0 },
      "outside": { "kind": "estimated", "usd": 4.3, "unknown_calls": 0 }
    },
    "sessions": {
      "total": 9,
      "by_source": [{ "source": "claude-code", "sessions": 9 }],
      "in_workflow": 4,
      "launched": 2,
      "observed": 3
    },
    "top_projects": [
      {
        "project": { "id": 3, "name": "omp-app" },
        "cost": { "kind": "estimated", "usd": 9.7, "unknown_calls": 0 },
        "share": 0.78,
        "sessions": 7,
        "last_activity": "2026-09-30T10:02:11Z"
      }
    ],
    "workflows": {
      "launched": 3,
      "done": 1,
      "failed": 0,
      "cancelled": 0,
      "in_progress": 2,
      "active_ms": 1980000,
      "waiting": {
        "gate_ms": 600000,
        "user_ms": 0,
        "queue_ms": 0,
        "stopped_ms": 0,
        "other_ms": 12000,
        "not_recorded_ms": 0
      }
    },
    "rework": {
      "cost": { "kind": "estimated", "usd": 1.1, "unknown_calls": 0 },
      "step_cost": { "kind": "estimated", "usd": 8.1, "unknown_calls": 0 },
      "share": 0.136
    }
  }
  ```

- `GET /api/subscriptions[?refresh=1]`: the Subscription of each Source your
  `serve` indexes that Encordia can read (Claude Code, then OpenCode;
  oh-my-pi has none, so `serve --source omp` returns `[]`). `channel` is
  `cache` (Claude Code's `~/.claude.json`) or `token` (OpenCode's access token
  sent to Anthropic). A Source that is not tracked has `account` and
  `measured_at` `null`, `limits` `[]` and `unavailable` `null`. A window limit
  has `used_fraction` (0 to 1) and `resets_at`; a spend limit has
  `used_amount`, `limit_amount` and `currency` (in the currency's unit), and
  `resets_at` only when the data gives one. A limit whose `resets_at` has
  passed since the measurement is `state: "reset_since"` with its figures
  `null`. `unavailable` says why there is no measurement, as instants and
  never text: `stale` (a cache measurement over 24 hours old), `token_expired`,
  `refused` (Anthropic's `401` or `403`), `rate_limited` (only while no
  measurement is kept), `no_cache`, `no_credential` and `unreadable`. A Source
  that is tracked but not measured yet has `unavailable`, `measured_at` `null`
  and `limits` `[]`. The freshness rules apply at the time of the request.
  `refresh=1` asks for a new OpenCode measurement when the last is over 2
  minutes old, without waiting for it (it arrives as a `subscription-change`),
  and does nothing for Claude Code or an untracked Source. The token is in no
  response:

  ```json
  [
    {
      "source": "claude-code",
      "tracked": true,
      "channel": "cache",
      "account": {
        "email": "enterprise.user@example.com",
        "organization_name": "Demo Corp",
        "organization_type": "claude_enterprise"
      },
      "measured_at": "2026-11-02T12:00:00Z",
      "limits": [
        {
          "id": "extra_usage",
          "label": "Monthly spend",
          "kind": "spend",
          "used_fraction": null,
          "resets_at": null,
          "used_amount": 352.63,
          "limit_amount": 400.0,
          "currency": "USD",
          "state": "current"
        }
      ],
      "unavailable": null
    },
    {
      "source": "opencode",
      "tracked": false,
      "channel": "token",
      "account": null,
      "measured_at": null,
      "limits": [],
      "unavailable": null
    }
  ]
  ```

- `PUT /api/subscriptions/{source}` with `{"tracked": true}` or
  `{"tracked": false}`: tracks the Source's Subscription or stops tracking
  it, and answers its row (`200`, same shape). A newly tracked Source is
  measured at once; an untracked one is forgotten. `404` for an unknown Source
  name, a Source your `serve` does not index or one Encordia cannot read
  (`omp`), `400` for a body that is not a JSON object with a boolean `tracked`.
  Sending the same value again changes nothing. The choice is kept in the
  Archive; nothing else about a Subscription is.

- `GET /api/workflows/{workflow_id}`: one Workflow with its steps in the
  frozen template's order (`404` for an unknown id). `step` is the same
  object as a template's step above, read from the frozen text; `status` is
  `pending`, `running`, `waiting`, `done`, `failed` or `stopped`; `session`
  is `null` until the step has one; `stop_reason` is `user` or `serve` when
  the Workflow was stopped, else `null`; `cancelled_at` is the date of the
  Workflow's Cancel, `null` when it was not cancelled; `failure` is the one-line reason
  of a failed step. Each step also says what it offers, so a client holds
  no rule: `waiting_for` is `"gate"` (the user's Approve or Refuse) or
  `"user"` (the step waits for the user, not for a gate) for a `waiting`
  step and `null` otherwise; `can_take_over` tells whether the user can
  take the step over (an autonomous step that failed, or that waits for its
  gate, has a session and whose Workflow was neither stopped nor cancelled); `taken_over_at`
  is the date of that Takeover, `null` for a step not taken over; `terminal`
  is `{id, state: "running" | "exited"}` while the step has an open
  Terminal (an interactive step, from the moment it starts until the
  Terminal is closed), `null` otherwise; `can_retry` tells whether the step
  can be retried (it is `failed` and its Workflow is neither stopped nor cancelled).
  `input` is the text the user gave the step at launch, `null` for a step
  that declares no `input` (the question itself is `step.input`). `inputs` is
  the Workflow inputs it was launched with, `[{id, question, text}]` in the
  frozen template's order (`[]` for a template without inputs and for a
  Workflow launched before they existed). `start` is `{ref, commit}`, the
  start point and its commit, for a Workflow launched in a Workflow worktree
  (also on the rows of the project's Workflows above), `null` for any other,
  an older one included.

  A step that repeats over another (`for_each`) also carries `items`:
  `null` until the items are frozen (and for a step that does not repeat),
  then one row per item in run order, `{id, needs, prompt, status,
  waiting_for, can_take_over, can_retry, session, deliverable, failure,
  started_at, ended_at, taken_over_at, terminal, earlier_sessions, worktree,
  branch, merge}`: what the item's actions need, computed for the item
  (`worktree` is the absolute path and `branch` the branch where an item of a
  parallel step works, `null` for any other item and until it starts; they
  stay once the item is done and its worktree removed; `merge` is how a done
  item of a parallel step was merged, `{"state": "merged", "commit":
  "<sha>"}` or `{"state": "nothing"}` for a branch with no commit, `null`
  for any other item). The repeated step itself
  has no current item and no action: its `status` is derived from its
  items (`waiting` if one waits, else `running` if one runs or a pending one
  has its needs done, else `stopped`, else `failed`, else `done` when all
  are, else `pending`), its `deliverable` the items' deliverables in run
  order, each under a `#### <item id>` heading, once it is `done` (`null`
  before), and `waiting_for`, `session`, `taken_over_at` and `terminal` are
  `null`, `can_take_over` and `can_retry` `false`, `earlier_sessions` `[]`:
  they live on the items. `earlier_sessions` (on a step, and on each item)
  lists the
  sessions it ran before its current one, oldest first: `{session: {source,
  session_id}, started_at, replaced_at, replaced_by: "retry" | "resume",
  failure}` (`failure` is the reason the Retry replaced, `null` for a
  Resume):

  ```json
  {
    "id": 7,
    "name": "feature 2026-09-30 09:12",
    "project_id": 3,
    "template_name": "feature",
    "cwd": "/Users/demo/code/omp-app",
    "status": "waiting",
    "stop_reason": null,
    "started_at": "2026-09-30T09:12:44Z",
    "ended_at": null,
    "steps": [
      {
        "step": { "id": "spec", "gate": true, "...": "as in a template's steps" },
        "status": "waiting",
        "session": { "source": "claude-code", "session_id": "5b0c6d1e-7f2a-4c3b-8d4e-9f0a1b2c3d4e" },
        "deliverable": "The spec is issue #97.",
        "failure": null,
        "started_at": "2026-09-30T09:12:44Z",
        "ended_at": null,
        "waiting_for": "gate",
        "can_take_over": true,
        "can_retry": false,
        "items": null,
        "earlier_sessions": [],
        "taken_over_at": null,
        "terminal": null
      },
      {
        "step": { "id": "implement", "for_each": "tickets", "gate": true, "...": "as above" },
        "status": "waiting",
        "session": null,
        "deliverable": null,
        "failure": null,
        "started_at": "2026-09-30T09:40:10Z",
        "ended_at": null,
        "waiting_for": null,
        "can_take_over": false,
        "can_retry": false,
        "taken_over_at": null,
        "terminal": null,
        "earlier_sessions": [],
        "items": [
          {
            "id": "t101", "needs": [], "prompt": "Implement ticket #101.",
            "status": "done", "deliverable": "Done t101.", "failure": null,
            "session": { "source": "omp", "session_id": "01a0d8f2-0000-7000-8000-0a0b0c0d0e0f" },
            "started_at": "2026-09-30T09:40:10Z", "ended_at": "2026-09-30T09:52:31Z",
            "waiting_for": null, "can_take_over": false, "can_retry": false,
            "taken_over_at": null, "terminal": null, "earlier_sessions": [],
            "worktree": null, "branch": null, "merge": null
          },
          {
            "id": "t102", "needs": ["t101"], "prompt": "Implement ticket #102.",
            "status": "waiting", "deliverable": "Done t102.", "failure": null,
            "session": { "source": "omp", "session_id": "01a0d900-1a2b-7000-8000-0a0b0c0d0e0f" },
            "started_at": "2026-09-30T09:52:31Z", "ended_at": null,
            "waiting_for": "gate", "can_take_over": true, "can_retry": false,
            "taken_over_at": null, "terminal": null, "earlier_sessions": [],
            "worktree": null, "branch": null, "merge": null
          }
        ]
      }
    ]
  }
  ```

- `POST /api/workflows/{workflow_id}/steps/{step_id}/approve`: approves the
  deliverable of a `waiting` step and starts what comes next. `204`; `409`
  when the step is not `waiting`, or waits for the user rather than for its
  gate (`waiting_for` is `"user"`), or repeats (`step "<id>" repeats: act on
  one of its items`); `404` for an unknown Workflow or step.
- `POST /api/workflows/{workflow_id}/steps/{step_id}/items/{item_id}/{approve|refuse|done|reopen|takeover|retry}`:
  the same actions on one item of a repeated step, with the same bodies and
  codes as the step routes, decided by that item's own status, takeover and
  session; `404` for an unknown Workflow, step or item, or a step whose
  items are not frozen yet. A repeated step has no action of its own: all
  six step routes answer `409` on it. For an item of a parallel step, Refuse,
  Reopen terminal and Take over answer `422` naming the directory when its
  recorded worktree is gone, and "Step done" answers `409` with the reason
  when the merge finds a problem (see Parallel steps in Workflows above).
  For an item of a step that is not parallel, Retry and Take over answer
  `409` (`item "<other>" of step "<id>" is active: the step runs its items
  one at a time`) while another of its items runs, waits or is stopped, and
  the item's row then has `can_retry` and `can_take_over` `false`: a second
  session would share the Workflow's directory.
- `GET /api/workflows/{workflow_id}/steps/{step_id}/diff` and
  `GET /api/workflows/{workflow_id}/steps/{step_id}/items/{item_id}/diff`:
  the Step diff of a step that does not repeat, or of one item of a repeated
  step (see the Diff tab above). `200` with `{"state": "live" | "frozen" |
  "unavailable", "reason": string | null, "files": [{"path", "old_path",
  "status": "added" | "modified" | "deleted" | "renamed", "binary",
  "additions", "deletions", "patch"}], "additions", "deletions",
  "overlaps": [{"step_id", "item_id"}]}`: `reason` says why a diff is
  `unavailable` (not started, no diff recorded for a Workflow from before
  this feature, no repository, a base pruned by `git gc`, git's message);
  `path` is the new path (the old one for a deletion), `old_path` is set for
  a rename only, `patch` holds the hunks as git wrote them (empty for a
  binary file, a pure rename or a mode change), `additions` and `deletions`
  are the totals of the files; `overlaps` names the other steps (and items)
  that worked in the Workflow's directory during the same time (never
  between items of a parallel step). A frozen diff is read from the
  Archive, a live one computed by git at the request. `404` for an unknown
  Workflow, step or item, or a step whose items are not frozen yet; `409`
  on the step route of a repeated step (`step "<id>" repeats: act on one of
  its items`).
- `POST /api/workflows/{workflow_id}/steps/{step_id}/refuse` with
  `{"comment": "…"}` (JSON): refuses it, resuming the step's session with
  the comment (trimmed). `204`; `400` for an empty comment (after
  trimming); `409` as for approve; `404` for an unknown
  Workflow or step.
- `POST /api/workflows/{workflow_id}/steps/{step_id}/done`: ends a step
  waiting for the user ("Step done"): the content of the last Marked reply
  of its session, read from the Archive after indexing its Source now, is
  its deliverable; the step is `done`, the steps that need it start (their
  prompt holds that content), then its Terminal is closed. `204`; `409` with
  a plain-text message when the step is not waiting for the user, when
  another "Step done" of it is in progress, or when it has no deliverable
  yet (its Source has not named its session, the session is not in the
  Archive, it has no Marked reply (the message tells you to ask the agent
  for its deliverable between a line `<deliverable>` and a line
  `</deliverable>`), or, for a step another step repeats over, its marked
  deliverable holds no valid items block: the message lists every error with
  its line, as `invalid items block: line 3: …`): the step stays `waiting`;
  `500` when the
  Archive cannot be indexed or read (the step stays `waiting`); `404` for
  an unknown Workflow or step.
- `POST /api/workflows/{workflow_id}/steps/{step_id}/reopen`: reopens the
  Terminal of a step waiting for the user: its session (the one the step
  follows, after a `/clear` the new one) is resumed with the step's flags
  and no prompt. `201 {"terminal_id": "…"}` for a new Terminal (an exited
  Terminal the step left behind is closed first); `200 {"terminal_id":
  "…"}` with the Terminal that still runs the session, nothing started;
  `409` with a plain-text message when the step is not waiting for the user
  or has no session yet; `422` when the program is not on `serve`'s `PATH`
  or the directory is gone; `404` for an unknown Workflow or step.
- `POST /api/workflows/{workflow_id}/steps/{step_id}/takeover`: takes over
  an autonomous step that `failed` with a session or waits for its gate
  (see Workflows above): its session is resumed in a new Terminal with the
  step's flags and no prompt. `201 {"terminal_id": "…"}`; `409` with a
  plain-text message when the step cannot be taken over (its status, an
  interactive step, a stopped Workflow, already taken over, no session),
  when its session is not in the Archive, or when a Terminal runs it;
  `422` when the program is not on `serve`'s `PATH`, the directory is gone
  or a skill of a `pending` step is gone (named in the message); `404` for
  an unknown Workflow or step.
- `POST /api/workflows/{workflow_id}/steps/{step_id}/retry`: runs a
  `failed` step again (see Workflows above; for a repeated step, its failed
  item) in a new session built from its prompt; the failed session becomes
  an earlier session of the step or item. `204` once it runs again (or
  waits in its Terminal, for an interactive step); `409` with a plain-text
  message when the step is not `failed` or its Workflow is stopped ("resume
  the workflow first"); `422` when the directory is gone, a Source of the
  step or of a `pending` step is not indexed by this `serve`, or a skill of
  one of them is gone (named in the message), or when the template has a
  parallel step that cannot get its worktrees (as at launch); `500` when the Archive cannot
  be read, or git fails removing the worktree of a failed parallel item; `404` for an unknown Workflow or step. A refusal changes
  nothing; a failed Workflow comes back to life (its status `running`, no
  end date).
- `POST /api/workflows/{workflow_id}/resume`: puts a `stopped` Workflow
  back in progress (see Workflows above). `204`; `409` with a plain-text
  message when it is not stopped, or its Stop is still ending its
  processes; `422` as for retry, for the steps that are neither `done` nor
  `failed` (the parallel-step check and the recorded worktree of a stopped item that waited for its gate or for you included); `500` when the Archive cannot be read or written; `404` for an
  unknown id. A refusal changes nothing.
- `POST /api/workflows/{workflow_id}/stop`: stops a running or waiting
  Workflow (see Workflows above), answering once the step processes and
  Terminals are gone. `204`; `409` when it is already `done`, `failed`,
  `stopped` or `cancelled`; `404` for an unknown id.
- `POST /api/workflows/{workflow_id}/cancel`: cancels a running, waiting,
  stopped or failed Workflow (see Cancel above); a running or waiting one is
  stopped first and the request answers once the step processes and
  Terminals are gone. `204`; `409` "the workflow is done" for a `done` one
  and "the workflow is already cancelled" for a cancelled one; `404` for an
  unknown id; `500` when the Archive cannot be read or written. Once
  cancelled, Resume, Retry and Take over (step and item routes) answer `409`
  "the workflow is cancelled". A refusal changes nothing.
- `POST /api/terminals` (JSON, like the other writes): starts a Terminal
  and answers `{"terminal_id": "<32 hex characters>"}`. Three bodies. A
  launch, `{"project_id": 3, "cwd": "/abs/dir", "source": "claude-code" |
  "omp" | "opencode", "model"?: "...", "name"?: "..."}`: `cwd` must be the
  project's root or one of its `worktrees`. A launch in a new Session
  worktree, `{"project_id": 3, "new_worktree": {"name"?: "feat-x"},
  "source": "omp", "model"?: "...", "name"?: "..."}`, instead of `cwd` (both
  or neither: `422`, as for any malformed body): `new_worktree.name` is the
  worktree's name, not the Session `name`; it must be a slug (letters,
  digits, `-`, `_` and `.`, starting with a letter or a digit, no `..`, not
  ending with `.` or `.lock`, at most 60 characters), blank or absent it is
  the UTC time (`20261027-101530`). Encordia runs `git worktree add` from
  the project's root, creating the branch `encordia/session/<name>` at the
  Default branch (`origin/HEAD`, else `origin/main`, else `origin/master`, as
  of your last fetch; it never fetches) in `<data dir>/encordia/
  session-worktrees/<project id>/<name>`, a path it builds itself, and runs the
  Terminal there; the root's `HEAD` and uncommitted changes play no part. The
  answer is `201` `{"terminal_id": "...", "cwd": "<the new directory>"}`, and
  the directory is listed in `worktrees` afterwards. A resume, `{"resume": {"source":
  "omp", "session_id": "..."}, "model"?: "...", "name"?: "..."}`: the
  session runs in its recorded working directory. Answers: `201` a
  Terminal started; `200` (resume only) the session is the current
  session of a running Terminal, that Terminal's id is returned, nothing
  is started and the model and name are ignored; `400` invalid model,
  name or source, a worktree name that is not a slug, or a `cwd` outside the
  project; `404` unknown project,
  or session not archived; `409` (new Session worktree) the directory or the
  branch `encordia/session/<name>` already exists, named in the message,
  nothing changed, never a suffixed name (resume: the session is a running
  or waiting step of a Workflow); `422` the program is not on `serve`'s
  `PATH`, the directory does not exist, (new Session worktree) `git` is not on
  `serve`'s `PATH`, the project is not a git repository, its root is not a git
  working tree (a bare repository) or the repository has
  no Default branch, each with its own message and nothing created, or
  (resume) the session has no recorded
  working directory or no project; `500` the PTY or process could not be
  created, or `git worktree add` failed. A launch that created a Session
  worktree and whose Terminal then fails to start (`422` or `500`) removes the
  worktree and the branch it just made and answers its own error; once a
  Terminal runs, the Session worktree and its branch stay: Encordia never
  merges, removes or prunes one on its own. Error messages are plain text.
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
    "previous_sessions": [],
    "workflow": null
  }
  ```

  `state` is `running` or `exited`; `exit_code` is `null` while it runs
  and when a signal killed the Source. `current_session` is `null` until
  the Source's state file names one (at once for Claude Code, which is
  given its session id); `previous_sessions` lists the earlier ones, most
  recent first. `workflow` is `{id, name, step_id, item_id}` for a Terminal
  that runs a Workflow step (`item_id` names the item of a repeated step,
  `null` otherwise; see "Step Terminals"), `null` for any other.
- `DELETE /api/terminals/{terminal_id}`: closes the Terminal (kills the
  Source if it still runs, then forgets the Terminal): `204`, `404` if
  unknown.
- `GET /api/terminals/{terminal_id}/ws`: WebSocket upgrade to attach a view
  to the Terminal (`404` for an unknown Terminal, before upgrading).
  Besides the token, `Host` and `Origin` checks, the request must carry an
  `Origin` header (`403` without): a WebSocket has no CORS, and a browser
  always sends one, so only Encordia's own page can attach. The browser
  sends the `encordia_token` cookie itself; scripts use `Authorization:
  Bearer`. Server to client: binary messages are terminal output (the
  buffered replay first, then live output); a text message
  `{"type": "exit", "exit_code": 3}` says the Source is gone
  (`exit_code` is `null` when a signal killed it). Client to server:
  binary messages are input bytes for the PTY; a text message
  `{"type": "resize", "cols": 120, "rows": 40}` resizes it (non-zero
  sizes). Any other text message is ignored.

Ctrl-C shuts `serve` down gracefully, including any open `/api/events`
connection and Terminal WebSocket, and stops every Terminal's Source and
every Workflow's running steps (see Terminal lifetime and Workflows).
A real Archive error while indexing or watching makes
it print the error, shut down and exit non-zero, like `index --watch`.

## Project context

The **Project context** is a project's local base of information, in
`.encordia/context/` at the root of its main checkout. Agents write it, you
read it. It keeps the why of changes, the decisions and the known pitfalls,
never fast-changing state (open PRs, issues, CI): ask your host for those.
It is excluded from git through `.git/info/exclude`, so it is never
committed, pushed or in conflict, and a linked worktree (a Workflow's
included) uses the one of the main checkout.

```
.encordia/context/
├── README.md       the entry format
├── state.md        the summary to read first, regenerated from the entries
├── skipped.md      merged PRs deliberately left without an entry
├── tools.md        the host, CLI, issue tracker, ADR directory and docs
├── refs.md         the form of each kind of ref as a link (read by the skill, not shown)
└── entries/        one Context entry per event: <YYYY-MM-DD>-<slug>.md
```

### Installing the skills

Two skills in `.agents/skills/` of this repository keep it:
`project-context` (read, write, refresh and check) and
`project-context-setup` (install and fill it from recent history).

1. Once per machine, from a checkout of Encordia:
   `.agents/skills/project-context-setup/install.sh --machine`. It links both
   skills into `~/.claude/skills/` (Claude Code and OpenCode read it) and says
   whether your global instructions (`~/.claude/CLAUDE.md`, or
   `~/.config/opencode/AGENTS.md`) mention the Project context; when they do
   not, append `assets/global-instructions.md` to them.
2. Once per repository, ask your agent to run the `project-context-setup`
   skill. It inspects the repository, asks a few questions, then runs
   `install.sh <repository dir> --lang <language> [--encordia]`, which creates
   `.encordia/context/` and excludes it from git, then backfills the entries
   and `state.md`. An existing `.context/` is moved to the new location
   (`journal/` becomes `entries/`) and its exclude line replaced; nothing
   existing is ever overwritten.

`generated` in the front matter of `state.md` is an RFC 3339 UTC timestamp
(`2026-12-08T09:30:00Z`); a date alone is still accepted.
`.agents/skills/project-context/context-check.sh` checks the format and
`context-pending.sh` lists the merged PRs (or GitLab merge requests, with
`glab`) with no entry and says whether `state.md` is behind.

### The refresh template and Trigger

With `--encordia`, the setup installs a `project-context-refresh` template
and Trigger, excluded from git. The Trigger runs `context-pending.sh` every 6
hours and starts the template when merged PRs have no entry or `state.md` is
a week behind; the template writes the missing entries and regenerates
`state.md`. Arm the Trigger on the project page (see Triggers). Encordia's
own repository versions both in `.encordia/`. A Trigger named `journal-refresh`
from an earlier setup turns `removed`: remove its files and arm
`project-context-refresh`.

### The tab

The project page has a "Project context" tab, last in its tab bar. It shows
`state.md` (without its front matter) and how fresh it is (the date and time
it was generated, how long ago, and how many Workflows are done since), the
entries newest first (search the title and body, filter by kind and by areas,
each filter in force shown as a badge you can remove, or "Clear all"; open an entry to read it as Markdown) and `tools.md` in a collapsed "Tools"
section. The state and tools are in the main area and the entries in a side
panel on the right, which you can resize by dragging its left edge and hide
or show with the "Hide entries" / "Show entries" button (Encordia remembers
your choice; with none, the panel is open on a wide screen and closed on a
narrow one). A link of `state.md` to an entry (`entries/<file>.md`) shows only
that entry, opened (and shows the panel if it was hidden), until you clear the "Entry" badge above the list. To refresh the Project context, start the
`project-context-refresh` Template from the Overview tab: the tab has no
refresh button. Encordia only reads the Project context, it never writes it.

## Roadmap

1. Index all your history in SQLite.
2. Live updates + local web server (`encordia serve`).
3. Web UI: sessions, agent graph, detail panel (prompts, tool calls; diffs postponed).
3 bis. Projects and launched sessions: the project list and page, then
   launching and resuming sessions in a terminal shown in the browser, with a
   control screen (terminal + live agent graph) (done).
4. Multi-session dashboard and critical path (postponed after 5: it will
   use the cost of each workflow step), started: 4a the Home, at `/`, with
   the workflows in progress of all projects, the Activity of the last 7 or
   30 days and the top five projects by cost (done; the project list moved
   to `/projects`); 4c the Subscription of each Source you track, as an
   indication: a "Subscriptions" button and modal, and a block on the Home
   (done); 4b the critical path of sessions comes later.
5. Workflow templates: the YAML format, its strict validation
   (`encordia template check`) and the planned workflow as a graph in the UI
   (done).
6. Running workflows and the repository, in nine features, all in this version: 6a autonomous
   steps, deliverables handed from step to step, approval gates, launch,
   stop and follow-up from the UI; 6b interactive steps and taking over a
   running step; 6c `for_each` (one session per item), retry of a failed
   step and resume of a stopped workflow; 6d items in parallel, each in its
   own git worktree that Encordia merges, and actions addressed to an item;
   6e the diff of each step and item, read from git, in a Diff tab; 6f the
   repository status of a project's directories on its page, read from git
   and never written; 6g cancelling a workflow for good: closed, nothing of
   it can run again; 6h the merge conflict of a parallel item resolved once
   by the item's own session, then merged again; 6i several inputs asked once
   at launch and substituted by `{{id}}` in the steps' prompts (done).
7. Workflow cost, time and context statistics, in three features, all in this
   version: 7a the cost of each LLM call at the price of its date, the step
   cost by model and by token kind and the cache hit rate in a step's Usage
   tab; 7b active and waiting time, rework cost; 7c the figures over time: the
   project's Stats tab, a template's Workflows tab, a Workflow's header
   figures and the context curve of a step. A 7d (subagents by type, tools,
   the distribution of items, the parallel queue) comes later.
10. Triggers: a versioned file that launches a Workflow of the same repository
   when a condition is met, once armed on the machine, in three features:
   10a the mechanism with the `cron` and `workflow_end` kinds (done: see
   Triggers, except a trigger row's last check and next due time, #404, and
   the history of a trigger disarmed then deleted, #405); 10b the `command` kind, with its edge and structured modes and
   the Baseline check (done: see Triggers); 10c the `agent` kind, its checks
   being sessions outside any Workflow, with their cost (done: see Triggers).
14. Distribution through package managers: 14a Homebrew (`brew install
   grousseldev/tap/encordia`, written by the Release pipeline); 14c a signed
   APT repository (`sudo apt install encordia`); 14b the Update check (one
   stderr line at `serve` and `index` startup when a newer version is
   published).
15. Shared templates: Includes declared in `.encordia/includes.yaml` and
   fetched only at explicit moments into the Include cache: 15a Shared skills
   `<alias>/<skill>`, 15b Included templates, 15c Included triggers armed with
   the frozen Include commit (done: see Includes).

Later: re-run a subagent with an edited prompt, control a running agent.

## Development

```sh
cargo test              # Rust tests (snapshot tests use insta); also
                         # regenerates the ts-rs bindings in web/src/bindings/
cargo insta review      # accept snapshot changes (cargo install cargo-insta)
cargo clippy --all-targets
```

With a git whose messages are not in English, run `LC_ALL=C cargo test`
instead: 3 tests assert git's English messages.

Front loop: run the server, then Vite's dev server against it (it proxies
`/api`, and the Terminal WebSocket with it, there, see
`web/vite.config.ts`), and run the front's own tests. The proxy adds the
access token to what it forwards, from your environment: export the token
`serve` printed in its link (or `encordia token rotate`'s file) as
`ENCORDIA_TOKEN` before `npm run dev`, or every `/api` call answers `401`.
It also rewrites `Host` and `Origin` to the server's own and refuses a
request from a foreign `Origin`, WebSocket upgrades included.

```sh
cargo run -- serve                     # prints http://127.0.0.1:4317/?token=<token>
cd web && npm install
ENCORDIA_TOKEN=<token> npm run dev    # http://127.0.0.1:5173
cd web && npm test                     # Vitest
```

A release build needs a built front first: `npm ci && npm run build` in
`web/`, before `cargo build --release` embeds `web/dist` into the binary
(a debug build works without it, serving a placeholder page instead).

Layout: `crates/encordia-core` (model + source adapters), `crates/encordia`
(CLI, HTTP API, embedded front), `web/` (React UI), `fixtures/` (test
sessions), `docs/` (design notes, in French).

## Privacy

Encordia reads your agent transcripts, which may contain code, prompts and
secrets. It never sends them anywhere. `encordia index` copies that data
verbatim into the local SQLite Archive (`encordia.db`, see above): treat it
like your session files, and be careful before sharing it, fixtures or
exports.

`serve` exposes that content over HTTP on `127.0.0.1` only, so binding
loopback is not the whole protection: any web page open in your browser
could otherwise reach `localhost` (DNS rebinding, cross-site requests).
Every `/api` route therefore checks the `Host` and `Origin` headers and
requires the access token, a `0600` file in the data directory (see Serve).
That includes what starts a process: launching a Terminal and typing into
one (its WebSocket), and launching, stopping or gating a Workflow, are
behind the same checks, and the WebSocket also requires an `Origin`. A
Workflow's steps run `claude` or `omp` with the `permissions` their
template grants (`all` lets a step run any command unattended), and
a template comes from the repository, so review templates like code. Keep
the token file, and any link `serve` printed,
private; if it leaks, run `encordia token rotate` and restart `serve`.

The one thing that leaves your machine is the access token of a Source whose
Subscription you track, and only for OpenCode: if you turn on "Track
subscription" for OpenCode, after you confirm, Encordia reads OpenCode's
Claude OAuth access token from `opencode.db` (read only, the `access` and
`expires` fields and nothing else) on each check and sends it to
`api.anthropic.com/api/oauth/usage` and `api.anthropic.com/api/oauth/profile`,
under a `User-Agent` that says `encordia`. It never stores, renews, logs or
writes that token, never returns it from the API, and makes no call once it has
expired. Those endpoints are not documented by Anthropic, who may change them or
refuse the call, and the use of a subscription token there is your call to
make. Claude Code's Subscription is read from the cache it keeps in
`~/.claude.json`, with no network and no token (Encordia never reads the macOS
Keychain or `~/.claude/.credentials.json`). A Source you do not track is never
read. Your transcripts are still sent nowhere.

### Update check

When `serve` or `index` starts, a background thread asks GitHub
(`GET https://api.github.com/repos/grousseldev/encordia/releases/latest`, 3 s
timeout, `User-Agent: encordia/<version>` and
`Accept: application/vnd.github+json` headers, nothing else about you or your
sessions) whether a newer final version was published, and prints one stderr
line: `encordia <latest> is available (you have <current>): <command>`. The
command matches how Encordia was installed: `brew upgrade encordia` for
Homebrew, `sudo apt update && sudo apt install --only-upgrade encordia` for
APT, the Releases page otherwise. The answer is cached for 24 hours in
`update-check.json` of the cache directory (`encordia/`), so GitHub is called
at most once a day; an offline machine retries at most once a day too. It
never delays startup (a short `index` run waits for it, 3 s at most, before
exiting), never fails a command and never updates anything.
`template check`, `token rotate` and `prices update` never run it. Turn it
off with `ENCORDIA_NO_UPDATE_CHECK=1` (any non-empty value except `0`), or
for one run with `serve --no-update-check` or `index --no-update-check`.

## License

Licensed under either of [Apache License 2.0](../LICENSE-APACHE) or
[MIT license](../LICENSE-MIT) at your option.
