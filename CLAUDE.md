# CLAUDE.md

Guidance for AI coding agents working on vibetrace.

## Project
vibetrace is a local, open-source observability tool for AI-assisted dev
workflows: it reads the session files written by coding agents (Claude Code,
then oh-my-pi) and shows agents/subagents as a graph with tokens, duration and
cost. Design notes (in French): `docs/besoin-fonctionnel.md`,
`docs/architecture.md`; milestones and their status: `docs/roadmap.md`.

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
  while serving the Archive read-only on `http://127.0.0.1:<port>`
  (`GET /api/sessions`, `GET /api/sessions/{source}/{session_id}`,
  `GET /api/events` SSE) until Ctrl-C.
- Web: `cd web && npm run dev | build | lint`.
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
