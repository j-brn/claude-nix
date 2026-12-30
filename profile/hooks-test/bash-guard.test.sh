#!/usr/bin/env bash
# Offline checks for the Bash guard.
# shellcheck source=harness.sh
source "$(dirname -- "${BASH_SOURCE[0]}")/harness.sh" || exit 1

bash_guard=$1/claude-bash-guard

for cmd in 'git commit -m x' 'git push' 'sudo nixos-rebuild switch' 'home-manager switch' 'terraform apply' 'deploy' 'ls && git push' \
  'git -C /x commit -m y' 'git -c a=b commit' 'if true; then git push; fi' 'if git push; then :; fi' 'env FOO=1 git push' $'ls;\tgit push' \
  "host-run --reason 'check the host' 'true'" 'cd /x && host-run id' "CLAUDE_SSH_REASON='commit package x' git commit -m x" \
  "CLAUDE_SSH_REASON='commit package x' git push" 'CLAUDE_SSH_REASON="push the fix" git push' \
  "jail-job start --name train --reason 'train the model' 'python train.py'"; do
  out=$(bash_input "$cmd" | "$bash_guard")
  printf '%s\n' "$out" | jq -e '.hookSpecificOutput.hookEventName == "PreToolUse" and .hookSpecificOutput.permissionDecision == "deny"' >/dev/null ||
    fail "bash guard did not deny '$cmd': $out"
done
for cmd in 'git status' 'echo git commit' 'terraform plan' 'nix build' 'git commit-graph write' 'git -C /x status' 'echo host-run' \
  "FOO='a b' git status" 'jail-job list' 'jail-job logs start' 'jail-job stop train'; do
  out=$(bash_input "$cmd" | "$bash_guard")
  [[ -z "$out" ]] || fail "bash guard denied '$cmd': $out"
done

# A jq that cannot write the reply still has to block the call.
input=$(bash_input 'git push')
status=0
(
  jq() {
    [[ $1 != -n ]] || return 1
    command jq "$@"
  }
  export -f jq
  "$bash_guard" <<<"$input" >"$home/deny.out" 2>"$home/deny.err"
) || status=$?
[[ $status == 2 && ! -s "$home/deny.out" && "$(<"$home/deny.err")" == "Bash guard: "* ]] ||
  fail "a failing jq did not block the call: status $status, $(<"$home/deny.out") $(<"$home/deny.err")"
