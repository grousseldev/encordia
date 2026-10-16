#!/bin/sh
# Fake oh-my-pi in print mode, for the Workflow seam. The test's wrapper
# sets FAKE_ROOT to the oh-my-pi sessions directory it watches.
#
# It checks its arguments (-p --mode json --model <m> --thinking <e>
# [--approval-mode <a>] -- <prompt>), prints oh-my-pi's first line (the
# session line), then writes a session file whose last Reply echoes the
# flags, the working directory and the prompt (see reply_text). With
# --resume=<id> (right after --mode json), the prompt is a refusal
# comment: it prints the session line of that session, hangs, commits and
# leaves a file if asked (the markers below, read from the comment), and
# appends a user message and a Reply, echoing the same way, to its file.
#
# Markers in the first line of the prompt, or in the first line of the
# prompt of its `## Item` section, pick another behaviour:
#   FAKE_EXIT_3     exit with code 3 before printing anything
#   FAKE_EXIT_LATE  write the session as usual, then exit with code 3
#   FAKE_FAIL_UNTIL=<path>
#                   like FAKE_EXIT_LATE until the file <path> exists
#   FAKE_NO_SESSION exit 0 before printing the session line
#   FAKE_NO_REPLY   write a session with no Reply (on a resume, append the
#                   user message only)
#   FAKE_UNMARKED   write the Replies as they are, with no `<deliverable>`
#                   tags around them (see mark in common.sh)
#   FAKE_ITEMS_OUTSIDE
#                   with FAKE_REPLY_FILE: the file's contents come after the
#                   closing tag, outside the deliverable
#   FAKE_NO_FILE    print the session line but write no session file
#   FAKE_SLEEP      sleep a second after the session line, before the file
#   FAKE_DRAFT      write the session with the Reply "early draft", wait two
#                   seconds (long enough for the watch to index it), then
#                   write the final one and exit at once
#   FAKE_HANG       after the session line, record the pid in $FAKE_PIDS and
#                   wait a minute (hang_if_asked in common.sh)
#   FAKE_STUBBORN   like FAKE_HANG, ignoring SIGTERM
#   FAKE_WAIT_UNTIL=<path>
#                   like FAKE_HANG until the file <path> exists
#   FAKE_REPLY_FILE=<path>
#                   the last Reply of a new session is the contents of that
#                   file, not the echo (how a test writes an items block)
#   FAKE_COMMIT=<file>:<content>
#                   after hanging (if asked), commit <file> holding <content>
#                   in the working directory (commit_if_asked in common.sh)
#   FAKE_DIRTY=<file>:<content>
#                   after the commit (if asked), leave <file> holding
#                   <content> uncommitted (dirty_if_asked in common.sh)
#   FAKE_LIST_FILES add the files git tracks to the last Reply (reply_text)
#
# Resumed with the Conflict resolution's instruction (a first line `##
# Conflict resolution`, ADR 0028), it reads FAKE_RESOLVE=<file>:<content>,
# FAKE_RESOLVE_DIRTY=<file>:<content>, FAKE_RESOLVE_WAIT_UNTIL=<path>,
# FAKE_RESOLVE_HOLD_UNTIL=<path>, FAKE_RESOLVE_EXIT=<code> and
# FAKE_RESOLVE_COST=<usd> from the item's own
# prompt, in the session it resumes (see common.sh); without them it does
# nothing.
FAKE_NAME=fake-omp
. "${0%/*}/common.sh"

split_args "$@"
resume_id=""
case "$flags" in
  " -p --mode json --model "*" --thinking "*) ;;
  " -p --mode json --resume="*" --model "*" --thinking "*)
    resume_id=$(printf '%s' "$flags" | sed -n 's/.* --resume=\([^ ]*\).*/\1/p')
    ;;
  *) fail "unexpected arguments:$flags" ;;
esac
case "$flags" in
  *" --approval-mode "*)
    mode=$(flag_value --approval-mode)
    case "$mode" in
      write | yolo) ;;
      *) fail "unexpected approval mode: $mode" ;;
    esac
    ;;
esac

has_marker FAKE_EXIT_3 && exit 3
has_marker FAKE_NO_SESSION && exit 0

cwd=$(json_escape "$PWD")
if [ -n "$resume_id" ]; then
  file=""
  for candidate in "$FAKE_ROOT"/-fake-project/*_"$resume_id".jsonl; do
    [ -f "$candidate" ] && file=$candidate
  done
  [ -n "$file" ] || fail "no session to resume: $resume_id"
  printf '{"type":"session","version":3,"id":"%s","timestamp":"2026-09-20T10:00:00.000Z","cwd":"%s"}\n' \
    "$resume_id" "$cwd"
  hang_if_asked
  commit_if_asked
  dirty_if_asked
  resolve_if_asked "$file"
  user_at=2026-09-20T10:10:02.000Z
  reply_at=2026-09-20T10:10:05.000Z
  reply_cost=0
  conflict_dating "$file"
  {
    printf '{"type":"message","id":"u2","parentId":"a1","timestamp":"%s","message":{"role":"user","content":[{"type":"text","text":"%s"}]}}\n' \
      "$user_at" "$(json_escape "$prompt")"
    has_marker FAKE_NO_REPLY ||
      printf '{"type":"message","id":"a2","parentId":"u2","timestamp":"%s","message":{"role":"assistant","content":[{"type":"text","text":"%s"}],"api":"anthropic-messages","provider":"fake","model":"fake-model","usage":{"input":1,"output":1,"cacheRead":0,"cacheWrite":0,"totalTokens":2,"cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0,"total":%s}},"stopReason":"stop"}}\n' \
        "$reply_at" "$(json_escape "$(reply_text)")" "$reply_cost"
  } >>"$file"
  echo '{"type":"agent_end"}'
  resolution_exit "$file"
  exit 0
fi

session_id="01fa0000-0000-7000-8000-$(printf '%012d' $$)"
printf '{"type":"session","version":3,"id":"%s","timestamp":"2026-09-20T10:00:00.000Z","cwd":"%s"}\n' \
  "$session_id" "$cwd"
echo '{"type":"agent_start"}'
has_marker FAKE_NO_FILE && exit 0
has_marker FAKE_SLEEP && sleep 1
hang_if_asked
commit_if_asked
dirty_if_asked

dir="$FAKE_ROOT/-fake-project"
mkdir -p "$dir"
file="$dir/2026-09-20T10-00-00-000Z_$session_id.jsonl"
# write_session <reply>: the session file, whose last Reply is <reply>
# (none with FAKE_NO_REPLY).
write_session() {
  {
    printf '{"type":"session","version":3,"id":"%s","timestamp":"2026-09-20T10:00:00.000Z","cwd":"%s"}\n' \
      "$session_id" "$cwd"
    printf '{"type":"message","id":"u1","parentId":null,"timestamp":"2026-09-20T10:00:02.000Z","message":{"role":"user","content":[{"type":"text","text":"%s"}]}}\n' \
      "$(json_escape "$prompt")"
    if ! has_marker FAKE_NO_REPLY; then
      printf '{"type":"message","id":"a1","parentId":"u1","timestamp":"2026-09-20T10:00:05.000Z","message":{"role":"assistant","content":[{"type":"text","text":"%s"}],"api":"anthropic-messages","provider":"fake","model":"fake-model","usage":{"input":1,"output":1,"cacheRead":0,"cacheWrite":0,"totalTokens":2,"cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0,"total":0}},"stopReason":"stop"}}\n' \
        "$(json_escape "$1")"
    fi
  } >"$file"
}

if has_marker FAKE_DRAFT; then
  write_session "$(mark "early draft")"
  sleep 2
fi
write_session "$(final_reply)"
echo '{"type":"agent_end"}'
fails_late && exit 3
exit 0
