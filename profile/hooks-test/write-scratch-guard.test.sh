#!/usr/bin/env bash
# Offline checks for the write scratch guard.
# shellcheck source=harness.sh
source "$(dirname -- "${BASH_SOURCE[0]}")/harness.sh" || exit 1

write_guard=$1/claude-write-scratch-guard

write_input() {
  jq -nc --arg path "$1" '{cwd: "/tmp/claude-1000/session/scratchpad", hook_event_name: "PreToolUse", tool_name: "Write", tool_input: {file_path: $path}}'
}
design=$home/.cache/claude-design
mkdir -p "$tmproot/checkout/.git" "$design/repo/.git"
for path in /tmp/claude-1000/session/scratchpad/spec.js "$tmproot/mockup.html" "$design/landing/x.png"; do
  out=$(write_input "$path" | "$write_guard")
  [[ -z "$out" ]] || fail "write guard denied '$path': $out"
done
# shellcheck disable=SC2088 # the literal ~ is the case under test
for path in "$cwd/templates/page.html" "$tmproot/checkout/mockups/page.html" /tmp/../etc/passwd /tmpfoo/x.html \
  mockup.html '~/x.html' "$design/repo/shots/x.png" "$home/.cache/other/x" "$design/../other/x"; do
  out=$(write_input "$path" | "$write_guard")
  printf '%s\n' "$out" | jq -e '.hookSpecificOutput.hookEventName == "PreToolUse" and .hookSpecificOutput.permissionDecision == "deny"' >/dev/null ||
    fail "write guard did not deny '$path': $out"
done
for input in 'not json' '{}'; do
  out=$(printf '%s' "$input" | "$write_guard")
  printf '%s\n' "$out" | jq -e '.hookSpecificOutput.permissionDecision == "deny"' >/dev/null || fail "write guard did not deny input '$input': $out"
done
