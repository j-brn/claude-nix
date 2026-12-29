#!/usr/bin/env bash
# Offline checks for the handoff restart hook.
# shellcheck source=harness.sh
source "$(dirname -- "${BASH_SOURCE[0]}")/harness.sh" || exit 1

restart=$1/claude-handoff-restart
mkdir -p "$pending" "$task_handoffs/pending"

gone() {
  for _ in {1..50}; do
    kill -0 "$1" 2>/dev/null || return 0
    sleep 0.1
  done
  return 1
}

sleep 300 &
dummy=$!
echo "# mine" >"$pending/-home-user-Code-example--$session.md"
out=$(hook_input Stop default | "$restart")
[[ -z "$out" ]] || fail "restart hook printed without the loop: $out"
[[ -f "$pending/-home-user-Code-example--$session.md" ]] || fail "restart hook claimed a handoff without the loop"

rm "$pending/-home-user-Code-example--$session.md"
echo "# theirs" >"$pending/-home-user-Code-example--other-session.md"
hook_input Stop default ',"agent_id":"agent-3"' | CLAUDE_HANDOFF_LOOP_PID=$dummy "$restart"
hook_input Stop default | CLAUDE_HANDOFF_LOOP_PID=$dummy "$restart"
sleep 0.2
kill -0 "$dummy" 2>/dev/null || fail "restart hook signalled the loop without a handoff of its own"
[[ -f "$pending/-home-user-Code-example--other-session.md" ]] || fail "restart hook claimed another session's handoff"
[[ ! -e "$handoffs/state/restart-$dummy" ]] || fail "restart marker written without a handoff"

echo "# mine" >"$pending/-home-user-Code-example--$session.md"
hook_input Stop default | CLAUDE_HANDOFF_LOOP_PID=$dummy "$restart"
gone "$dummy" || fail "restart hook did not signal the loop"
wait "$dummy" 2>/dev/null || true
[[ -f "$consumed" ]] || fail "restart hook did not claim the handoff"
[[ ! -e "$pending/-home-user-Code-example--$session.md" ]] || fail "handoff left in pending after claim"
[[ "$(sed -n 1p "$handoffs/state/restart-$dummy")" = "$consumed" ]] || fail "restart marker does not name the claimed file"
[[ "$(sed -n 2p "$handoffs/state/restart-$dummy")" = default ]] || fail "restart marker does not record the permission mode"
[[ -f "$pending/-home-user-Code-example--other-session.md" ]] || fail "another session's handoff was claimed"
rm "$handoffs/state/restart-$dummy"

sleep 300 &
unit=$!
echo "# mine" >"$pending/-home-user-Code-example--$session.md"
hook_input Stop default | INVOCATION_ID=unit-a CLAUDE_HANDOFF_LOOP_PID=$unit "$restart"
wait "$unit" 2>/dev/null || true
[[ -f "$handoffs/state/restart-unit-a" ]] || fail "restart marker not keyed by INVOCATION_ID"
[[ ! -e "$handoffs/state/restart-$unit" ]] || fail "restart marker keyed by PID despite INVOCATION_ID"
rm "$handoffs/state/restart-unit-a"

sleep 300 &
unit=$!
echo "# mine" >"$task_handoffs/pending/-home-user-Code-example--$session.md"
hook_input Stop default | INVOCATION_ID=unit-t CLAUDE_HANDOFF_LOOP_PID=$unit CLAUDE_HANDOFF_DIR=$task_handoffs "$restart"
wait "$unit" 2>/dev/null || true
[[ "$(sed -n 1p "$task_handoffs/state/restart-unit-t")" = "$task_handoffs/consumed/-home-user-Code-example--$session.md" ]] ||
  fail "restart hook did not claim under CLAUDE_HANDOFF_DIR"
[[ ! -e "$handoffs/state/restart-unit-t" ]] || fail "restart marker written outside CLAUDE_HANDOFF_DIR"
rm "$task_handoffs/state/restart-unit-t"

# Runs the hook on the input on stdin and prints the path it claimed, or nothing.
claim() {
  local marker=$handoffs/state/restart-unit-c pid

  sleep 300 >/dev/null &
  pid=$!
  INVOCATION_ID=unit-c CLAUDE_HANDOFF_LOOP_PID=$pid "$restart" || fail "restart hook failed"

  if [[ ! -e $marker ]]; then
    kill "$pid"
    return
  fi
  wait "$pid" 2>/dev/null || true
  sed -n 1p "$marker"
  rm "$marker"
}
echo "# mine" >"$pending/-home-user-Code-example--$session.md"
got=$(cwd=/home/user/Code/elsewhere hook_input Stop default | claim)
[[ "$got" = "$consumed" ]] || fail "handoff not claimed after a cd: $got"
echo "# mine" >"$pending/-home-user-Code-example--$session.md"
got=$(printf '{"session_id":"%s"}' "$session" | claim)
[[ "$got" = "$consumed" ]] || fail "handoff not claimed without .cwd: $got"

echo "# theirs" >"$pending/-home-user-Code-example--other-$session.md"
got=$(hook_input Stop default | claim)
[[ -z "$got" ]] || fail "claimed the handoff of a session whose id ends in this one's: $got"
[[ -f "$pending/-home-user-Code-example--other-$session.md" ]] || fail "handoff of a session whose id ends in this one's was moved"

echo "# star" >"$pending/-home-user-Code-example--*.md"
got=$(session='*' hook_input Stop default | claim)
[[ -z "$got" ]] || fail "an id with a pattern character claimed a handoff: $got"
[[ -f "$pending/-home-user-Code-example--*.md" ]] || fail "an id with a pattern character moved a handoff"

mkdir "$pending/-home-directory--$session.md"
ln -s "$pending/-home-user-Code-example--other-session.md" "$pending/-home-link--$session.md"
got=$(hook_input Stop default | claim)
[[ -z "$got" ]] || fail "claimed a directory or a symlink: $got"

echo "# old" >"$pending/-home-a--$session.md"
echo "# new" >"$pending/-home-b--$session.md"
echo "# old" >"$pending/-home-c--$session.md"
touch -d '1 hour ago' "$pending/-home-a--$session.md" "$pending/-home-c--$session.md"
got=$(hook_input Stop default | claim)
[[ "$got" = "$handoffs/consumed/-home-b--$session.md" ]] || fail "did not claim the newest of several handoffs: $got"
rm -r "$pending"/*"--$session.md"

got=$(hook_input Stop default | CLAUDE_HANDOFF_DIR=$home/none claim)
[[ -z "$got" ]] || fail "claimed a handoff without a pending directory: $got"

restart_model() {
  local marker=$handoffs/state/restart-unit-m pid

  sleep 300 &
  pid=$!
  echo "# mine" >"$pending/-home-user-Code-example--$session.md"
  hook_input Stop default | INVOCATION_ID=unit-m CLAUDE_HANDOFF_LOOP_PID=$pid ANTHROPIC_MODEL='claude-opus-5-6[1m]' "$restart"
  wait "$pid" 2>/dev/null || true
  (($(wc -l <"$marker") == 3)) || fail "restart marker does not have three lines: $(cat "$marker")"
  sed -n 3p "$marker"
  rm "$marker"
}
transcript=$home/models.jsonl
{
  assistant 1 1 1 claude-opus-5-6
  assistant 1 1 1 claude-fable-5-2
  assistant 1 1 1 claude-haiku-4-5 true
  printf '{"type":"assistant","isSidechain":false,"message":{"model":"<synthetic>"}}\n'
} >"$transcript"
got=$(restart_model)
[[ "$got" = 'claude-fable-5-2[1m]' ]] || fail "non-default model not recorded with [1m], or a sidechain model recorded"
assistant 1 1 1 claude-opus-5-6 >>"$transcript"
got=$(restart_model)
[[ -z "$got" ]] || fail "default model recorded in the restart marker"
assistant 1 1 1 claude-haiku-4-5 >>"$transcript"
got=$(restart_model)
[[ "$got" = claude-haiku-4-5 ]] || fail "Haiku model not recorded without [1m]"
transcript=$home/hetzner.jsonl
assistant 1 1 1 zai-org/GLM-5.3 >"$transcript"
got=$(restart_model)
[[ -z "$got" ]] || fail "non-claude model recorded in the restart marker"
transcript=$home/missing.jsonl
got=$(restart_model)
[[ -z "$got" ]] || fail "missing transcript recorded a model"
