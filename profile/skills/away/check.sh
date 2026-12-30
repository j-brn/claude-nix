# Prints what a run without the user needs from this session, one line per item: `ok|todo|warn <item>: <what to do>`.
# The report of the gateway's limits and, in a meta session, the rows of task-status follow.

# Arguments of item: ok, todo or warn, the name of the item, and what to do.
item() {
  printf '%s %s: %s\n' "$1" "$2" "$3"
}

if [[ -n ${CLAUDE_HANDOFF_LOOP_PID:-} ]]; then
  item ok restart 'a handoff restarts this session'
else
  item todo restart 'this session cannot restart itself; start it again as claude in a terminal'
fi

if [[ -z ${SSH_AUTH_SOCK:-} ]]; then
  item todo ssh-keys 'the SSH agent is off; start this session again with CLAUDE_SSH_AGENT=auto'
elif ssh-add -l >/dev/null 2>&1; then
  item ok ssh-keys 'the SSH agent has keys'
else
  item todo ssh-keys 'the SSH agent shows no keys; unlock them, with F7 where it is set up'
fi

# The children of a meta session sign without a prompt in both modes.
case ${CLAUDE_TASK_ROLE:-}:${CLAUDE_SSH_AGENT_MODE:-} in
  *:auto | meta:confirm) item ok signatures 'commits are signed without a prompt' ;;
  *:confirm | *:off) item todo signatures 'a signed commit prompts or fails; start this session again with CLAUDE_SSH_AGENT=auto' ;;
  *) item warn signatures 'CLAUDE_SSH_AGENT_MODE is unset, so a signed commit may prompt' ;;
esac

if [[ -n ${CLAUDE_SSH_FETCH_SOCK:-} ]]; then
  item ok push-approval 'the git relay is on'
else
  item warn push-approval 'the git relay is off, so no push can be approved; CLAUDE_SSH_FETCH=relay at the start turns it on'
fi

if [[ -n ${CLAUDE_HOST_EXEC_SOCK:-} ]]; then
  item ok host-approval 'host-run is on'
else
  item warn host-approval 'host-run is off, so no host command can be approved; CLAUDE_HOST_EXEC=on at the start turns it on'
fi

unplugged=

for supply in "${CLAUDE_AWAY_POWER_SUPPLIES:-/sys/class/power_supply}"/*; do
  if [[ "$(cat -- "$supply/type" 2>/dev/null)" == Mains && "$(cat -- "$supply/online" 2>/dev/null)" == 0 ]]; then
    unplugged=1
  fi
done

if [[ -n $unplugged ]]; then
  item todo power 'the machine runs on battery; plug it in'
else
  item ok power 'no unplugged mains supply'
fi

free=$(timeout 10 df --output=avail -BG -- . /nix/store 2>/dev/null | grep -oE '[0-9]+' | sort -n | head -n 1 || true)

if [[ -z $free ]]; then
  item warn disk 'the free space is unknown'
elif ((free < 20)); then
  item warn disk "only $free GB are free; remove build output that is no longer needed"
else
  item ok disk "$free GB are free"
fi

if timeout 10 docker info >/dev/null 2>&1; then
  item ok docker 'the daemon answers'
else
  item warn docker 'the daemon does not answer; hold the work that needs containers'
fi

# A meta session runs no git in the repositories it reads.
if [[ ${CLAUDE_TASK_ROLE:-} == meta ]] || ! git_dir=$(git rev-parse --absolute-git-dir 2>/dev/null); then
  item ok git 'no repository of this session'
elif [[ -d $git_dir/rebase-merge || -d $git_dir/rebase-apply ]]; then
  item warn git 'a rebase has stopped; finish or abort it'
elif ! changes=$(git --no-optional-locks status --porcelain 2>/dev/null); then
  item warn git 'git status fails'
elif [[ -n $changes ]]; then
  item warn git 'there are uncommitted files; commit them or name them in the handoff'
else
  item ok git 'the working tree is clean'
fi

report=$HOME/.local/state/claude-gateway-report/limits.txt
limits=

if written=$(stat -c %Y -- "$report" 2>/dev/null) && limits=$(cat -- "$report" 2>/dev/null); then
  age=$((EPOCHSECONDS - written))
  level=ok
  ((age <= 900)) || level=warn
  item "$level" limits "the report below is $((age / 60)) minutes old"
else
  item warn limits 'there is no report, so the limits are unknown'
fi

children=

if [[ ${CLAUDE_TASK_ROLE:-} == meta ]]; then
  if children=$(timeout 30 task-status 2>/dev/null); then
    item ok children 'the rows of task-status are below'
  else
    children=
    item warn children 'task-status fails, so the state of the child sessions is unknown'
  fi
fi

[[ -z $limits ]] || printf '\nlimits.txt:\n%s\n' "$limits"
[[ -z $children ]] || printf '\ntask-status:\n%s\n' "$children"
