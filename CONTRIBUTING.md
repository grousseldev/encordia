# Contributing to Encordia

Thanks for your interest. Encordia is a small project maintained by one person,
so a short discussion before a big change saves everyone time.

## Before you start

- **Bug**: open an issue with the steps to reproduce, your OS, the Encordia
  version and the Source (Claude Code, oh-my-pi, OpenCode) involved. Do not
  paste real transcripts: they may contain secrets.
- **Feature**: open an issue first and describe the need, not only the
  solution. Larger features are tracked in [`docs/roadmap.md`](docs/roadmap.md).
- **Security problem**: see [`SECURITY.md`](SECURITY.md), not a public issue.

## Vocabulary

Domain terms are defined in [`CONTEXT.md`](CONTEXT.md). Use them exactly in
code, UI and docs. Past decisions are in [`docs/adr/`](docs/adr/).

## Set up

Rust 1.89+, and Node 22 with npm for the web interface.

```sh
git clone https://github.com/grousseldev/encordia.git
cd encordia
cd web && npm ci && npm run build && cd ..   # the binary embeds web/dist
cargo run -- serve
```

For the front loop, see the [guide](docs/guide.md#development).

## Checks

Your pull request must pass the same checks as the CI:

```sh
cargo fmt --all --check
cargo clippy --all-targets -- -D warnings
cargo test --all          # also regenerates web/src/bindings/: commit the result
cd web && npm run lint && npm test && npm run build
```

Snapshot tests use [insta](https://insta.rs): review changes with
`cargo insta review`.

## Code conventions

- Keep the Rust simple: owned data (`String`, `Vec`), `.clone()` is fine, no
  lifetimes in structs, no advanced generics or macros, threads and channels
  rather than shared state.
- `crates/encordia-core` is a library with no I/O besides reading a Source's
  session store; errors use `thiserror`. `crates/encordia` is the binary;
  errors use `anyhow`.
- Session formats are not stable APIs: parsing must stay tolerant (optional
  fields, unknown variants, broken lines recorded as issues, never fatal).
- Never hard-code a model price: estimates come from the LiteLLM table.
- Fixtures must be synthetic or anonymized: no real paths, prompts, code or
  secrets.
- Code, comments, commit messages and docs are in English. Some design notes in
  `docs/` are still in French.
- Every new `/api` route goes through the token, `Origin` and `Host` guard and
  is added to the guard tests' `API_ROUTES`.
- When behaviour changes, update [`docs/guide.md`](docs/guide.md) and
  [`docs/agents/commands-reference.md`](docs/agents/commands-reference.md).

## Pull requests

- One topic per pull request, branched from `main`.
- Explain what and why, and link the issue.
- Add or update tests with your change.
- By contributing, you agree that your work is licensed under the project's
  terms: MIT OR Apache-2.0, at the user's option.

## AI assistants

Agent instructions are in [`CLAUDE.md`](CLAUDE.md) and `.agents/skills/`. They
describe the maintainer's own workflow; you are not required to follow it.
