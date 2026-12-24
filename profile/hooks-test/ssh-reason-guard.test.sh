#!/usr/bin/env bash
# Offline checks for the SSH reason guard.
# shellcheck source=harness.sh
source "$(dirname -- "${BASH_SOURCE[0]}")/harness.sh" || exit 1

reason_guard=$1/claude-ssh-reason-guard

# shellcheck disable=SC2016 # the literal expansions are the cases under test
for cmd in 'git fetch' 'git -C /x pull' 'ls && git push' 'git commit -m x' 'git merge topic' 'git remote update' \
  'nix flake update' 'nix flake lock' "FOO='a b' git fetch" 'CLAUDE_SSH_REASON= git fetch' 'CLAUDE_SSH_REASON=x git fetch' \
  'CLAUDE_SSH_REASON="$r" git fetch' "CLAUDE_SSH_REASON='push WC-2' git push" \
  "CLAUDE_SSH_REASON='commit package x' git add -A && git commit -m x" \
  "CLAUDE_SSH_REASON='fetch the flake input' true; git fetch" 'git fetch origin && git fetch file:///x HEAD' \
  'git -C "${d}" fetch' 'git -C "$(pwd)" push' 'git -C ${d} fetch' "CLAUDE_SSH_REASON='a;' git push" "FOO='a;b' git push" \
  '(git fetch)' '{ git fetch; }' 'x=$(git fetch)' 'git push origin main #file://x' 'git commit -m see-file://x' \
  'if git fetch; then echo ok; fi' 'if true; then :; else git fetch; fi' 'git push>/tmp/log'; do
  out=$(bash_input "$cmd" | "$reason_guard")
  printf '%s\n' "$out" | jq -e '.hookSpecificOutput.hookEventName == "PreToolUse" and .hookSpecificOutput.permissionDecision == "deny"' >/dev/null ||
    fail "ssh reason guard did not deny '$cmd': $out"
done
# shellcheck disable=SC2016 # the literal $pkg is a case under test
for cmd in "CLAUDE_SSH_REASON='fetch the flake input' git fetch" "export CLAUDE_SSH_REASON='push the reviewed fix'; git push" \
  "env CLAUDE_SSH_REASON='clone the scratch copy' git clone u" 'git status' 'echo git fetch' 'nix build' 'git commit-graph write' \
  'git merge-base --is-ancestor a b' 'git submodule update' "git add -A && CLAUDE_SSH_REASON='commit package x' git commit -m x" \
  "CLAUDE_SSH_REASON='fetch deps' git fetch" 'CLAUDE_SSH_REASON=fetch-deps git fetch' \
  'CLAUDE_SSH_REASON="commit package $pkg" git commit' 'git fetch file:///x HEAD' 'git ls-remote --symref file:///x HEAD' \
  "CLAUDE_SSH_REASON='commit package x' git commit -m \"a; git push now\"" 'echo "done; git push later"' \
  "CLAUDE_SSH_REASON='fetch (all) the inputs' git fetch"; do
  out=$(bash_input "$cmd" | "$reason_guard")
  [[ -z "$out" ]] || fail "ssh reason guard denied '$cmd': $out"
done
for cmd in 'git commit -m x' 'git push'; do
  out=$(bash_input "$cmd" | jq -c '.agent_id = "a1"' | "$reason_guard")
  [[ -z "$out" ]] || fail "ssh reason guard denied '$cmd' of a subagent: $out"
done
out=$(bash_input 'git fetch' | jq -c '.agent_id = "a1"' | "$reason_guard")
printf '%s\n' "$out" | jq -e '.hookSpecificOutput.hookEventName == "PreToolUse" and .hookSpecificOutput.permissionDecision == "deny"' >/dev/null ||
  fail "ssh reason guard did not deny a subagent's fetch: $out"
for cmd in 'git fetch' 'git pull' 'nix flake lock' $'git fetch \\\n  origin' $'echo \\\\\ngit push' $'# note \\\ngit push'; do
  out=$(bash_input "$cmd" | CLAUDE_SSH_FETCH_SOCK='' "$reason_guard")
  printf '%s\n' "$out" | jq -e '.hookSpecificOutput.permissionDecision == "deny"' >/dev/null ||
    fail "ssh reason guard with an empty CLAUDE_SSH_FETCH_SOCK did not deny '$cmd': $out"
done
for cmd in 'git pull' 'git -C /x pull' 'git merge x' 'git commit -m x' 'git push' 'ls && git push' 'git fetch && git pull' \
  'if git ls-remote origin; then git merge x; fi' 'nix flake lock --commit-lock-file' 'nix flake update --commit-lock-file' \
  'nix flake update nixpkgs --commit-lock-file' 'nix flake update --commit-lock-file nixpkgs' 'cd /x && nix flake update --commit-lock-file' \
  "nix flake update '--commit-lock-file'" 'nix flake update "--commit-lock-file"' "nix flake lock '--commit-lock-file' nixpkgs" \
  $'nix flake update \\\n  --commit-lock-file' 'f=--commit-lock-file; nix flake update $f' 'nix flake update $(echo --commit-lock-file)' \
  'nix flake update --option commit-lock-file true' $'echo \\\\\ngit push' $'# note \\\ngit push'; do
  out=$(bash_input "$cmd" | CLAUDE_SSH_FETCH_SOCK=/run/fetch.sock "$reason_guard")
  printf '%s\n' "$out" | jq -e '.hookSpecificOutput.hookEventName == "PreToolUse" and .hookSpecificOutput.permissionDecision == "deny"' >/dev/null ||
    fail "ssh reason guard with the read relay did not deny '$cmd': $out"
done
for cmd in 'git fetch' 'git clone u' 'git ls-remote origin' 'git remote update' 'nix flake update' 'nix flake lock' \
  'git -C /x fetch' 'ls && git fetch origin' 'cd /x && git clone u && nix flake lock' '(git fetch)' \
  "CLAUDE_SSH_REASON='pull the reviewed fix' git pull" "CLAUDE_SSH_REASON='merge package x' git merge x" \
  "CLAUDE_SSH_REASON='commit package x' git commit -m x" "CLAUDE_SSH_REASON='update the nixpkgs input' nix flake update --commit-lock-file" \
  "cd /x && CLAUDE_SSH_REASON='update the nixpkgs input' nix flake lock --commit-lock-file" \
  $'CLAUDE_SSH_REASON=\'update the nixpkgs input\' nix flake update \\\n  --commit-lock-file' "git fetch && CLAUDE_SSH_REASON='push the reviewed fix' git push"; do
  out=$(bash_input "$cmd" | CLAUDE_SSH_FETCH_SOCK=/run/fetch.sock "$reason_guard")
  [[ -z "$out" ]] || fail "ssh reason guard with the read relay denied '$cmd': $out"
done
out=$(bash_input 'git fetch' | jq -c '.agent_id = "a1"' | CLAUDE_SSH_FETCH_SOCK=/run/fetch.sock "$reason_guard")
[[ -z "$out" ]] || fail "ssh reason guard with the read relay denied a subagent's fetch: $out"
for cmd in 'git pull' 'git merge x'; do
  out=$(bash_input "$cmd" | jq -c '.agent_id = "a1"' | CLAUDE_SSH_FETCH_SOCK=/run/fetch.sock "$reason_guard")
  printf '%s\n' "$out" | jq -e '.hookSpecificOutput.permissionDecision == "deny"' >/dev/null ||
    fail "ssh reason guard with the read relay did not deny a subagent's '$cmd': $out"
done
# shellcheck disable=SC2016 # the literal expansions are the cases under test
for cmd in 'ssh root@h' 'ssh h uptime' 'scp a root@h:/b' 'sftp root@h' 'rsync -a a root@h:/b' 'rsync -a root@h: b' \
  'rsync -e "ssh -p 22" a "$host:b c"' $'rsync -a \\\n  a \\\n  root@h:/b' 'sudo ssh h' 'cd /x && ssh h' 'tar c . | ssh h tar x' \
  'for h in a b; do ssh $h uptime; done' 'if ! ssh h true; then :; fi' 'x=$(ssh h uptime)' '(ssh h)' 'timeout 20 ssh h' \
  'timeout -k 5 20s scp a h:b' 'CLAUDE_SSH_REASON=x ssh h' "CLAUDE_SSH_REASON='check the unit' true; ssh h" 'ssh -V && ssh h' \
  'ssh -v h' $'ssh root@h bash <<EOF\nuptime\nEOF' $'cat <<EOF >x\nssh\nEOF\nssh h' $'echo "a\nb"\nssh h' $'echo \\\\\nssh h' \
  "ssh h 'CLAUDE_SSH_REASON=\"check the unit\" true'" $'# it\'s down\nssh root@h \'systemctl status x\''; do
  for sock in '' /run/fetch.sock; do
    out=$(bash_input "$cmd" | CLAUDE_SSH_FETCH_SOCK=$sock "$reason_guard")
    printf '%s\n' "$out" | jq -e '.hookSpecificOutput.permissionDecision == "deny"' >/dev/null ||
      fail "ssh reason guard did not deny '$cmd': $out"
  done
done
for cmd in 'ssh root@h' 'scp a h:b' 'sftp h' 'rsync a h:b'; do
  out=$(bash_input "$cmd" | jq -c '.agent_id = "a1"' | "$reason_guard")
  printf '%s\n' "$out" | jq -e '.hookSpecificOutput.permissionDecision == "deny"' >/dev/null ||
    fail "ssh reason guard did not deny a subagent's '$cmd': $out"
done
for cmd in "CLAUDE_SSH_REASON='check the failed unit' ssh root@h" "CLAUDE_SSH_REASON='copy the new config' scp a h:b" \
  "CLAUDE_SSH_REASON='copy the new config' sftp h" "CLAUDE_SSH_REASON='copy the new config' rsync -a a h:b" \
  "CLAUDE_SSH_REASON='check the failed unit' timeout 20 ssh h" "export CLAUDE_SSH_REASON='check the failed unit'; ssh h; scp h:a b" \
  $'CLAUDE_SSH_REASON=\'copy the new config\' \\\n  rsync -a \\\n  a h:b' "cd /x && CLAUDE_SSH_REASON='check the failed unit' ssh h" \
  'ssh-keygen -t ed25519 -f k' 'ssh-keyscan h' 'ssh-add -l' 'ssh -V' 'ssh -V 2>&1 | head' 'ssh -Q key' 'ssh -G h' 'timeout 5 ssh -V' \
  'cat ssh' './ssh root' 'ssh/run h' 'cd ssh && ls' 'git add ssh' 'command -v ssh' 'which ssh scp' 'type rsync' 'man ssh' 'echo ssh root@h' \
  'grep -r "a; ssh root@h" .' 'systemctl status sshd' 'rsync -a a/ b/' 'rsync -a --exclude=a:b a b' 'rsync --version' \
  'rsync -a rsync://h/m b' 'rsync h::m b' $'CLAUDE_SSH_REASON=\'commit package x\' git commit -m "a\n\nssh root@h now works"' \
  $'cat <<\'EOF\' >x\nssh root@h\nit\'s\nEOF\nls' $'cat <<-EOF\n\tssh root@h\n\tEOF' "GIT_SSH_COMMAND='ssh -v' git status"; do
  out=$(bash_input "$cmd" | "$reason_guard")
  [[ -z "$out" ]] || fail "ssh reason guard denied '$cmd': $out"
done
out=$(printf '%s' 'not json' | "$reason_guard")
printf '%s\n' "$out" | jq -e '.hookSpecificOutput.permissionDecision == "deny"' >/dev/null ||
  fail "ssh reason guard did not deny input jq cannot read: $out"
