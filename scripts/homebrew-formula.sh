#!/usr/bin/env bash
# Writes the Homebrew formula of a Release on stdout.
#
#   scripts/homebrew-formula.sh <tag> <dir>
#
# <tag> is the Release tag (v1.2.3). <dir> holds the four checksum files of
# the Release, encordia-<tag>-<target>.tar.gz.sha256 (`shasum -a 256` output).
set -euo pipefail

if [ "$#" -ne 2 ]; then
  echo "usage: $0 <tag> <dir with the four .sha256 files>" >&2
  exit 2
fi
tag=$1
dir=$2
case "$tag" in
  v[0-9]*.[0-9]*.[0-9]*) ;;
  *) echo "error: '$tag' is not a release tag (v<major>.<minor>.<patch>)" >&2; exit 2 ;;
esac
version=${tag#v}
case "$version" in
  *-*) echo "error: $tag is a pre-release, the tap only follows final versions" >&2; exit 2 ;;
esac

sha() {
  local file="$dir/encordia-$tag-$1.tar.gz.sha256" sum
  [ -f "$file" ] || { echo "error: $file not found" >&2; exit 1; }
  sum=$(awk '{ print $1; exit }' "$file")
  echo "$sum" | grep -Eq '^[0-9a-f]{64}$' || { echo "error: no SHA-256 in $file" >&2; exit 1; }
  echo "$sum"
}

base="https://github.com/grousseldev/encordia/releases/download/$tag/encordia-$tag"
arm_mac=$(sha aarch64-apple-darwin)
intel_mac=$(sha x86_64-apple-darwin)
arm_linux=$(sha aarch64-unknown-linux-gnu)
intel_linux=$(sha x86_64-unknown-linux-gnu)

cat <<FORMULA
class Encordia < Formula
  desc "Observe, launch and chain your coding-agent sessions"
  homepage "https://github.com/grousseldev/encordia"
  version "$version"
  license any_of: ["MIT", "Apache-2.0"]

  on_macos do
    on_arm do
      url "$base-aarch64-apple-darwin.tar.gz"
      sha256 "$arm_mac"
    end
    on_intel do
      url "$base-x86_64-apple-darwin.tar.gz"
      sha256 "$intel_mac"
    end
  end

  on_linux do
    on_arm do
      url "$base-aarch64-unknown-linux-gnu.tar.gz"
      sha256 "$arm_linux"
    end
    on_intel do
      url "$base-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "$intel_linux"
    end
  end

  def install
    bin.install "encordia"
  end

  def caveats
    <<~EOS
      Encordia reads the sessions of the coding agents you install separately
      (Claude Code, oh-my-pi, OpenCode, Copilot CLI). git is recommended.
    EOS
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/encordia --version")
  end
end
FORMULA
