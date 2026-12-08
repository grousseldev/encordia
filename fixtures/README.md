# Fixtures

Session files that mimic the on-disk layout of each source. They are used
by the snapshot tests (`cargo test`, review with `cargo insta review`).

- `claude-code/projects/…` mirrors `~/.claude/projects/…`.
- `omp/sessions/…` mirrors `~/.omp/agent/sessions/…`.
- `rewrites/claude-code/projects/…` holds one synthetic Claude Code session
  (spec #504): a gap of 90 minutes then an LLM call that writes the context
  again, a Cache rewrite past Claude Code's 1-hour Cache lifetime. It sits apart
  so the tests that index the other roots keep their counts.
- `calls/{claude-code/projects,omp/sessions}/…` hold the synthetic sessions
  of the per-call model (ADR 0017), three per Source: a model switch inside
  one agent, a compaction, a subagent woken up twice. They sit apart from
  the two roots above so the tests that index those keep their counts.
- `turns/claude-code/projects/…` holds six synthetic Claude Code sessions of
  the Agent turn (ADR 0048), one per end or continuation fact: a turn that
  ended (`end_turn`, then a `turn_duration` line), a tool call with no result,
  text then `tool_use`, an interruption, an API error and a Prompt after an end
  of turn. They sit apart from `claude-code/` so the tests that index it keep
  their counts. `turns/omp/sessions/…` holds the same six for oh-my-pi
  (`stop`, `toolUse` with no result, text then `toolUse`, `aborted`, `error`,
  a Prompt after a `stop`). `turns/opencode/turns.sql` holds the same six
  synthetic OpenCode sessions (`finish` of `stop` then an `idle` row, a
  message with no `completed`, text then `tool-calls`, `finish` of `error`,
  `finish` of `error` with an `aborted` error for an interruption, a Prompt after an end of turn), loaded like the other OpenCode fixtures.
- `opencode/` holds OpenCode's fixtures as **SQL text**, never a binary
  `.db`: OpenCode keeps its sessions in a database, so a fixture is a file
  that creates `session_v2` and `session_message` as OpenCode v2 does and
  fills them, loaded by the tests into a temporary database (in WAL mode, as
  OpenCode's). `session-tree.sql` is synthetic (a nested subagent, a fork, a
  compaction, a tool error, an unknown message type, an unreadable record…);
  `real-session.sql` is a real session, anonymized (one root, one subagent,
  two models, real tokens and costs).
  `rewrite-session.sql` is that session with one change (spec #504): a
  10-minute tool call (the subagent runs 10 minutes longer) then an LLM call
  that writes the whole context again, with its recorded cost recomputed, a
  Cache rewrite after a long tool.
- `subscription/` holds the synthetic `~/.claude.json` files of Claude Code's
  Subscription cache (milestone 4c): `claude-code-pro.json` (the 5-hour and
  Weekly windows), `claude-code-enterprise.json` (`extra_usage` alone, other
  windows null, unknown keys), `claude-code-no-cache.json` (no
  `cachedUsageUtilization`) and `claude-code-unreadable.json` (a truncated
  JSON text). It also holds the token channel's (OpenCode) answers of
  Anthropic, written after the shape observed on the real endpoint:
  `usage-response-pro.json`, `usage-response-opus-sonnet.json` (Weekly Opus
  and Sonnet windows), `usage-response-extra-usage-disabled.json`,
  `usage-response-enterprise.json` and `profile.json`; and
  `opencode-credential.sql`, an OpenCode `credential` table with a fake
  `Claude OAuth` credential, loaded by the tests into a temporary database.
  Emails are `@example.com`, UUIDs and tokens obviously fake.
- `templates/` is a synthetic repository for `template check`: templates
  under `.encordia/workflows/` (one valid, the others invalid by error
  family) and stub skills under `.agents/skills/` and `.claude/skills/`.
- `triggers/` is a synthetic repository for the trigger half of `template
  check` (milestone 10): a handful of templates under `.encordia/workflows/`
  (with inputs, with a Step input, an invalid one) and the trigger files under
  `.encordia/triggers/`, one valid trigger per kind (`spec-to-impl` for `workflow_end`,
  `nightly-deps` for `cron`) and one invalid trigger per error family
  (`bad-*`, the two cycles `z-cycle-*`).
- `workflow/` holds the fake Source programs of the Workflow seam
  (`fake-claude.sh`, `fake-omp.sh`, sharing `common.sh`): they check the
  arguments of a step's command line, print oh-my-pi's first line, write a
  synthetic session file and reply with what they received. Markers in a
  step's prompt (`FAKE_EXIT_3`, `FAKE_NO_REPLY`, …) pick another behaviour;
  each script's header lists them. `fake-claude-tui.sh` and
  `fake-omp-tui.sh` stand in for the Sources' interactive interface in a
  step Terminal (a real PTY): they check their arguments, write a session
  and the Source's runtime state file, record their pid in `$FAKE_PIDS`,
  then read what is typed (`exit <code>`, `reply <text>`, `work` for an
  in-progress Agent turn (Claude Code and oh-my-pi), `session`, `args`
  for a Reply that echoes the flags they started with) until
  killed; markers `FAKE_NO_REPLY`, `FAKE_NO_FILE` (Claude Code) and
  `FAKE_NO_STATE` (oh-my-pi) leave out the Reply, the session file or the
  state file, and `FAKE_IGNORE_HUP` (both) makes them outlive `SIGHUP` and
  the end of their terminal, so only `SIGKILL` ends them.
- Two kinds: **synthetic** fixtures, written by hand for one scenario, and
  **real** fixtures, anonymized from a session actually produced by an
  agent (see `CONTEXT.md`). Add a real one with the `anonymise-trace` skill
  (`.agents/skills/anonymise-trace/SKILL.md`: for OpenCode it reads one root
  session tree from `opencode.db` read only and writes
  `fixtures/opencode/real-session.sql`); never write a real session's files
  or rows here by hand.

When you add a real fixture, **anonymize it first** (paths, prompts, code,
secrets): the `anonymise-trace` skill does this. Keep fixtures small: one
scenario per synthetic file; a real fixture is kept whole (no line
dropped).
- `context/{valid,date-only,no-front-matter,unreadable}/…` hold synthetic
  Project contexts (milestone 13b, spec #570), each the content of a
  `.encordia/context/` directory: a valid one (RFC 3339 `generated`, `tools.md`,
  entries of several kinds and areas, an inline list, a block list, a scalar
  `areas`, an unknown key, an entry with no body), one whose `generated` is a
  date alone, one with no `generated` and an entry with no front matter, and
  one with an unreadable front matter.
