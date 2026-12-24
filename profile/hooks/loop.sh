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

# Non-interactive runs (IDE, SDK, pipes, -p) must not be restarted.
if [[ ! -t 0 || ! -t 1 ]]; then
  exec "$real" --append-system-prompt-file "$prompt" "${task_args[@]}" "$@"
fi

for arg in "$@"; do
  case $arg in
    -p | --print) exec "$real" --append-system-prompt-file "$prompt" "${task_args[@]}" "$@" ;;
  esac
done

handoffs=$(handoffs_dir)
# INVOCATION_ID is per jail unit; $$ repeats across PID namespaces.
marker=$handoffs/state/restart-${INVOCATION_ID:-$$}
export CLAUDE_HANDOFF_LOOP_PID=$$

child=
hup=
trap '[[ -n $child ]] && kill -TERM "$child" 2>/dev/null || true' TERM
# setsid --ctty makes the loop the session leader, and as the jail's PID 1 the
# kernel drops a hangup it does not catch, so it passes it on to claude.
trap 'hup=1; [[ -n $child ]] && kill -HUP "$child" 2>/dev/null || true' HUP

while :; do
  rm -f -- "$marker"
  [[ -z $hup ]] || exit 129
  # Backgrounded so the TERM trap can run while claude is alive; <&0 keeps the
  # terminal as stdin, which & would otherwise replace.
  "$real" --append-system-prompt-file "$prompt" "${task_args[@]}" "$@" <&0 &
  child=$!
  [[ -z $hup ]] || kill -HUP "$child" 2>/dev/null || true
  status=0
  wait "$child" || status=$?

  while kill -0 "$child" 2>/dev/null; do
    wait "$child" || status=$?
  done
  child=

  if [[ -n $hup || ! -r $marker ]]; then
    rm -f -- "$marker"
    exit "$status"
  fi
  file=$(sed -n 1p -- "$marker")
  [[ $file == "$handoffs/consumed/"* && ${file#"$handoffs/consumed/"} != */* ]] || file=
  mode=$(sed -n 2p -- "$marker")
  model=$(sed -n 3p -- "$marker")
  rm -f -- "$marker"
  stty sane 2>/dev/null || true
  printf 'handoff written, restarting claude in %s\n' "$PWD"
  export CLAUDE_HANDOFF_FILE=$file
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
