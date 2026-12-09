#!/usr/bin/env bash
# Starts a throw-away `encordia serve` on a clone of the SQLite Archive, so that
# a change can be tried without stopping the `serve` that uses the real Archive.
#
# Usage:
#   scripts/serve-clone.sh [options] [-- <extra serve args>]
#   scripts/serve-clone.sh --clean          # only remove stale clones, then exit
#
# Options:
#   --db <path>        Archive to clone (default: <data dir>/encordia/encordia.db)
#   --port <port>      port of the clone's serve (default: first free port from 4318)
#   --max-age <hours>  clones older than this are removed at startup (default: 24)
#   --keep             keep this run's clone when serve stops (default: remove it)
#   --clean            remove stale clones and exit
#
# Environment:
#   ENCORDIA_BIN       binary to run instead of `cargo run --` (e.g. target/debug/encordia)
#   ENCORDIA_CLONES    folder holding the clones (default: <tmp>/encordia-clones)
#
# Each clone lives in <clones>/<timestamp>-<pid>/ and is made with sqlite3's
# `.backup`, which is consistent even while the real serve is writing (WAL).
# Cleanup removes: this run's clone on exit (unless --keep), and at startup
# every clone whose owner process is gone or that is older than --max-age.
# The real Archive is only read. The access token is the real one (same
# token file), so the browser token keeps working.

set -euo pipefail

cd "$(dirname "$0")/.."

db=""
port=""
max_age_hours=24
keep=0
clean_only=0
extra=()

while [ $# -gt 0 ]; do
  case "$1" in
    --db) db="$2"; shift 2 ;;
    --port) port="$2"; shift 2 ;;
    --max-age) max_age_hours="$2"; shift 2 ;;
    --keep) keep=1; shift ;;
    --clean) clean_only=1; shift ;;
    --) shift; extra=("$@"); break ;;
    -h|--help) sed -n '2,25p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) echo "unknown option: $1 (see --help)" >&2; exit 2 ;;
  esac
done

if [ -z "$db" ]; then
  case "$(uname -s)" in
    Darwin) db="$HOME/Library/Application Support/encordia/encordia.db" ;;
    *) db="${XDG_DATA_HOME:-$HOME/.local/share}/encordia/encordia.db" ;;
  esac
fi

clones="${ENCORDIA_CLONES:-${TMPDIR:-/tmp}/encordia-clones}"
clones="${clones//\/\//\/}"

# A clone is stale when the process that made it (the pid in its name) is gone.
cleanup_stale() {
  [ -d "$clones" ] || return 0
  local dir pid removed=0
  for dir in "$clones"/*/; do
    [ -d "$dir" ] || continue
    dir="${dir%/}"
    pid="${dir##*-}"
    if [[ "$pid" =~ ^[0-9]+$ ]] && kill -0 "$pid" 2>/dev/null; then
      continue
    fi
    rm -rf "$dir"
    removed=$((removed + 1))
  done
  [ "$removed" -eq 0 ] || echo "cleanup: removed $removed stale clone(s)" >&2
}

# Age rule on top of the dead-owner rule: an old clone goes whoever owns it.
cleanup_old() {
  [ -d "$clones" ] || return 0
  find "$clones" -mindepth 1 -maxdepth 1 -type d -mmin +$((max_age_hours * 60)) \
    -exec rm -rf {} + 2>/dev/null || true
}

cleanup_stale
cleanup_old

if [ "$clean_only" -eq 1 ]; then
  exit 0
fi

command -v sqlite3 >/dev/null || { echo "sqlite3 is required" >&2; exit 1; }
[ -f "$db" ] || { echo "no Archive at $db (use --db)" >&2; exit 1; }

port_is_free() {
  ! (exec 3<>"/dev/tcp/127.0.0.1/$1") 2>/dev/null
}

if [ -z "$port" ]; then
  port=4318
  while ! port_is_free "$port"; do
    port=$((port + 1))
    [ "$port" -lt 4400 ] || { echo "no free port between 4318 and 4399" >&2; exit 1; }
  done
fi

clone_dir="$clones/$(date +%Y%m%d-%H%M%S)-$$"
mkdir -p "$clone_dir"
chmod 700 "$clones" "$clone_dir"
clone_db="$clone_dir/encordia.db"

cleanup_mine() {
  if [ "$keep" -eq 1 ]; then
    echo "clone kept: $clone_db" >&2
  else
    rm -rf "$clone_dir"
    echo "clone removed: $clone_dir" >&2
  fi
}
trap cleanup_mine EXIT
trap 'exit 130' INT TERM

echo "cloning $db -> $clone_db" >&2
sqlite3 "$db" ".timeout 10000" ".backup '$clone_db'"
chmod 600 "$clone_db"

if [ -n "${ENCORDIA_BIN:-}" ]; then
  cmd=("$ENCORDIA_BIN")
else
  cmd=(cargo run --)
fi

echo "serve on http://127.0.0.1:$port (Ctrl-C to stop)" >&2
# Not `exec`: the EXIT trap must run to remove the clone.
"${cmd[@]}" serve --port "$port" --db "$clone_db" ${extra[@]+"${extra[@]}"}
