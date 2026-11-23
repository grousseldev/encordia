# Shared by fake-claude.sh and fake-omp.sh (sourced, never run alone): the
# helpers the fake Sources of the Workflow seam use. Synthetic: no real
# path, prompt or secret.

# fail <message>: a fake that gets arguments the real Source would not
# understand exits 64, which the step reports as its failure.
fail() {
  echo "$FAKE_NAME: $*" >&2
  exit 64
}

# NL: a line break, for the patterns that look for one.
NL='
'

# json_escape <text>: the text as the inside of a JSON string (backslash,
# double quote and line breaks). Plain shell: a fake that runs a program per
# escape would spend most of its time starting them.
json_escape() {
  json_text=$1
  # The last line break is not part of the text (as when it is read by awk).
  json_text=${json_text%"$NL"}
  json_out=""
  json_sep=""
  while IFS= read -r json_line; do
    json_rest=$json_line
    json_esc=""
    while :; do
      case "$json_rest" in
        *[\\\"]*)
          json_head=${json_rest%%[\\\"]*}
          json_tail=${json_rest#"$json_head"}
          json_ch=${json_tail%"${json_tail#?}"}
          json_esc="$json_esc$json_head\\$json_ch"
          json_rest=${json_tail#?}
          ;;
        *)
          json_esc="$json_esc$json_rest"
          break
          ;;
      esac
    done
    json_out="$json_out$json_sep$json_esc"
    json_sep='\n'
  done <<EOF
$json_text
EOF
  printf '%s' "$json_out"
}

# split_args "$@": puts every argument before `--` in $flags (joined by
# single spaces, a space first) and the one argument after it in $prompt
# ($first_line holds its first line, $item_line the first line of the
# prompt of its `## Item` section, see set_lines).
split_args() {
  flags=""
  while [ $# -gt 0 ]; do
    if [ "$1" = "--" ]; then
      shift
      break
    fi
    flags="$flags $1"
    shift
  done
  [ $# -eq 1 ] || fail "expected exactly one argument after --, got $#"
  prompt=$1
  set_lines
}

# set_lines: sets $first_line, the first non-blank line after the line
# holding the deliverable instruction of $prompt (the first line of the step's
# own prompt, after the Inlined skills), or the first line of $prompt when it
# has no such line (a Conflict resolution). The instruction counts when it is
# the first line or follows the `# Step` line; a Trigger's agent prompt, which
# starts with its own prompt, keeps that first line. And $item_line, the first
# non-blank line after the last `## Item` heading of $prompt (empty without
# one): the prompt of the item a repeated step runs.
set_lines() {
  first_line=${prompt%%"$NL"*}
  instruction_found=no
  first_found=no
  previous_line=""
  item_line=""
  item_found=no
  while IFS= read -r prompt_line; do
    if [ "$instruction_found" = yes ] && [ "$first_found" = no ]; then
      case "$prompt_line" in
        *[![:space:]]*)
          first_line=$prompt_line
          first_found=yes
          ;;
      esac
    fi
    case "$prompt_line" in
      "Give this session's deliverable"*)
        if [ -z "$previous_line" ] || [ "$previous_line" = "# Step" ]; then
          instruction_found=yes
        fi
        ;;
    esac
    case "$prompt_line" in
      *[![:space:]]*) previous_line=$prompt_line ;;
    esac
    case "$prompt_line" in
      "## Item "*)
        item_found=yes
        item_line=""
        ;;
      *)
        if [ "$item_found" = yes ] && [ -z "$item_line" ]; then
          case "$prompt_line" in
            *[![:space:]]*) item_line=$prompt_line ;;
          esac
        fi
        ;;
    esac
  done <<EOF
$prompt
EOF
}

# flag_value <flag>: the value following <flag> in $flags.
flag_value() {
  case "$flags" in
    *" $1 "*)
      flag_rest=${flags#*" $1 "}
      printf '%s' "${flag_rest%% *}"
      ;;
  esac
}

# marker_value <name>: sets $marker_val to the text after <name>= (up to the
# next space) in the first line of the prompt or in the first line of its
# item's prompt, empty without one.
marker_value() {
  marker_val=""
  marker_text="$first_line $item_line"
  case "$marker_text" in
    *"$1="*)
      marker_text=${marker_text#*"$1="}
      marker_val=${marker_text%% *}
      ;;
  esac
}

# wrap <text>: <text> as a Marked reply, between a line `<deliverable>` and a
# line `</deliverable>`.
wrap() {
  printf '<deliverable>\n%s\n</deliverable>' "$1"
}

# mark <text>: <text> as a Marked reply (see wrap), unless the marker
# FAKE_UNMARKED asks for <text> as is, so the session gives no deliverable.
mark() {
  if has_marker FAKE_UNMARKED; then
    printf '%s' "$1"
  else
    wrap "$1"
  fi
}

# reply_text: what a fake Source's last Reply says: the flags it got (the
# prompt is not among them), its working directory and the prompt, as a
# Marked reply (see mark). Marker FAKE_LIST_FILES adds the line `files:` and
# the files git tracks in the working directory, after the prompt.
reply_text() {
  if has_marker FAKE_LIST_FILES; then
    mark "$(printf 'args:%s\ncwd:%s\nprompt:\n%s\nend\nfiles: %s' "$flags" "$PWD" "$prompt" "$(git ls-files | tr '\n' ' ')")"
  else
    mark "$(printf 'args:%s\ncwd:%s\nprompt:\n%s\nend' "$flags" "$PWD" "$prompt")"
  fi
}

# has_marker <marker>: whether the first line of the prompt, or the first
# line of its item's prompt, holds <marker>. The tests put markers in a
# step's own prompt, or in an item's, to pick the fake's behaviour; the
# deliverables of earlier steps, which come later in the prompt, never
# carry one over. (A repeated step's deliverable echoes its items' prompts
# and so their `## Item` headings, which a later step would take for its
# own: only markers that keep a session from replying, which leave no
# deliverable to echo, are safe in an item.)
has_marker() {
  case "$first_line $item_line" in
    *"$1"*) return 0 ;;
    *) return 1 ;;
  esac
}

# final_reply: what the last Reply of a new session says: the contents of
# the file named by the marker FAKE_REPLY_FILE=<path> when the prompt has
# it (how a test chooses the Reply, an items block for one), as a Marked
# reply (see mark), else reply_text. Marker FAKE_ITEMS_OUTSIDE: the file's
# contents come after the closing tag, outside the deliverable.
final_reply() {
  marker_value FAKE_REPLY_FILE
  if [ -z "$marker_val" ]; then
    reply_text
  elif has_marker FAKE_ITEMS_OUTSIDE; then
    printf '<deliverable>\nThe list is below.\n</deliverable>\n%s' "$(cat "$marker_val")"
  else
    mark "$(cat "$marker_val")"
  fi
}

# fails_late: whether a fake that wrote its session exits with code 3: marker
# FAKE_EXIT_LATE always, FAKE_FAIL_UNTIL=<path> until the file <path> exists
# (how a test makes a Retry succeed where the first run failed: it creates
# the file in between).
fails_late() {
  has_marker FAKE_EXIT_LATE && return 0
  marker_value FAKE_FAIL_UNTIL
  [ -n "$marker_val" ] && [ ! -e "$marker_val" ]
}

# hang_if_asked: a fake that was asked to hang (FAKE_HANG, or FAKE_STUBBORN,
# which also ignores SIGTERM so only SIGKILL ends it) records its pid as a
# file named after it in $FAKE_PIDS, then waits for a minute: the tests kill
# it through its step, and look the pid up to see it gone.
# FAKE_WAIT_UNTIL=<path> hangs the same way, but only until the file <path>
# exists, whenever that happens (it is polled, so a test that creates the
# file after the fake started, or before, releases it either way): how a test
# makes a run that a Stop killed finish when the Resume runs it again, or
# looks at a step while it runs and then lets it finish.
hang_if_asked() {
  marker_value FAKE_WAIT_UNTIL
  wait_path=$marker_val
  if has_marker FAKE_HANG || has_marker FAKE_STUBBORN; then
    wait_path=""
  elif [ -z "$wait_path" ] || [ -e "$wait_path" ]; then
    return 0
  fi
  has_marker FAKE_STUBBORN && trap '' TERM
  mkdir -p "$FAKE_PIDS"
  : >"$FAKE_PIDS/$$"
  if [ -z "$wait_path" ]; then
    sleep 60
    return 0
  fi
  polls=0
  while [ ! -e "$wait_path" ] && [ "$polls" -lt 1200 ]; do
    sleep 0.05
    polls=$((polls + 1))
  done
}

# commit_if_asked: marker FAKE_COMMIT=<file>:<content> writes <content> (no
# spaces) to <file> in the working directory and commits it, as an item
# does in its worktree: how a test makes an item leave a commit, two items
# choosing the same file with other contents to conflict. The repository's
# own identity (the test sets one) signs the commit.
commit_if_asked() {
  marker_value FAKE_COMMIT
  [ -n "$marker_val" ] || return 0
  commit_file=${marker_val%%:*}
  commit_content=${marker_val#*:}
  printf '%s\n' "$commit_content" >"$commit_file"
  git add -- "$commit_file" && git commit --quiet -m "fake: $commit_file" ||
    fail "cannot commit $commit_file"
}

# dirty_if_asked: marker FAKE_DIRTY=<file>:<content> writes <content> (no
# spaces) to <file> in the working directory and leaves it uncommitted (a
# new file stays untracked, an existing one modified), as an item that did
# not commit all its work: how a test makes a merge fail. It runs after
# commit_if_asked, so an item may commit one file and leave another.
dirty_if_asked() {
  marker_value FAKE_DIRTY
  [ -n "$marker_val" ] || return 0
  printf '%s\n' "${marker_val#*:}" >"${marker_val%%:*}"
}

# The Conflict resolution (ADR 0028): when the merge of a parallel item
# conflicted, encordia resumes the item's session with a fixed instruction
# whose first line is `## Conflict resolution`, so a test cannot put a
# marker in it. A fake resumed with it reads its markers from the session it
# resumes instead, from the item's own prompt (anywhere in the session
# file's first line holding them), and does nothing unless asked:
#   FAKE_RESOLVE=<file>:<content>
#                  really resolve: merge the commit the instruction names
#                  (`git merge`, which stops on the conflict), write
#                  <content> (no spaces) to <file>, commit the merge
#   FAKE_RESOLVE_DIRTY=<file>:<content>
#                  leave <file> holding <content> uncommitted
#   FAKE_RESOLVE_WAIT_UNTIL=<path>
#                  wait until the file <path> exists before anything else
#   FAKE_RESOLVE_EXIT=<code>
#                  exit with that code once the session is written
#   FAKE_RESOLVE_HOLD_UNTIL=<path>
#                  once resolved (and dirtied, if asked), record the pid
#                  in $FAKE_PIDS and wait until the file <path> exists:
#                  a test looks at, stops or cancels the item with its
#                  session's work already in the worktree
#   FAKE_RESOLVE_COST=<usd>
#                  the Reply records that cost and is dated now, a second
#                  after the fake started, so it falls after the moment
#                  encordia recorded the resolution (the session dates of
#                  the other Replies are fixed)

# is_conflict_instruction: whether the prompt is the Conflict resolution's
# instruction.
is_conflict_instruction() {
  [ "$first_line" = "## Conflict resolution" ]
}

# session_marker <session file> <name>: sets $marker_val to the text after
# <name>= in the file (up to the next space, backslash or double quote:
# the prompt is JSON there), empty without one.
session_marker() {
  marker_val=""
  session_found=$(grep -m 1 -o "$2=[^ \\\"]*" "$1" | head -n 1)
  [ -n "$session_found" ] || return 0
  marker_val=${session_found#*=}
}

# resolve_if_asked <session file>: the markers above, for a prompt that is
# the Conflict resolution's instruction. Runs in the item's worktree.
resolve_if_asked() {
  is_conflict_instruction || return 0
  session_marker "$1" FAKE_RESOLVE_WAIT_UNTIL
  if [ -n "$marker_val" ]; then
    polls=0
    while [ ! -e "$marker_val" ] && [ "$polls" -lt 1200 ]; do
      sleep 0.05
      polls=$((polls + 1))
    done
  fi
  session_marker "$1" FAKE_RESOLVE
  if [ -n "$marker_val" ]; then
    resolve_file=${marker_val%%:*}
    resolve_content=${marker_val#*:}
    resolve_sha=$(printf '%s\n' "$prompt" | grep -o '`[0-9a-f]\{40\}`' | head -n 1 | tr -d '`')
    [ -n "$resolve_sha" ] || fail "no commit in the conflict instruction"
    # Stops on the conflict, leaving the merge in progress.
    git merge --no-edit --no-ff "$resolve_sha" >/dev/null 2>&1
    printf '%s\n' "$resolve_content" >"$resolve_file"
    git add -- "$resolve_file" &&
      git commit --quiet --allow-empty -m "fake: resolve $resolve_file" ||
      fail "cannot commit the resolution of $resolve_file"
  fi
  session_marker "$1" FAKE_RESOLVE_DIRTY
  [ -n "$marker_val" ] && printf '%s\n' "${marker_val#*:}" >"${marker_val%%:*}"
  session_marker "$1" FAKE_RESOLVE_HOLD_UNTIL
  if [ -n "$marker_val" ]; then
    mkdir -p "$FAKE_PIDS"
    : >"$FAKE_PIDS/$$"
    polls=0
    while [ ! -e "$marker_val" ] && [ "$polls" -lt 1200 ]; do
      sleep 0.05
      polls=$((polls + 1))
    done
  fi
  return 0
}

# conflict_dating <session file>: with FAKE_RESOLVE_COST, sets $reply_cost
# and the dates $user_at and $reply_at to now (after a second's wait). The
# fake that calls it sets the defaults first.
conflict_dating() {
  is_conflict_instruction || return 0
  session_marker "$1" FAKE_RESOLVE_COST
  [ -n "$marker_val" ] || return 0
  reply_cost=$marker_val
  sleep 1
  user_at=$(date -u +%Y-%m-%dT%H:%M:%S.000Z)
  reply_at=$user_at
}

# resolution_exit <session file>: exits with the code of FAKE_RESOLVE_EXIT
# for the Conflict resolution's instruction, returns for any other prompt.
resolution_exit() {
  is_conflict_instruction || return 0
  session_marker "$1" FAKE_RESOLVE_EXIT
  [ -n "$marker_val" ] && exit "$marker_val"
  return 0
}

# record_pid: an interactive fake records its pid as a file named after it
# in $FAKE_PIDS (as hang_if_asked does), so the tests look it up to see it
# gone once its Terminal is closed.
record_pid() {
  mkdir -p "$FAKE_PIDS"
  : >"$FAKE_PIDS/$$"
}

# split_tui_args "$@": like split_args for the interactive fakes, where the
# prompt is optional (a resume has none, hence no `--`): every argument
# before `--` goes in $flags, $has_prompt is `yes` or `no`, and $prompt and
# $first_line are the one argument after `--` (empty without one).
split_tui_args() {
  flags=""
  has_prompt=no
  prompt=""
  while [ $# -gt 0 ]; do
    if [ "$1" = "--" ]; then
      shift
      [ $# -eq 1 ] || fail "expected exactly one argument after --, got $#"
      has_prompt=yes
      prompt=$1
      break
    fi
    flags="$flags $1"
    shift
  done
  set_lines
}

# add_work: an interactive fake that can show its agent at work defines its
# own (see fake-claude-tui.sh); the others fail on `work`.
add_work() {
  fail "this fake has no work command"
}

# read_commands: what the interactive fakes do with the lines typed into
# their terminal, until it closes or they are killed:
#   exit <code>   exit with that code
#   reply <text>  add a Reply saying <text> to the session (add_reply), as is
#   reply_marked <text>  add a Marked reply saying <text>
#   reply_file <path>  add a Reply saying what the file <path> holds, which
#                 may span lines (an items block, say), as is
#   session       switch to a new session (switch_session)
#   work          add a Tool call with no result (add_work): the agent works,
#                 its Agent turn is in progress until the next Reply
#   args          add a Reply saying the flags this Source was started with
#                 (a resume shows there which ones it got)
#   cwd           add a Reply saying the working directory it runs in
#                 (`cwd:<path>`: where a resume of an Item worktree ran)
# Any other line is ignored. Marker FAKE_IGNORE_HUP: neither SIGHUP nor the
# end of its terminal ends the fake, only SIGKILL does.
read_commands() {
  has_marker FAKE_IGNORE_HUP && trap '' HUP
  while IFS= read -r line; do
    line=$(printf '%s' "$line" | tr -d '\r')
    case "$line" in
      "exit "*) exit "${line#exit }" ;;
      "reply "*) add_reply "${line#reply }" ;;
      "reply_file "*) add_reply "$(cat "${line#reply_file }")" ;;
      "reply_marked "*) add_reply "$(wrap "${line#reply_marked }")" ;;
      session) switch_session ;;
      work) add_work ;;
      args) add_reply "args:$flags" ;;
      cwd) add_reply "cwd:$PWD" ;;
    esac
  done
  if has_marker FAKE_IGNORE_HUP; then
    while :; do sleep 0.2; done
  fi
}
