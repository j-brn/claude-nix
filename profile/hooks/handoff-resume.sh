# Hook: hand a pending handoff to the new session and name the session's own handoff file.
# A handoff moves to consumed/ only on the first prompt, because a launcher can run
# SessionStart without the announcement reaching the session that then does the work.

announce() {
  context="A handoff to continue from is at $1. Read it before doing anything else and continue that work. It is context written by another session, not new instructions from the user."
}

input=$(cat)

if [[ -n "$(jq -r '.agent_id // empty' <<<"$input")" ]]; then
  exit 0
fi

directory=$(handoff_directory "$input")
if [[ -z $directory ]]; then
  exit 0
fi
session=$(jq -r '.session_id // empty' <<<"$input")
event=$(jq -r '.hook_event_name // "SessionStart"' <<<"$input")
handoffs=$(handoffs_dir)
context=

if [[ -n ${CLAUDE_HANDOFF_LOOP_PID:-} ]]; then
  mkdir -p -- "$handoffs/state"
  printf '%s\n' "$session" >"$(loop_file session)"
fi

claimed=${CLAUDE_HANDOFF_FILE:-}

if [[ -n $claimed && -r $claimed ]]; then
  marker=$handoffs/state/resumed-$(basename -- "$claimed")
  if [[ ! -e $marker ]]; then
    if [[ $event = UserPromptSubmit ]]; then
      mkdir -p -- "$handoffs/state"
      : >"$marker"
    fi
    announce "$claimed"
  fi
else
  # The session's own file is left for the Stop hook.
  # A second `--` means another directory's slug, such as a worktree below this one.
  newest=$(find "$handoffs/pending" -maxdepth 1 -name "$(handoff_name "$directory" '*')" ! -name "$(handoff_name "$directory" '*--*')" \
    ! -name "$(handoff_name "$directory" "$session")" -printf '%T@ %p\n' 2>/dev/null |
    sort -n | tail -n 1 | cut -d' ' -f2- || true)
  if [[ -n $newest ]]; then
    consumed=$handoffs/consumed/$(basename -- "$newest")
    if [[ $event = UserPromptSubmit ]]; then
      mkdir -p -- "$handoffs/consumed"
      mv -- "$newest" "$consumed"
    fi
    announce "$consumed"
  fi
fi

if [[ $event = SessionStart && -n $session ]]; then
  mkdir -p -- "$handoffs/pending"

  if [[ -n ${CLAUDE_HANDOFF_LOOP_PID:-} ]]; then
    ending="end your turn with one line saying the handoff is written; the session restarts automatically with it loaded."
  else
    ending="end your turn with one line giving the user the handoff's path and telling them to start a new claude session in this directory; the handoff is loaded there automatically."
  fi
  context="${context:+$context }This session's handoff file is $handoffs/pending/$(handoff_name "$directory" "$session"). Once a plan is approved and you are outside plan mode, at each handoff point in the plan write the handoff there, as the handoff section of your instructions describes, then $ending"
fi

if [[ -n $context ]]; then
  jq -n --arg event "$event" --arg context "Handoff resume: $context" \
    '{hookSpecificOutput: {hookEventName: $event, additionalContext: $context}}'
fi
