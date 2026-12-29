# PreToolUse hook on the edit tools: send every code change of the main session through a delegation.

input=$(cat)

if [[ -n "$(jq -r '.agent_id // empty' <<<"$input")" ]]; then
  exit 0
fi

session=$(jq -r '.session_id // empty' <<<"$input")
directory=$(handoff_directory "$input")
own=$(handoffs_dir)/pending/$(handoff_name "$directory" "$session")

if [[ -n $session ]] && jq -e --arg own "$own" \
  '.tool_name == "Write" and (.permission_mode // "plan") != "plan" and .tool_input.file_path == $own' <<<"$input" >/dev/null; then
  jq -n --arg reason "Delegate guard: this session's own handoff file." \
    '{hookSpecificOutput: {hookEventName: "PreToolUse", permissionDecision: "allow", permissionDecisionReason: $reason}}'
  exit 0
fi

if [[ ${CLAUDE_MAIN_EDITS:-} = allow ]]; then
  exit 0
fi

path=$(jq -r '.tool_input.file_path // .tool_input.notebook_path // empty' <<<"$input")
if [[ -z $path ]]; then
  exit 0
fi

case "$path" in
  *.md | */.claude/* | */.codex/*) exit 0 ;;
esac

reason="Delegate guard: the main session does not edit code, configuration or tests itself. Delegate this change to the drone, editor or engineer agent, or to the illustrator agent for a logo, icon or illustration, with the spec, the path ${path} and the checks it must run, then read the diff and verify the result yourself. Plan files, handoffs and markdown are the only files you may write. The user can lift this for a session by setting CLAUDE_MAIN_EDITS=allow."

deny "$reason"
