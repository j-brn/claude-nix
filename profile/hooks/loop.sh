# Claude Code launcher: runs claude and restarts it from a written handoff.

real=${CLAUDE_HANDOFF_CLAUDE:?path to the claude binary}

case ${CLAUDE_TASK_ROLE:-} in
  '') prompt=${CLAUDE_ORCHESTRATOR_PROMPT:?path to the main-session instructions} ;;
  meta) prompt=${CLAUDE_META_PROMPT:?path to the meta orchestrator instructions} ;;
  child) prompt=${CLAUDE_CHILD_PROMPT:?path to the child session instructions} ;;
  *)
    printf 'claude-handoff-loop: unknown CLAUDE_TASK_ROLE %s\n' "$CLAUDE_TASK_ROLE" >&2
    exit 2
    ;;
esac

# The C locale keeps the bracket ranges ASCII-only.
projects_valid() {
  local LC_ALL=C

  [[ $1 =~ ^(/[A-Za-z0-9._-]+)+$ && $1/ != */./* && $1/ != */../* ]]
}

if [[ -n ${CLAUDE_TASK_PROJECTS:-} ]] && ! projects_valid "$CLAUDE_TASK_PROJECTS"; then
  printf 'claude-handoff-loop: CLAUDE_TASK_PROJECTS must be an absolute path of non-empty [A-Za-z0-9._-] components, none of them . or ..\n' >&2
  exit 2
fi

task_args=()
IFS=: read -r -a dirs <<<"${CLAUDE_TASK_ADD_DIRS:-}"

for dir in "${dirs[@]}"; do
  # --add-dir is variadic; the = form keeps a following prompt from being taken as a directory.
  [[ -z $dir ]] || task_args+=("--add-dir=$dir")
done
[[ -z ${CLAUDE_TASK_PROJECTS:-} ]] || task_args+=("--allowedTools=Read(/$CLAUDE_TASK_PROJECTS/**)")

# Nobody may be there to answer a permission dialog of a child or an away session, so it is refused instead.
set_args() {
  args=(--append-system-prompt-file "$prompt" "${task_args[@]}")

  if [[ ${CLAUDE_TASK_ROLE:-} == child || -n ${CLAUDE_AWAY:-} ]]; then
    args+=(--settings '{"permissions":{"denyInsteadOfPrompting":true}}')
  fi
}

# Only a handoff turns the away state on, and the retry hook of a nested run must not signal the outer loop.
unset CLAUDE_AWAY CLAUDE_HANDOFF_LOOP_PID
set_args

# Non-interactive runs (IDE, SDK, pipes, -p) must not be restarted.
if [[ ! -t 0 || ! -t 1 ]]; then
  exec "$real" "${args[@]}" "$@"
fi

for arg in "$@"; do
  case $arg in
    -p | --print) exec "$real" "${args[@]}" "$@" ;;
  esac
done

handoffs=$(handoffs_dir)
export CLAUDE_HANDOFF_LOOP_PID=$$
marker=$(loop_file restart)
current=$(loop_file session)

child=
hup=
trap '[[ -n $child ]] && kill -TERM "$child" 2>/dev/null || true' TERM
# setsid --ctty makes the loop the session leader, and as the jail's PID 1 the
# kernel drops a hangup it does not catch, so it passes it on to claude.
trap 'hup=1; [[ -n $child ]] && kill -HUP "$child" 2>/dev/null || true' HUP

while :; do
  rm -f -- "$marker" "$current"
  [[ -z $hup ]] || exit 129
  # Backgrounded so the TERM trap can run while claude is alive; <&0 keeps the
  # terminal as stdin, which & would otherwise replace.
  "$real" "${args[@]}" "$@" <&0 &
  child=$!
  [[ -z $hup ]] || kill -HUP "$child" 2>/dev/null || true
  status=0
  wait "$child" || status=$?

  while kill -0 "$child" 2>/dev/null; do
    wait "$child" || status=$?
  done
  child=

  if [[ -n $hup || ! -r $marker ]]; then
    rm -f -- "$marker" "$current"
    exit "$status"
  fi
  stty sane 2>/dev/null || true
  file=$(sed -n 1p -- "$marker")

  if [[ $file == retry ]]; then
    printf 'API error before the heartbeat, restarting claude in %s\n' "$PWD"
    # The failed session marked the handoff as announced.
    rm -f -- "$handoffs/state/resumed-$(basename -- "${CLAUDE_HANDOFF_FILE:-}")"
    continue
  fi
  [[ $file == "$handoffs/consumed/"* && ${file#"$handoffs/consumed/"} != */* ]] || file=
  mode=$(sed -n 2p -- "$marker")
  model=$(sed -n 3p -- "$marker")
  rm -f -- "$marker"
  export CLAUDE_HANDOFF_FILE=$file
  away=$(grep -i -m 1 -E '^Away:[[:space:]]*(until[[:space:]]+[0-9]{4}-[0-9]{2}-[0-9]{2}|off\.?[[:space:]]*$)' -- "$file" 2>/dev/null || true)

  case ${away,,} in
    '') ;;
    *until*) export CLAUDE_AWAY=1 ;;
    *) unset CLAUDE_AWAY ;;
  esac
  printf 'handoff written, restarting claude in %s%s\n' "$PWD" "${CLAUDE_AWAY:+, away}"
  set_args
  goal=$(grep -m 1 '^Goal: ' -- "$file" 2>/dev/null | cut -c 7- || true)
  name=$(sed -n '/^Session name: /{s///;p;q;}' -- "$file" 2>/dev/null || true)
  [[ -n $name ]] || name=$goal
  [[ -n $name ]] || name=$(sed -E -n '/^#{1,6}[[:space:]]/{s/^#{1,6}[[:space:]]*//;p;q;}' -- "$file" 2>/dev/null || true)
  [[ -n $name ]] || name="Work in $(basename -- "$PWD")"

  if [[ -n $goal ]]; then
    set -- --name "$name" "/goal $goal"
  elif [[ -n $file ]]; then
    set -- --name "$name" "Read the handoff at $file and continue the work it describes."
  else
    set -- --name "$name" 'Continue the work described in the handoff.'
  fi

  if [[ $model =~ ^[A-Za-z0-9._-]+(\[1m\])?$ ]]; then
    set -- --model "$model" "$@"
  fi

  # The hook calls the ordinary mode "default"; the command line calls it "manual".
  # Without the mode the restart would stop at a plan approval.
  case $mode in
    default) set -- --permission-mode manual "$@" ;;
    acceptEdits | auto | bypassPermissions | dontAsk) set -- --permission-mode "$mode" "$@" ;;
  esac
done
