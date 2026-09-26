# vibetrace

**Local observability for AI-assisted dev workflows.** See your coding agents
and their subagents as a live graph, with tokens, duration and cost for each
of them.

> Status: early work in progress (milestone 0 bis). Only a CLI is available for now.

- **Zero config**: reads the session files your tools already write on disk.
- **Local only**: nothing leaves your machine.
- **Sources**: Claude Code and oh-my-pi, picked with `--source` (`omp` by default).

## Try it

Requires a Rust toolchain ([rustup](https://rustup.rs)).

```sh
# List your oh-my-pi sessions (default source, ~/.omp/agent/sessions)
cargo run -- sessions

# ... or your Claude Code sessions
cargo run -- sessions --source claude-code

# Show the agent tree of one session
cargo run -- inspect --source omp ~/.omp/agent/sessions/<bucket>/<timestamp>_<session-id>.jsonl
cargo run -- inspect --source claude-code ~/.claude/projects/<project>/<session-id>.jsonl

# ... with API-equivalent costs for Claude Code, using the LiteLLM price table
# (an omp session already carries its own recorded cost, no table needed)
curl -L -o prices.json https://raw.githubusercontent.com/BerriAI/litellm/main/model_prices_and_context_window.json
cargo run -- inspect --source claude-code --prices prices.json <session.jsonl>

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

Example output, `--source claude-code --prices prices.json`: costs are estimated from the
LiteLLM table, marked `~$`:

```text
session 0f6c2a4e-1111-4c2b-9d3e-5a6b7c8d9e0f · ClaudeCode · /Users/demo/code/demo-app
0f6c2a4e [main] claude-sonnet-4-5-20250929 · 3 LLM call(s) · 2 tool call(s) · 1m20s · in 40 · out 270 · cache read 53.3k · cache write 4.3k · ~$0.0363
└─ a1b2c3d4 [Explore: Find config loading] claude-haiku-4-5-20251001 · 4 LLM call(s) · 3 tool call(s) (1 failed) · 1m02s · in 5.7k · out 295 · cache read 4.8k · cache write 0 · ~$0.0061
   └─ e5f6a7b8 [Explore: Check config tests] claude-haiku-4-5-20251001 · 1 LLM call(s) · 0 tool call(s) · 14s · in 800 · out 40 · cache read 0 · cache write 0 · ~$0.0008

total · in 6.5k · out 605 · cache read 58.1k · cache write 4.3k · ~$0.0432
```

## Roadmap

1. Index all your history in SQLite.
2. Live updates + local web server (`vibetrace serve`).
3. Web UI: sessions, agent graph, detail panel (prompts, tool calls, diffs).
4. Multi-session dashboard and critical path.

Later: re-run a subagent with an edited prompt, control a running agent.

## Development

```sh
cargo test              # Rust tests (snapshot tests use insta)
cargo insta review      # accept snapshot changes (cargo install cargo-insta)
cargo clippy --all-targets
cd web && npm install && npm run dev   # web UI (placeholder for now)
```

Layout: `crates/vibetrace-core` (model + source adapters), `crates/vibetrace`
(CLI), `web/` (React UI), `fixtures/` (test sessions), `docs/` (design notes, in French).

## Privacy

vibetrace reads your agent transcripts, which may contain code, prompts and
secrets. It never sends them anywhere. Be careful before sharing fixtures or
exports.

## License

Licensed under either of [Apache License 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option.
