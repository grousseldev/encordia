# vibetrace

**Local observability for AI-assisted dev workflows.** See your coding agents
and their subagents as a live graph, with tokens, duration and cost for each
of them.

> Status: early work in progress (milestone 0). Only a CLI is available for now.

- **Zero config**: reads the session files your tools already write on disk.
- **Local only**: nothing leaves your machine.
- **Sources**: Claude Code (now), oh-my-pi (next).

## Try it

Requires a Rust toolchain ([rustup](https://rustup.rs)).

```sh
# List your Claude Code sessions
cargo run -- sessions

# Show the agent tree of one session
cargo run -- inspect ~/.claude/projects/<project>/<session-id>.jsonl

# ... with API-equivalent costs, using the LiteLLM price table
curl -L -o prices.json https://raw.githubusercontent.com/BerriAI/litellm/main/model_prices_and_context_window.json
cargo run -- inspect --prices prices.json <session.jsonl>

# Try it on the bundled fixture
cargo run -- inspect fixtures/claude-code/projects/-Users-demo-code-demo-app/0f6c2a4e-1111-4c2b-9d3e-5a6b7c8d9e0f.jsonl
```

Example output:

```text
session 0f6c2a4e-1111-4c2b-9d3e-5a6b7c8d9e0f · ClaudeCode · /Users/demo/code/demo-app
0f6c2a4e [main] claude-sonnet-4-5-20250929 · 3 LLM call(s) · 2 tool call(s) · 1m20s · in 40 · out 270 · cache read 53.3k · cache write 4.3k
└─ a1b2c3d4 [Explore] claude-haiku-4-5-20251001 · 3 LLM call(s) · 2 tool call(s) (1 failed) · 1m02s · in 4.1k · out 225 · cache read 3.3k · cache write 0
```

## Roadmap

1. Index all your history in SQLite.
2. Live updates + local web server (`vibetrace serve`).
3. Web UI: sessions, agent graph, detail panel (prompts, tool calls, diffs).
4. oh-my-pi support.
5. Multi-session dashboard and critical path.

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
