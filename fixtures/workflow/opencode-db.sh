# Shared by fake-opencode.sh and fake-opencode-tui.sh (sourced, never run
# alone, after common.sh): how the fake OpenCodes write their synthetic
# sessions into `$FAKE_ROOT/opencode.db`, a write-ahead-log SQLite database
# with the two tables the OpenCode adapter reads, through the `sqlite3`
# command (which the CI runners have). Synthetic: no real path, prompt or
# secret.

# sql_text <text>: <text> as the inside of an SQL string.
sql_text() {
  printf '%s' "$1" | sed "s/'/''/g"
}

# opencode_schema: the SQL that creates what the adapter reads, when it is
# not there yet.
opencode_schema() {
  printf '%s\n' \
    'PRAGMA busy_timeout = 10000;' \
    'PRAGMA journal_mode = WAL;' \
    'CREATE TABLE IF NOT EXISTS `session_v2` (`id` text PRIMARY KEY, `project_id` text NOT NULL, `workspace_id` text, `parent_id` text, `fork_session_id` text, `fork_boundary` text, `slug` text NOT NULL, `directory` text NOT NULL, `path` text, `title` text, `version` text NOT NULL, `share_url` text, `summary_additions` integer, `summary_deletions` integer, `summary_files` integer, `summary_diffs` text, `metadata` text, `cost` real DEFAULT 0 NOT NULL, `tokens_input` integer DEFAULT 0 NOT NULL, `tokens_output` integer DEFAULT 0 NOT NULL, `tokens_reasoning` integer DEFAULT 0 NOT NULL, `tokens_cache_read` integer DEFAULT 0 NOT NULL, `tokens_cache_write` integer DEFAULT 0 NOT NULL, `revert` text, `permission` text, `agent` text, `model` text, `time_created` integer NOT NULL, `time_updated` integer NOT NULL, `time_idle` integer, `time_viewed` integer, `idle_outcome` text, `time_compacting` integer, `time_archived` integer, `time_suspended` integer, `resume_attempts` integer DEFAULT 0 NOT NULL);' \
    'CREATE TABLE IF NOT EXISTS `session_message` (`id` text PRIMARY KEY, `session_id` text NOT NULL, `type` text NOT NULL, `seq` integer NOT NULL, `time_created` integer NOT NULL, `time_updated` integer NOT NULL, `data` text NOT NULL);' \
    'CREATE UNIQUE INDEX IF NOT EXISTS `session_message_session_seq_idx` ON `session_message` (`session_id`,`seq`);'
}

# opencode_last_seq <session id>: the seq of the session's last message; 0
# when it has none, or while the database has no table yet.
opencode_last_seq() {
  oc_last=$(sqlite3 -cmd '.timeout 10000' "$FAKE_ROOT/opencode.db" \
    "SELECT COALESCE(MAX(seq), 0) FROM session_message WHERE session_id = '$1';" 2>/dev/null)
  echo "${oc_last:-0}"
}

# opencode_session_sql <session id> <created> <updated>: the SQL of the
# session's row in the working directory (kept as it is when it exists),
# last updated at <updated>.
opencode_session_sql() {
  printf "INSERT OR IGNORE INTO session_v2 (id, project_id, slug, directory, version, time_created, time_updated) VALUES ('%s', 'prj_fake', 'fake-%s', '%s', '2.0.28', %s, %s);\n" \
    "$1" "$$" "$(sql_text "$PWD")" "$2" "$3"
  printf "UPDATE session_v2 SET time_updated = %s WHERE id = '%s';\n" "$3" "$1"
}

# opencode_message_sql <session id> <user|assistant> <seq> <created>
# <updated> <data>: the SQL of one message.
opencode_message_sql() {
  printf "INSERT INTO session_message (id, session_id, type, seq, time_created, time_updated, data) VALUES ('msg_%s_%s', '%s', '%s', %s, %s, %s, '%s');\n" \
    "$1" "$3" "$1" "$2" "$3" "$4" "$5" "$(sql_text "$6")"
}

# opencode_user_sql <session id> <seq> <at> <text>: the SQL of a user
# message. (The message data are built in variables: a brace in a quoted
# command substitution is mangled by some shells' word expansion.)
opencode_user_sql() {
  oc_data="{\"time\":{\"created\":$3},\"text\":\"$(json_escape "$4")\",\"files\":[],\"agents\":[]}"
  opencode_message_sql "$1" user "$2" "$3" "$3" "$oc_data"
}

# opencode_reply_sql <session id> <seq> <at> <completed> <text> <cost>: the
# SQL of a Reply of the main agent, recorded cost <cost>.
opencode_reply_sql() {
  oc_data="{\"time\":{\"created\":$3,\"completed\":$4},\"agent\":\"build\",\"model\":{\"id\":\"fake-model\",\"providerID\":\"fake\",\"variant\":\"default\"},\"content\":[{\"type\":\"text\",\"text\":\"$(json_escape "$5")\"}],\"finish\":\"stop\",\"cost\":$6,\"tokens\":{\"input\":1,\"output\":1,\"reasoning\":0,\"cache\":{\"read\":0,\"write\":0}}}"
  opencode_message_sql "$1" assistant "$2" "$3" "$4" "$oc_data"
}

# opencode_work_sql <session id> <seq> <at>: the SQL of a message of the main
# agent that has not completed: a tool call still running, no `completed`
# date and no `finish` (its Agent turn is in progress).
opencode_work_sql() {
  oc_data="{\"time\":{\"created\":$3},\"agent\":\"build\",\"model\":{\"id\":\"fake-model\",\"providerID\":\"fake\",\"variant\":\"default\"},\"content\":[{\"type\":\"tool\",\"id\":\"toolu_work$2\",\"name\":\"bash\",\"state\":{\"status\":\"running\",\"input\":{\"command\":\"make build\"},\"metadata\":{}},\"time\":{\"created\":$3}}]}"
  opencode_message_sql "$1" assistant "$2" "$3" "$3" "$oc_data"
}

# opencode_idle_sql <session id> <seq> <at>: the SQL of the `idle` row
# OpenCode writes when the session's turn is over, an end fact of its Agent
# turn.
opencode_idle_sql() {
  oc_data="{\"time\":{\"created\":$3},\"outcome\":\"succeeded\"}"
  opencode_message_sql "$1" idle "$2" "$3" "$3" "$oc_data"
}

# opencode_write_db: applies the SQL statements read on stdin to the
# database, after its schema. The fakes of steps that run at once write the
# same database: one at a time (SQLite cannot create it, or switch it to
# WAL, under two writers).
opencode_write_db() {
  db="$FAKE_ROOT/opencode.db"
  mkdir -p "$FAKE_ROOT"
  lock="$FAKE_ROOT/.write-lock"
  polls=0
  until mkdir "$lock" 2>/dev/null; do
    polls=$((polls + 1))
    [ "$polls" -lt 1200 ] || fail "cannot lock $lock"
    sleep 0.05
  done
  trap 'rmdir "$lock"' EXIT
  {
    opencode_schema
    cat
  } | sqlite3 "$db" >/dev/null || fail "cannot write $db"
  trap - EXIT
  rmdir "$lock"
}
