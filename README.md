<p align="center"><img src="docs/design/encordia-logo-256.png" alt="Encordia logo" width="256" height="256"></p>

# Encordia

*Rope your AI agents into one team.*

[![CI](https://github.com/grousseldev/encordia/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/grousseldev/encordia/actions/workflows/ci.yml)
[![Latest release](https://img.shields.io/github/v/release/grousseldev/encordia?display_name=tag&sort=semver)](https://github.com/grousseldev/encordia/releases/latest)
[![Downloads](https://img.shields.io/github/downloads/grousseldev/encordia/total)](https://github.com/grousseldev/encordia/releases)
[![Last commit](https://img.shields.io/github/last-commit/grousseldev/encordia)](https://github.com/grousseldev/encordia/commits/main)
[![Open issues](https://img.shields.io/github/issues/grousseldev/encordia)](https://github.com/grousseldev/encordia/issues)
[![License](https://img.shields.io/badge/license-MIT%20%2F%20Apache--2.0-blue)](#license)
[![Rust 1.89+](https://img.shields.io/badge/rust-1.89%2B-orange?logo=rust)](https://rustup.rs)

**A local tool to observe and drive AI-assisted dev workflows.** See your
coding agents and their subagents as a live graph, with tokens, duration and
cost for each of them, grouped by project. Launch or resume sessions in a
terminal shown in the browser, and run your team's workflows from versioned
YAML templates.

![A session's Agent graph and its Timeline](docs/images/session.png)

## Features

- **Zero config, local only**: reads the session data your tools already write
  on disk. Nothing leaves your machine, except the public LiteLLM price table
  it downloads.
- **Sources**: Claude Code, oh-my-pi, OpenCode and Copilot CLI (observation only: `~/.copilot/session-state/`).
- **Projects and sessions**: sessions grouped by git repository, each with its
  agent graph, timeline, context window gauge, cost per LLM call and active time.
- **Archive**: a local SQLite copy of your history that survives the Sources'
  own cleanup.
- **Drive sessions**: launch or resume a session in a browser terminal
  (macOS and Linux), with its live usage next to it.
- **Templates and Workflows**: describe a team workflow (steps, gates,
  deliverables, items in parallel) in `.encordia/workflows/<name>.yaml`,
  validate it with `encordia template check`, then run it from the UI with
  per-step diffs, retry, resume and cancel.
- **Triggers**: start a Workflow by itself from a cron, the end of another
  Workflow, a command or an agent, once armed on your machine from the texts
  you reviewed (the template and every file of its skills' directories).
- **Statistics**: cost, time, rework and context over time, per project,
  template and workflow; Subscription limits of the Sources you track.

![A Workflow waiting on the gate of its last step](docs/images/workflow.png)

## Install

From a [GitHub Release](https://github.com/grousseldev/encordia/releases)
(macOS and Linux, no Rust or Node needed):

```sh
shasum -a 256 -c encordia-v<version>-<target>.tar.gz.sha256
tar -xzf encordia-v<version>-<target>.tar.gz
mv encordia-v<version>-<target>/encordia ~/.local/bin/   # a directory on your PATH
encordia --version
```

From source (Rust 1.89+, Node 22 and npm):

```sh
git clone https://github.com/grousseldev/encordia.git
cd encordia
scripts/install.sh
```

Update, uninstall and switching over from the former `vibetrace` name are in
the [guide](docs/guide.md#install).

## Quick start

```sh
encordia serve
```

It indexes your sessions, keeps watching them and prints a link carrying the
access token:

```text
listening on http://127.0.0.1:4317/?token=<64 hex characters>
```

Open it once (the browser keeps the token in a cookie), then:

1. `/projects` lists your projects; open one to see its sessions and their
   agent graph.
2. **New session** on a project's Overview tab opens Claude Code, oh-my-pi or
   OpenCode in a terminal in the browser.
3. Add a template to `.encordia/workflows/`, check it with
   `encordia template check`, and **Run** it from its page.

![A project's Overview tab](docs/images/project-overview.png)

Troubleshooting (`401`, port taken, `422` on launch, missing `web/dist`) is in
the [guide](docs/guide.md#quick-start).

## Documentation

- [User guide](docs/guide.md): install, Archive, Templates, Triggers,
  Workflows, Serve, privacy details.
- [Roadmap](docs/roadmap.md) and [guide's roadmap section](docs/guide.md#roadmap).
- [Architecture](docs/architecture.md), [decisions (ADR)](docs/adr/) and
  [glossary](CONTEXT.md).
- AI agents working on the code: [`CLAUDE.md`](CLAUDE.md).
- Project: [contributing](CONTRIBUTING.md), [security policy](SECURITY.md),
  [code of conduct](CODE_OF_CONDUCT.md), [third-party notices](NOTICE.md).
  Some design notes (`docs/architecture.md`, `docs/roadmap.md`, ...) are in French.

## Development

```sh
cargo test              # also regenerates the ts-rs bindings in web/src/bindings/
cargo clippy --all-targets -- -D warnings
cargo fmt
cd web && npm test      # Vitest
```

`cargo run -- <command>` is `encordia <command>` from a checkout. For the front
loop (`ENCORDIA_TOKEN=<token> npm run dev` in `web/`) and the release build,
see the [guide](docs/guide.md#development).

## Privacy

Encordia reads your agent transcripts, which may contain code, prompts and
secrets, and never sends them anywhere. `serve` listens on `127.0.0.1` only and
every `/api` route checks `Host`, `Origin` and an access token. Review templates
like code: `permissions: all` lets a step run any command unattended. Details,
including the optional Subscription tracking, are in the
[guide](docs/guide.md#privacy).

## License

Licensed under either of [Apache License 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option.
