#!/usr/bin/env bash
# Offline checks for the retry of an unattended session that has no heartbeat yet.
# shellcheck source=harness.sh
source "$(dirname -- "${BASH_SOURCE[0]}")/harness.sh" || exit 1

retry=$1/claude-away-retry
resume=$1/claude-handoff-resume
marker=$handoffs/state/restart-unit-r
export INVOCATION_ID=unit-r CLAUDE_AWAY_RETRY_WAIT=0

# Has the resume hook record session $1 as the one the loop runs.
runs() {
  session=$1 hook_input UserPromptSubmit auto | CLAUDE_HANDOFF_LOOP_PID=1 "$resume" >/dev/null || fail "resume hook failed"
}

# Runs the hook with the environment assignments in $@ and the input fields in $extra, after error $error; prints the marker it wrote, or none.
outcome() {
  local pid status=0

  sleep 300 >/dev/null &
  pid=$!
  hook_input StopFailure auto ",\"error\":\"$error\"$extra" | env CLAUDE_HANDOFF_LOOP_PID="$pid" "$@" "$retry" || fail "retry hook failed"

  if [[ ! -e $marker ]]; then
    kill -0 "$pid" || fail "loop signalled without a restart marker"
    kill -KILL "$pid"
    echo none
    return
  fi
  wait "$pid" 2>/dev/null || status=$?
  ((status == 143)) || fail "loop not signalled: $status"
  cat "$marker"
  rm "$marker"
}

expect() {
  local want=$1 what=$2 got

  shift 2
  got=$(outcome "$@")
  [[ $got == "$want" ]] || fail "$what: expected $want, got $got"
}

error=rate_limit
extra=
failed='{"type":"assistant","isSidechain":false,"message":{"model":"<synthetic>"},"isApiErrorMessage":true}'

expect none "session the loop no longer runs" CLAUDE_AWAY=1
runs "$session"
expect retry "away session without a transcript" CLAUDE_AWAY=1
printf '{"type":"mode"}\n[]\n%s\n{"type":"assis' "$failed" >"$transcript"
expect retry "away session after a failed request" CLAUDE_AWAY=1
expect retry "child session after a failed request" CLAUDE_TASK_ROLE=child
runs later-session
expect none "hook that outlived its session" CLAUDE_AWAY=1
runs "$session"
(
  sleep 1
  runs cleared-session
) &
expect none "another session in the same claude during the wait" CLAUDE_AWAY=1 CLAUDE_AWAY_RETRY_WAIT=3
runs "$session"

error=server_error
expect retry "outage" CLAUDE_AWAY=1

for error in authentication_failed unknown ''; do
  expect none "permanent error '$error'" CLAUDE_AWAY=1
done
error=rate_limit

sleep 300 &
pid=$!
echo handoff >"$marker"
hook_input StopFailure auto ',"error":"rate_limit"' | CLAUDE_AWAY=1 CLAUDE_HANDOFF_LOOP_PID=$pid "$retry" || fail "retry hook failed on an existing marker"
[[ "$(<"$marker")" == handoff ]] || fail "retry replaced the marker of a claimed handoff: $(<"$marker")"
kill "$pid" || fail "retry signalled the loop despite an existing marker"
rm "$marker"

expect none "attended session" CLAUDE_AWAY=
expect none "attended meta session" CLAUDE_TASK_ROLE=meta
expect none "session without the loop" CLAUDE_AWAY=1 CLAUDE_HANDOFF_LOOP_PID=
extra=',"agent_id":"agent-1"'
expect none "subagent" CLAUDE_AWAY=1
extra=

answer=$(assistant 1 1 1 claude-opus-5-6)
cron='{"type":"assistant","isSidechain":false,"message":{"content":[{"type":"tool_use","name":"CronCreate"}]}}'

printf '%s\n%s\n' "$answer" "$failed" >"$transcript"
expect retry "failure after an answer without a heartbeat" CLAUDE_AWAY=1
{
  printf '%s\n' "${cron/false/true}"
  assistant 1 1 1 claude-haiku-4-5 true
} >>"$transcript"
expect retry "a subagent's CronCreate and answer" CLAUDE_AWAY=1

(
  sleep 1
  printf '%s\n{"type":"assis' "$answer" >>"$transcript"
) &
expect none "recovery during the wait" CLAUDE_AWAY=1 CLAUDE_AWAY_RETRY_WAIT=3

printf '%s\n%s\n' "$cron" "$failed" >"$transcript"
before=$SECONDS
expect none "failure with a heartbeat" CLAUDE_TASK_ROLE=child CLAUDE_AWAY_RETRY_WAIT=60
((SECONDS - before < 30)) || fail "retry hook waited despite a heartbeat"
