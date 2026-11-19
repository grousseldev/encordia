#!/bin/sh
# Cuts a release locally: bumps the version, commits, tags, builds the front
# and the release binary, and packs them in dist/.
#
# Usage: scripts/release.sh <version>      (for example 0.1.1, without the "v")
#
# It stops at the first error and pushes nothing: the commands that publish
# the commit, the tag and the GitHub Release are printed at the end. Host
# target only (no cross-compilation).

set -eu

MIN_NODE_MAJOR=22

die() {
  echo "release.sh: error: $*" >&2
  exit 1
}

have() {
  command -v "$1" >/dev/null 2>&1
}

# Runs a command with its output in $logs/<name>.log; on failure, shows the
# tail of the log and stops.
run_logged() {
  log="$logs/$1.log"
  shift
  "$@" >"$log" 2>&1 || {
    tail -n 40 "$log" >&2
    die "$* failed, full log: $log"
  }
}

[ "$#" -eq 1 ] || die "usage: scripts/release.sh <version>"
version=$1
tag="v$version"

# Semver: MAJOR.MINOR.PATCH, optional -prerelease and +build.
echo "$version" | grep -Eq '^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-[0-9A-Za-z-]+(\.[0-9A-Za-z-]+)*)?(\+[0-9A-Za-z-]+(\.[0-9A-Za-z-]+)*)?$' ||
  die "'$version' is not a semver version (expected MAJOR.MINOR.PATCH, without a leading v)"

for tool in git cargo npm node rustc tar shasum; do
  have "$tool" || die "$tool was not found on the PATH"
done

node_version=$(node --version) || die "could not run node --version"
node_major=${node_version#v}
node_major=${node_major%%.*}
case "$node_major" in
  '' | *[!0-9]*) die "could not read the Node version from '$node_version'" ;;
esac
if [ "$node_major" -lt "$MIN_NODE_MAJOR" ]; then
  die "Node $MIN_NODE_MAJOR or later is required, found $node_version"
fi

root=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)
cd "$root"

echo "==> checks"
[ -z "$(git status --porcelain)" ] || die "the working tree is not clean"

git fetch --quiet origin main || die "could not fetch origin/main"
head_sha=$(git rev-parse HEAD)
main_sha=$(git rev-parse origin/main)
[ "$head_sha" = "$main_sha" ] ||
  die "HEAD ($head_sha) is not origin/main ($main_sha); a detached HEAD at origin/main is fine"

if git rev-parse --verify --quiet "refs/tags/$tag" >/dev/null; then
  die "the tag $tag already exists locally"
fi
remote_tag=$(git ls-remote --tags origin "refs/tags/$tag") || die "could not read the tags of origin"
[ -z "$remote_tag" ] || die "the tag $tag already exists on origin"

target=$(rustc -vV | sed -n 's/^host: //p')
[ -n "$target" ] || die "could not read the host target from rustc -vV"

logs="${TMPDIR:-/tmp}/encordia-release"
mkdir -p "$logs"

echo "==> bumping the version to $version"
tmp=$(mktemp)
awk -v v="$version" '
  /^\[/ { in_pkg = ($0 == "[workspace.package]") }
  in_pkg && !done && /^version[ \t]*=/ { print "version = \"" v "\""; done = 1; next }
  { print }
  END { if (!done) exit 1 }
' Cargo.toml >"$tmp" || {
  rm -f "$tmp"
  die "no version found in [workspace.package] of Cargo.toml"
}
cat "$tmp" >Cargo.toml
rm -f "$tmp"
run_logged cargo-update cargo update -w
git add Cargo.toml Cargo.lock
git commit --quiet -m "chore(release): $tag"
git tag -a "$tag" -m "$tag"

trap 'status=$?; [ "$status" -eq 0 ] || printf "%s\n" "release.sh: the commit and the tag $tag were created locally; to retry, undo them with:" "  git tag -d $tag && git reset --hard $main_sha" >&2' EXIT

echo "==> building the web front (web/)"
run_logged web sh -c 'cd web && npm ci && npm run build'

echo "==> building the release binary"
run_logged cargo-build cargo build --release --locked

echo "==> packing dist/"
name="encordia-$tag-$target"
stage="dist/$name"
rm -rf "$stage"
mkdir -p "$stage"
cp target/release/encordia README.md LICENSE-MIT LICENSE-APACHE "$stage/"
archive="dist/$name.tar.gz"
tar -czf "$archive" -C dist "$name"
rm -rf "$stage"
(cd dist && shasum -a 256 "$name.tar.gz" >"$name.tar.gz.sha256")
sha256="$archive.sha256"
(cd dist && shasum -a 256 -c "$name.tar.gz.sha256" >/dev/null) || die "the checksum does not verify"

echo
echo "==> release $tag ready (nothing was pushed)"
echo "commit:  $(git rev-parse HEAD)"
echo "tag:     $tag"
echo "archive: $archive"
echo "sha256:  $sha256"
echo "         $(cat "$sha256")"
echo
echo "To publish:"
echo "  git push origin HEAD:refs/heads/main"
echo "  git push origin $tag"
echo "  gh release create $tag $archive $sha256 --title $tag --generate-notes"
