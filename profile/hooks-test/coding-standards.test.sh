#!/usr/bin/env bash
# Offline checks for the coding standards hook.
# shellcheck source=harness.sh
source "$(dirname -- "${BASH_SOURCE[0]}")/harness.sh" || exit 1

standards=$1/claude-coding-standards

standards_input() {
  printf '{"hook_event_name":"PreToolUse","tool_name":"Edit","tool_input":{"file_path":"%s"}%s}' "$1" "${2:-}"
}
export XDG_CACHE_HOME=$home/cache
out=$(standards_input "$cwd/flake.nix" | "$standards")
[[ -z "$out" ]] || fail "coding standards ran for the main session: $out"
out=$(standards_input "$cwd/flake.nix" ',"agent_id":"agent-9"' | "$standards")
printf '%s\n' "$out" | jq -e '.hookSpecificOutput.additionalContext | test("## Rules") and (test("## Detail") | not)' >/dev/null ||
  fail "coding standards context wrong: $out"
[[ -e "$XDG_CACHE_HOME/claude-coding-standards/agent-9-nix" ]] || fail "coding standards marker missing"
out=$(standards_input "$cwd/default.nix" ',"agent_id":"agent-9"' | "$standards")
[[ -z "$out" ]] || fail "coding standards repeated for the same agent and language: $out"
out=$(standards_input "$cwd/src/main.rs" ',"agent_id":"agent-9"' | "$standards")
printf '%s\n' "$out" | jq -e '.hookSpecificOutput.additionalContext | test("Coding rules for rust")' >/dev/null ||
  fail "coding standards skipped a second language for the same agent: $out"
out=$(standards_input "$cwd/notes.txt" ',"agent_id":"agent-9"' | "$standards")
[[ -z "$out" ]] || fail "coding standards ran for an unknown extension: $out"
out=$(standards_input "$cwd/flake.nix" ',"agent_id":"../x"' | "$standards")
[[ -z "$out" ]] || fail "coding standards accepted an unsafe agent_id: $out"
out=$(standards_input "$cwd/flake.nix" ',"agent_id":"agent-9"' | "$standards" structure)
printf '%s\n' "$out" | jq -e '.hookSpecificOutput.additionalContext | test("Structure rules for every language") and test("## Rules") and (test("## Detail") | not) and length < 10000' >/dev/null ||
  fail "structure rules missing beside the language page: $out"
out=$(standards_input "$cwd/src/main.rs" ',"agent_id":"agent-9"' | "$standards" structure)
[[ -z "$out" ]] || fail "structure rules repeated for the same agent: $out"
out=$(standards_input "$cwd/notes.txt" ',"agent_id":"agent-10"' | "$standards" structure)
[[ -z "$out" ]] || fail "structure rules given for an unknown extension: $out"
