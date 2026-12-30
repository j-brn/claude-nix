# Hook: lists a task session's running subagents and background commands in its `agents` file, one `<type> | <description>` each.

input=$(cat)

dir=${CLAUDE_TASK_OUT:-${CLAUDE_TASK_DIR:-}}
[[ -n $dir && -d $dir && -w $dir ]] || exit 0

(
  flock -w "${CLAUDE_AGENTS_LOCK_WAIT:-5}" 9 || exit 0
  old=$(jq -cs '.[0] | if type == "object" and (.agents | type) == "array" then . else {agents: []} end' \
    "$dir/.agents.state") || old='{"agents":[]}'
  new=$(jq -c --argjson old "$old" '
    def entry($id; $type; $description): {
      id: $id,
      type: ($type // "agent" | tostring | gsub("[\r\n]"; "")
        | if test("^[A-Za-z0-9][A-Za-z0-9._:-]{0,31}\\z") then . else "agent" end),
      description: ($description // "" | tostring | gsub("[\r\n]"; " ") | gsub("[^ -~]"; "?") | .[0:90])
    };
    def drop($id): .agents |= map(select(.id != $id));
    . as $in
    | ($in.tool_response | try .status catch null) as $status
    | ($in.hook_event_name == "Stop" and ($in.background_tasks | type == "array" and length > 0)) as $busy_stop
    | $old
    # Another session may only take the list over: a rewrite would renew the age of a list that a crash left behind.
    | if .owner != $in.session_id and ($in.agent_id != null or ($in.hook_event_name != "PreToolUse" and ($busy_stop | not))) then empty
      elif $in.hook_event_name == "SubagentStop" then drop($in.agent_id)
      elif $in.hook_event_name == "StopFailure" or $in.hook_event_name == "Notification" then .agents = []
      elif $in.agent_id != null then .
      elif $in.hook_event_name == "PreToolUse" then
        (if .owner != $in.session_id then {owner: $in.session_id, agents: []} end)
        | drop($in.tool_use_id)
        | .agents += [entry($in.tool_use_id; $in.tool_input.subagent_type; $in.tool_input.description) + {pending: true}]
      elif $in.hook_event_name == "PostToolUse" and $status == "async_launched" then
        .agents |= map(if .id == $in.tool_use_id then .id = $in.tool_response.agentId | del(.pending) end)
      elif $in.hook_event_name == "PostToolUse" or $in.hook_event_name == "PostToolUseFailure" then
        drop($in.tool_use_id)
      elif $busy_stop then
        {owner: $in.session_id,
         agents: [$in.background_tasks[] | select((.type == "subagent" or .type == "shell") and .status == "running")
           | entry(.id; if .type == "shell" then "shell" else .agent_type end; .description)]}
      elif $in.hook_event_name == "Stop" and ($in.background_tasks | type == "array") then .agents = []
      elif $in.hook_event_name == "Stop" or $in.hook_event_name == "UserPromptSubmit" then
        .agents |= map(select(.pending | not))
      elif $in.hook_event_name == "SessionEnd" then null
      end
    | if . != null then .agents |= .[-64:] | select(.owner != null) end
  ' <<<"$input") || exit 0
  [[ -n $new ]] || exit 0

  if [[ $new == null ]]; then
    rm -f -- "$dir/agents" "$dir/.agents.tmp" "$dir/.agents.state" "$dir/.agents.state.tmp"
    exit 0
  fi
  printf '%s\n' "$new" >"$dir/.agents.state.tmp" || exit 0
  mv -f -- "$dir/.agents.state.tmp" "$dir/.agents.state" || exit 0
  jq -r '.agents[] | "\(.type) | \(.description)"' <<<"$new" >"$dir/.agents.tmp" || exit 0
  mv -f -- "$dir/.agents.tmp" "$dir/agents" || exit 0
) 2>/dev/null 9>>"$dir/.agents.lock" || true
