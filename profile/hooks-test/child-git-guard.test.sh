#!/usr/bin/env bash
# Offline checks for the child git guard.
# shellcheck source=harness.sh
source "$(dirname -- "${BASH_SOURCE[0]}")/harness.sh" || exit 1

git_guard=$1/claude-child-git-guard

# shellcheck disable=SC2016 # the hook gets the commands unexpanded
for cmd in 'git stash' 'git gc' 'git prune' 'git worktree prune' 'git stash list' 'git stash push -m "a b"' 'git gc --auto' \
  'git -C /x stash' 'git -C "/x y" gc' 'git -c a=b prune' 'git -c "a=b c" stash' 'git --git-dir=/x/.git worktree prune' \
  'git --git-dir /x/.git stash' 'git --no-pager -C /x worktree  prune -v' 'cd /x && git stash' 'cd "/x" && git gc' \
  $'git status\ngit prune' 'git status;git stash;ls' '(git stash)' 'git stash|cat' 'git gc 2>/dev/null' 'git stash>/dev/null' \
  "FOO='a b' git stash" 'if true; then git gc; fi' 'git commit -m "x" && git stash' \
  $'git commit -F - <<\'EOF\'\ndon\'t\nEOF\ngit stash' $'# don\'t lose work\ngit stash\necho \'ok\'' \
  "echo it\\'s && git stash && echo 'x'" $'echo "a \\\nb" && git stash && echo "x"' $'git \\\n  stash' 'git -C /a\ b stash' \
  'x="$(git stash list)"' 'echo "$(git gc 2>&1)"' 'if git stash; then :; fi' 'if false; then :; else git gc; fi' 'echo a#b; git prune' \
  'git -C "$(git rev-parse --show-toplevel)" stash' 'git -C "$(dirname "$x")" stash' 'git --git-dir="$(git rev-parse --git-dir)" gc' \
  $'echo $\'it\\\'s\' && git stash && echo \'x\''; do
  for agent in '' a1; do
    out=$(bash_input "$cmd" | jq -c --arg agent "$agent" 'if $agent == "" then . else .agent_id = $agent end' | CLAUDE_TASK_ROLE=child "$git_guard")
    jq -e '.hookSpecificOutput.hookEventName == "PreToolUse" and .hookSpecificOutput.permissionDecision == "deny"' <<<"$out" >/dev/null ||
      fail "child git guard did not deny '$cmd' of agent '$agent': $out"
  done
done

# A here-string, since the hook ends without reading its input and jq would fail on the closed pipe.
for role in '' meta; do
  out=$(CLAUDE_TASK_ROLE=$role "$git_guard" <<<"$(bash_input 'git stash')")
  [[ -z "$out" ]] || fail "child git guard denied with the role '$role': $out"
done

for cmd in 'git status' 'git worktree remove /x' 'git worktree list' 'git remote prune origin' 'git fetch --prune' 'git stash-foo' \
  'git -C stash status' 'git log --grep stash' 'echo git stash' 'echo "a; git stash"' 'git commit -m "git stash"' \
  "git commit -m 'deny (git gc)'" $'git commit -m "guard\n\ngit stash is \\"shared\\"\ngit prune too"' 'git add stash' '# git stash' \
  $'git commit -F - <<\'EOF\'\nfix: x\n\ngit stash is shared\nEOF' \
  $'git commit -m "$(cat <<\'EOF\'\nfix: x\n\ngit stash is \"shared\"\nEOF\n)"' 'echo a \; git stash' $'ls # a; git stash\nls'; do
  out=$(bash_input "$cmd" | CLAUDE_TASK_ROLE=child "$git_guard")
  [[ -z "$out" ]] || fail "child git guard denied '$cmd': $out"
done
