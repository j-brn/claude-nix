#!/usr/bin/env bash
# Offline checks for the handoff resume hook.
# shellcheck source=harness.sh
source "$(dirname -- "${BASH_SOURCE[0]}")/harness.sh" || exit 1

resume=$1/claude-handoff-resume

note() {
  printf '%s\n' "$1" | jq -e --arg p "${3:-$pending}/-home-user-Code-example--$2.md" \
    '.hookSpecificOutput.hookEventName == "SessionStart" and (.hookSpecificOutput.additionalContext | contains("This session'\''s handoff file is \($p). "))' >/dev/null
}
announced() {
  printf '%s\n' "$1" | jq -e '.hookSpecificOutput.additionalContext | contains("A handoff to continue from is at")' >/dev/null
}

fresh=$(mktemp -d)
out=$(printf '{"session_id":"new","cwd":"%s","hook_event_name":"SessionStart","source":"startup"}' "$cwd" |
  HOME=$fresh "$resume") || fail "resume failed without a handoffs directory"
note "$out" new "$fresh/.claude/handoffs/pending" || fail "own handoff path missing without a handoffs directory: $out"
! announced "$out" || fail "resume announced a handoff without a handoffs directory: $out"
[[ -d "$fresh/.claude/handoffs/pending" ]] || fail "pending directory not created"
rm -rf "$fresh"

out=$(printf '{"session_id":"new","cwd":"%s","hook_event_name":"SessionStart","source":"startup"}' "$cwd" | "$resume")
note "$out" new || fail "own handoff path missing without a handoff: $out"
! announced "$out" || fail "resume announced without a handoff: $out"
printf '%s\n' "$out" | jq -e '.hookSpecificOutput.additionalContext | test("start a new claude session")' >/dev/null || fail "manual restart wording missing in note: $out"
out=$(printf '{"session_id":"new","cwd":"%s","hook_event_name":"SessionStart","source":"clear"}' "$cwd" | CLAUDE_HANDOFF_LOOP_PID=1 "$resume")
printf '%s\n' "$out" | jq -e '.hookSpecificOutput.additionalContext | test("restarts automatically")' >/dev/null || fail "automatic restart wording missing in note: $out"

[[ "$(<"$handoffs/state/session-1")" == new ]] || fail "session of the loop not recorded"
printf '{"session_id":"new","cwd":"%s","hook_event_name":"UserPromptSubmit","agent_id":"agent-1"}' "$cwd" | CLAUDE_HANDOFF_LOOP_PID=2 "$resume"
[[ ! -e $handoffs/state/session-2 ]] || fail "subagent recorded as the session of the loop"

out=$(printf '{"cwd":"%s","hook_event_name":"SessionStart","source":"startup"}' "$cwd" | "$resume")
[[ -z "$out" ]] || fail "note emitted without a session id: $out"

mkdir -p "$pending"
echo "# handoff" >"$pending/-home-user-Code-example--$session.md"
echo "# other project" >"$pending/-home-user-Code-other--$session.md"
out=$(printf '{"session_id":"new","cwd":"%s","hook_event_name":"SessionStart","source":"startup"}' "$cwd" | "$resume")
[[ -n "$out" ]] || fail "resume did not announce the handoff at session start"
announced "$out" || fail "announcement wording missing: $out"
printf '%s\n' "$out" | jq -e --arg p "$consumed" \
  '.hookSpecificOutput.hookEventName == "SessionStart" and (.hookSpecificOutput.additionalContext | contains($p))' >/dev/null ||
  fail "consumed path missing at session start: $out"
note "$out" new || fail "own handoff path missing next to the announcement: $out"
[[ -f "$pending/-home-user-Code-example--$session.md" ]] || fail "session start moved the handoff"

out=$(printf '{"session_id":"new","cwd":"%s","hook_event_name":"UserPromptSubmit","prompt":"continue"}' "$cwd" | "$resume")
[[ -n "$out" ]] || fail "first prompt did not announce the handoff"
printf '%s\n' "$out" | jq -e --arg p "$consumed" \
  '.hookSpecificOutput.hookEventName == "UserPromptSubmit" and (.hookSpecificOutput.additionalContext | contains($p))' >/dev/null ||
  fail "consumed path missing at first prompt: $out"
[[ -f "$consumed" ]] || fail "handoff not moved on first prompt"
[[ -f "$pending/-home-user-Code-other--$session.md" ]] || fail "handoff of another directory was touched"

echo "# own" >"$pending/-home-user-Code-example--$session.md"
out=$(printf '{"session_id":"%s","cwd":"%s","hook_event_name":"UserPromptSubmit","prompt":"go"}' "$session" "$cwd" | "$resume")
[[ -z "$out" ]] || fail "resume claimed its own session's handoff: $out"
[[ -f "$pending/-home-user-Code-example--$session.md" ]] || fail "own handoff removed from pending"

printf '{"session_id":"new","cwd":"%s","hook_event_name":"UserPromptSubmit","prompt":"go"}' "$cwd" | "$resume" >/dev/null
[[ -f "$consumed" ]] || fail "handoff not moved for a different session"

out=$(printf '{"session_id":"new","cwd":"%s","hook_event_name":"UserPromptSubmit","prompt":"next"}' "$cwd" | "$resume")
[[ -z "$out" ]] || fail "handoff injected twice: $out"
out=$(printf '{"session_id":"new","cwd":"%s","hook_event_name":"SessionStart","source":"startup"}' "$cwd" | "$resume")
note "$out" new || fail "own handoff path missing after consumption: $out"
! announced "$out" || fail "consumed handoff announced again: $out"
echo "# again" >"$pending/-home-user-Code-example--again.md"
out=$(printf '{"session_id":"new","cwd":"%s","hook_event_name":"UserPromptSubmit","agent_id":"agent-2"}' "$cwd" | "$resume")
[[ -z "$out" ]] || fail "resume ran inside a subagent: $out"
out=$(printf '{"session_id":"new","cwd":"%s","hook_event_name":"SessionStart","source":"startup","agent_id":"agent-2"}' "$cwd" | "$resume")
[[ -z "$out" ]] || fail "resume noted inside a subagent: $out"
[[ -f "$pending/-home-user-Code-example--again.md" ]] || fail "subagent consumed a handoff"

claimed=$handoffs/consumed/-home-user-Code-example--claimed.md
echo "# claimed" >"$claimed"
out=$(printf '{"session_id":"restarted","cwd":"%s","hook_event_name":"SessionStart","source":"startup"}' "$cwd" | CLAUDE_HANDOFF_FILE=$claimed "$resume")
printf '%s\n' "$out" | jq -e --arg p "$claimed" '.hookSpecificOutput.additionalContext | contains($p)' >/dev/null || fail "claimed handoff not announced at start: $out"
note "$out" restarted || fail "own handoff path missing in a restarted session: $out"
out=$(printf '{"session_id":"restarted","cwd":"%s","hook_event_name":"UserPromptSubmit","prompt":"continue"}' "$cwd" | CLAUDE_HANDOFF_FILE=$claimed "$resume")
printf '%s\n' "$out" | jq -e --arg p "$claimed" '.hookSpecificOutput.additionalContext | contains($p)' >/dev/null || fail "claimed handoff not announced on first prompt: $out"
out=$(printf '{"session_id":"restarted","cwd":"%s","hook_event_name":"UserPromptSubmit","prompt":"next"}' "$cwd" | CLAUDE_HANDOFF_FILE=$claimed "$resume")
[[ -z "$out" ]] || fail "claimed handoff announced twice: $out"
out=$(printf '{"session_id":"cleared","cwd":"%s","hook_event_name":"SessionStart","source":"clear"}' "$cwd" | CLAUDE_HANDOFF_FILE=$claimed "$resume")
note "$out" cleared || fail "own handoff path missing after clear: $out"
! announced "$out" || fail "claimed handoff announced after clear: $out"
[[ -f "$pending/-home-user-Code-example--again.md" ]] || fail "restarted session consumed a pending handoff"
rm "$pending/-home-user-Code-example--again.md"

echo "# regular" >"$pending/-home-user-Code-example--regular.md"
out=$(printf '{"session_id":"task","cwd":"%s","hook_event_name":"SessionStart","source":"startup"}' "$cwd" | CLAUDE_HANDOFF_DIR=$task_handoffs "$resume")
note "$out" task "$task_handoffs/pending" || fail "own handoff path not under CLAUDE_HANDOFF_DIR: $out"
! announced "$out" || fail "task session announced a regular session's handoff: $out"
echo "# task" >"$task_handoffs/pending/-home-user-Code-example--earlier.md"
out=$(printf '{"session_id":"task","cwd":"%s","hook_event_name":"UserPromptSubmit","prompt":"go"}' "$cwd" | CLAUDE_HANDOFF_DIR=$task_handoffs "$resume")
printf '%s\n' "$out" | jq -e --arg p "$task_handoffs/consumed/-home-user-Code-example--earlier.md" \
  '.hookSpecificOutput.additionalContext | contains($p)' >/dev/null || fail "task handoff not consumed under CLAUDE_HANDOFF_DIR: $out"
[[ -f "$pending/-home-user-Code-example--regular.md" ]] || fail "task session consumed a regular session's handoff"

# A worktree below the directory has handoffs of its own.
nested=$task_handoffs/pending/-home-user-Code-example--claude-worktrees-x--nested.md
echo "# nested" >"$nested"
out=$(printf '{"session_id":"task","cwd":"%s","hook_event_name":"UserPromptSubmit","prompt":"go"}' "$cwd" | CLAUDE_HANDOFF_DIR=$task_handoffs "$resume")
[[ -z "$out" && -f "$nested" ]] || fail "took the handoff of a directory below: $out"

moved='{"session_id":"moved","cwd":"/home/user/Code/elsewhere","hook_event_name":"SessionStart","source":"compact"}'
out=$(printf '%s' "$moved" | CLAUDE_PROJECT_DIR=$cwd "$resume")
note "$out" moved || fail "own handoff path changed after a cd: $out"
announced "$out" || fail "handoff of the start directory not announced after a cd: $out"
out=$(printf '{"session_id":"moved","cwd":"%s","hook_event_name":"SessionStart","source":"startup"}' "$cwd" | CLAUDE_PROJECT_DIR='' "$resume")
note "$out" moved || fail "empty CLAUDE_PROJECT_DIR not replaced by .cwd: $out"
