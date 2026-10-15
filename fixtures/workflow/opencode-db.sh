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
