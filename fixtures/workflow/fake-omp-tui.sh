#!/bin/sh
# Fake oh-my-pi interface (its terminal UI), for the interactive steps of
# the Workflow seam. It runs in a PTY, as the real one does for a step
# Terminal. The test's wrapper sets FAKE_ROOT to the oh-my-pi sessions
# directory it watches and FAKE_STATE to the directory of oh-my-pi's
# runtime state files.
#
# It checks its arguments: --model <m> --thinking <e> [--approval-mode <a>]
# -- <prompt> for a new session, or --resume=<id> --model <m> --thinking
# <e> [--approval-mode <a>] with no prompt for a step's resume (any other
# --resume=<id> is a resume from the session page). A new session
# gets a session file whose last Reply echoes the flags, the working
# directory and the prompt (see reply_text); a resume needs that file to
# exist. Either way it writes its state file ($FAKE_STATE/<tty>, the
# working directory then the session file), then reads what is typed until
# it is killed or the terminal closes (read_commands in common.sh: `exit
# <code>`, `reply <text>`, `reply_marked <text>`, `reply_file <path>`,
# `work`, `session`, `args`, `cwd`). Every Reply is an end fact of the Agent
# turn (`stopReason: stop`), `work` an in-progress one (a Tool call with no
# result, `stopReason: toolUse`), like a user turn. Markers in the first line
# of the prompt: FAKE_NO_REPLY (the file holds the user turn only),
# FAKE_UNMARKED (its first Reply is not a Marked reply), FAKE_NO_STATE (no
# state file at first), FAKE_IGNORE_HUP (see read_commands),
# FAKE_COMMIT=<file>:<content> and FAKE_DIRTY=<file>:<content> (a new session
# commits, or leaves uncommitted, a file in its working directory:
# commit_if_asked and dirty_if_asked in common.sh). It records its pid
# (record_pid).
FAKE_NAME=fake-omp-tui
. "${0%/*}/common.sh"

split_tui_args "$@"
resume_id=""
case "$flags" in
  " --model "*" --thinking "*)
    [ "$has_prompt" = yes ] || fail "a new session needs its prompt after --"
    ;;
  " --resume="*" --model "*" --thinking "*)
    [ "$has_prompt" = no ] || fail "a resume takes no prompt"
    resume_id=$(printf '%s' "$flags" | sed -n 's/.* --resume=\([^ ]*\).*/\1/p')
    ;;
  " --resume="*)
    # A resume from the session page: the session alone, no step flags.
    [ "$has_prompt" = no ] || fail "a resume takes no prompt"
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

tty_device=$(tty) || fail "not run in a terminal"
tty_name=$(printf '%s' "$tty_device" | sed -e 's|^/dev/||' -e 's|/|-|g')
dir="$FAKE_ROOT/-fake-project"
mkdir -p "$dir" "$FAKE_STATE"
cwd=$(json_escape "$PWD")
# Lines of the session file so far: numbers the next one.
n=0
switches=0

# stamp: the timestamp of line number $n, always later than the previous.
stamp() {
  printf '2026-09-20T10:%02d:00.000Z' "$n"
}

# new_file <id>: the session <id>'s file, with only its first line.
new_file() {
  session_id=$1
  file="$dir/2026-09-20T10-00-00-000Z_$session_id.jsonl"
  printf '{"type":"session","version":3,"id":"%s","timestamp":"2026-09-20T10:00:00.000Z","cwd":"%s"}\n' \
    "$session_id" "$cwd" >"$file"
  n=1
}

# add_user <text>: appends a user message to the session file.
add_user() {
  n=$((n + 1))
  printf '{"type":"message","id":"u%s","parentId":"p%s","timestamp":"%s","message":{"role":"user","content":[{"type":"text","text":"%s"}]}}\n' \
    "$n" "$((n - 1))" "$(stamp)" "$(json_escape "$1")" >>"$file"
}

# add_reply <text>: appends a Reply of the main agent.
add_reply() {
  n=$((n + 1))
  printf '{"type":"message","id":"a%s","parentId":"p%s","timestamp":"%s","message":{"role":"assistant","content":[{"type":"text","text":"%s"}],"api":"anthropic-messages","provider":"fake","model":"fake-model","usage":{"input":1,"output":1,"cacheRead":0,"cacheWrite":0,"totalTokens":2,"cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0,"total":0}},"stopReason":"stop"}}\n' \
    "$n" "$((n - 1))" "$(stamp)" "$(json_escape "$1")" >>"$file"
}

# add_work: appends a Tool call of the main agent with no result yet, an
# in-progress fact of its Agent turn (`stopReason: toolUse`): the agent
# works until a Reply ends the turn.
add_work() {
  n=$((n + 1))
  printf '{"type":"message","id":"a%s","parentId":"p%s","timestamp":"%s","message":{"role":"assistant","content":[{"type":"toolCall","id":"toolu_%s","name":"bash","arguments":{"command":"make build"}}],"api":"anthropic-messages","provider":"fake","model":"fake-model","usage":{"input":1,"output":1,"cacheRead":0,"cacheWrite":0,"totalTokens":2,"cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0,"total":0}},"stopReason":"toolUse"}}\n' \
    "$n" "$((n - 1))" "$(stamp)" "$n" >>"$file"
}

# write_state: the state file, naming the current session file.
write_state() {
  printf '%s\n%s\n' "$PWD" "$file" >"$FAKE_STATE/$tty_name"
}

# switch_session: a new session (what /new does), with its own file.
switch_session() {
  switches=$((switches + 1))
  new_file "01fa0000-0000-7000-8000-$(printf '%012d' $(($$ * 100 + switches)))"
  add_user "(new session)"
  add_reply "$(wrap "new session $session_id")"
  write_state
}

if [ -n "$resume_id" ]; then
  file=""
  for candidate in "$dir"/*_"$resume_id".jsonl; do
    [ -f "$candidate" ] && file=$candidate
  done
  [ -n "$file" ] || fail "no session to resume: $resume_id"
  session_id=$resume_id
  n=$(wc -l <"$file" | tr -d ' ')
else
  commit_if_asked
  dirty_if_asked
  # The file is built aside and moved in whole: the watch must never index
  # it with its first line only (no user turn yet, so no Agent turn), which
  # would add a spurious `user` interval to the step's Status history.
  real_dir=$dir
  dir=$(mktemp -d) || fail "no temporary directory"
  new_file "01fa0000-0000-7000-8000-$(printf '%012d' $$)"
  add_user "$prompt"
  # FAKE_NO_REPLY: only the user turn.
  has_marker FAKE_NO_REPLY || add_reply "$(reply_text)"
  built=$file
  dir=$real_dir
  file="$dir/${built##*/}"
  mv "$built" "$file"
  rmdir "${built%/*}"
fi
record_pid
# FAKE_NO_STATE: no state file yet, so the session is not known (it is once
# the user types `session`).
has_marker FAKE_NO_STATE || write_state
echo "fake-omp-tui: ready"

read_commands
