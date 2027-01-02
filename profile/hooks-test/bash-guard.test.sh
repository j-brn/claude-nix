#!/usr/bin/env bash
# Offline checks for the Bash guard.
# shellcheck source=harness.sh
source "$(dirname -- "${BASH_SOURCE[0]}")/harness.sh" || exit 1

bash_guard=$1/claude-bash-guard

for cmd in 'git commit -m x' 'git push' 'sudo nixos-rebuild switch' 'home-manager switch' 'terraform apply' 'deploy' 'ls && git push' \
  'git -C /x commit -m y' 'git -c a=b commit' 'if true; then git push; fi' 'if git push; then :; fi' 'env FOO=1 git push' $'ls;\tgit push' \
  "host-run --reason 'check the host' 'true'" 'cd /x && host-run id' "CLAUDE_SSH_REASON='commit package x' git commit -m x" \
  "CLAUDE_SSH_REASON='commit package x' git push" 'CLAUDE_SSH_REASON="push the fix" git push' \
  "jail-job start --name train --reason 'train the model' 'python train.py'" \
  'claude-github' "claude-github grant attended 60 'merge o/r#3 squash'" 'claude-github revoke' 'claude-github revoke;' 'cat calls | claude-github' \
  'claude-github<calls' 'CLAUDE_GITHUB_MCP_SOCK=/x claude-github >out' \
  'gh pr create --fill' 'gh pr merge 3' 'gh -R o/r pr close 3' 'gh pr -R o/r comment 3 -b x' 'gh pr --repo=o/r review --approve' 'gh pr update-branch' \
  'gh issue new -t x' 'url=$(gh issue create -t x)' 'gh issue comment 3 -b x && echo done' 'gh issue artifact create 3 f' 'gh discussion comment 3 -b x' \
  'gh run rerun 7' 'gh run cancel 7;' 'gh workflow run ci.yml' 'gh cache delete --all' 'gh label clone o/r' 'gh release create v1' \
  'gh repo sync o/r' 'gh repo deploy-key add k' 'gh secret set A' 'gh variable remove A' 'gh gist create f' 'gh project item-add 1' \
  'cd /x && gh pr edit 3' 'GH_REPO=o/r gh pr close 3' $'gh pr \\\n  create --fill' \
  'gh api -X POST repos/o/r/issues' 'gh api repos/o/r/issues -f title=x' 'gh api repos/o/r/issues -ftitle=x' 'gh api repos/o/r -F a=1' \
  'gh api --method=PATCH repos/o/r' 'gh api repos/o/r/issues --input -' 'gh api -iXDELETE repos/o/r/labels/x' 'gh api repos/o/r --raw-field a=b' \
  "gh api graphql -f query='mutation { x }'" "gh api graphql -f query='{ viewer { login } }'" "gh api repos/o/r --jq '.a | .b' -X PUT" $'gh api repos/o/r \\\n  -X DELETE'; do
  out=$(bash_input "$cmd" | "$bash_guard")
  printf '%s\n' "$out" | jq -e '.hookSpecificOutput.hookEventName == "PreToolUse" and .hookSpecificOutput.permissionDecision == "deny"' >/dev/null ||
    fail "bash guard did not deny '$cmd': $out"
done
for cmd in 'git status' 'echo git commit' 'terraform plan' 'nix build' 'git commit-graph write' 'git -C /x status' 'echo host-run' \
  "FOO='a b' git status" 'jail-job list' 'jail-job logs start' 'jail-job stop train' \
  'echo claude-github' 'git log --grep claude-github' \
  'gh pr list' 'gh pr view 3 --comments' 'gh pr view create' 'gh pr diff 3' 'gh -R o/r pr checks 3' 'gh pr checkout 3' 'gh issue list -S "is:open close"' 'gh issue view 3' \
  'gh search issues create' 'gh run list' 'gh run view 7 --log-failed' 'gh run watch 7' 'gh run download 7' 'gh workflow view ci.yml' 'gh release view' \
  'gh repo view o/r' 'gh repo clone o/r' 'gh auth status' 'echo gh pr create' 'gh api repos/o/r' "gh api 'repos/o/r/issues?state=all' --paginate --jq '.[].title'" \
  'gh api repos/o/r/pulls -q .[0].url | cut -f1' 'gh api repos/o/r > f; grep -f f g' 'gh api -H "X-A: b -f" repos/o/r' 'gh api -i repos/o/r'; do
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
