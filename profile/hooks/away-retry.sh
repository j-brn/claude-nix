# Hook: has the launcher loop start an unattended session again when an API error stops it before it has a heartbeat.

input=$(cat)

if [[ -z ${CLAUDE_HANDOFF_LOOP_PID:-} || -n "$(jq -r '.agent_id // empty' <<<"$input")" || (-z ${CLAUDE_AWAY:-} && ${CLAUDE_TASK_ROLE:-} != child) ]]; then
  exit 0
fi

# Only limits and outages, also an overload or a lost connection, pass by themselves; `unknown` is mostly a refused request.
case $(jq -r '.error // empty' <<<"$input") in
  rate_limit | server_error) ;;
  *) exit 0 ;;
esac

session=$(jq -r '.session_id // empty' <<<"$input")
transcript=$(jq -r '.transcript_path // empty' <<<"$input")

# Applies the jq filter $1 to the assistant entries of the main chain; the last line may be incomplete.
main_chain() {
  jq -nR "[inputs | fromjson? | objects | select(.type == \"assistant\" and .isSidechain != true)] | $1" -- "$transcript" 2>/dev/null || true
}

heartbeat='any(.[].message.content[]?; .type == "tool_use" and .name == "CronCreate")'
# A session with a heartbeat goes on by itself, so no hook has to wait for it.
[[ $(main_chain "$heartbeat") != true ]] || exit 0
sleep "${CLAUDE_AWAY_RETRY_WAIT:-900}"

# Read again after the wait, because the transcript lags behind the hook and the session may have recovered.
stalled=$(main_chain "($heartbeat | not) and (.[-1] | . == null or .isApiErrorMessage == true or .message.model == \"<synthetic>\")")
# The hook can outlive its session, and the loop then runs another one that must go on.
current=$(cat -- "$(loop_file session)" 2>/dev/null || true)

if [[ $stalled != true || -z $session || $session != "$current" ]]; then
  exit 0
fi

# noclobber keeps the marker of a handoff that was just claimed.
set -o noclobber
request_restart retry 2>/dev/null || true
