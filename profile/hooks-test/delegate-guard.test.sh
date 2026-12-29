#!/usr/bin/env bash
# Offline checks for the delegate guard.
# shellcheck source=harness.sh
source "$(dirname -- "${BASH_SOURCE[0]}")/harness.sh" || exit 1

delegate=$1/claude-delegate-guard

out=$(printf '{"session_id":"%s","cwd":"%s","hook_event_name":"PreToolUse","tool_name":"Edit","tool_input":{"file_path":"%s/src/main.rs"}}' "$session" "$cwd" "$cwd" | "$delegate")
printf '%s\n' "$out" | jq -e '.hookSpecificOutput.hookEventName == "PreToolUse" and .hookSpecificOutput.permissionDecision == "deny"' >/dev/null || fail "code edit not denied: $out"
printf '%s\n' "$out" | jq -e '.hookSpecificOutput.permissionDecisionReason | test("drone, editor or engineer agent")' >/dev/null || fail "deny reason does not name the drone, editor or engineer agent: $out"

out=$(printf '{"cwd":"%s","hook_event_name":"PreToolUse","tool_name":"Write","tool_input":{"file_path":"%s/README.md"}}' "$cwd" "$cwd" | "$delegate")
[[ -z "$out" ]] || fail "markdown denied: $out"
out=$(printf '{"cwd":"%s","hook_event_name":"PreToolUse","tool_name":"Edit","tool_input":{"file_path":"/home/user/.claude/plans/x.md"}}' "$cwd" | "$delegate")
[[ -z "$out" ]] || fail "plan file denied: $out"
out=$(printf '{"cwd":"%s","hook_event_name":"PreToolUse","tool_name":"Edit","tool_input":{"file_path":"%s/.claude/settings.json"}}' "$cwd" "$cwd" | "$delegate")
[[ -z "$out" ]] || fail "project .claude file denied: $out"

out=$(printf '{"agent_id":"agent-9","cwd":"%s","hook_event_name":"PreToolUse","tool_name":"Edit","tool_input":{"file_path":"%s/src/main.rs"}}' "$cwd" "$cwd" | "$delegate")
[[ -z "$out" ]] || fail "subagent edit denied: $out"
out=$(printf '{"cwd":"%s","hook_event_name":"PreToolUse","tool_name":"Edit","tool_input":{"file_path":"%s/src/main.rs"}}' "$cwd" "$cwd" | CLAUDE_MAIN_EDITS=allow "$delegate")
[[ -z "$out" ]] || fail "override did not allow the edit: $out"

own=$pending/$(printf '%s' "$cwd" | tr -c 'A-Za-z0-9\n' '-')--$session.md
edit_input() {
  printf '{"session_id":"%s","cwd":"%s","hook_event_name":"PreToolUse","permission_mode":"%s","tool_name":"%s","tool_input":{"file_path":"%s"}%s}' \
    "$session" "$cwd" "$1" "$2" "$3" "${4:-}"
}
out=$(edit_input default Write "$own" | "$delegate")
printf '%s\n' "$out" | jq -e '.hookSpecificOutput.hookEventName == "PreToolUse" and .hookSpecificOutput.permissionDecision == "allow"' >/dev/null || fail "own handoff not allowed: $out"
out=$(edit_input default Write "$own" | CLAUDE_MAIN_EDITS=allow "$delegate")
printf '%s\n' "$out" | jq -e '.hookSpecificOutput.permissionDecision == "allow"' >/dev/null || fail "override disabled the own handoff allow: $out"
out=$(edit_input plan Write "$own" | "$delegate")
[[ -z "$out" ]] || fail "own handoff allowed in plan mode: $out"
out=$(printf '{"session_id":"%s","cwd":"%s","hook_event_name":"PreToolUse","tool_name":"Write","tool_input":{"file_path":"%s"}}' "$session" "$cwd" "$own" | "$delegate")
[[ -z "$out" ]] || fail "own handoff allowed without a permission_mode field: $out"
out=$(edit_input default Write "${own%--*}--99999999-2222-3333-4444-555555555555.md" | "$delegate")
[[ -z "$out" ]] || fail "another session's handoff allowed: $out"
out=$(edit_input default Edit "$own" | "$delegate")
[[ -z "$out" ]] || fail "Edit of own handoff allowed: $out"
out=$(edit_input default Write "$own" ',"agent_id":"agent-9"' | "$delegate")
[[ -z "$out" ]] || fail "subagent got a handoff decision: $out"
out=$(edit_input default Write "$task_handoffs/pending/${own##*/}" | CLAUDE_HANDOFF_DIR=$task_handoffs "$delegate")
printf '%s\n' "$out" | jq -e '.hookSpecificOutput.permissionDecision == "allow"' >/dev/null || fail "own handoff under CLAUDE_HANDOFF_DIR not allowed: $out"
out=$(edit_input default Write "$own" | CLAUDE_HANDOFF_DIR=$task_handoffs "$delegate")
[[ -z "$out" ]] || fail "handoff outside CLAUDE_HANDOFF_DIR allowed: $out"
out=$(session='' edit_input default Write "${own%--*}--.md" | "$delegate")
[[ -z "$out" ]] || fail "handoff allowed without a session id: $out"

moved=/home/user/Code/elsewhere
out=$(cwd=$moved edit_input default Write "$own" | CLAUDE_PROJECT_DIR=$cwd "$delegate")
printf '%s\n' "$out" | jq -e '.hookSpecificOutput.permissionDecision == "allow"' >/dev/null || fail "own handoff not allowed after a cd: $out"
out=$(cwd=$moved edit_input default Write "${own%--*}--99999999-2222-3333-4444-555555555555.md" | CLAUDE_PROJECT_DIR=$cwd "$delegate")
[[ -z "$out" ]] || fail "another session's handoff allowed after a cd: $out"
out=$(cwd=$moved edit_input default Write "$pending/-home-user-Code-elsewhere--$session.md" | CLAUDE_PROJECT_DIR=$cwd "$delegate")
[[ -z "$out" ]] || fail "handoff named for the directory after a cd allowed: $out"

out=$(printf '{"cwd":"%s","hook_event_name":"PreToolUse","tool_name":"NotebookEdit","tool_input":{"notebook_path":"%s/analysis.ipynb"}}' "$cwd" "$cwd" | "$delegate")
printf '%s\n' "$out" | jq -e '.hookSpecificOutput.permissionDecision == "deny"' >/dev/null || fail "notebook edit not denied: $out"
