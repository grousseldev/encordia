#!/bin/sh
# Fake Copilot CLI in non-interactive mode, for the Workflow seam. The test's
# wrapper sets FAKE_ROOT to the Copilot CLI session store it watches
# (`~/.copilot/session-state`).
#
# It checks its arguments (--prompt=<prompt> --session-id <uuid> | --resume=
# <uuid>, then --model <m> [--reasoning-effort <e>] --no-ask-user --no-color
# --output-format json [--allow-tool=write | --allow-all]; --trust-folder is
# refused, as the real CLI does with a session), reads the prompt from the first argument, exactly as it was written, then
# writes `<FAKE_ROOT>/<uuid>/events.jsonl`, whose last Reply echoes the flags,
# the working directory and the prompt (see reply_text). A resume appends a
# user message and a Reply to that file. Nothing is read on stdin.
#
# Resumed with the Conflict resolution's instruction (a first line `##
# Conflict resolution`, ADR 0028), it reads FAKE_RESOLVE=<file>:<content>,
# FAKE_RESOLVE_DIRTY, FAKE_RESOLVE_WAIT_UNTIL, FAKE_RESOLVE_HOLD_UNTIL and
# FAKE_RESOLVE_EXIT from the item's own prompt (see common.sh).
#
# Markers in the first line of the prompt, or in the first line of the
# prompt of its `## Item` section, pick another behaviour:
#   FAKE_EXIT_3     exit with code 3 before printing anything
#   FAKE_ERROR_LINE=<text>
#                   write `Error: fake error: <text>` on stderr, as Copilot
#                   CLI does (the run does not exit by itself: with
#                   FAKE_EXIT_LATE it fails with it, alone it still succeeds)
#   FAKE_NO_EFFORT  a run given --reasoning-effort is refused before any
#                   session is written: exit 1 and, on stderr, `Error: Model
#                   "<m>" does not support reasoning effort configuration
#                   (requested: "<e>").`, nothing on stdout;
#                   a run without it is not (ADR 0027), and is the only one
#                   allowed to omit it
#   FAKE_SLEEP      sleep a second before writing the session
#   FAKE_EXIT_LATE  write the session as usual, then exit with code 3
#   FAKE_FAIL_UNTIL=<path>
#                   like FAKE_EXIT_LATE until the file <path> exists
#   FAKE_NO_REPLY   write a session with no assistant message
#   FAKE_UNMARKED   write the reply with no `<deliverable>` tags around it
#   FAKE_HANG       record the pid in $FAKE_PIDS and wait a minute
#   FAKE_STUBBORN   like FAKE_HANG, ignoring SIGTERM
#   FAKE_WAIT_UNTIL=<path>
#                   like FAKE_HANG until the file <path> exists
#   FAKE_REPLY_FILE=<path>
#                   the reply is the contents of that file, not the echo
#   FAKE_COMMIT=<file>:<content>, FAKE_DIRTY=<file>:<content>
#                   commit, or leave uncommitted, a file in the working
#                   directory
#   FAKE_LIST_FILES add the files git tracks to the reply
FAKE_NAME=fake-copilot
. "${0%/*}/common.sh"

[ $# -ge 1 ] || fail "no arguments"
case "$1" in
  --prompt=*) prompt=${1#--prompt=} ;;
  *) fail "the first argument is not --prompt=<prompt>" ;;
esac
shift
set_lines

flags=""
for arg in "$@"; do
  flags="$flags $arg"
done
case "$flags" in
  *" --trust-folder"*)
    # As the real CLI, which refuses it with --session-id and --resume.
    echo "error: the argument '--session-id <id>' cannot be used with '--trust-folder'" >&2
    exit 1
    ;;
esac
case "$flags" in
  " --session-id "*" --model "*" --no-ask-user --no-color --output-format json"*)
    session_flag=--session-id
    session_id=$(flag_value --session-id)
    ;;
  " --resume="*" --model "*" --no-ask-user --no-color --output-format json"*)
    session_flag=--resume
    session_id=${flags# --resume=}
    session_id=${session_id%% *}
    ;;
  *) fail "unexpected arguments:$flags" ;;
esac
case "$flags" in
  *" --output-format json "*)
    perm=${flags#*" --output-format json "}
    case "$perm" in
      "--allow-tool=write" | "--allow-all") ;;
      *) fail "unexpected permission flags: $perm" ;;
    esac
    ;;
esac
case "$session_id" in
  ????????-????-????-????-????????????) ;;
  *) fail "session id is not a uuid: $session_id" ;;
esac

has_marker FAKE_EXIT_3 && exit 3
case "$flags" in
  *" --reasoning-effort "*)
    if has_marker FAKE_NO_EFFORT; then
      has_marker FAKE_SLEEP && sleep 1
      printf 'Error: Model "%s" does not support reasoning effort configuration (requested: "%s").\n' \
        "$(flag_value --model)" "$(flag_value --reasoning-effort)" >&2
      exit 1
    fi
    ;;
  *) has_marker FAKE_NO_EFFORT || fail "no --reasoning-effort:$flags" ;;
esac
marker_value FAKE_ERROR_LINE
if [ -n "$marker_val" ]; then
  printf 'Error: fake error: %s\n' "$marker_val" >&2
fi
has_marker FAKE_SLEEP && sleep 1
hang_if_asked
commit_if_asked
dirty_if_asked

dir="$FAKE_ROOT/$session_id"
file="$dir/events.jsonl"
cwd=$(json_escape "$PWD")
mkdir -p "$dir"

if [ "$session_flag" = --resume ]; then
  [ -f "$file" ] || fail "no session to resume: $session_id"
  resolve_if_asked "$file"
  {
    printf '{"type":"user.message","timestamp":"2026-09-20T10:10:00.000Z","data":{"content":"%s"}}\n' \
      "$(json_escape "$prompt")"
    printf '{"type":"assistant.turn_start","timestamp":"2026-09-20T10:10:01.000Z","data":{"turnId":"1"}}\n'
    has_marker FAKE_NO_REPLY ||
      printf '{"type":"assistant.message","timestamp":"2026-09-20T10:10:05.000Z","data":{"content":"%s"}}\n' \
        "$(json_escape "$(reply_text)")"
    printf '{"type":"session.usage_record","timestamp":"2026-09-20T10:10:05.000Z","data":{"usage":{"model":"fake-model","inputTokens":1,"outputTokens":1}}}\n'
    printf '{"type":"assistant.turn_end","timestamp":"2026-09-20T10:10:06.000Z","data":{"turnId":"1"}}\n'
  } >>"$file"
else
  # Written whole, then moved, so the watch never sees a first line alone.
  {
    printf '{"type":"session.start","timestamp":"2026-09-20T10:00:00.000Z","data":{"sessionId":"%s","context":{"cwd":"%s"}}}\n' \
      "$session_id" "$cwd"
    printf '{"type":"user.message","timestamp":"2026-09-20T10:00:01.000Z","data":{"content":"%s"}}\n' \
      "$(json_escape "$prompt")"
    printf '{"type":"assistant.turn_start","timestamp":"2026-09-20T10:00:02.000Z","data":{"turnId":"0"}}\n'
    has_marker FAKE_NO_REPLY ||
      printf '{"type":"assistant.message","timestamp":"2026-09-20T10:00:05.000Z","data":{"content":"%s"}}\n' \
        "$(json_escape "$(final_reply)")"
    printf '{"type":"session.usage_record","timestamp":"2026-09-20T10:00:05.000Z","data":{"usage":{"model":"fake-model","inputTokens":1,"outputTokens":1}}}\n'
    printf '{"type":"assistant.turn_end","timestamp":"2026-09-20T10:00:06.000Z","data":{"turnId":"0"}}\n'
  } >"$dir/.events.tmp"
  mv "$dir/.events.tmp" "$file"
fi

resolution_exit "$file"
fails_late && exit 3
exit 0
