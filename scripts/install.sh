#!/bin/sh
# Builds the web front, then installs the `vibetrace` binary with it embedded.
#
# Run it from anywhere; it works on the checkout it lives in. Running it again
# is the update path: `git pull`, then `scripts/install.sh`.
#
# It fails when `cargo`, `npm` or Node >= 22 is missing, and only warns when
# `git`, `claude` or `omp` is. It never installs those tools, and there is no
# uninstall mode (see "Uninstall" in the README).
#
# The binary goes where `cargo install` puts it: `$CARGO_INSTALL_ROOT/bin`
# when that variable is set, else `$CARGO_HOME/bin`, else `~/.cargo/bin`.

set -eu

MIN_NODE_MAJOR=22

die() {
  echo "install.sh: error: $*" >&2
  exit 1
}

warn() {
  echo "install.sh: warning: $*" >&2
}

have() {
  command -v "$1" >/dev/null 2>&1
}

root=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)

# Required tools.
have cargo || die "cargo was not found on the PATH; install Rust stable (>= 1.88) with https://rustup.rs"
have npm || die "npm was not found on the PATH; install Node $MIN_NODE_MAJOR or later with npm (https://nodejs.org)"
have node || die "node was not found on the PATH; install Node $MIN_NODE_MAJOR or later (https://nodejs.org)"

node_version=$(node --version) || die "could not run node --version"
node_major=${node_version#v}
node_major=${node_major%%.*}
case "$node_major" in
  '' | *[!0-9]*) die "could not read the Node version from '$node_version'" ;;
esac
if [ "$node_major" -lt "$MIN_NODE_MAJOR" ]; then
  die "Node $MIN_NODE_MAJOR or later is required, found $node_version"
fi

# Optional tools: vibetrace installs without them, but cannot use them.
have git || warn "git was not found on the PATH; projects, the Repository status, Step diffs and parallel items need it"
have claude || warn "claude was not found on the PATH; launching Claude Code sessions and steps will fail"
have omp || warn "omp was not found on the PATH; launching oh-my-pi sessions and steps will fail"

echo "==> building the web front (web/)"
(cd "$root/web" && npm ci && npm run build)

echo "==> installing vibetrace (cargo install)"
(cd "$root" && cargo install --path crates/vibetrace --locked)

if [ -n "${CARGO_INSTALL_ROOT:-}" ]; then
  bin_dir="$CARGO_INSTALL_ROOT/bin"
elif [ -n "${CARGO_HOME:-}" ]; then
  bin_dir="$CARGO_HOME/bin"
elif [ -n "${HOME:-}" ]; then
  bin_dir="$HOME/.cargo/bin"
else
  # No HOME to expand (cargo found the home directory elsewhere): name it as
  # the user would.
  # shellcheck disable=SC2088
  bin_dir='~/.cargo/bin'
fi

echo "==> vibetrace installed in $bin_dir/vibetrace"
case ":$PATH:" in
  *":$bin_dir:"*) ;;
  *) warn "$bin_dir is not on your PATH; add it to run vibetrace by name" ;;
esac
