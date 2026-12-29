#!/usr/bin/env bash
# Offline checks for the context guard.
# shellcheck source=harness.sh
source "$(dirname -- "${BASH_SOURCE[0]}")/harness.sh" || exit 1

guard=$1/claude-context-guard

assistant 100 50000 50000 >"$transcript"
out=$(hook_input PostToolUse default | "$guard")
[[ -z "$out" ]] || fail "nudged below threshold: $out"

assistant 32 10000 450000 >>"$transcript"
printf '{"type":"progress","partial":true\n' >>"$transcript" # truncated trailing write
out=$(hook_input PostToolUse default | "$guard")
[[ -n "$out" ]] || fail "no nudge at threshold"
printf '%s\n' "$out" | jq -e '.hookSpecificOutput.hookEventName == "PostToolUse"' >/dev/null || fail "wrong event: $out"
printf '%s\n' "$out" | jq -e '.hookSpecificOutput.additionalContext | test("460032 tokens")' >/dev/null || fail "token count missing: $out"
printf '%s\n' "$out" | jq -e --arg p "$pending/-home-user-Code-example--$session.md" \
  '.hookSpecificOutput.additionalContext | contains($p)' >/dev/null || fail "handoff path missing: $out"
printf '%s\n' "$out" | jq -e '.hookSpecificOutput.additionalContext | test("start a new claude session")' >/dev/null || fail "manual restart wording missing: $out"
printf '%s\n' "$out" | jq -e --arg p "giving the user the handoff's path" \
  '.hookSpecificOutput.additionalContext | contains($p)' >/dev/null || fail "manual ending lacks the handoff path: $out"
printf '%s\n' "$out" | jq -e '.hookSpecificOutput.additionalContext | contains("Consider handing") and contains("next natural point") and contains("Session name: ") and (contains("do not start new work") | not)' >/dev/null ||
  fail "nudge is not advisory or lacks the session name line: $out"
[[ "$(cat "$handoffs/state/$session")" = 460032 ]] || fail "state not recorded"

out=$(hook_input UserPromptSubmit default | "$guard")
[[ -z "$out" ]] || fail "repeated nudge without growth: $out"

out=$(hook_input PostToolUse default ',"agent_id":"agent-1","agent_type":"Explore"' | "$guard")
[[ -z "$out" ]] || fail "nudged inside subagent: $out"

assistant 32 10000 560000 >>"$transcript"
out=$(hook_input UserPromptSubmit plan | "$guard")
[[ -n "$out" ]] || fail "no re-nudge after growth"
printf '%s\n' "$out" | jq -e '.hookSpecificOutput.hookEventName == "UserPromptSubmit"' >/dev/null || fail "wrong event on re-nudge: $out"
printf '%s\n' "$out" | jq -e '.hookSpecificOutput.additionalContext | test("plan file")' >/dev/null || fail "plan-mode wording missing: $out"
printf '%s\n' "$out" | jq -e '.hookSpecificOutput.additionalContext | test("loaded there automatically") | not' >/dev/null || fail "plan-mode nudge promises an automatic load: $out"
printf '%s\n' "$out" | jq -e '.hookSpecificOutput.additionalContext | contains("Session name: ") | not' >/dev/null || fail "plan-mode nudge asks for a session name line: $out"

assistant 32 10000 660000 >>"$transcript"
out=$(hook_input PostToolUse default | CLAUDE_HANDOFF_LOOP_PID=1 "$guard")
[[ -n "$out" ]] || fail "no re-nudge under the loop"
printf '%s\n' "$out" | jq -e '.hookSpecificOutput.additionalContext | test("restarts automatically")' >/dev/null || fail "automatic restart wording missing: $out"

assistant 32 10000 50000 >>"$transcript"
out=$(hook_input PreToolUse default | "$guard")
[[ -z "$out" ]] || fail "nudged below threshold after shrink: $out"
[[ ! -e "$handoffs/state/$session" ]] || fail "state kept after shrink: $(cat "$handoffs/state/$session")"
assistant 32 10000 420000 >>"$transcript"
out=$(hook_input PreToolUse default | "$guard")
[[ -n "$out" ]] || fail "no nudge after re-arm"
printf '%s\n' "$out" | jq -e '.hookSpecificOutput.hookEventName == "PreToolUse" and (.hookSpecificOutput | has("permissionDecision") | not)' >/dev/null || fail "wrong PreToolUse output: $out"
[[ "$(cat "$handoffs/state/$session")" = 430032 ]] || fail "state not recorded after re-arm"

assistant 32 10000 415000 >>"$transcript"
out=$(hook_input PreToolUse default | "$guard")
[[ -z "$out" ]] || fail "re-advised after a shrink above the threshold: $out"
[[ "$(cat "$handoffs/state/$session")" = 430032 ]] || fail "state changed after a shrink above the threshold"

assistant 0 0 0 >>"$transcript"
out=$(hook_input PreToolUse default | "$guard")
[[ -z "$out" ]] || fail "nudged on a zero reading: $out"
[[ "$(cat "$handoffs/state/$session")" = 430032 ]] || fail "zero reading cleared the state"
assistant 32 10000 425000 >>"$transcript"
out=$(hook_input PreToolUse default | "$guard")
[[ -z "$out" ]] || fail "re-advised after a zero reading: $out"

out=$(hook_input PreToolUse default | CLAUDE_HANDOFF_DIR=$task_handoffs "$guard")
printf '%s\n' "$out" | jq -e --arg p "$task_handoffs/pending/-home-user-Code-example--$session.md" \
  '.hookSpecificOutput.additionalContext | contains($p)' >/dev/null || fail "context guard ignored CLAUDE_HANDOFF_DIR: $out"
[[ -f "$task_handoffs/state/$session" ]] || fail "context guard state not under CLAUDE_HANDOFF_DIR"

out=$(cwd=/home/user/Code/elsewhere hook_input PreToolUse default | CLAUDE_PROJECT_DIR=$cwd CLAUDE_HANDOFF_DIR=$home/moved "$guard")
printf '%s\n' "$out" | jq -e --arg p "$home/moved/pending/-home-user-Code-example--$session.md" \
  '.hookSpecificOutput.additionalContext | contains($p)' >/dev/null || fail "context guard names another handoff file after a cd: $out"
