#!/bin/sh
# Fake Claude Code in print mode, for the Workflow seam. The test's wrapper
# sets FAKE_ROOT to the Claude Code projects directory it watches.
#
# It checks its arguments (-p --output-format stream-json --verbose
# --session-id <uuid> --model <m> --effort <e> [--permission-mode <p>] --
# <prompt>), then writes a session file whose last Reply echoes the flags,
# the working directory and the prompt (see reply_text). With --resume
# <uuid> instead of --session-id, the prompt is a refusal comment: it
# appends a user turn and a Reply, echoing the same way, to that session's
# file.
#
# Markers in the first line of the prompt, or in the first line of the
# prompt of its `## Item` section, pick another behaviour:
#   FAKE_EXIT_3    exit with code 3, writing nothing
#   FAKE_EXIT_LATE write the session as usual, then exit with code 3
#   FAKE_FAIL_UNTIL=<path>
#                  like FAKE_EXIT_LATE until the file <path> exists
#   FAKE_NO_REPLY  write a session with no Reply (on a resume, append the
#                  user turn only)
#   FAKE_UNMARKED  write the Replies as they are, with no `<deliverable>`
#                  tags around them (see mark in common.sh)
#   FAKE_ITEMS_OUTSIDE
#                  with FAKE_REPLY_FILE: the file's contents come after the
#                  closing tag, outside the deliverable
#   FAKE_NO_FILE   write no session file, exit 0
#   FAKE_SLEEP     sleep a second before writing the session file
#   FAKE_DRAFT     write the session with the Reply "early draft", wait two
#                  seconds (long enough for the watch to index it), then
#                  write the final one and exit at once
#   FAKE_HANG      after the init line, record the pid in $FAKE_PIDS and wait
#                  a minute (hang_if_asked in common.sh)
#   FAKE_STUBBORN  like FAKE_HANG, ignoring SIGTERM
#   FAKE_WAIT_UNTIL=<path>
#                  like FAKE_HANG until the file <path> exists
#   FAKE_REPLY_FILE=<path>
#                  the last Reply of a new session is the contents of that
#                  file, not the echo (how a test writes an items block)
#   FAKE_COMMIT=<file>:<content>
#                  after hanging (if asked), commit <file> holding <content>
#                  in the working directory (commit_if_asked in common.sh)
#   FAKE_DIRTY=<file>:<content>
#                  after the commit (if asked), leave <file> holding
#                  <content> uncommitted (dirty_if_asked in common.sh)
#   FAKE_LIST_FILES add the files git tracks to the last Reply (reply_text)
#
# Resumed with the Conflict resolution's instruction (a first line `##
# Conflict resolution`, ADR 0028), it reads FAKE_RESOLVE=<file>:<content>,
# FAKE_RESOLVE_DIRTY=<file>:<content>, FAKE_RESOLVE_WAIT_UNTIL=<path>,
# FAKE_RESOLVE_HOLD_UNTIL=<path> and FAKE_RESOLVE_EXIT=<code> from the
# item's own prompt, in the session it
# resumes (see common.sh); without them it does nothing.
FAKE_NAME=fake-claude
. "${0%/*}/common.sh"

split_args "$@"
case "$flags" in
  " -p --output-format stream-json --verbose --session-id "*" --model "*" --effort "*)
    session_flag=--session-id
    ;;
  " -p --output-format stream-json --verbose --resume "*" --model "*" --effort "*)
    session_flag=--resume
    ;;
  *) fail "unexpected arguments:$flags" ;;
esac
case "$flags" in
  *" --permission-mode "*)
    mode=$(flag_value --permission-mode)
    case "$mode" in
      acceptEdits | bypassPermissions) ;;
      *) fail "unexpected permission mode: $mode" ;;
    esac
    ;;
esac
session_id=$(flag_value "$session_flag")
case "$session_id" in
  ????????-????-????-????-????????????) ;;
  *) fail "session id is not a uuid: $session_id" ;;
esac

has_marker FAKE_EXIT_3 && exit 3
echo '{"type":"system","subtype":"init"}'
has_marker FAKE_NO_FILE && exit 0
has_marker FAKE_SLEEP && sleep 1
hang_if_asked
commit_if_asked
dirty_if_asked

dir="$FAKE_ROOT/-fake-project"
mkdir -p "$dir"
file="$dir/$session_id.jsonl"
cwd=$(json_escape "$PWD")

if [ "$session_flag" = --resume ]; then
  [ -f "$file" ] || fail "no session to resume: $session_id"
  resolve_if_asked "$file"
  {
    printf '{"type":"user","uuid":"u2","parentUuid":"a1","sessionId":"%s","timestamp":"2026-09-20T10:10:00.000Z","cwd":"%s","isSidechain":false,"message":{"role":"user","content":"%s"}}\n' \
      "$session_id" "$cwd" "$(json_escape "$prompt")"
    has_marker FAKE_NO_REPLY ||
      printf '{"type":"assistant","uuid":"a2","parentUuid":"u2","sessionId":"%s","timestamp":"2026-09-20T10:10:05.000Z","cwd":"%s","isSidechain":false,"requestId":"req_2","message":{"id":"msg_2","role":"assistant","model":"fake-model","content":[{"type":"text","text":"%s"}],"stop_reason":"end_turn","usage":{"input_tokens":1,"output_tokens":1}}}\n' \
        "$session_id" "$cwd" "$(json_escape "$(reply_text)")"
  } >>"$file"
  echo '{"type":"result","subtype":"success"}'
  resolution_exit "$file"
  exit 0
fi
# write_session <reply>: the session file, whose last Reply is <reply>
# (none with FAKE_NO_REPLY).
write_session() {
  {
    printf '{"type":"user","uuid":"u1","parentUuid":null,"sessionId":"%s","timestamp":"2026-09-20T10:00:00.000Z","cwd":"%s","isSidechain":false,"message":{"role":"user","content":"%s"}}\n' \
      "$session_id" "$cwd" "$(json_escape "$prompt")"
    if ! has_marker FAKE_NO_REPLY; then
      printf '{"type":"assistant","uuid":"a1","parentUuid":"u1","sessionId":"%s","timestamp":"2026-09-20T10:00:05.000Z","cwd":"%s","isSidechain":false,"requestId":"req_1","message":{"id":"msg_1","role":"assistant","model":"fake-model","content":[{"type":"text","text":"%s"}],"stop_reason":"end_turn","usage":{"input_tokens":1,"output_tokens":1}}}\n' \
        "$session_id" "$cwd" "$(json_escape "$1")"
    fi
  } >"$file"
}

if has_marker FAKE_DRAFT; then
  write_session "$(mark "early draft")"
  sleep 2
fi
write_session "$(final_reply)"
echo '{"type":"result","subtype":"success"}'
fails_late && exit 3
exit 0
