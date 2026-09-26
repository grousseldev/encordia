---
name: anonymise-trace
description: Turn a real Claude Code session under ~/.claude/projects/ or a real oh-my-pi session under ~/.omp/agent/sessions/ into an anonymized real fixture (fixtures/claude-code/projects/ or fixtures/omp/sessions/). Use when asked to add or refresh a real fixture.
disable-model-invocation: true
---

# anonymise-trace

Produces a **real fixture** (see `CONTEXT.md`) from a session actually
written by Claude Code or oh-my-pi, so vibetrace's tests run against the
format each tool really writes, not just a hand-written approximation.

## Only personal sessions

**Never** run this on a session from a professional / client project. Only
the maintainer's own personal projects may end up in this public repo's
fixtures. If in doubt which project a session belongs to, ask before running
the script.

## Command

The format (Claude Code or oh-my-pi) is auto-detected from the session
file's own header; there is no mode flag.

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

The script fails with a clear message and writes nothing if the input does
not look like a session of either format (wrong extension, a line that is
not JSON, or no line carrying the header each format requires: `type` +
`sessionId` for Claude Code, `{"type":"session","version":<int>,...}` for
oh-my-pi).

Both formats' file layouts and allowlists are isolated in `anonymise.py`
from the generic JSON-redaction code (`deep_redact`/`keep_only`), which
neither format's section touches.

## Manual review before committing

The script has no automated tests: it is validated by hand on first use, and
every time you re-run it. Before committing its output:

1. Read the anonymized files. No prompt, code, file content or real path
   should remain; only structural fields (ids, timestamps, model, usage,
   tool names, `type`/`role`) are kept verbatim, and `cwd` (both formats)
   plus oh-my-pi's `parentSession` are rewritten to fixed demo paths.
   Everything else must read as `"<redacted N chars>"`.
2. Run `cargo test`: the leak test in
   `crates/vibetrace-core/tests/claude_code.rs` (it walks the whole
   `fixtures/` tree, so it covers both formats) fails if any real home path
   slipped through, and the relevant snapshot test shows what vibetrace
   makes of the session.

