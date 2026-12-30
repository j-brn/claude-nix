#!/usr/bin/env bash
# Offline checks for check.sh against fake tools, power supplies and a fake limits report.
# Takes the raw script, since writeShellApplication's PATH would shadow the fakes.
set -euo pipefail

check=$1
root=$(mktemp -d)
trap 'rm -rf -- "$root"' EXIT
export HOME=$root/home CLAUDE_AWAY_POWER_SUPPLIES=$root/power PATH=$root/bin:$PATH
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_SYSTEM=/dev/null
unset CLAUDE_HANDOFF_LOOP_PID CLAUDE_HOST_EXEC_SOCK CLAUDE_SSH_AGENT_MODE CLAUDE_SSH_FETCH_SOCK CLAUDE_TASK_ROLE SSH_AUTH_SOCK
report=$HOME/.local/state/claude-gateway-report/limits.txt
mkdir -p -- "$root/bin" "$root/power/AC" "$root/power/BAT0" "$root/repo" "${report%/*}"
cd -- "$root/repo"

fail() {
  printf 'FAIL: %s\n' "$*" >&2
  exit 1
}

# Arguments of fake: the name of the tool, its exit status and its output.
fake() {
  printf '#!%s\nprintf "%%s\\n" %q\nexit %s\n' "$BASH" "$3" "$2" >"$root/bin/$1"
  chmod +x -- "$root/bin/$1"
}

# Runs the check with the assignments given and leaves its output in `out`.
run() {
  out=$(env "$@" bash -euo pipefail "$check" 2>&1) || fail "the check failed: $out"
}

# Whether a line of the output starts with the text.
has() {
  [[ $'\n'$out == *$'\n'"$1"* ]] || fail "no line starts with '$1' in: $out"
}

lacks() {
  [[ $out != *"$1"* ]] || fail "'$1' is in: $out"
}

fake ssh-add 2 'cannot connect'
fake docker 1 'cannot connect'
fake df 1 ''
run
for line in 'todo restart:' 'todo ssh-keys: the SSH agent is off' 'warn signatures:' 'warn push-approval:' 'warn host-approval:' \
  'ok power:' 'warn disk: the free space is unknown' 'warn docker:' 'ok git: no repository' 'warn limits: there is no report'; do
  has "$line"
done
lacks children
[[ $(wc -l <<<"$out") == 10 ]] || fail "not one line per item: $out"

git init -q
fake ssh-add 0 '256 SHA256:fingerprint key-comment (ED25519)'
fake docker 0 'Server: fake'
fake df 0 $'Avail\n 300G\n  20G'
echo Mains >"$root/power/AC/type"
echo 1 >"$root/power/AC/online"
echo Battery >"$root/power/BAT0/type"
echo 'account at 5 %' >"$report"
all=(CLAUDE_HANDOFF_LOOP_PID=1 SSH_AUTH_SOCK=/agent CLAUDE_SSH_AGENT_MODE=auto CLAUDE_SSH_FETCH_SOCK=/relay CLAUDE_HOST_EXEC_SOCK=/host)
run "${all[@]}"
[[ $(grep -c '^ok ' <<<"$out") == 10 ]] || fail "not everything is ok: $out"
has 'ok disk: 20 GB'
has 'account at 5 %'
lacks fingerprint

fake ssh-add 1 'The agent has no identities.'
fake df 0 $'Avail\n 300G\n  19G'
echo 0 >"$root/power/AC/online"
touch -d '-20 minutes' -- "$report"
touch new-file
run "${all[@]}" CLAUDE_SSH_AGENT_MODE=confirm
for line in 'todo ssh-keys: the SSH agent shows no keys' 'todo signatures:' 'todo power:' 'warn disk: only 19 GB' \
  'warn git: there are uncommitted files' 'warn limits: the report below is 20 minutes old' 'account at 5 %'; do
  has "$line"
done
run "${all[@]}" CLAUDE_SSH_AGENT_MODE=off
has 'todo signatures:'

mkdir .git/rebase-merge
run "${all[@]}"
has 'warn git: a rebase has stopped'

fake task-status 0 'example running build working 1/2 30'
run "${all[@]}" CLAUDE_TASK_ROLE=meta CLAUDE_SSH_AGENT_MODE=confirm
for line in 'ok signatures:' 'ok git: no repository' 'ok children:' 'example running build'; do
  has "$line"
done
fake task-status 1 'broken'
run "${all[@]}" CLAUDE_TASK_ROLE=meta
has 'warn children:'
lacks broken
