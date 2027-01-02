#!/usr/bin/env bash
# Offline checks for the record of a task's sessions.
# shellcheck source=harness.sh
source "$(dirname -- "${BASH_SOURCE[0]}")/harness.sh" || exit 1

task_session=$1/claude-task-session
root=$home/.local/state/claude-task
unset CLAUDE_TASK_DIR CLAUDE_JAIL_UNIT CLAUDE_HANDOFF_LOOP_PID

# Runs the hook for session $1 with transcript $2, which must succeed without a word.
start() {
  local out

  out=$(jq -nc --arg session "$1" --arg transcript "${2-}" \
    '{hook_event_name: "SessionStart", source: "startup", session_id: $session, transcript_path: $transcript}' | "$task_session" 2>&1) \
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

# The hint of a jail's unit names the transcript of its latest session, also without a task.
unit=claude-jail-4711
hint=$home/.claude/copy/$unit
transcripts=$home/.claude/projects/-home-user-Code-example
start "$session" "$transcripts/$session.jsonl"
[[ ! -e $home/.claude/copy ]] || fail "a session outside a jail left a hint"
export CLAUDE_HANDOFF_LOOP_PID=$$

for id in "$session" "$other"; do
  CLAUDE_JAIL_UNIT=$unit start "$id" "$transcripts/$id.jsonl"
  [[ $(<"$hint") == "$transcripts/$id.jsonl" && $(stat -c %a -- "$hint") == 600 ]] || fail "the hint for $id is $(<"$hint")"
done

CLAUDE_HANDOFF_LOOP_PID='' CLAUDE_JAIL_UNIT=$unit start "$session" "$transcripts/$session.jsonl"
[[ $(<"$hint") == "$transcripts/$other.jsonl" ]] || fail "a nested run replaced the hint"

for hostile in '' claude-jail- claude-jail-x claude-jail-1x ../claude-jail-1 claude-jail-1/../x claude-jobs-1 claude-jail-1.service claude-jail-$'1\n'; do
  CLAUDE_JAIL_UNIT=$hostile start "$session" "$transcripts/$session.jsonl"
done
for hostile in '' "${transcripts#/}/$session.jsonl" "$transcripts/$session" "$transcripts/x.jsonl" "$home/$session.jsonl" "$transcripts/a b/$session.jsonl" \
  "$transcripts/$session.jsonl"$'\n' $'/a\nb'"$transcripts/$session.jsonl"; do
  CLAUDE_JAIL_UNIT=$unit start "$session" "$hostile"
done
[[ $(find "$home/.claude/copy" -mindepth 1) == "$hint" && $(<"$hint") == "$transcripts/$other.jsonl" ]] || fail "a hostile value changed the hints"

touch -d '61 days ago' "$hint" "$home/.claude/copy/claude-jail-1"
touch -d '59 days ago' "$home/.claude/copy/claude-jail-2"
CLAUDE_JAIL_UNIT=$unit start "$session" "$transcripts/$session.jsonl"
[[ $(find "$home/.claude/copy" -mindepth 1 -printf '%f\n' | sort | paste -sd ' ') == "claude-jail-2 $unit" ]] || fail "the wrong hints were deleted"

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

# The config directory itself may be a link.
mkdir "$home/real"
ln -s real "$home/alias"
CLAUDE_CONFIG_DIR=$home/alias CLAUDE_TASK_DIR=$root/$task start "$session"
[[ -f $home/real/task-sessions/$task/$session ]] || fail "no session was recorded below a linked config directory"

# A link at any level leads nowhere: nothing is created behind it, and nothing there is touched.
export CLAUDE_CONFIG_DIR=$home/linked
sessions=$CLAUDE_CONFIG_DIR/task-sessions
target=$home/target
mkdir -p "$target/$task"
touch -d '1 hour ago' "$target/$session" "$target/$task/$session"
before=$(find "$target" -printf '%p %T@\n' | sort)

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
    CLAUDE_TASK_DIR=$root/$task-new start "$id"
  done

  [[ $(find "$target" -printf '%p %T@\n' | sort) == "$before" ]] || fail "a session was recorded behind the link $link"
done

for link in "$CLAUDE_CONFIG_DIR/copy" "$CLAUDE_CONFIG_DIR/copy/$unit"; do
  for leads_to in "$target" "$target/$session" "$target/new"; do
    rm -rf -- "$CLAUDE_CONFIG_DIR"
    mkdir -p "${link%/*}"
    ln -s "$leads_to" "$link"
    CLAUDE_JAIL_UNIT=$unit start "$session" "$transcripts/$session.jsonl"
    [[ $(find "$target" -printf '%p %T@\n' | sort) == "$before" ]] || fail "a hint was written behind the link $link"
  done
done

# Nor does a link that replaces the directory or the file while the hook runs.
stop=$home/stop
swapper=

# The swapper ends by itself: a kill would leave its running ln or rm behind.
stop_swapper() {
  [[ -n $swapper ]] || return 0

  touch -- "$stop"
  wait "$swapper" 2>/dev/null || true
  swapper=
  rm -f -- "$stop"
}

trap 'stop_swapper; rm -rf -- "$home" "$tmproot"' EXIT

for link in "$sessions" "$sessions/$task" "$sessions/$task/$other"; do
  rm -rf -- "$CLAUDE_CONFIG_DIR"
  mkdir -p "${link%/*}"
  leads_to=$target
  [[ $link != */"$other" ]] || leads_to=$target/new
  (
    set +e

    while [[ -d $home && ! -e $stop ]]; do
      ln -sfT "$leads_to" "$link"
      rm -rf -- "$link"
    done
  ) 2>/dev/null &
  swapper=$!

  for _ in {1..40}; do
    CLAUDE_TASK_DIR=$root/$task start "$other"
  done

  kill -0 "$swapper" || fail "nothing changed the link $link"
  stop_swapper
  [[ $(find "$target" -printf '%p %T@\n' | sort) == "$before" ]] || fail "a session was recorded behind the changing link $link"
done

# Root could write here anyway.
if ((EUID != 0)); then
  export CLAUDE_CONFIG_DIR=$home/locked
  mkdir -m 500 "$CLAUDE_CONFIG_DIR"
  CLAUDE_TASK_DIR=$root/$task start "$session"
  expect ''
  chmod 700 "$CLAUDE_CONFIG_DIR"
fi
