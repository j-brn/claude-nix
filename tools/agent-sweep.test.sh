#!/usr/bin/env bash
# Checks what the agent-sweep wrapper alone does: its scan sees a live cwd and open fd that a clean filter cannot.
# The user namespace hides those links already, so the cmdline read tests the PID namespace.
# Run in a scratch working directory: the test creates its repositories under it.
set -euo pipefail

agent_sweep=$1

# Unprivileged CI containers deny user namespaces or mounts inside them, so the wrapper cannot run there.
mkdir -p -- "$TMPDIR/probe"
if ! unshare --user --map-root-user --pid --fork --kill-child --mount-proc \
  mount --rbind "$TMPDIR/probe" "$TMPDIR/probe"; then
  if [[ ${CLAUDE_NIX_REQUIRE_USERNS-} == 1 ]]; then
    echo "FAIL: agent-sweep: user namespaces unavailable and CLAUDE_NIX_REQUIRE_USERNS=1" >&2
    exit 1
  fi

  echo "agent-sweep: user namespaces unavailable, skipping the sweep test" >&2
  exit 0
fi

export HOME="$PWD/home" GIT_AUTHOR_NAME=test GIT_AUTHOR_EMAIL=test@example.com
export GIT_COMMITTER_NAME=test GIT_COMMITTER_EMAIL=test@example.com
holder="" fd_holder=""
fail() {
  printf 'FAIL: %s\n' "$*" >&2
  kill "$holder" "$fd_holder" 2>/dev/null || true
  exit 1
}
code="$HOME/Code"
repo="$code/repo"
git init -q -b main "$repo"
echo one >"$repo/README"
git -C "$repo" add README
git -C "$repo" commit -q -m init

for name in busy fd-busy probe job session; do
  git -C "$repo" worktree add -q "$code/$name" -b "$name"
  mkdir -p -- "$code/$name/target/debug/.fingerprint"
  echo x >"$code/$name/target/debug/binary"
done
find "$code" -exec touch -h -d '2 days ago' {} +
(cd "$code/busy" && exec sleep 60) >/dev/null 2>&1 &
holder=$!
(exec 3<"$code/fd-busy/target/debug/binary"; exec sleep 60) >/dev/null 2>&1 &
fd_holder=$!
holders_ready() {
  [[ "$(readlink -f "/proc/$holder/cwd")" == "$code/busy" ]] &&
    [[ "$(readlink -f "/proc/$fd_holder/fd/3")" == "$code/fd-busy/target/debug/binary" ]]
}

for _ in {1..100}; do
  holders_ready && break
  sleep 0.05
done
holders_ready || fail "holders not ready"
git -C "$repo" config filter.probe.clean \
  "{ readlink /proc/$holder/cwd /proc/$fd_holder/fd/3; tr '\\0' ' ' < /proc/$holder/cmdline; cat '$HOME/.local/state/claude-job/1-1/record.json' '$PWD/run/claude-session/claude-jail-1.service'; } >> '$PWD/probe-log' 2>&1; cat"
echo '* filter=probe' >"$repo/.git/info/attributes"

export AGENT_SWEEP_USER_CGROUP="$PWD/cgroup" XDG_RUNTIME_DIR="$PWD/run"
export AGENT_SWEEP_IDLE_HOURS=24 AGENT_SWEEP_CARGO_DAYS=7 AGENT_SWEEP_BRANCHES=refs/heads/main

job() {
  local id=$1 populated=$2 root=$3
  local unit="$AGENT_SWEEP_USER_CGROUP/claude.slice/claude-job-$id.service"
  local dir="$HOME/.local/state/claude-job/$id"
  mkdir -p -- "$unit" "$dir"
  echo "populated $populated" >"$unit/cgroup.events"
  (umask 077 && cat >"$dir/record.json") <<JSON
{"id": "$id", "name": "train", "root": "$root", "dev": 1, "ino": 1, "git": true, "cwd": "$root",
 "cmd": "true", "reason": "a test", "gpu": false, "started": 1}
JSON
}

session() {
  local pid=$1 populated=$2 root=$3
  local unit="$AGENT_SWEEP_USER_CGROUP/claude.slice/claude-jail-$pid.service"
  mkdir -p -- "$unit" "$XDG_RUNTIME_DIR/claude-session"
  echo "populated $populated" >"$unit/cgroup.events"
  (umask 077 && printf %s "$root" >"$XDG_RUNTIME_DIR/claude-session/claude-jail-$pid.service")
}

sweeps_nothing() {
  if "$agent_sweep" "$code" 2>sweep-err; then
    fail "sweep went on $1"
  fi

  grep -Fq "$2" sweep-err || fail "sweep $1 did not say why: $(<sweep-err)"
  [[ -e "$code/probe/target/debug" ]] || fail "sweep $1 stripped a worktree"
}

sweeps_nothing "without the manager's cgroup" "cannot read $AGENT_SWEEP_USER_CGROUP"
job 1-1 1 "$code/job"
job 1-2 0 "$code/probe"
rm -- "$HOME/.local/state/claude-job/1-1/record.json"
sweeps_nothing "beside a job without a record" "the running claude-job-1-1.service"
job 1-1 1 "$code/job"
session 1 1 "$code/session"
session 2 0 "$code/probe"
rm -- "$XDG_RUNTIME_DIR/claude-session/claude-jail-1.service"
sweeps_nothing "beside a session without a record" "the running claude-jail-1.service"
session 1 1 "$code/session"
(unset XDG_RUNTIME_DIR && sweeps_nothing "without a runtime directory" "XDG_RUNTIME_DIR: parameter null")
"$agent_sweep" "$code"

[[ -e "$code/busy/target/debug" ]] || fail "worktree with a live cwd was stripped"
[[ -e "$code/fd-busy/target/debug" ]] || fail "worktree with an open fd was stripped"
[[ -e "$code/job/target/debug" ]] || fail "worktree of a running job was stripped"
[[ -e "$code/session/target/debug" ]] || fail "worktree of an open session was stripped"
[[ ! -e "$code/probe/target/debug" ]] || fail "idle worktree of an ended job and session was not stripped"
[[ -e probe-log ]] || fail "probe clean filter never ran"

if grep -Fxq -e "$code/busy" -e "$code/fd-busy/target/debug/binary" probe-log ||
  grep -Fq 'sleep 60' probe-log; then
  fail "repo filter read a host process through /proc: $(<probe-log)"
fi

if grep -Fq '"train"' probe-log; then
  fail "repo filter read a job's record"
fi

if grep -Fq "$code/session" probe-log; then
  fail "repo filter read a session's record"
fi

# In a user namespace of its own, as in the timer's service, the scan of /proc sees no other process.
unshare --user --map-current-user "$agent_sweep" "$code"
kill -0 "$holder" || fail "the holder ended before the last sweep"
[[ ! -e "$code/busy/target/debug" ]] || fail "the last sweep saw the holder's cwd"
[[ -e "$code/session/target/debug" ]] || fail "worktree of an open session was stripped without the scan of /proc"
kill "$holder" "$fd_holder"
