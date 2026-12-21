# Homebrew goes through our own tap with prebuilt binaries, and the Release pipeline writes the formula

Spec #645 (milestone 14a, ticket #646). Installing Encordia meant downloading a Release archive by hand or building it from source, and the architecture notes claimed cargo-dist did the distribution, which was never true: the Release is a hand-written pipeline.

## Decision

- **A tap of our own.** `grousseldev/homebrew-tap` holds `Formula/encordia.rb`. `brew install grousseldev/tap/encordia` installs the prebuilt binary of the latest Release on macOS (`aarch64`, `x86_64`) and Linux (`aarch64`, `x86_64`, Linuxbrew): an `on_macos`/`on_linux` × `on_arm`/`on_intel` block per target with the archive URL and its `sha256`. `install` copies `encordia` into `bin`, a `test` block runs `encordia --version`, `caveats` say the Sources are installed separately and `git` is recommended. No `depends_on`, no `service`.
- **The Release pipeline writes the formula.** `scripts/homebrew-formula.sh <tag> <dir>` reads the four `.sha256` files of the Release and writes the formula on stdout; it refuses a pre-release tag. CI runs it on `fixtures/packaging/` and compares byte for byte, and runs `brew style` on the result on macOS.
- **A reusable workflow.** The `homebrew` job lives in `.github/workflows/packages.yml` (`workflow_call`, input `tag`), called by `release.yml` after `publish` for a final version only, and by the manual `Publish packages` workflow (`workflow_dispatch`, input `tag`), which refuses a pre-release and a tag with no Release. The job pushes with `HOMEBREW_TAP_TOKEN` (fine-grained, `Contents: Read and write` on the tap only), then runs `brew install` and checks `encordia --version`.
- **Linux binaries on Ubuntu 22.04.** The Linux build jobs use `ubuntu-22.04` and `ubuntu-22.04-arm`, so the binaries need glibc 2.35 at most.

## Considered Options

1. homebrew-core: needs notability and reviews, and builds from source.
2. cargo-dist: replaces the hand-written pipeline the project already relies on.
3. **Chosen**: a job in the hand-written pipeline, writing a formula of our own tap.

## Consequences

- One more secret, `HOMEBREW_TAP_TOKEN`.
- A failed tap push never fails the Release (already published); it is redone with `Publish packages`.
- Pre-releases are never published to the tap, so `brew upgrade` only gives final versions.
- Linux binaries no longer run on a distribution older than glibc 2.35.
- Later Package channels (APT, ADR 0063) add jobs to the same reusable workflow.
