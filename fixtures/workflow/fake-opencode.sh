#!/bin/sh
# Fake OpenCode in `run` mode, for the Workflow seam. The test's wrapper sets
# FAKE_ROOT to the OpenCode data directory it watches (the directory of
# `opencode.db`).
#
# It checks its arguments (run --standalone --session <id> --format json
# --model <provider/model>[#<effort>] [--auto], no `--`, no message), that the
# id has OpenCode's shape, and reads the prompt on its stdin, exactly as it
# was written. It prints a line of OpenCode's JSON output, then writes a
# synthetic session, its Marked reply included, into `opencode.db`, a
# write-ahead-log SQLite database with the two tables the OpenCode adapter
# reads (through the `sqlite3` command, which the CI runners have): the
# `session_v2` row at the id it was given, a user message holding the prompt
# and an assistant message whose text echoes the flags, the working
# directory and the prompt (see reply_text).
#
# A session that already exists (a refused Gate runs the same command on the
# step's session) is continued: the prompt becomes a new user message and the
# reply a new assistant message, after the ones the session has.
#
# Markers in the first line of the prompt, or in the first line of the
# prompt of its `## Item` section, pick another behaviour:
#   FAKE_EXIT_3     exit with code 3 before printing anything
#   FAKE_ERROR_LINE=<text>
#                   print OpenCode's error line, message `fake error:
#                   <text>`, before the rest (it does not exit by itself:
#                   with FAKE_EXIT_LATE the run fails with it, alone the run
#                   still succeeds)
#   FAKE_SLEEP      sleep a second before writing the session
#   FAKE_EXIT_LATE  write the session as usual, then exit with code 3
#   FAKE_FAIL_UNTIL=<path>
#                   like FAKE_EXIT_LATE until the file <path> exists
#   FAKE_NO_REPLY   write a session with no assistant message
#   FAKE_UNMARKED   write the reply as it is, with no `<deliverable>` tags
#                   around it (see mark in common.sh)
#   FAKE_HANG       record the pid in $FAKE_PIDS and wait a minute
#                   (hang_if_asked in common.sh)
#   FAKE_STUBBORN   like FAKE_HANG, ignoring SIGTERM
#   FAKE_WAIT_UNTIL=<path>
#                   like FAKE_HANG until the file <path> exists
#   FAKE_REPLY_FILE=<path>
#                   the reply is the contents of that file, not the echo
#   FAKE_COMMIT=<file>:<content>, FAKE_DIRTY=<file>:<content>
#                   commit, or leave uncommitted, a file in the working
#                   directory (commit_if_asked, dirty_if_asked)
#   FAKE_LIST_FILES add the files git tracks to the reply (reply_text)
#   FAKE_NO_VARIANT a run given a Model variant (`#<effort>`) is refused
#                   before any session is written: exit 1 and the error
#                   line `Variant unavailable for <provider/model>:
#                   <variant>`; a run without one is not (ADR 0027)
#   FAKE_VARIANT_UNTIL=<path>
#                   like FAKE_NO_VARIANT until the file <path> exists
#   FAKE_VARIANT_WORDS
#                   a run given a Model variant is refused with another
#                   message (`no such variant: <variant>`), in other words
#                   than OpenCode's own, so the step must fail with it
FAKE_NAME=fake-opencode
. "${0%/*}/common.sh"

flags=""
for arg in "$@"; do
  flags="$flags $arg"
done
case "$flags" in
  " run --standalone --session ses_"*" --format json --model "*) ;;
  *) fail "unexpected arguments:$flags" ;;
esac
# After the model, only `--auto` may follow: no `--`, no message.
after_model=${flags#* --model }
case "$after_model" in
  *" "*) [ "${after_model#* }" = "--auto" ] || fail "unexpected arguments:$flags" ;;
esac
session_id=$(flag_value --session)
printf '%s' "$session_id" | grep -Eq '^ses_[0-9a-f]{12}[0-9A-Za-z]{14}$' ||
  fail "not an OpenCode session id: $session_id"

# The prompt, byte for byte (the trailing x keeps the last line breaks).
prompt=$(
  cat
  printf x
)
prompt=${prompt%x}
set_lines

has_marker FAKE_EXIT_3 && exit 3

# A run given a Model variant (`#<effort>` after the model) may be refused
# before any session is written, as OpenCode does: exit 1 with one error
# line. A run without a variant (the fallback) never is.
model=$(flag_value --model)
case "$model" in
  *"#"*)
    base=${model%%#*}
    variant=${model#*#}
    refuse_variant=no
    has_marker FAKE_NO_VARIANT && refuse_variant=yes
    marker_value FAKE_VARIANT_UNTIL
    [ -n "$marker_val" ] && [ ! -e "$marker_val" ] && refuse_variant=yes
    if [ "$refuse_variant" = yes ]; then
      has_marker FAKE_SLEEP && sleep 1
      printf '{"type":"error","sessionID":"%s","error":{"type":"provider.no-route","message":"Variant unavailable for %s: %s"}}\n' \
        "$session_id" "$base" "$variant"
      exit 1
    fi
    if has_marker FAKE_VARIANT_WORDS; then
      printf '{"type":"error","sessionID":"%s","error":{"type":"provider.no-route","message":"no such variant: %s"}}\n' \
        "$session_id" "$variant"
      exit 1
    fi
    ;;
esac

marker_value FAKE_ERROR_LINE
if [ -n "$marker_val" ]; then
  printf '{"type":"error","sessionID":"%s","error":{"type":"fake","message":"fake error: %s"}}\n' \
    "$session_id" "$marker_val"
fi

has_marker FAKE_SLEEP && sleep 1
hang_if_asked
commit_if_asked
dirty_if_asked

# sql_text <text>: <text> as the inside of an SQL string.
sql_text() {
  printf '%s' "$1" | sed "s/'/''/g"
}

created=1790000000000
db="$FAKE_ROOT/opencode.db"
mkdir -p "$FAKE_ROOT"
# The fakes of steps that run at once write the same database: one at a
# time (SQLite cannot create it, or switch it to WAL, under two writers).
lock="$FAKE_ROOT/.write-lock"
polls=0
until mkdir "$lock" 2>/dev/null; do
  polls=$((polls + 1))
  [ "$polls" -lt 1200 ] || fail "cannot lock $lock"
  sleep 0.05
done
trap 'rmdir "$lock"' EXIT
# A session that exists is continued (a refused Gate): its messages come
# after the ones it has, shifted by five seconds a message. The query fails while
# the tables do not exist yet, which is a first run.
last_seq=$(sqlite3 "$db" "SELECT COALESCE(MAX(seq), 0) FROM session_message WHERE session_id = '$session_id'" 2>/dev/null)
last_seq=${last_seq:-0}
user_seq=$((last_seq + 1))
reply_seq=$((last_seq + 2))
shift_ms=$((last_seq * 5000))
user_at=$((created + shift_ms + 1000))
reply_at=$((created + shift_ms + 2000))
done_at=$((created + shift_ms + 5000))
# The message data are built in variables (a brace in a quoted command
# substitution is mangled by some shells' word expansion).
user_data="{\"time\":{\"created\":$user_at},\"text\":\"$(json_escape "$prompt")\",\"files\":[],\"agents\":[]}"
{
  printf '%s\n' \
    'PRAGMA busy_timeout = 10000;' \
    'PRAGMA journal_mode = WAL;' \
    'CREATE TABLE IF NOT EXISTS `session_v2` (`id` text PRIMARY KEY, `project_id` text NOT NULL, `workspace_id` text, `parent_id` text, `fork_session_id` text, `fork_boundary` text, `slug` text NOT NULL, `directory` text NOT NULL, `path` text, `title` text, `version` text NOT NULL, `share_url` text, `summary_additions` integer, `summary_deletions` integer, `summary_files` integer, `summary_diffs` text, `metadata` text, `cost` real DEFAULT 0 NOT NULL, `tokens_input` integer DEFAULT 0 NOT NULL, `tokens_output` integer DEFAULT 0 NOT NULL, `tokens_reasoning` integer DEFAULT 0 NOT NULL, `tokens_cache_read` integer DEFAULT 0 NOT NULL, `tokens_cache_write` integer DEFAULT 0 NOT NULL, `revert` text, `permission` text, `agent` text, `model` text, `time_created` integer NOT NULL, `time_updated` integer NOT NULL, `time_idle` integer, `time_viewed` integer, `idle_outcome` text, `time_compacting` integer, `time_archived` integer, `time_suspended` integer, `resume_attempts` integer DEFAULT 0 NOT NULL);' \
    'CREATE TABLE IF NOT EXISTS `session_message` (`id` text PRIMARY KEY, `session_id` text NOT NULL, `type` text NOT NULL, `seq` integer NOT NULL, `time_created` integer NOT NULL, `time_updated` integer NOT NULL, `data` text NOT NULL);' \
    'CREATE UNIQUE INDEX IF NOT EXISTS `session_message_session_seq_idx` ON `session_message` (`session_id`,`seq`);'
  echo 'BEGIN;'
  printf "INSERT OR IGNORE INTO session_v2 (id, project_id, slug, directory, version, time_created, time_updated) VALUES ('%s', 'prj_fake', 'fake-%s', '%s', '2.0.28', %s, %s);\n" \
    "$session_id" "$$" "$(sql_text "$PWD")" "$created" "$done_at"
  printf "UPDATE session_v2 SET time_updated = %s WHERE id = '%s';\n" "$done_at" "$session_id"
  printf "INSERT INTO session_message (id, session_id, type, seq, time_created, time_updated, data) VALUES ('msg_%s_%s', '%s', 'user', %s, %s, %s, '%s');\n" \
    "$session_id" "$user_seq" "$session_id" "$user_seq" "$user_at" "$user_at" "$(sql_text "$user_data")"
  if ! has_marker FAKE_NO_REPLY; then
    reply_data="{\"time\":{\"created\":$reply_at,\"completed\":$done_at},\"agent\":\"build\",\"model\":{\"id\":\"fake-model\",\"providerID\":\"fake\",\"variant\":\"default\"},\"content\":[{\"type\":\"text\",\"text\":\"$(json_escape "$(final_reply)")\"}],\"finish\":\"stop\",\"cost\":0,\"tokens\":{\"input\":1,\"output\":1,\"reasoning\":0,\"cache\":{\"read\":0,\"write\":0}}}"
    printf "INSERT INTO session_message (id, session_id, type, seq, time_created, time_updated, data) VALUES ('msg_%s_%s', '%s', 'assistant', %s, %s, %s, '%s');\n" \
      "$session_id" "$reply_seq" "$session_id" "$reply_seq" "$reply_at" "$done_at" "$(sql_text "$reply_data")"
  fi
  echo 'COMMIT;'
} | sqlite3 "$db" >/dev/null || fail "cannot write $db"
trap - EXIT
rmdir "$lock"

echo '{"type":"step_finish"}'
fails_late && exit 3
exit 0
