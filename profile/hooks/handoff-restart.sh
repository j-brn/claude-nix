# Stop hook: claim this session's written handoff and ask its launcher loop to restart claude.

input=$(cat)

loop=${CLAUDE_HANDOFF_LOOP_PID:-}

if [[ -z $loop || -n "$(jq -r '.agent_id // empty' <<<"$input")" ]]; then
  exit 0
fi

session=$(jq -r '.session_id // empty' <<<"$input")
mode=$(jq -r '.permission_mode // empty' <<<"$input")
transcript=$(jq -r '.transcript_path // empty' <<<"$input")
if [[ ! $session =~ ^[A-Za-z0-9-]+$ ]]; then
  exit 0
fi

handoffs=$(handoffs_dir)
pending=

# Found by the session id alone, because `.cwd` follows a `cd` and need not be the directory in the name.
for file in "$handoffs/pending/"*"--$session.md"; do
  if [[ -f $file && ! -L $file && (-z $pending || $file -nt $pending) ]]; then
    pending=$file
  fi
done

if [[ -z $pending ]]; then
  exit 0
fi

mkdir -p -- "$handoffs/consumed" "$handoffs/state"
consumed=$handoffs/consumed/$(basename -- "$pending")
mv -- "$pending" "$consumed"
# The transcript is the only record of a /model switch; the Stop hook input has no model.
model=$(tac -- "$transcript" 2>/dev/null |
  jq -nRr 'first(inputs | fromjson? | select(.type == "assistant" and .isSidechain != true)
    | .message.model | strings | select(startswith("claude-")))' 2>/dev/null || true)
default=${ANTHROPIC_MODEL:-}
if [[ $model == "${default%\[1m\]}" ]]; then
  model=
elif [[ -n $model && $default == *'[1m]' && $model != *haiku* ]]; then
  model+='[1m]'
fi
# The marker carries the permission mode, so the restart does not wait for a plan approval in the
# plan-mode default, and the model unless it is the default.
printf '%s\n%s\n%s\n' "$consumed" "$mode" "$model" >"$handoffs/state/restart-${INVOCATION_ID:-$loop}"
kill -TERM "$loop"
