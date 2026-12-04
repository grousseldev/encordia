#!/bin/sh
# Fake Copilot CLI interface (`copilot -i`), for the interactive steps of the
# Workflow seam. It runs in a PTY, as the real one does for a step Terminal.
# The test's wrapper sets FAKE_ROOT to the Copilot CLI session store it
# watches (`~/.copilot/session-state`). Copilot CLI keeps no state file:
# nothing tells encordia which session a client is on.
#
# It checks its arguments: -i <prompt> --session-id <uuid> --model <m>
# --reasoning-effort <e> [--allow-tool=write | --allow-all] for a new
# session, or --resume=<uuid> --model <m> --reasoning-effort <e>
# [--allow-tool=write | --allow-all] with no prompt for a step's resume
# (Takeover, Reopen terminal). Never `--prompt=`, `--no-ask-user`,
# `--trust-folder` nor `--output-format` (those are for the print mode). A
# new session gets `<FAKE_ROOT>/<uuid>/events.jsonl`, whose last Reply echoes
# the flags, the working directory and the prompt (see reply_text); a resume
# needs that file to exist. Then it reads what is typed until it is killed or
# the terminal closes (read_commands in common.sh: `exit <code>`,
# `reply <text>`, `reply_marked <text>`, `reply_file <path>`, `work`, `args`,
# `cwd`). Every Reply is followed by an `assistant.turn_end`, an end fact of
# the Agent turn; `work` is a turn start with no end, an in-progress one, like
# a user turn. Markers in the first line of the prompt: FAKE_NO_REPLY (the
# session holds the user turn only, the agent works), FAKE_UNMARKED (its first
# Reply is not a Marked reply), FAKE_IGNORE_HUP (see read_commands),
# FAKE_COMMIT=<file>:<content> and FAKE_DIRTY=<file>:<content> (commit_if_asked
# and dirty_if_asked in common.sh). It records its pid (record_pid).
FAKE_NAME=fake-copilot-tui
. "${0%/*}/common.sh"

# Every argument but the prompt goes in $flags; the prompt is the argument
# after `-i`, in one piece whatever it holds.
flags=""
has_prompt=no
prompt=""
while [ $# -gt 0 ]; do
  if [ "$1" = "-i" ]; then
    [ $# -ge 2 ] || fail "-i needs a prompt"
    has_prompt=yes
    prompt=$2
    shift 2
  else
    flags="$flags $1"
    shift
  fi
done
set_lines

case "$flags" in
  *" --prompt="* | *" --no-ask-user"* | *" --trust-folder"* | *" --output-format"* | *" --no-color"*)
    fail "unexpected arguments:$flags"
    ;;
esac
case "$flags" in
  " --session-id "*" --model "*" --reasoning-effort "*)
    [ "$has_prompt" = yes ] || fail "a new session needs its prompt after -i"
    session_id=$(flag_value --session-id)
    ;;
  " --resume="*" --model "*" --reasoning-effort "*)
    [ "$has_prompt" = no ] || fail "a resume takes no prompt"
    session_id=${flags# --resume=}
    session_id=${session_id%% *}
    ;;
  *) fail "unexpected arguments:$flags" ;;
esac
# What follows the effort's value: the Permissions flag, or nothing.
perm=${flags#*" --reasoning-effort "}
case "$perm" in
  *" "*)
    perm=${perm#* }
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

dir="$FAKE_ROOT/$session_id"
file="$dir/events.jsonl"
cwd=$(json_escape "$PWD")
mkdir -p "$dir"
# Lines of the session file so far: numbers the next one.
n=0
turn=0

# stamp: the timestamp of line number $n, always later than the previous.
stamp() {
  printf '2026-09-20T10:%02d:%02d.000Z' $((n / 60)) $((n % 60))
}

# emit <type> <data>: appends one event, in one write, to the session file.
emit() {
  n=$((n + 1))
  printf '{"type":"%s","timestamp":"%s","data":%s}\n' "$1" "$(stamp)" "$2" >>"$file"
}

# add_user <text>: a user turn.
add_user() {
  emit user.message "{\"content\":\"$(json_escape "$1")\"}"
}

# add_work: a turn that has begun and not ended, an in-progress fact.
add_work() {
  turn=$((turn + 1))
  emit assistant.turn_start "{\"turnId\":\"$turn\"}"
}

# add_reply <text>: a whole turn of the main agent, ended: an end fact.
add_reply() {
  add_work
  emit assistant.message "{\"content\":\"$(json_escape "$1")\"}"
  emit session.usage_record '{"usage":{"model":"fake-model","inputTokens":1,"outputTokens":1}}'
  emit assistant.turn_end "{\"turnId\":\"$turn\"}"
}

switch_session() {
  fail "this fake has no session command"
}

if [ "$has_prompt" = yes ]; then
  commit_if_asked
  dirty_if_asked
  # Written whole, then moved, so the watch never sees a first line alone.
  real_file=$file
  file="$dir/.events.tmp"
  emit session.start "{\"sessionId\":\"$session_id\",\"context\":{\"cwd\":\"$cwd\"}}"
  add_user "$prompt"
  if has_marker FAKE_NO_REPLY; then
    add_work
  else
    add_reply "$(final_reply)"
  fi
  mv "$file" "$real_file"
  file=$real_file
else
  [ -f "$file" ] || fail "no session to resume: $session_id"
  n=$(wc -l <"$file" | tr -d ' ')
  turn=$(grep -c '"assistant.turn_start"' "$file")
fi
record_pid
echo "fake-copilot-tui: ready"

read_commands
