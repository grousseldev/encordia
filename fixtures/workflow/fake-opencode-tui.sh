#!/bin/sh
# Fake OpenCode interface (`opencode mini`), for the interactive steps of the
# Workflow seam. It runs in a PTY, as the real one does for a step Terminal.
# The test's wrapper sets FAKE_ROOT to the OpenCode data directory it watches
# (the directory of `opencode.db`). OpenCode keeps no state file: nothing
# tells vibetrace which session a client is on.
#
# It checks its arguments: mini --standalone --session <id> --model
# <provider/model>#<effort> --prompt=<prompt> for a new session, or mini
# --standalone --session <id> --model <provider/model>#<effort> with no
# prompt for a step's resume (Takeover, Reopen terminal), and mini
# --standalone --session <id> [--model <m>] for a resume from the session
# page. Never `--auto` (`mini` has none), never `-c`, never a fork. A new
# session gets a synthetic session in `opencode.db` (see opencode-db.sh)
# whose last Reply echoes the flags, the working directory and the prompt
# (see reply_text); a resume needs that session to exist. Then it reads what
# is typed until it is killed or the terminal closes (read_commands in
# common.sh: `exit <code>`, `reply <text>`, `reply_marked <text>`,
# `reply_file <path>`, `session`, `args`, `cwd`; `session` is a `/new`: a
# session of its own, which the step never follows). Markers in the first
# line of the prompt: FAKE_NO_REPLY (the session holds the user turn only),
# FAKE_UNMARKED (its first Reply is not a Marked reply), FAKE_IGNORE_HUP
# (see read_commands), FAKE_COMMIT=<file>:<content> and
# FAKE_DIRTY=<file>:<content> (commit_if_asked and dirty_if_asked in
# common.sh). It records its pid (record_pid).
FAKE_NAME=fake-opencode-tui
. "${0%/*}/common.sh"
. "${0%/*}/opencode-db.sh"

# Every argument before the prompt goes in $flags; the prompt is the value of
# the one `--prompt=` argument, in one piece whatever it holds.
flags=""
has_prompt=no
prompt=""
for arg in "$@"; do
  case "$arg" in
    --prompt=*)
      has_prompt=yes
      prompt=${arg#--prompt=}
      ;;
    *) flags="$flags $arg" ;;
  esac
done
set_lines

case "$flags" in
  *" --auto"* | *" -c"* | *" --continue"* | *" --fork"*) fail "unexpected arguments:$flags" ;;
esac
case "$flags" in
  " mini --standalone --session ses_"*" --model "*"#"*) ;;
  " mini --standalone --session ses_"*)
    # A resume from the session page: the session alone.
    [ "$has_prompt" = no ] || fail "a resume takes no prompt"
    ;;
  *) fail "unexpected arguments:$flags" ;;
esac
session_id=$(printf '%s' "$flags" | sed -n 's/.* --session \([^ ]*\).*/\1/p')
printf '%s' "$session_id" | grep -Eq '^ses_[0-9a-f]{12}[0-9A-Za-z]{14}$' ||
  fail "not an OpenCode session id: $session_id"

created=1790000000000
db="$FAKE_ROOT/opencode.db"
switches=0

# next_seq: the seq of the next message of the current session.
next_seq() {
  sqlite3 -cmd '.timeout 10000' "$db" \
    "SELECT COALESCE(MAX(seq), 0) + 1 FROM session_message WHERE session_id = '$session_id';"
}

# new_session: a session row for $session_id, in the working directory.
new_session() {
  {
    echo 'BEGIN;'
    printf "INSERT INTO session_v2 (id, project_id, slug, directory, version, time_created, time_updated) VALUES ('%s', 'prj_fake', 'fake-%s', '%s', '2.0.28', %s, %s);\n" \
      "$session_id" "$$" "$(sql_text "$PWD")" "$created" "$created"
    echo 'COMMIT;'
  } | opencode_write_db
}

# add_message <user|assistant> <text>: appends a message to the current
# session, later than the one before.
add_message() {
  seq=$(next_seq)
  at=$((created + seq * 1000))
  text=$(json_escape "$2")
  if [ "$1" = user ]; then
    data="{\"time\":{\"created\":$at},\"text\":\"$text\",\"files\":[],\"agents\":[]}"
  else
    data="{\"time\":{\"created\":$at,\"completed\":$((at + 500))},\"agent\":\"build\",\"model\":{\"id\":\"fake-model\",\"providerID\":\"fake\",\"variant\":\"default\"},\"content\":[{\"type\":\"text\",\"text\":\"$text\"}],\"finish\":\"stop\",\"cost\":0,\"tokens\":{\"input\":1,\"output\":1,\"reasoning\":0,\"cache\":{\"read\":0,\"write\":0}}}"
  fi
  {
    echo 'BEGIN;'
    printf "INSERT INTO session_message (id, session_id, type, seq, time_created, time_updated, data) VALUES ('msg_%s_%s', '%s', '%s', %s, %s, %s, '%s');\n" \
      "$session_id" "$seq" "$session_id" "$1" "$seq" "$at" "$at" "$(sql_text "$data")"
    printf "UPDATE session_v2 SET time_updated = %s WHERE id = '%s';\n" "$at" "$session_id"
    echo 'COMMIT;'
  } | opencode_write_db
}

add_user() {
  add_message user "$1"
}

# add_reply <text>: appends a Reply of the main agent.
add_reply() {
  add_message assistant "$1"
}

# switch_session: a new session (what /new does), with its own rows.
switch_session() {
  switches=$((switches + 1))
  session_id=$(printf 'ses_%012x%014d' "$$" "$switches")
  new_session
  add_user "(new session)"
  add_reply "$(wrap "new session $session_id")"
}

if [ "$has_prompt" = yes ]; then
  commit_if_asked
  dirty_if_asked
  new_session
  add_user "$prompt"
  has_marker FAKE_NO_REPLY || add_reply "$(reply_text)"
else
  [ -f "$db" ] &&
    [ "$(sqlite3 -cmd '.timeout 10000' "$db" "SELECT count(*) FROM session_v2 WHERE id = '$session_id';")" = 1 ] ||
    fail "no session to resume: $session_id"
fi
record_pid
echo "fake-opencode-tui: ready"

read_commands
