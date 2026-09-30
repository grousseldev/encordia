# Shared by fake-claude.sh and fake-omp.sh (sourced, never run alone): the
# helpers the fake Sources of the Workflow seam use. Synthetic: no real
# path, prompt or secret.

# fail <message>: a fake that gets arguments the real Source would not
# understand exits 64, which the step reports as its failure.
fail() {
  echo "$FAKE_NAME: $*" >&2
  exit 64
}

# json_escape <text>: the text as the inside of a JSON string (backslash,
# double quote and line breaks).
json_escape() {
  printf '%s' "$1" | sed -e 's/\\/\\\\/g' -e 's/"/\\"/g' |
    awk 'NR > 1 { printf "\\n" } { printf "%s", $0 }'
}

# split_args "$@": puts every argument before `--` in $flags (joined by
# single spaces, a space first) and the one argument after it in $prompt
# ($first_line holds its first line).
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
  first_line=$(printf '%s\n' "$prompt" | sed -n 1p)
}

# flag_value <flag>: the value following <flag> in $flags.
flag_value() {
  printf '%s' "$flags" | sed -n "s/.* $1 \([^ ]*\).*/\1/p"
}

# reply_text: what a fake Source's last Reply says: the flags it got (the
# prompt is not among them), its working directory and the prompt.
reply_text() {
  printf 'args:%s\ncwd:%s\nprompt:\n%s\nend' "$flags" "$PWD" "$prompt"
}

# has_marker <marker>: whether the first line of the prompt holds <marker>.
# The tests put markers in a step's own prompt to pick the fake's
# behaviour; the deliverables of earlier steps, which come later in the
# prompt, never carry one over.
has_marker() {
  case "$first_line" in
    *"$1"*) return 0 ;;
    *) return 1 ;;
  esac
}

# hang_if_asked: a fake that was asked to hang (FAKE_HANG, or FAKE_STUBBORN,
# which also ignores SIGTERM so only SIGKILL ends it) records its pid as a
# file named after it in $FAKE_PIDS, then waits for a minute: the tests kill
# it through its step, and look the pid up to see it gone.
hang_if_asked() {
  if has_marker FAKE_HANG || has_marker FAKE_STUBBORN; then
    has_marker FAKE_STUBBORN && trap '' TERM
    mkdir -p "$FAKE_PIDS"
    : >"$FAKE_PIDS/$$"
    sleep 60
  fi
}
