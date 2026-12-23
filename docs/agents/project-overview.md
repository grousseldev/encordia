# Project overview (detail)

Long-form description of what Encordia does, milestone by milestone. Moved out of `CLAUDE.md` to keep the session context small; read it when you need the history or the scope of a feature.

Encordia is a local, open-source tool to observe and drive AI-assisted dev
workflows: it reads the session data written by coding agents (Claude Code,
then oh-my-pi, then OpenCode, then Copilot CLI), shows agents/subagents as a graph with tokens, duration and
cost, groups sessions by project, (milestone 3 bis b, ADR 0004) launches
and resumes sessions from the browser, (milestone 5, ADRs 0006/0007)
reads and validates workflow Templates versioned in a repository, and
(milestones 6a-6e, ADRs 0008-0014) runs their steps (autonomous or
interactive, repeated per item, retried, resumed) and shows what each one
changed (a Step diff, read from git): a Workflow is one
execution of a Template, run inside `serve`. A project's page also shows
(milestone 6f, ADR 0015) where the repository stands in each of its
directories (the Repository status, read from git on demand, never written).
Each agent also shows (milestone 6 bis, ADR 0016) its Context size, the prompt
of its last LLM call, against its model's Context window from the Price
table, as a "Context window" gauge. Each LLM call is priced
(milestone 7a, ADRs 0017 and 0018) with its own model at the price in force
on its date, from a Price history kept in the Archive, and a step's or item's
Usage tab shows its Step cost by model and by token kind with its Cache hit
rate. Its time (milestone 7b, ADR 0019, closes #16) is its Active time, the
Waiting time of each step and item by cause from a Status history the engine
writes, and its Rework cost with its counters of failures, Retries, Takeovers
and gate refusals (and Conflict resolutions, milestone 6h). These figures are followed over time (milestone 7c, ADR
0020): a project's Stats tab (cost per day, week or month, the time of its
Workflows, the templates that have Workflows), a template's Workflows tab, a
Workflow's header figures and a step's context curve, drawn with Recharts. The Usage tab also audits a
step's cost (milestone 7d, spec #504, ADR 0053): its Cache rewrites with their
cause and Rewrite cost, and a "By Agent kind" table (Main agent, each Subagent
type, untyped) by model. A
Workflow can be cancelled (milestone 6g, ADR 0021, spec #238): closed for
good, nothing of it can run again. The merge conflict of a parallel item
(milestone 6h, ADR 0028, spec #285) is resolved once, in the background, by
the item's own session in its worktree, then merged again (a Conflict
resolution). A Template can also declare **Workflow inputs** (milestone 6i,
ADR 0031, spec #314): top-level `inputs` (`id`, `question`), asked once in the
Run box before the Step inputs, required, frozen with the Workflow (Archive
schema v16) and substituted for `{{<id>}}` in the `prompt` of every step, in
one pass, never interpreted by Encordia; the Step input is deprecated and
reported by a Template warning. A Workflow can also run in its own **Workflow
worktree** (milestone 6j, ADR 0032, spec #328): a detached git worktree that
Encordia creates at launch, on request, at a **Start point** (the Default
branch or a **Clean branch**, read on demand, never fetched) and that it never
merges or removes. A unit in its Step terminal (an interactive step or item,
a Takeover, a reopened Terminal) is `running` while the **Agent turn** of its
Main agent is in progress and `waiting` for the user once it has ended
(milestone 6o, ADR 0048, spec #424, which corrects 6b): each adapter reads the
end of turn its Source writes in its own session. A step's prompt (milestone 6p, ADR 0052, spec #497) copies the text of its
skills first (each an **Inlined skill**, in Template order, YAML front matter
stripped, under ``# Skill `<path>` `` then a `# Step` line), then the fixed
Deliverable instruction, then what varies (the step's prompt, Deliverable
description, items format, `## Input`, previous Deliverables, worktree
instruction, `## Item <id>`), which saves the tool calls that read each
`SKILL.md` (no prompt cache gain on OpenCode or Claude Code, ADR 0052); the texts are read from the project's root each time a
prompt is built, and an unreadable `SKILL.md` is refused with `422` at launch,
Retry, Resume and Takeover and fails a unit that starts later. A template can name a **Start ref** (milestone 6r, ADR 0061, spec #636): `start_from`, built from its Workflow inputs, makes its Workflow always run in a Workflow worktree created at that ref, fetched first when it is `<remote>/<branch>`; Encordia makes a **Worktree cleanup** (without force, `workflows.worktree_cleanup`, Archive v22) of a Workflow worktree at `done` and `cancelled`. A step can state a **Deliverable format** (milestone 6q, ADR 0059, spec #440): `deliverable_format`, a regular expression the whole Deliverable must match, checked when it is read, before its gate: an autonomous step that does not match fails (no automatic retry) and "Step done" is refused with `409`. Copilot CLI is a fourth Source (milestone 12a, spec #522, ADRs 0054 and 0055): its `events.jsonl` files are read, with an Estimated cost only. It is launched and resumed in a Terminal (12b, spec #531, ADR 0056: `copilot --session-id <id>`, the id chosen by Encordia, no state file) and runs as a workflow step's Source (milestone 12c, spec #535, ADR 0057): `source: copilot`, an autonomous step is `copilot --prompt=<prompt> --session-id <uuid> …` on a session id Encordia chooses, a refused gate resumes it with `--resume=<id>`, and an Effort Copilot CLI refuses runs again without `--reasoning-effort` with a Step warning. OpenCode is a third Source (milestone 9a,
ADRs 0022 to 0024, spec #248): its sessions are observed (indexed, watched,
shown with their subagents, Timeline, costs and Stats like the others), and
(milestone 9b, ADR 0025, spec #263) launched in a Terminal as
`opencode mini --standalone`, and (milestone 9c, ADRs 0026 and 0027, spec #270)
run as the Source of a workflow step, autonomous as `opencode run --standalone`
or interactive as `opencode mini --standalone`. The web UI opens on the
**Home** (milestone 4a, ADRs 0034 and 0035, spec #344), `/`, which covers every
project: its Workflows in progress, its "Triggers needing review" (the
`needs_review` Triggers, linked to the project page where the Re-arm is,
issue #443), its "Upcoming triggers" (the armed Triggers that have a Next due
time, spec #433), the **Activity** of a **Period** of 7 or 30 days (Cost,
Sessions, Workflows and Rework cost cards, then the top 5 projects by cost); the project list is at `/projects` (`?hidden=1` shows the
hidden ones), and the menu reads Home · Projects · Sessions. Each Source also
shows, as an indication only, the state of its **Subscription** (milestone 4c,
ADRs 0036 to 0038, spec #353): the limits of the Anthropic account it is
logged into, for the Sources the user chose to track (off by default). A
"Subscriptions" button in the navigation bar, on every page, opens a modal with
the account, the Measurement channel, "as of", a gauge per limit and a "Track
subscription" switch; the Home has a "Subscriptions" block for the Tracked
Sources. Claude Code is read from its own cache (`~/.claude.json`, no token, no
network); OpenCode, on explicit confirmation, with its own access token read
from `opencode.db` on each check, never stored, renewed or written. A
**Trigger** (milestone 10, ADRs 0042 to 0049, specs #387, #407 and #449; 10a ships the mechanism
with the `cron` and `workflow_end` kinds, 10b the `command` kind (edge and structured modes), 10c the
`agent` kind and 10d the **Manual check** ("Check now", ADR 0049, spec #449) and manual-only
`command` and `agent` triggers, with `every` left out) is a versioned file `.encordia/triggers/<name>.yaml` that
launches a Workflow of a template of the same repository when its condition is
met, and does nothing on a machine until the user **arms** it there; code, UI
and docs never say hook, schedule, automation, rule or watcher for a Trigger,
nor enable or activate for Arming. Design
notes (in French): `docs/besoin-fonctionnel.md`, `docs/architecture.md`,
`docs/triggers-design.md` (Triggers: use cases and sequences);
milestones and their status: `docs/roadmap.md`. **Visual identity**
(milestone 11, ADR 0050, spec #465; 11a is a frozen static mockup in
`docs/design/mockup/` and the optimised logo in `docs/design/`, 11b applies it to the
web UI ticket by ticket; 11c, ADR 0051, spec #479, adds a light Theme and a
System · Light · Dark switch kept per browser) gives the web UI a dark and a light
Theme: semantic colour tokens in one `@theme` block (dark) and a light set, DM Sans and Space Grotesk bundled into the binary, the Encordia logo as
favicon, orange reserved for the brand and actions; nothing changes in Rust, the API, the
Archive or the bindings. To write or edit a workflow
**Project context** (milestone 13, ADR 0058, spec #570; 13a moves the local base to
`.encordia/context/` and renames its skills and scripts, 13b adds `GET /api/projects/{id}/context`
and the "Project context" tab of the project page): Encordia reads a project's Project context
on demand from its main checkout and never writes it; no Archive change. Template, use the `encordia-template` skill
(`.agents/skills/encordia-template/`, its format reference is `REFERENCE.md`).
**Distribution** (milestone 14, spec #645; 14a, ADR 0062, ticket #646): the Release pipeline publishes every final Release to the **Package channels**: the Homebrew tap `grousseldev/homebrew-tap` (`brew install grousseldev/tap/encordia`, prebuilt binaries, formula written by `scripts/homebrew-formula.sh` in the reusable workflow `.github/workflows/packages.yml`, redone by the manual `Publish packages` workflow) and, from 14c (ADR 0063, ticket #648), the signed APT repository `grousseldev/apt` (the `apt` job of the same workflow builds the `.deb` files with `cargo-deb`, metadata in `crates/encordia/Cargo.toml`, signs with `APT_SIGNING_KEY`, publishes to GitHub Pages with `APT_REPO_TOKEN` and checks the install in `ubuntu:22.04` and `debian:12`); the Linux binaries are built on Ubuntu 22.04. 14b (ADR 0064, ticket #647) adds the **Update check**: `serve` and `index` start a background thread (`crates/encordia/src/update_check.rs`) that prints one stderr line when a newer final version is published, cached 24 h in `update-check.json`, off with `ENCORDIA_NO_UPDATE_CHECK` or `--no-update-check`; nothing changes in the Archive or the API.
**Shared templates** (milestone 15, spec #651, ADR 0065 to 0068): `.encordia/includes.yaml` declares **Includes** (alias, Shared repository, ref, selected `templates` and `triggers`); the **Include cache** (`<data dir>/encordia/includes/`, one bare clone per Shared repository and one read-only extraction per commit) is fetched only at a launch for a branch ref, through "Fetch includes" or when a frozen commit is missing, never by a read or the Trigger manager. 15a adds Shared skills `<alias>/<skill>` and the Include commit frozen with a Workflow (Archive v23), 15b Included templates (listed with their origin, launched by name with their skills and scripts), 15c Included triggers and the Arming that freezes the Include commit and every text (Archive v24).
