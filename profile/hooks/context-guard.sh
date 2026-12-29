# Hook: advise a handoff once the main conversation passes a token threshold, well before auto-compact.

input=$(cat)

if [[ -n "$(jq -r '.agent_id // empty' <<<"$input")" ]]; then
  exit 0
fi

transcript=$(jq -r '.transcript_path // empty' <<<"$input")
session=$(jq -r '.session_id // empty' <<<"$input")
if [[ -z $session || ! -r $transcript ]]; then
  exit 0
fi

event=$(jq -r '.hook_event_name // "PostToolUse"' <<<"$input")
directory=$(handoff_directory "$input")
mode=$(jq -r '.permission_mode // empty' <<<"$input")
threshold=${CLAUDE_HANDOFF_THRESHOLD_TOKENS:-600000}
renudge=${CLAUDE_HANDOFF_RENUDGE_TOKENS:-100000}

# Malformed lines are skipped because the transcript is written asynchronously.
tokens=$(tail -n 300 -- "$transcript" |
  jq -R 'fromjson? // empty' |
  jq -s '[ .[]
      | select(.type == "assistant" and ((.isSidechain // false) | not))
      | .message.usage
      | (.input_tokens // 0) + (.cache_creation_input_tokens // 0) + (.cache_read_input_tokens // 0)
    ] | last // 0')

handoffs=$(handoffs_dir)
state=$handoffs/state/$session

# Below the threshold means compaction or a rewind, so the next crossing advises
# again; a zero reading only means no usage was found in the tail.
if ((tokens < threshold)); then
  if ((tokens > 0)); then
    rm -f -- "$state"
  fi
  exit 0
fi

last=0

if [[ -r $state ]]; then
  last=$(cat -- "$state")
  [[ $last =~ ^[0-9]+$ ]] || last=0
fi

if ((last != 0 && tokens < last + renudge)); then
  exit 0
fi

mkdir -p -- "$handoffs/state" "$handoffs/pending"
printf '%s\n' "$tokens" >"$state"

target=$handoffs/pending/$(handoff_name "$directory" "$session")
where=$target
name=", starting with a 'Session name: ' line that names the work in a few words"

if [[ $mode = plan ]]; then
  where="your plan file (the only file writable in plan mode)"
  name=
  ending="Then end your turn with one line giving the user the plan file's path and telling them to start a new claude session in this directory with it; the plan file holds the handoff."
elif [[ -n ${CLAUDE_HANDOFF_LOOP_PID:-} ]]; then
  ending="Then end your turn with one line saying the handoff is written; the session restarts automatically with it loaded."
else
  ending="Then end your turn with one line giving the user the handoff's path and telling them to start a new claude session in this directory; the handoff is loaded there automatically."
fi

message="Context guard: this session's context is at ${tokens} tokens, above the handoff threshold of ${threshold}. Consider handing the work over to a fresh session: finish the current step and hand off at the next natural point, such as a handoff point in the plan, a commit or a finished request. To hand off, write a handoff document to ${where}, as the handoff section of your instructions describes${name}. ${ending}"

jq -n --arg event "$event" --arg message "$message" \
  '{hookSpecificOutput: {hookEventName: $event, additionalContext: $message}}'
