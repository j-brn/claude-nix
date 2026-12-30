# shellcheck shell=bash
# Environment, fixtures and assertions shared by the hook tests.
# shellcheck disable=SC2034 # the test files that source this read the variables
set -euo pipefail

# The callers' `|| exit` turns errexit off while this file is sourced.
home=$(mktemp -d) || exit 1
tmproot=$(mktemp -d /tmp/hooks-test.XXXXXX) || exit 1
trap 'rm -rf -- "$home" "$tmproot"' EXIT
export HOME=$home
export CLAUDE_HANDOFF_THRESHOLD_TOKENS=400000
export CLAUDE_HANDOFF_RENUDGE_TOKENS=100000
unset CLAUDE_HANDOFF_LOOP_PID CLAUDE_HANDOFF_FILE CLAUDE_MAIN_EDITS INVOCATION_ID ANTHROPIC_MODEL
unset CLAUDE_PROJECT_DIR CLAUDE_CONFIG_DIR CLAUDE_HANDOFF_DIR CLAUDE_TASK_ROLE CLAUDE_TASK_ADD_DIRS CLAUDE_TASK_PROJECTS CLAUDE_SSH_FETCH_SOCK CLAUDE_AWAY CLAUDE_AWAY_RETRY_WAIT

transcript=$home/transcript.jsonl
cwd=/home/user/Code/example
session=11111111-2222-3333-4444-555555555555
handoffs=$home/.claude/handoffs
pending=$handoffs/pending
consumed=$handoffs/consumed/-home-user-Code-example--$session.md
task_handoffs="$home/task out/handoffs"

assistant() {
  printf '{"type":"assistant","isSidechain":%s,"message":{%s"usage":{"input_tokens":%s,"cache_creation_input_tokens":%s,"cache_read_input_tokens":%s,"output_tokens":10}}}\n' \
    "${5:-false}" "${4:+\"model\":\"$4\",}" "$1" "$2" "$3"
}

hook_input() {
  printf '{"session_id":"%s","transcript_path":"%s","cwd":"%s","hook_event_name":"%s","permission_mode":"%s"%s}' \
    "$session" "$transcript" "$cwd" "$1" "$2" "${3:-}"
}

fail() {
  printf 'FAIL: %s\n' "$*" >&2
  exit 1
}

bash_input() {
  jq -nc --arg cmd "$1" '{hook_event_name: "PreToolUse", tool_name: "Bash", tool_input: {command: $cmd}}'
}
