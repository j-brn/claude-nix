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

for name in busy fd-busy probe; do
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
  "{ readlink /proc/$holder/cwd /proc/$fd_holder/fd/3; tr '\\0' ' ' < /proc/$holder/cmdline; } >> '$PWD/probe-log' 2>&1; cat"
echo '* filter=probe' >"$repo/.git/info/attributes"

AGENT_SWEEP_IDLE_HOURS=24 AGENT_SWEEP_CARGO_DAYS=7 AGENT_SWEEP_BRANCHES=refs/heads/main \
  "$agent_sweep" "$code"

[[ -e "$code/busy/target/debug" ]] || fail "worktree with a live cwd was stripped"
[[ -e "$code/fd-busy/target/debug" ]] || fail "worktree with an open fd was stripped"
[[ ! -e "$code/probe/target/debug" ]] || fail "idle worktree was not stripped"
[[ -e probe-log ]] || fail "probe clean filter never ran"

if grep -Fxq -e "$code/busy" -e "$code/fd-busy/target/debug/binary" probe-log ||
  grep -Fq 'sleep 60' probe-log; then
  fail "repo filter read a host process through /proc: $(<probe-log)"
fi
kill "$holder" "$fd_holder"
