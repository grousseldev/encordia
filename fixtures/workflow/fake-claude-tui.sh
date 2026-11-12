#!/bin/sh
# Fake Claude Code interface (its terminal UI), for the interactive steps of
# the Workflow seam. It runs in a PTY, as the real one does for a step
# Terminal. The test's wrapper sets FAKE_ROOT to the Claude Code projects
# directory it watches and FAKE_STATE to the directory of Claude Code's
# runtime state files.
#
# It checks its arguments: --session-id <uuid> --model <m> --effort <e>
# [--permission-mode <p>] -- <prompt> for a new session, or --resume <uuid>
# --model <m> --effort <e> [--permission-mode <p>] with no prompt for a
# step's resume (any other --resume <uuid> is a resume from the session
# page). A new session gets a session file whose last Reply echoes the
# flags, the working directory and the prompt (see reply_text); a resume
# needs that file to exist. Either way it writes its state file
# ($FAKE_STATE/<pid>.json, naming the session), then reads what is typed
# until it is killed or the terminal closes (read_commands in common.sh:
# `exit <code>`, `reply <text>`, `reply_marked <text>`, `reply_file <path>`,
# `work`, `session`, `args`, `cwd`). Every Reply is an end fact of the Agent
# turn (`stop_reason: end_turn`), `work` an in-progress one (a Tool call with
# no result), like a user turn. Markers in the first line of the
# prompt: FAKE_NO_FILE (a new session writes no session file), FAKE_NO_REPLY
# (its file holds the user turn only, the agent works), FAKE_UNKNOWN_TURN
# (its file holds one Reply that says nothing of how it stopped: no fact
# tells whether the Agent turn ended), FAKE_UNMARKED (its first Reply is
# not a Marked reply), FAKE_IGNORE_HUP (see read_commands), FAKE_COMMIT=<file>:<content> and
# FAKE_DIRTY=<file>:<content> (a new session commits, or leaves
# uncommitted, a file in its working directory: commit_if_asked and
# dirty_if_asked in common.sh).
# It records its pid (record_pid).
FAKE_NAME=fake-claude-tui
. "${0%/*}/common.sh"

split_tui_args "$@"
case "$flags" in
  " --session-id "*" --model "*" --effort "*)
    [ "$has_prompt" = yes ] || fail "a new session needs its prompt after --"
    session_flag=--session-id
    ;;
  " --resume "*" --model "*" --effort "*)
    [ "$has_prompt" = no ] || fail "a resume takes no prompt"
    session_flag=--resume
    ;;
  " --resume "*)
    # A resume from the session page: the session alone, no step flags.
    [ "$has_prompt" = no ] || fail "a resume takes no prompt"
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

dir="$FAKE_ROOT/-fake-project"
mkdir -p "$dir" "$FAKE_STATE"
cwd=$(json_escape "$PWD")
file="$dir/$session_id.jsonl"
# Lines of the session file so far: numbers the next one.
n=0
switches=0

# stamp: the timestamp of line number $n, always later than the previous.
stamp() {
  printf '2026-09-20T10:%02d:00.000Z' "$n"
}

# add_user <text>: appends a user turn to the session file.
add_user() {
  n=$((n + 1))
  printf '{"type":"user","uuid":"u%s","parentUuid":"p%s","sessionId":"%s","timestamp":"%s","cwd":"%s","isSidechain":false,"message":{"role":"user","content":"%s"}}\n' \
    "$n" "$((n - 1))" "$session_id" "$(stamp)" "$cwd" "$(json_escape "$1")" >>"$file"
}

# add_reply_with <text> <stop>: appends a Reply of the main agent whose
# message carries <stop>, the JSON the Source writes about how it stopped
# (empty: nothing, as when it says nothing the Agent turn can be told from).
add_reply_with() {
  n=$((n + 1))
  printf '{"type":"assistant","uuid":"a%s","parentUuid":"p%s","sessionId":"%s","timestamp":"%s","cwd":"%s","isSidechain":false,"requestId":"req_%s","message":{"id":"msg_%s","role":"assistant","model":"fake-model","content":[{"type":"text","text":"%s"}],%s"usage":{"input_tokens":1,"output_tokens":1}}}\n' \
    "$n" "$((n - 1))" "$session_id" "$(stamp)" "$cwd" "$n" "$n" "$(json_escape "$1")" "$2" >>"$file"
}

# add_reply <text>: appends a Reply of the main agent, an end fact of its
# Agent turn (`stop_reason: end_turn`).
add_reply() {
  add_reply_with "$1" '"stop_reason":"end_turn",'
}

# add_work: appends a Tool call of the main agent with no result yet, an
# in-progress fact of its Agent turn (`stop_reason: tool_use`): the agent
# works until a Reply ends the turn.
add_work() {
  n=$((n + 1))
  printf '{"type":"assistant","uuid":"a%s","parentUuid":"p%s","sessionId":"%s","timestamp":"%s","cwd":"%s","isSidechain":false,"requestId":"req_%s","message":{"id":"msg_%s","role":"assistant","model":"fake-model","content":[{"type":"tool_use","id":"toolu_%s","name":"Bash","input":{"command":"make build"}}],"stop_reason":"tool_use","usage":{"input_tokens":1,"output_tokens":1}}}\n' \
    "$n" "$((n - 1))" "$session_id" "$(stamp)" "$cwd" "$n" "$n" "$n" >>"$file"
}

# write_state: the state file, naming the current session.
write_state() {
  printf '{"pid":%s,"sessionId":"%s"}\n' "$$" "$session_id" >"$FAKE_STATE/$$.json"
}

# switch_session: a new session (what /clear does), with its own file.
switch_session() {
  switches=$((switches + 1))
  session_id=$(printf '%08d-0000-4000-8000-%012d' "$$" "$switches")
  file="$dir/$session_id.jsonl"
  n=0
  add_user "(new session)"
  add_reply "$(wrap "new session $session_id")"
  write_state
}

if [ "$session_flag" = --resume ]; then
  [ -f "$file" ] || fail "no session to resume: $session_id"
  n=$(wc -l <"$file" | tr -d ' ')
else
  commit_if_asked
  dirty_if_asked
  # FAKE_NO_FILE: no session file at all; FAKE_NO_REPLY: only the user turn.
  if has_marker FAKE_UNKNOWN_TURN; then
    # A session file with no fact the Agent turn can be told from: a Reply
    # that says nothing of how it stopped, no user turn.
    add_reply_with "$(reply_text)" ""
  elif ! has_marker FAKE_NO_FILE; then
    add_user "$prompt"
    has_marker FAKE_NO_REPLY || add_reply "$(reply_text)"
  fi
fi
record_pid
write_state
echo "fake-claude-tui: ready"

read_commands
