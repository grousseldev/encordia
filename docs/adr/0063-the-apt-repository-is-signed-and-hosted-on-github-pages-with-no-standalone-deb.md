# The APT repository is signed and hosted on GitHub Pages, with no standalone `.deb`

Spec #645 (milestone 14c, ticket #648). Ubuntu and Debian users expect `sudo apt install` and `apt upgrade`, which a `.deb` downloaded by hand cannot give.

## Decision

- **A repository of our own.** `grousseldev/apt`, served by GitHub Pages (branch `main`, root) at `https://grousseldev.github.io/apt`. Layout: `pool/main/e/encordia/*.deb`, `dists/stable/main/binary-<arch>/Packages(.gz)`, `dists/stable/{Release,InRelease,Release.gpg}`, and the public key at the root (`encordia.gpg`, binary, and `encordia.asc`, armored).
- **`.deb` files from the Release binaries.** `cargo-deb` builds one per architecture (`amd64` from `x86_64-unknown-linux-gnu`, `arm64` from `aarch64-unknown-linux-gnu`) with `--no-build`, so the package holds the very binary of the Release. The metadata is in `[package.metadata.deb]` of `crates/encordia/Cargo.toml`: binary in `/usr/bin/encordia`, `Depends: libc6 (>= 2.35)` (written by hand, since `$auto` cannot inspect a foreign architecture), `Recommends: git`, no deb revision.
- **Index and signature.** `apt-ftparchive` writes `Packages` and `Release` (suite and codename `stable`, component `main`); `InRelease` and `Release.gpg` are signed with the private key of the `APT_SIGNING_KEY` secret (armored, no passphrase). The key is read from the secret only and never sits in a repository.
- **Every version is kept** in the pool (`apt install encordia=<version>` pins or downgrades); a pre-release never reaches the repository.
- **The user trusts the key for this repository only**: `/etc/apt/keyrings/encordia.gpg` with `signed-by=` in the source line.
- **The `apt` job** is in the reusable workflow `packages.yml` next to `homebrew` (ADR 0062): same triggers, same `Publish packages` recovery. It pushes with `APT_REPO_TOKEN` (fine-grained, `Contents: Read and write` on `grousseldev/apt` only), then installs the package in `ubuntu:22.04` and `debian:12` containers and runs `encordia --version`.
- Guaranteed on Ubuntu 22.04+ and Debian 12+ (glibc 2.35), `amd64` and `arm64`; only the `amd64` install is checked in CI.

## Considered Options

1. A `.deb` attached to the Release: no `apt upgrade`.
2. The `gh-pages` branch of `encordia`: mixes packages into the code repository's history.
3. Cloudsmith or packagecloud: a third-party account and its limits.
4. Snap: `classic` confinement, reviewed by hand by the Snap Store.
5. **Chosen**: a signed repository of our own on GitHub Pages.

## Consequences

- A GPG key to keep and eventually rotate (rotation is not automated: users download the new key).
- A second repository and a second secret (`APT_REPO_TOKEN`), plus `APT_SIGNING_KEY`.
- `apt upgrade` updates Encordia.
- A failed `apt` job never fails the Release (already published); `Publish packages` redoes it.
- The repository grows by two `.deb` files per final Release.
