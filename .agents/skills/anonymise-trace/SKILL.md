---
name: anonymise-trace
description: Turn a real Claude Code session under ~/.claude/projects/ into an anonymized real fixture in fixtures/claude-code/projects/. Use when asked to add or refresh a real fixture.
disable-model-invocation: true
---

# anonymise-trace

Produces a **real fixture** (see `CONTEXT.md`) from a session actually
written by Claude Code, so vibetrace's tests run against the format Claude
Code really writes, not just a hand-written approximation.

## Only personal sessions

**Never** run this on a session from a professional / client project. Only
the maintainer's own personal projects may end up in this public repo's
fixtures. If in doubt which project a session belongs to, ask before running
the script.

## Command

```bash
python3 .agents/skills/anonymise-trace/anonymise.py <session.jsonl> --out fixtures/claude-code/projects
```

`<session.jsonl>` is the main transcript, e.g.
`~/.claude/projects/-Users-you-code-your-app/91dd56c7-….jsonl`. The script
picks up its sibling `<sessionId>/subagents/agent-*.jsonl` and
`.meta.json` files on its own. Output goes to
`fixtures/claude-code/projects/-Users-demo-code-real-session/`, same
filenames as the input.

The script fails with a clear message and writes nothing if the input does
not look like a Claude Code session (wrong extension, a line that is not
JSON, or no line carrying both `type` and `sessionId`).

Only Claude Code is supported today. Its file layout and allowlist are
isolated in `anonymise.py` from the generic JSON-redaction code, so an
oh-my-pi mode can be added later (milestone 4) without touching the generic
part.

## Manual review before committing

The script has no automated tests: it is validated by hand on first use, and
every time you re-run it. Before committing its output:

1. Read the anonymized files. No prompt, code, file content or real path
   should remain; only structural fields (ids, timestamps, model, usage,
   tool names, `type`/`role`) are kept verbatim, and `cwd` is rewritten to
   `/Users/demo/code/real-session`. Everything else must read as
   `"<redacted N chars>"`.
2. Run `cargo test`: the leak test in
   `crates/vibetrace-core/tests/claude_code.rs` fails if any real home path
   slipped through, and the snapshot test shows what vibetrace makes of the
   session.
