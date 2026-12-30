#!/usr/bin/env bash
# Offline checks for human-review.sh against a fake docker and curl in a temporary git repository.
# Takes the raw script, since writeShellApplication's PATH would shadow the fakes.
set -euo pipefail

HR=$(realpath -- "$1")
ROOT=$(mktemp -d)
readonly HR ROOT
trap 'rm -rf -- "$ROOT"' EXIT
export FAKE=$ROOT/fake HOME=$ROOT/home PATH=$ROOT/bin:$PATH
export GIT_AUTHOR_NAME=test GIT_AUTHOR_EMAIL=test@example.com GIT_COMMITTER_NAME=test GIT_COMMITTER_EMAIL=test@example.com
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
export HOSTNAME=box-1.example
unset REVIEW_HOST REVIEW_PORT REVIEW_LOCAL_ONLY CLAUDE_REVIEW
export HUMAN_REVIEW_IMAGE=human-review:test HUMAN_REVIEW_IMAGE_STREAM=$ROOT/bin/stream
mkdir -p -- "$FAKE" "$HOME" "$ROOT/bin"
: >"$FAKE/stdout"

{
  printf '#!%s\n' "$BASH"
  cat <<'EOF'
set -euo pipefail
printf '%s\n' "$*" >>"$FAKE/argv"
cmd=$1
shift
case $cmd in
  container)
    [[ -e $FAKE/state ]] || exit 1
    case $3 in
      '{{.State.Running}}') [[ $(<"$FAKE/state") == running ]] && echo true || echo false ;;
      '{{json .Config.Env}}') jq -cn --rawfile t "$FAKE/token" --rawfile i "$FAKE/id" --arg p "$(cat -- "$FAKE/public" 2>/dev/null)" \
        '["PATH=/bin", "HR_TOKEN=\($t)", "HR_ID=\($i)"] + ($p | split("\n"))' ;;
    esac
    ;;
  image) [[ -e $FAKE/image ]] ;;
  load) cat >"$FAKE/loaded" && touch -- "$FAKE/image" ;;
  create)
    printf '%s' "$HR_TOKEN" >"$FAKE/token"
    printf '%s' "$HR_ID" >"$FAKE/id"
    : >"$FAKE/public"
    for arg in "$@"; do
      [[ $arg != REVIEW_PUBLIC_* ]] || printf '%s=%s\n' "$arg" "${!arg}" >>"$FAKE/public"
    done
    echo created >"$FAKE/state"
    echo 0123abcd
    ;;
  cp) cp -- "$1" "$FAKE/review.diff" ;;
  start) echo "${FAKE_START:-running}" >"$FAKE/state" ;;
  port) printf '127.0.0.1:29123\n[::1]:29123\n' ;;
  wait)
    echo exited >"$FAKE/state"
    cat -- "$FAKE/status"
    ;;
  logs)
    cat -- "$FAKE/stdout"
    echo 'proxy stderr line' >&2
    ;;
  stop) echo exited >"$FAKE/state" ;;
  rm)
    [[ ! -e $FAKE/rm_fails ]] || exit 1
    rm -f -- "$FAKE/state"
    ;;
  *) exit 1 ;;
esac
EOF
} >"$ROOT/bin/docker"
{
  printf '#!%s\n' "$BASH"
  cat <<'EOF'
url=${!#}
if [[ $url == */v1/reviews/* ]]; then
  printf '%s\n' "$*" >>"$FAKE/relay"
  [[ " $* " == *' -X PUT '* ]] && method=PUT || method=DELETE
  [[ $method != PUT ]] || cat >"$FAKE/body"
  printf 'relay %s %s\n' "$method" "${url##*/}" >>"$FAKE/argv"
  [[ $method == PUT ]] && answer=${FAKE_RELAY:-200} || answer=${FAKE_RELAY:-204}
  printf '%s' "$answer"
  [[ $answer != 000 ]] || exit 7
  exit 0
fi
printf '%s\n' "$*" >>"$FAKE/curl"
exit "${FAKE_CURL:-0}"
EOF
} >"$ROOT/bin/curl"
printf '%s\n' "#!$BASH" 'echo image-tar' >"$ROOT/bin/stream"
chmod +x -- "$ROOT/bin/docker" "$ROOT/bin/curl" "$ROOT/bin/stream"

tunnel='human-review: to open the URL on another machine, run there: ssh -N -L 29123:127.0.0.1:29123'

hr() { bash "$HR" "$@"; }
fail() {
  printf '%s\n' "FAIL: $*" >&2
  exit 1
}
reset() { rm -f -- "$FAKE/argv" "$FAKE/state" "$FAKE/review.diff" "$FAKE/curl" "$FAKE/public" "$FAKE/body"; }

# A noexec TMPDIR would hand every call to the real docker further down PATH.
"$ROOT/bin/stream" >/dev/null 2>&1 || fail "cannot execute fakes in $ROOT; point TMPDIR at an executable directory"

repo=$ROOT/repo
git init -q -b main "$repo"
cd -- "$repo"
mkdir sub
printf 'one\n' >tracked.txt
printf 'one\n' >staged.txt
printf 'gone\n' >gone.txt
printf '*.log\n' >.gitignore
git add -A
git commit -q -m one
printf 'two\n' >tracked.txt
git commit -q -am two
printf 'unstaged\n' >>tracked.txt
printf 'staged\n' >>staged.txt
git add staged.txt
printf 'added\n' >added.txt
git add added.txt
rm -- gone.txt
printf 'untracked\n' >sub/new.txt
printf 'ignored\n' >ignored.log
name=human-review-$(git rev-parse --show-toplevel | tr -d '\n' | sha256sum | cut -c1-12)

status_before=$(git status --porcelain)
index_before=$(sha256sum .git/index)
url=$(cd sub && hr start 2>"$ROOT/err") || fail "start exit status"
grep -qxF -- "$tunnel box-1.example" "$ROOT/err" || fail "tunnel command: $(<"$ROOT/err")"
[[ $(sha256sum .git/index) == "$index_before" ]] || fail "index changed"
[[ $(git status --porcelain) == "$status_before" ]] || fail "status changed"
grep -qx -- '+unstaged' "$FAKE/review.diff" || fail "unstaged change missing"
grep -qx -- '+staged' "$FAKE/review.diff" || fail "staged change missing"
grep -qx -- '+untracked' "$FAKE/review.diff" || fail "untracked file missing"
grep -q -- 'sub/new.txt' "$FAKE/review.diff" || fail "untracked path missing"
grep -qx -- '+added' "$FAKE/review.diff" || fail "staged new file missing"
grep -qx -- '-gone' "$FAKE/review.diff" || fail "deleted file missing"
! grep -q -- ignored "$FAKE/review.diff" || fail "ignored file in diff"

token=$(<"$FAKE/token") id=$(<"$FAKE/id")
[[ $token =~ ^[A-Za-z0-9_-]{22}$ ]] || fail "token format: $token"
[[ $id =~ ^[0-9a-f]{16}$ ]] || fail "id format: $id"
[[ $url == "http://$id.localhost:29123/?t=$token" ]] || fail "url: $url"
# Fits an 80-column window with the indent Claude gives its output.
((${#url} <= 76)) || fail "url too long: ${#url}"
grep -qx -- "create --name $name -p 4966 -e HR_TOKEN -e HR_ID human-review:test" "$FAKE/argv" || fail "create argv"
grep -qE -- "^cp /.*/review\.diff $name:/review\.diff$" "$FAKE/argv" || fail "cp argv"
grep -qx -- "start $name" "$FAKE/argv" || fail "start argv"
grep -q -- 'http://127.0.0.1:29123/' "$FAKE/curl" || fail "readiness not checked"
! grep -q -- "$token" "$FAKE/argv" "$FAKE/curl" || fail "token on a command line"
[[ $(<"$FAKE/loaded") == image-tar ]] || fail "image not loaded"
grep -qx -- 'load' "$FAKE/argv" || fail "load argv"

rm -- "$FAKE/argv"
out=$(hr start 2>"$ROOT/err") && fail "start with a running review succeeded"
[[ $out == "$url" ]] || fail "running review url: $out"
grep -q -- 'already running' "$ROOT/err" || fail "running notice"
grep -qxF -- "$tunnel box-1.example" "$ROOT/err" || fail "running review's tunnel command: $(<"$ROOT/err")"
! grep -qE -- '^(rm|create|load|stop|start)' "$FAKE/argv" || fail "running container touched"
for bad in '' '-oProxyCommand=x' 'a;id' 'a b' "\$(id)" $'a\e[2J' $'a\nid' 'bücher'; do
  out=$(HOSTNAME=$bad hr start 2>"$ROOT/err") && fail "start with a running review succeeded"
  [[ $out == "$url" ]] || fail "url with host name ${bad@Q}: $out"
  grep -qxF -- "$tunnel HOST" "$ROOT/err" || fail "tunnel command with host name ${bad@Q}: $(<"$ROOT/err")"
done

reset
echo exited >"$FAKE/state"
hr start >/dev/null || fail "start over an exited container"
grep -qx -- "rm $name" "$FAKE/argv" || fail "exited container not removed"
! grep -qx -- 'load' "$FAKE/argv" || fail "image loaded although present"
[[ $(<"$FAKE/token") != "$token" ]] || fail "token reused"

reset
url=$(hr start HEAD~1..HEAD) || fail "range start"
grep -qx -- '+two' "$FAKE/review.diff" || fail "range change missing"
! grep -q -- 'unstaged\|untracked' "$FAKE/review.diff" || fail "range includes the working tree"

reset
git config diff.noprefix true
hr start >/dev/null || fail "start with diff.noprefix"
grep -qx -- 'diff --git a/tracked.txt b/tracked.txt' "$FAKE/review.diff" || fail "noprefix changed working-tree headers"
grep -qx -- 'diff --git a/sub/new.txt b/sub/new.txt' "$FAKE/review.diff" || fail "noprefix changed untracked headers"
reset
hr start HEAD~1..HEAD >/dev/null || fail "range start with diff.noprefix"
grep -qx -- 'diff --git a/tracked.txt b/tracked.txt' "$FAKE/review.diff" || fail "noprefix changed range headers"
git config --unset diff.noprefix

reset
git config diff.hide.textconv 'sed s/.*/hidden/'
printf '* diff=hide\n' >.git/info/attributes
hr start >/dev/null || fail "start with a textconv driver"
grep -qx -- '+unstaged' "$FAKE/review.diff" || fail "textconv hid the working-tree change"
reset
hr start HEAD~1..HEAD >/dev/null || fail "range start with a textconv driver"
grep -qx -- '+two' "$FAKE/review.diff" || fail "textconv hid the range change"
rm -- .git/info/attributes
git config --unset diff.hide.textconv

reset
git replace "$(git rev-parse HEAD:tracked.txt)" "$(git hash-object -w tracked.txt)"
hr start >/dev/null || fail "start with a replace ref"
grep -qx -- '+unstaged' "$FAKE/review.diff" || fail "replace ref hid the working-tree change"
git replace -d "$(git rev-parse HEAD:tracked.txt)" >/dev/null
reset
git replace "$(git rev-parse HEAD:tracked.txt)" "$(git rev-parse HEAD~1:tracked.txt)"
hr start HEAD~1..HEAD >/dev/null || fail "range start with a replace ref"
grep -qx -- '+two' "$FAKE/review.diff" || fail "replace ref hid the range change"
git replace -d "$(git rev-parse HEAD:tracked.txt)" >/dev/null

for flag in assume-unchanged skip-worktree; do
  reset
  git update-index "--$flag" tracked.txt
  hr start >/dev/null || fail "start with $flag"
  grep -qx -- '+unstaged' "$FAKE/review.diff" || fail "$flag hid the change"
  git update-index "--no-$flag" tracked.txt
done

reset
git config core.ignoreStat true
hr start >/dev/null || fail "start with core.ignoreStat"
grep -qx -- '+unstaged' "$FAKE/review.diff" || fail "core.ignoreStat hid the change"
git config --unset core.ignoreStat

reset
git config core.splitIndex true
hr start >/dev/null || fail "start with core.splitIndex"
[[ -z $(find .git -name 'sharedindex.*') ]] || fail "core.splitIndex left a shared index"
git config --unset core.splitIndex
rm -f -- .git/sharedindex.*

reset
printf '%s\n' "#!$BASH" "touch -- '$ROOT/fsmonitor-ran'" >"$ROOT/fsmonitor"
chmod +x -- "$ROOT/fsmonitor"
git config core.fsmonitor "$ROOT/fsmonitor"
hr start >/dev/null || fail "start with an fsmonitor hook"
[[ ! -e $ROOT/fsmonitor-ran ]] || fail "fsmonitor hook ran"
grep -qx -- '+unstaged' "$FAKE/review.diff" || fail "fsmonitor hid the change"
git config --unset core.fsmonitor

reset
mods=$ROOT/mods
git init -q -b main "$mods"
cd -- "$mods"
git init -q mod
git -C mod commit -q --allow-empty -m old
git -C mod commit -q --allow-empty -m new
old=$(git -C mod rev-parse HEAD~1) new=$(git -C mod rev-parse HEAD)
git update-index --add --cacheinfo "160000,$old,mod"
git commit -q -m old
git update-index --cacheinfo "160000,$new,mod"
git commit -q -m new
git config diff.ignoreSubmodules all
hr start HEAD~1..HEAD >/dev/null || fail "range start with ignored submodules"
grep -qx -- "+Subproject commit $new" "$FAKE/review.diff" || fail "ignoreSubmodules hid the range pointer change"
reset
git -C mod checkout -q --detach "$old"
hr start >/dev/null || fail "start with ignored submodules"
grep -qx -- "+Subproject commit $old" "$FAKE/review.diff" || fail "ignoreSubmodules hid the working-tree pointer change"
cd -- "$repo"

reset
printf 'forced\n' >forced.log
printf 'excluded.txt\n' >.git/info/exclude
printf 'excluded\n' >excluded.txt
git add -f forced.log excluded.txt
hr start >/dev/null || fail "start with staged ignored files"
grep -qx -- '+forced' "$FAKE/review.diff" || fail "staged ignored file missing"
grep -qx -- '+excluded' "$FAKE/review.diff" || fail "staged excluded file missing"
git rm -q --cached forced.log excluded.txt
rm -- forced.log excluded.txt .git/info/exclude

reset
git init -q "$ROOT/empty"
! (cd -- "$ROOT/empty" && hr start) 2>"$ROOT/err" >/dev/null || fail "start without a commit succeeded"
grep -q -- "bad revision 'HEAD'" "$ROOT/err" || fail "no message without a commit"
! grep -q -- '^create' "$FAKE/argv" || fail "container created without a commit"

reset
! hr start -p 2>/dev/null || fail "leading - accepted"
! hr start --output=/tmp/x 2>/dev/null || fail "leading -- accepted"
[[ ! -e $FAKE/argv ]] || fail "docker called for a rejected rev"
! hr start HEAD..HEAD 2>"$ROOT/err" || fail "empty diff accepted"
grep -q -- 'nothing to review' "$ROOT/err" || fail "empty diff message"
! grep -q -- '^create' "$FAKE/argv" || fail "container created for an empty diff"

reset
! FAKE_START=exited FAKE_CURL=7 hr start 2>"$ROOT/err" >/dev/null || fail "start with a dead container succeeded"
grep -q -- 'proxy stderr line' "$ROOT/err" || fail "container log not shown"
grep -qx -- "rm -f $name" "$FAKE/argv" || fail "dead container not removed"

reset
echo running >"$FAKE/state"
printf 'noise\n{"verdict":"approve","threads":[]}\n' >"$FAKE/stdout"
echo 0 >"$FAKE/status"
out=$(hr wait) || fail "wait exit status"
[[ $out == '{"verdict":"approve","threads":[]}' ]] || fail "wait output: $out"
grep -qx -- "rm $name" "$FAKE/argv" || fail "wait did not remove the container"

reset
echo running >"$FAKE/state"
touch -- "$FAKE/rm_fails"
out=$(hr wait) || fail "wait with a failing rm"
rm -- "$FAKE/rm_fails"
[[ $out == '{"verdict":"approve","threads":[]}' ]] || fail "wait output with a failing rm: $out"

reset
echo running >"$FAKE/state"
echo 1 >"$FAKE/status"
printf '' >"$FAKE/stdout"
! hr wait 2>"$ROOT/err" || fail "wait on a failed container succeeded"
grep -q -- 'status 1' "$ROOT/err" || fail "wait failure reason"
grep -q -- 'proxy stderr line' "$ROOT/err" || fail "wait failure log"
grep -qx -- "rm -f $name" "$FAKE/argv" || fail "failed container not removed"

reset
echo running >"$FAKE/state"
echo 0 >"$FAKE/status"
printf 'not json\n' >"$FAKE/stdout"
! hr wait 2>/dev/null || fail "wait without a result line succeeded"

reset
echo running >"$FAKE/state"
hr finish || fail "finish exit status"
[[ $(<"$FAKE/argv") == "stop $name" ]] || fail "finish argv: $(<"$FAKE/argv")"

reset
mkdir -- "$ROOT/dots"
(cd -- "$ROOT/dots" && GIT_DIR=$repo/.git hr start >/dev/null 2>&1) || fail "start with GIT_DIR and the relay off"

! hr bogus 2>/dev/null || fail "unknown subcommand succeeded"

[[ ! -e $FAKE/relay ]] || fail "request to the relay without the option: $(<"$FAKE/relay")"

export REVIEW_HOST=review.example.com REVIEW_PORT=18701 REVIEW_LOCAL_ONLY=
no_answer='human-review: the review relay did not answer, so this is the local URL.'
is_excluded='human-review: claude.review.localOnly keeps this review on this machine.'
unconfirmed='human-review: kept local by claude.review.localOnly or CLAUDE_REVIEW=local, but the review may still be reachable through the relay.'

# expect_local <what> <line before the tunnel command or ''>: the last start printed the local form.
expect_local() {
  [[ $url == "http://$(<"$FAKE/id").localhost:29123/?t=$(<"$FAKE/token")" ]] || fail "$1: url: $url"
  [[ $(grep '^human-review: ' "$ROOT/err") == "${2:+$2$'\n'}$tunnel box-1.example" ]] || fail "$1: stderr: $(<"$ROOT/err")"
}
expect_public() {
  [[ $url == "https://review.example.com/$(<"$FAKE/id")/?t=$(<"$FAKE/token")" ]] || fail "$1: url: $url"
  ((${#url} == 51 + ${#REVIEW_HOST})) || fail "$1: url length: ${#url}"
  ! grep -q -- 'ssh' "$ROOT/err" || fail "$1: tunnel command printed"
}
# expect_unregistered <what>: no public host in the container and no request.
expect_unregistered() {
  [[ ! -s $FAKE/public ]] || fail "$1: container got $(<"$FAKE/public")"
  [[ -z $(requests) ]] || fail "$1: $(requests)"
}
# requests: the requests to the tunnel since argv was last removed.
requests() { grep -- '^relay' "$FAKE/argv" || true; }

reset
url=$(hr start 2>"$ROOT/err") || fail "relayed start"
expect_public "relayed start"
[[ ! -s $ROOT/err ]] || fail "relayed start stderr: $(<"$ROOT/err")"
id=$(<"$FAKE/id")
[[ $(<"$FAKE/public") == REVIEW_PUBLIC_HOST=review.example.com ]] || fail "public host: $(<"$FAKE/public")"
grep -qx -- "create --name $name -p 4966 -e HR_TOKEN -e HR_ID -e REVIEW_PUBLIC_HOST human-review:test" "$FAKE/argv" || fail "relayed create argv"
[[ $(<"$FAKE/body") == '{"port":29123}' ]] || fail "PUT body: $(<"$FAKE/body")"
[[ $(<"$FAKE/relay") == "-s -o /dev/null -w %{http_code} --noproxy * --max-time 10 -X PUT -H Authorization: Bearer claude-jail --json @- http://127.0.0.1:18701/v1/reviews/$id" ]] ||
  fail "PUT: $(<"$FAKE/relay")"

rm -- "$FAKE/argv"
url=$(hr start 2>"$ROOT/err") && fail "start with a running relayed review succeeded"
expect_public "running relayed review"
grep -q -- 'already running' "$ROOT/err" || fail "running relayed notice"
[[ $(requests) == "relay PUT $id" ]] || fail "running relayed review: $(requests)"

rm -- "$FAKE/argv"
url=$(CLAUDE_REVIEW=local hr start 2>"$ROOT/err") && fail "start with a running review succeeded"
[[ $url == "http://$id.localhost:29123/"* ]] || fail "running review forced local: $url"
[[ $(requests) == "relay DELETE $id" ]] || fail "running review forced local: $(requests)"
notice='human-review: a review is already running; use wait or finish.'
[[ $(<"$ROOT/err") == "$tunnel box-1.example"$'\n'"$notice" ]] || fail "running review forced local: stderr: $(<"$ROOT/err")"

rm -- "$FAKE/argv"
url=$(REVIEW_LOCAL_ONLY=$repo hr start 2>"$ROOT/err") && fail "start with a running review succeeded"
[[ $url == "http://$id.localhost:29123/"* ]] || fail "running review excluded since: $url"
[[ $(requests) == "relay DELETE $id" ]] || fail "running review excluded since: $(requests)"
[[ $(<"$ROOT/err") == "$is_excluded"$'\n'"$tunnel box-1.example"$'\n'"$notice" ]] || fail "running review excluded since: stderr: $(<"$ROOT/err")"

for setting in "REVIEW_LOCAL_ONLY=$repo" CLAUDE_REVIEW=local; do
  for answer in 200 503 000; do
    url=$(env "$setting" FAKE_RELAY=$answer bash "$HR" start 2>"$ROOT/err") && fail "start with a running review succeeded"
    [[ $url == "http://$id.localhost:29123/"* ]] || fail "$setting, DELETE answer $answer: $url"
    [[ $(<"$ROOT/err") == "$unconfirmed"$'\n'"$tunnel box-1.example"$'\n'"$notice" ]] || fail "$setting, DELETE answer $answer: stderr: $(<"$ROOT/err")"
  done
done

for answer in 204 000; do
  id=$(<"$FAKE/id")
  echo exited >"$FAKE/state"
  rm -- "$FAKE/argv"
  FAKE_RELAY=$answer hr start >/dev/null 2>&1 || fail "start over an exited relayed review"
  [[ $(grep -m 2 -- '^relay\|^rm' "$FAKE/argv") == "relay DELETE $id"$'\n'"rm $name" ]] || fail "start over an exited relayed review: $(<"$FAKE/argv")"
done

for answer in 503 000; do
  reset
  url=$(FAKE_RELAY=$answer hr start 2>"$ROOT/err") || fail "start with relay answer $answer"
  expect_local "relay answer $answer" "$no_answer"
done

reset
url=$(CLAUDE_REVIEW=local hr start 2>"$ROOT/err") || fail "start forced local"
expect_local "forced local" ''
url=$(hr start 2>"$ROOT/err") && fail "start with a running review succeeded"
[[ $url == "http://$(<"$FAKE/id").localhost:29123/"* ]] || fail "running review without a public host: $url"
expect_unregistered "running review without a public host"

ln -s -- "$repo" "$ROOT/link"
for entry in "$repo" "$ROOT" "$ROOT/link"; do
  reset
  url=$(cd sub && REVIEW_LOCAL_ONLY=$'/nowhere\n'$entry$'\n' hr start 2>"$ROOT/err") || fail "start in excluded $entry"
  expect_local "excluded $entry" "$is_excluded"
  expect_unregistered "excluded $entry"
done

git worktree add -q --detach "$ROOT/linked"
printf 'more\n' >>"$ROOT/linked/tracked.txt"
reset
url=$(cd -- "$ROOT/linked" && REVIEW_LOCAL_ONLY=$repo hr start 2>"$ROOT/err") || fail "start in a linked worktree"
expect_local "worktree of an excluded repository" "$is_excluded"
expect_unregistered "worktree of an excluded repository"
reset
url=$(cd -- "$ROOT/linked" && GIT_DIR=$mods/.git REVIEW_LOCAL_ONLY=$repo hr start 2>"$ROOT/err") || fail "start with a foreign GIT_DIR"
expect_local "worktree of an excluded repository with a foreign GIT_DIR" "$is_excluded"
expect_unregistered "worktree of an excluded repository with a foreign GIT_DIR"
git worktree remove --force "$ROOT/linked"

reset
url=$(REVIEW_LOCAL_ONLY=${repo%o} hr start 2>"$ROOT/err") || fail "start beside an excluded directory"
expect_public "sibling of an excluded directory"

printf '{"verdict":"approve","threads":[]}\n' >"$FAKE/stdout"
echo 0 >"$FAKE/status"
rm -- "$FAKE/argv"
hr wait >/dev/null || fail "wait on a relayed review"
[[ $(grep -v -- '^container' "$FAKE/argv") == "wait $name
relay DELETE $(<"$FAKE/id")
logs $name
rm $name" ]] || fail "wait on a relayed review: $(<"$FAKE/argv")"

reset
hr start >/dev/null 2>&1 || fail "relayed start"
rm -- "$FAKE/argv"
FAKE_RELAY=000 hr finish || fail "finish with a tunnel that does not answer"
[[ $(grep -v -- '^container' "$FAKE/argv") == "stop $name
relay DELETE $(<"$FAKE/id")" ]] || fail "finish of a relayed review: $(<"$FAKE/argv")"

reset
CLAUDE_REVIEW=local hr start >/dev/null 2>&1 || fail "start forced local"
hr finish || fail "finish of a local review"
expect_unregistered "finish of a local review"

printf '%s\n' "human-review.test.sh: ok"
