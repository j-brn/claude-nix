#!/usr/bin/env bash
# Offline checks for the record of a task's sessions.
# shellcheck source=harness.sh
source "$(dirname -- "${BASH_SOURCE[0]}")/harness.sh" || exit 1

task_session=$1/claude-task-session
root=$home/.local/state/claude-task
unset CLAUDE_TASK_DIR

# Runs the hook for session $1, which must succeed without a word.
start() {
  local out

  out=$(jq -nc --arg session "$1" '{hook_event_name: "SessionStart", source: "startup", session_id: $session}' | "$task_session" 2>&1) \
    || fail "task session failed for '$1'"
  [[ -z $out ]] || fail "task session spoke for '$1': $out"
}

# Everything below the directory of the sessions must be $1, one path per line.
expect() {
  local found

  found=$(cd -- "${CLAUDE_CONFIG_DIR:-$home/.claude}" && { find task-sessions -mindepth 1 2>/dev/null || true; } | sort)
  [[ $found == "$1" ]] || fail "expected the sessions '$1', found '$found'"
}

other=22222222-2222-3333-4444-555555555555
task='task-1220-0815'
mkdir -p "$home/.claude" "$root/$task"

start "$session"
expect ''

CLAUDE_TASK_DIR=$root/$task CLAUDE_TASK_ROLE=meta start "$session"
CLAUDE_TASK_DIR=$root/$task CLAUDE_TASK_ROLE=child start "$other"
expect "task-sessions/$task
task-sessions/$task/$session
task-sessions/$task/$other"
[[ ! -s $home/.claude/task-sessions/$task/$session ]] || fail "the file of a session is not empty"

# A resumed session stays as long as a new one.
touch -d '61 days ago' "$home/.claude/task-sessions/$task/$session"
CLAUDE_TASK_DIR=$root/$task start "$session"
[[ -n $(find "$home/.claude/task-sessions/$task/$session" -mmin -5) ]] || fail "a resumed session kept its old time"

before=$(find "$home/.claude/task-sessions" | sort)

for hostile in / .. . "$root/.." "$root/Task" "$root/-task" "$root/a b" "$root/a_b" "$root/é" "$root/"$'a\nb' "$root/$(printf 'a%.0s' {1..33})"; do
  CLAUDE_TASK_DIR=$hostile start "$session"
done
for hostile in '' ../../x "$session/x" "../$session" "${session}0" "$session"$'\nx' "${session//-/_}"; do
  CLAUDE_TASK_DIR=$root/$task start "$hostile"
done
for hostile in '' 'no JSON' '[]' '{}' '{"session_id":1}'; do
  out=$(CLAUDE_TASK_DIR=$root/$task "$task_session" <<<"$hostile" 2>&1) || fail "task session failed for '$hostile'"
  [[ -z $out ]] || fail "task session spoke for '$hostile': $out"
done
[[ $(find "$home/.claude/task-sessions" | sort) == "$before" ]] || fail "a hostile name changed the sessions"
[[ ! -e $home/x && ! -e $home/.claude/x ]] || fail "a session id left the directory"

# Old files go, also when the session has no task; young ones and what a link leads to stay.
export CLAUDE_CONFIG_DIR=$home/config
sessions=$CLAUDE_CONFIG_DIR/task-sessions
mkdir -p "$sessions"/{old,mixed,empty,fresh} "$home/elsewhere"
touch -d '61 days ago' "$sessions/old/$session" "$sessions/mixed/$session" "$home/elsewhere/$session"
touch -d '59 days ago' "$sessions/mixed/$other"
ln -s "$home/elsewhere" "$sessions/link"
touch -d '1 hour ago' "$sessions"/{old,mixed,empty}
start "$session"
expect "task-sessions/fresh
task-sessions/link
task-sessions/mixed
task-sessions/mixed/$other"
[[ -e $home/elsewhere/$session ]] || fail "the cleanup followed a link"

# A link at any level leads nowhere: no file is created behind it, and none there is touched.
export CLAUDE_CONFIG_DIR=$home/linked
sessions=$CLAUDE_CONFIG_DIR/task-sessions
target=$home/target
mkdir -p "$target/$task"
touch -d '1 hour ago' "$target/$session" "$target/$task/$session"
before=$(find "$target" -type f -printf '%p %T@\n' | sort)

for link in "$sessions" "$sessions/$task" "$sessions/$task/$session" "$sessions/$task/$other"; do
  rm -rf -- "$CLAUDE_CONFIG_DIR"
  mkdir -p "${link%/*}"

  case $link in
    */"$session") ln -s "$target/$session" "$link" ;;
    */"$other") ln -s "$target/new" "$link" ;;
    *) ln -s "$target" "$link" ;;
  esac

  for id in "$session" "$other"; do
    CLAUDE_TASK_DIR=$root/$task start "$id"
  done

  [[ $(find "$target" -type f -printf '%p %T@\n' | sort) == "$before" ]] || fail "a session was recorded behind the link $link"
done

# Root could write here anyway.
if ((EUID != 0)); then
  export CLAUDE_CONFIG_DIR=$home/locked
  mkdir -m 500 "$CLAUDE_CONFIG_DIR"
  CLAUDE_TASK_DIR=$root/$task start "$session"
  expect ''
  chmod 700 "$CLAUDE_CONFIG_DIR"
fi
