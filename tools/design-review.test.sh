#!/usr/bin/env bash
# Offline checks for design-review.sh against a fake docker and curl in a temporary HOME.
# Takes the raw script, since writeShellApplication's PATH would shadow the fakes.
set -euo pipefail

DR=$(realpath -- "$1")
ROOT=$(mktemp -d)
readonly DR ROOT
trap 'rm -rf -- "$ROOT"' EXIT
export FAKE=$ROOT/fake HOME=$ROOT/home PATH=$ROOT/bin:$PATH
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
export HOSTNAME=box-1.example
unset REVIEW_HOST REVIEW_FRAME_HOST REVIEW_PORT REVIEW_LOCAL_ONLY CLAUDE_REVIEW
export DESIGN_REVIEW_IMAGE=design-review:test DESIGN_REVIEW_IMAGE_STREAM=$ROOT/bin/stream
mkdir -p -- "$FAKE" "$HOME" "$ROOT/bin"

{
  printf '#!%s\n' "$BASH"
  cat <<'EOF'
set -euo pipefail
printf '%s\n' "$*" >>"$FAKE/argv"
cmd=$1
shift
case $cmd in
  info) [[ ! -e $FAKE/down ]] ;;
  container)
    [[ -e $FAKE/state ]] || exit 1
    case $3 in
      '{{.State.Running}}') [[ $(<"$FAKE/state") == running ]] && echo true || echo false ;;
      '{{json .Config.Env}}') jq -cn --rawfile t "$FAKE/token" --rawfile i "$FAKE/id" --rawfile f "$FAKE/frame" \
        --arg p "$(cat -- "$FAKE/public" 2>/dev/null)" \
        '["PATH=/bin", "DR_TOKEN=\($t)", "DR_ID=\($i)", "DR_FRAME=\($f)"] + ($p | split("\n"))' ;;
    esac
    ;;
  image) [[ -e $FAKE/image ]] ;;
  load) cat >"$FAKE/loaded" && touch -- "$FAKE/image" && echo 'Loaded image: design-review:test' ;;
  create)
    printf '%s' "$DR_TOKEN" >"$FAKE/token"
    printf '%s' "$DR_ID" >"$FAKE/id"
    printf '%s' "$DR_FRAME" >"$FAKE/frame"
    printf '%s' "$DR_TASK" >"$FAKE/task"
    : >"$FAKE/public"
    for arg in "$@"; do
      [[ $arg != REVIEW_PUBLIC_* ]] || printf '%s=%s\n' "$arg" "${!arg}" >>"$FAKE/public"
    done
    echo created >"$FAKE/state"
    echo 0123abcd
    ;;
  start) echo running >"$FAKE/state" && echo "$1" ;;
  cp) cp -R -- "$1" "$FAKE/incoming" && echo "Successfully copied 1kB to $2" ;;
  port) [[ -e $FAKE/noport ]] || printf '127.0.0.1:29123\n[::1]:29123\n' ;;
  exec)
    [[ $(<"$FAKE/state") == running ]] || {
      echo "Error response from daemon: container $1 is not running" >&2
      exit 1
    }
    case $4 in
      publish)
        [[ ! -e $FAKE/publish_fails ]] || {
          echo 'artifact layout/a.html is missing' >&2
          exit 1
        }
        [[ ! -e $FAKE/late ]] || cp -- "$FAKE/result" "$(<"$FAKE/late")"
        revision=$(($(cat -- "$FAKE/revision" 2>/dev/null || echo 0) + 1))
        echo "$revision" | tee -- "$FAKE/revision"
        ;;
      wait)
        [[ ! -e $FAKE/wait_stops ]] || {
          rm -f -- "$FAKE/state"
          exit 137
        }
        [[ ! -e $FAKE/wait_exits ]] || {
          echo exited >"$FAKE/state"
          exit 137
        }
        [[ ! -e $FAKE/wait_fails ]] || {
          echo 'design-review-server: server not reachable' >&2
          exit 1
        }
        cat -- "$FAKE/result"
        ;;
      status)
        [[ ! -e $FAKE/status_stops ]] || {
          rm -f -- "$FAKE/state"
          exit 137
        }
        [[ ! -e $FAKE/status_fails ]] || {
          echo 'design-review-server: server not reachable' >&2
          exit 1
        }
        cat -- "$FAKE/status"
        ;;
      finish)
        echo finished
        [[ ! -e $FAKE/finish_fails ]]
        ;;
      *) exit 1 ;;
    esac
    ;;
  ps) cat -- "$FAKE/exited" 2>/dev/null || true ;;
  logs) echo 'server stderr line' >&2 ;;
  rm)
    [[ $1 != -f ]] || shift
    if [[ $1 == design-review-* ]]; then
      rm -f -- "$FAKE/state"
    elif [[ -e $FAKE/rm_fails ]]; then
      echo "Error response from daemon: No such container: $1" >&2
      exit 1
    fi
    printf '%s\n' "$@"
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
exit 1
EOF
} >"$ROOT/bin/curl"
printf '%s\n' "#!$BASH" 'echo image-tar' >"$ROOT/bin/stream"
chmod +x -- "$ROOT/bin/docker" "$ROOT/bin/curl" "$ROOT/bin/stream"

exec 3>&2
dr() { bash "$DR" "$@"; }
fail() {
  printf '%s\n' "FAIL: $*" >&3
  exit 1
}
expect() {
  local want=$1 rc=0
  shift
  "$@" || rc=$?
  [[ $rc == "$want" ]] || fail "exit $rc, want $want: $*"
}
reset() {
  rm -rf -- "$FAKE/argv" "$FAKE/state" "$FAKE/incoming" "$FAKE/revision" "$FAKE/exited" "$FAKE/publish_fails" \
    "$FAKE/noport" "$FAKE/wait_stops" "$FAKE/wait_fails" "$FAKE/finish_fails" "$FAKE/rm_fails" \
    "$FAKE/wait_exits" "$FAKE/status_stops" "$FAKE/status_fails" "$FAKE/late" "$FAKE/public" "$FAKE/body"
}

# A noexec TMPDIR would hand every call to the real docker further down PATH.
"$ROOT/bin/stream" >/dev/null 2>&1 || fail "cannot execute fakes in $ROOT; point TMPDIR at an executable directory"

base=$HOME/.cache/claude-design
task=$base/t1
mkdir -p -- "$task/layout"
printf '<p>a</p>\n' >"$task/layout/a.html"
name=design-review-$(printf '%s' "$task" | sha256sum | cut -c1-12)
manifest='{"title":"t","stage":"layout","artifacts":[{"file":"layout/a.html","stage":"layout","title":"A"}]}'
tunnel='design-review: to open the URL on another machine, run there: ssh -N -L 29123:127.0.0.1:29123 box-1.example'
url_re='^http://[0-9a-f]{16}\.localhost:29123/\?t=[A-Za-z0-9_-]{22}$'

reset
out=$(dr publish "$task" <<<"$manifest" 2>"$ROOT/err") || fail "publish exit status: $(<"$ROOT/err")"
[[ $out =~ $url_re ]] || fail "publish stdout: $out"
# Fits an 80-column window with the indent Claude gives its output.
((${#out} <= 76)) || fail "url too long: ${#out}"
[[ $(tail -n2 -- "$ROOT/err") == $'revision 1 published\n'"$tunnel" ]] || fail "publish stderr: $(<"$ROOT/err")"
[[ $out == "http://$(<"$FAKE/id").localhost:29123/?t=$(<"$FAKE/token")" ]] || fail "url does not carry the container's values"
[[ $(<"$FAKE/token") =~ ^[A-Za-z0-9_-]{22}$ ]] || fail "DR_TOKEN: $(<"$FAKE/token")"
[[ $(<"$FAKE/id") =~ ^[0-9a-f]{16}$ ]] || fail "DR_ID: $(<"$FAKE/id")"
[[ $(<"$FAKE/frame") =~ ^[0-9a-f]{32}$ ]] || fail "DR_FRAME: $(<"$FAKE/frame")"
[[ $(<"$FAKE/task") == t1 ]] || fail "DR_TASK: $(<"$FAKE/task")"
grep -qx -- "create --name $name --label design-review -p 4967 -e DR_TOKEN -e DR_ID -e DR_FRAME -e DR_TASK design-review:test" "$FAKE/argv" ||
  fail "create argv: $(grep ^create "$FAKE/argv")"
[[ $(<"$FAKE/loaded") == image-tar ]] || fail "image not loaded"
grep -qx -- "cp $task/. $name:/data/incoming" "$FAKE/argv" || fail "cp argv: $(grep ^cp "$FAKE/argv")"
grep -qx -- "exec $name design-review-server ctl publish" "$FAKE/argv" || fail "ctl publish not called"
[[ $(<"$task/review.json") == "$manifest" ]] || fail "review.json: $(<"$task/review.json")"
cmp -s -- "$task/review.json" "$FAKE/incoming/review.json" || fail "review.json not copied"
[[ -f $FAKE/incoming/layout/a.html ]] || fail "artifacts not copied"
grep -qx -- 'ps -aq --filter label=design-review --filter status=exited' "$FAKE/argv" || fail "publish did not look for exited containers"

first=$out
rm -rf -- "$FAKE/argv" "$FAKE/incoming"
out=$(dr publish "$task" <<<"$manifest" 2>"$ROOT/err") || fail "second publish exit status"
[[ $out == "$first" ]] || fail "second publish url: $out (first: $first)"
[[ $(tail -n2 -- "$ROOT/err") == $'revision 2 published\n'"$tunnel" ]] || fail "second publish stderr: $(<"$ROOT/err")"
! grep -q -- '^create' "$FAKE/argv" || fail "second publish created a container"
[[ -f $FAKE/incoming/review.json ]] || fail "second publish copied nothing"

reset
printf 'secret\n' >"$ROOT/victim"
rm -f -- "$task/review.json"
ln -s -- "$ROOT/victim" "$task/review.json"
dr publish "$task" <<<"$manifest" >/dev/null 2>&1 || fail "publish over a review.json symlink"
[[ $(<"$ROOT/victim") == secret ]] || fail "publish wrote through a review.json symlink"
[[ -f $task/review.json && ! -L $task/review.json ]] || fail "review.json symlink not replaced"
[[ $(<"$task/review.json") == "$manifest" ]] || fail "replaced review.json: $(<"$task/review.json")"

reset
rm -f -- "$task/review.json"
mkdir -- "$task/review.json"
expect 1 dr publish "$task" <<<"$manifest" >/dev/null 2>&1
[[ -z $(find "$task" -name ".review.json.*") ]] || fail "failed publish left a temp manifest"
rmdir -- "$task/review.json"

reset
touch -- "$FAKE/noport"
expect 1 dr publish "$task" <<<"$manifest" >"$ROOT/out" 2>/dev/null
grep -qx -- "rm -f $name" "$FAKE/argv" || fail "container without a port not removed"
[[ ! -s $ROOT/out ]] || fail "publish without a port printed: $(<"$ROOT/out")"

reset
echo created >"$FAKE/state"
dr publish "$task" <<<"$manifest" >/dev/null 2>&1 || fail "publish over a stopped container"
grep -qx -- "rm $name" "$FAKE/argv" || fail "stopped container not removed before create"
grep -q -- '^create' "$FAKE/argv" || fail "no container created over a stopped one"

reset
echo running >"$FAKE/state"
touch -- "$FAKE/image" "$FAKE/publish_fails"
rm -f -- "$FAKE/loaded"
expect 1 dr publish "$task" <<<"$manifest" >"$ROOT/out" 2>"$ROOT/err"
grep -q -- 'artifact layout/a.html is missing' "$ROOT/err" || fail "ctl publish reason not shown: $(<"$ROOT/err")"
[[ ! -s $ROOT/out ]] || fail "failed publish printed a url"
[[ ! -e $FAKE/loaded ]] || fail "present image loaded again"

for bad in '' 'not json' '{"title":' '[1]'; do
  reset
  rm -f -- "$task/review.json"
  expect 1 dr publish "$task" <<<"$bad" 2>"$ROOT/err" >/dev/null
  [[ ! -e $task/review.json ]] || fail "invalid manifest written: $bad"
  [[ ! -e $FAKE/argv ]] || ! grep -qv -- '^info$' "$FAKE/argv" || fail "invalid manifest reached docker: $bad"
  grep -q -- 'design-review: ' "$ROOT/err" || fail "invalid manifest message: $bad"
done

mkdir -p -- "$ROOT/outside"
ln -s -- "$ROOT/outside" "$base/escape"
for bad in "$ROOT/outside" "$base" "$base/" "$base/escape" "$base/t1/../../claude-design" "$task/layout"; do
  reset
  expect 2 dr publish "$bad" <<<"$manifest" 2>"$ROOT/err" >/dev/null
  [[ ! -e $FAKE/argv ]] || fail "refused task dir reached docker: $bad"
  grep -q -- 'below ~/.cache/claude-design/' "$ROOT/err" || fail "refusal message for $bad: $(<"$ROOT/err")"
done
[[ ! -e $ROOT/outside/review.json && ! -e $task/layout/review.json ]] || fail "review.json written outside a task dir"

long=$(printf 'a._-%.0s' {1..32})
for bad in "$base/has space" "$base/${long}x"; do
  mkdir -p -- "$bad"
  for cmd in publish wait status finish; do
    reset
    expect 2 dr "$cmd" "$bad" <<<"$manifest" 2>"$ROOT/err" >/dev/null
    [[ ! -e $FAKE/argv ]] || fail "$cmd with a refused task dir name reached docker: $bad"
    grep -q -- 'name may hold only' "$ROOT/err" || fail "name refusal message: $(<"$ROOT/err")"
  done
  rmdir -- "$bad"
done
mkdir -p -- "$base/$long"
reset
dr publish "$base/$long" <<<"$manifest" >/dev/null 2>&1 || fail "publish with a 128-character task dir name"
[[ $(<"$FAKE/task") == "$long" ]] || fail "DR_TASK for a long name: $(<"$FAKE/task")"
rm -rf -- "${base:?}/$long"

mkdir -p -- "$ROOT/home2/.cache" "$ROOT/elsewhere/t"
ln -s -- "$ROOT/elsewhere" "$ROOT/home2/.cache/claude-design"
reset
expect 2 env HOME="$ROOT/home2" bash "$DR" publish "$ROOT/home2/.cache/claude-design/t" <<<"$manifest" 2>/dev/null >/dev/null
[[ ! -e $FAKE/argv && ! -e $ROOT/elsewhere/t/review.json ]] || fail "symlinked base accepted"

reset
expect 1 dr publish "$base/missing" <<<"$manifest" 2>/dev/null >/dev/null

reset
touch -- "$FAKE/down"
echo '{}' >"$task/review.json"
expect 1 dr publish "$task" <<<"$manifest" 2>"$ROOT/err" >/dev/null
grep -q -- 'docker daemon is not reachable' "$ROOT/err" || fail "unreachable docker message: $(<"$ROOT/err")"
expect 1 dr wait "$task" 2>/dev/null
expect 1 dr status "$task" 2>/dev/null
expect 1 dr finish "$task" 2>/dev/null
[[ -f $task/review.json ]] || fail "finish without docker deleted the task dir"
rm -- "$FAKE/down"

reset
printf 'dead1\ndead2\n' >"$FAKE/exited"
dr publish "$task" <<<"$manifest" >/dev/null 2>&1 || fail "publish with exited containers"
grep -qx -- 'rm dead1 dead2' "$FAKE/argv" || fail "publish left exited containers: $(<"$FAKE/argv")"

reset
printf 'gone1\n' >"$FAKE/exited"
touch -- "$FAKE/rm_fails"
dr publish "$task" <<<"$manifest" >/dev/null 2>&1 || fail "publish aborted by an exited container removed concurrently"

reset
echo running >"$FAKE/state"
echo '{"task":"t1","revision":1,"verdict":"approve"}' >"$FAKE/result"
out=$(dr wait "$task") || fail "wait exit status"
[[ $out == '{"task":"t1","revision":1,"verdict":"approve"}' ]] || fail "wait output: $out"
grep -qx -- "exec $name design-review-server ctl wait" "$FAKE/argv" || fail "ctl wait not called"

reset
expect 1 dr wait "$task" 2>"$ROOT/err"
[[ $(<"$ROOT/err") == 'design-review: no page for t1' ]] || fail "wait without container message: $(<"$ROOT/err")"

reset
echo running >"$FAKE/state"
touch -- "$FAKE/wait_stops"
expect 1 dr wait "$task" 2>"$ROOT/err" >/dev/null
[[ $(<"$ROOT/err") == 'design-review: no page for t1' ]] || fail "wait on a container that stopped: $(<"$ROOT/err")"

reset
echo running >"$FAKE/state"
touch -- "$FAKE/wait_fails"
expect 1 dr wait "$task" 2>"$ROOT/err" >/dev/null
[[ $(<"$ROOT/err") == 'design-review-server: server not reachable' ]] || fail "failed ctl wait: $(<"$ROOT/err")"

# expect_status <what> <line>: `status` prints <line> and exits 0.
expect_status() {
  out=$(dr status "$task" 2>"$ROOT/err") || fail "$1: status exit status: $(<"$ROOT/err")"
  [[ $out == "$2" ]] || fail "$1: status: $out"
}
approved='{"task":"t1","revision":1,"stage":"layout","verdict":"approve","variant":null,"comment":"a \"b\" \\ ü","comments":[]}'
approved_status="{\"state\":\"approve\",\"revision\":1,\"result\":$approved}"
gone='{"state":"gone"}'

reset
rm -f -- "$task/verdict.json"
expect_status "no page and no verdict" "$gone"
out=$(dr status "$base/missing") || fail "status of a missing task dir"
[[ $out == "$gone" && ! -e $base/missing ]] || fail "status of a missing task dir: $out"

echo running >"$FAKE/state"
echo '{"state":"open","revision":1}' >"$FAKE/status"
expect_status "open page" '{"state":"open","revision":1}'
[[ ! -e $task/verdict.json ]] || fail "status saved an open page"
echo "$approved_status" >"$FAKE/status"
for _ in 1 2; do
  expect_status "approved page" "$approved_status"
  [[ $(<"$task/verdict.json") == "$approved" ]] || fail "status saved: $(<"$task/verdict.json")"
done
touch -- "$FAKE/status_stops"
expect_status "page that ends before the exec" "$approved_status"
expect_status "page gone after a status" "$approved_status"

reset
echo running >"$FAKE/state"
echo "$gone" >"$FAKE/status"
expect_status "running page without a revision" "$gone"

reset
echo running >"$FAKE/state"
touch -- "$FAKE/status_fails"
expect 1 dr status "$task" >"$ROOT/out" 2>"$ROOT/err"
[[ ! -s $ROOT/out && $(<"$ROOT/err") == 'design-review-server: server not reachable' ]] || fail "failed ctl status: $(<"$ROOT/out") $(<"$ROOT/err")"

reset
rm -- "$task/verdict.json"
echo running >"$FAKE/state"
echo '{"task":"t1","revision":1,"verdict":"none"}' >"$FAKE/result"
dr wait "$task" >/dev/null || fail "wait without a verdict"
[[ ! -e $task/verdict.json ]] || fail "wait saved verdict none"
echo "$approved" >"$FAKE/result"
[[ $(dr wait "$task") == "$approved" ]] || fail "wait changed the verdict"
rm -- "$FAKE/state"
expect_status "page gone after a wait" "$approved_status"

reset
dr publish "$task" <<<"$manifest" >/dev/null 2>&1 || fail "publish after a verdict"
[[ ! -e $task/verdict.json && ! -e $FAKE/incoming/verdict.json ]] || fail "publish kept the verdict of an earlier page"
echo "$task/verdict.json" >"$FAKE/late"
dr publish "$task" <<<"$manifest" >/dev/null 2>&1 || fail "publish during a verdict"
rm -- "$FAKE/state"
expect_status "page gone after a new publish" "$gone"

echo "$approved" >"$ROOT/victim"
ln -s -- "$ROOT/victim" "$task/verdict.json"
expect_status "symlinked verdict" "$gone"
rm -- "$task/verdict.json"
for bad in '' 'not json' '[1]' '{"verdict":"none","revision":1}' '{"verdict":"approve"}' "$approved$approved"; do
  printf '%s\n' "$bad" >"$task/verdict.json"
  expect_status "saved verdict $bad" "$gone"
done

rm -- "$task/verdict.json"
mkdir -- "$task/verdict.json"
echo running >"$FAKE/state"
echo "$approved_status" >"$FAKE/status"
[[ $(dr wait "$task" 2>"$ROOT/err") == "$approved" ]] || fail "wait swallowed a verdict it could not save"
grep -q -- 'could not be saved' "$ROOT/err" || fail "unsaved verdict message: $(<"$ROOT/err")"
expect_status "verdict that cannot be saved" "$approved_status"
[[ -z $(find "$task" -name ".verdict.json.*") ]] || fail "failed save left a temp file"
rmdir -- "$task/verdict.json"

reset
echo running >"$FAKE/state"
printf 'dead1\n' >"$FAKE/exited"
out=$(dr finish "$task" 2>/dev/null) || fail "finish exit status"
[[ -z $out ]] || fail "finish stdout: $out"
grep -qx -- "exec $name design-review-server ctl finish" "$FAKE/argv" || fail "ctl finish not called"
grep -qx -- "rm -f $name" "$FAKE/argv" || fail "finish did not remove the container"
grep -qx -- 'rm dead1' "$FAKE/argv" || fail "finish left exited containers"
[[ ! -e $FAKE/state ]] || fail "container still there"
[[ ! -e $task ]] || fail "finish kept a task dir with only review.json"

for keep in PRODUCT.md DESIGN.md; do
  reset
  mkdir -p -- "$task"
  echo '{}' >"$task/review.json"
  touch -- "$task/$keep"
  dr finish "$task" || fail "finish with $keep"
  [[ -e $task/$keep ]] || fail "finish deleted a task dir with $keep"
  rm -rf -- "$task"
done

reset
mkdir -p -- "$task"
echo '{}' >"$task/review.json"
ln -s -- nowhere "$task/PRODUCT.md"
dr finish "$task" || fail "finish with a dangling PRODUCT.md"
[[ -d $task ]] || fail "finish deleted a task dir with a dangling PRODUCT.md symlink"
rm -rf -- "$task"

reset
mkdir -p -- "$task"
echo '{}' >"$ROOT/outside/r.json"
ln -s -- "$ROOT/outside/r.json" "$task/review.json"
dr finish "$task" || fail "finish with a symlinked review.json"
[[ -d $task ]] || fail "finish deleted a task dir whose review.json is a symlink"
rm -rf -- "$task"

reset
mkdir -p -- "$task"
echo '{}' >"$task/review.json"
printf 'gone1\n' >"$FAKE/exited"
touch -- "$FAKE/rm_fails"
dr finish "$task" 2>/dev/null || fail "finish aborted by an exited container removed concurrently"
[[ ! -e $task ]] || fail "finish kept the task dir after a concurrent removal"

reset
mkdir -p -- "$task"
touch -- "$task/spec.md"
echo created >"$FAKE/state"
dr finish "$task" || fail "finish on a stopped container"
! grep -q -- 'ctl finish' "$FAKE/argv" || fail "ctl finish called on a stopped container"
grep -qx -- "rm -f $name" "$FAKE/argv" || fail "stopped container not removed by finish"

reset
echo running >"$FAKE/state"
touch -- "$FAKE/finish_fails"
dr finish "$task" 2>/dev/null >/dev/null || fail "finish with a failing ctl finish"
grep -qx -- "rm -f $name" "$FAKE/argv" || fail "container kept after a failing ctl finish"

reset
dr finish "$task" || fail "finish without a container"
[[ -e $task/spec.md ]] || fail "finish deleted a task dir without review.json"
! grep -q -- '^rm -f' "$FAKE/argv" || fail "finish removed a missing container"

expect 2 dr bogus "$task" 2>/dev/null
expect 2 dr publish 2>/dev/null </dev/null
expect 2 dr publish '' 2>"$ROOT/err" </dev/null
[[ $(<"$ROOT/err") == usage:* ]] || fail "empty task dir message: $(<"$ROOT/err")"

[[ ! -e $FAKE/relay ]] || fail "request to the relay without the option: $(<"$FAKE/relay")"

export REVIEW_HOST=review.example.com REVIEW_FRAME_HOST=review-frame.example.com REVIEW_PORT=18701 REVIEW_LOCAL_ONLY=
no_answer='design-review: the review relay did not answer, so this is the local URL.'
is_excluded='design-review: claude.review.localOnly keeps this review on this machine.'
mkdir -p -- "$task"

# publish_from <dir>: publishes with <dir> as the working directory, into $out and $ROOT/err.
publish_from() {
  rm -rf -- "$FAKE/argv" "$FAKE/incoming"
  out=$(cd -- "$1" && dr publish "$task" <<<"$manifest" 2>"$ROOT/err") || fail "publish from $1: $(<"$ROOT/err")"
}
# expect_local <what> <line before the tunnel command or ''>: the last publish printed the local form.
expect_local() {
  [[ $out == "http://$(<"$FAKE/id").localhost:29123/?t=$(<"$FAKE/token")" ]] || fail "$1: url: $out"
  [[ $(sed '1,/^revision /d' "$ROOT/err") == "${2:+$2$'\n'}$tunnel" ]] || fail "$1: stderr: $(<"$ROOT/err")"
}
expect_public() {
  [[ $out == "https://review.example.com/$(<"$FAKE/id")/?t=$(<"$FAKE/token")" ]] || fail "$1: url: $out"
  ((${#out} == 51 + ${#REVIEW_HOST})) || fail "$1: url length: ${#out}"
  [[ $(tail -n1 -- "$ROOT/err") == revision* ]] || fail "$1: stderr: $(<"$ROOT/err")"
}
# expect_unregistered <what>: no public host in the container and no request.
expect_unregistered() {
  [[ ! -s $FAKE/public ]] || fail "$1: container got $(<"$FAKE/public")"
  [[ -z $(requests) ]] || fail "$1: $(requests)"
}
# requests: the requests to the tunnel since argv was last removed.
requests() { grep -- '^relay' "$FAKE/argv" || true; }

work=$ROOT/work
mkdir -p -- "$work/plain" "$work/plain-notes"
git init -q -b main "$work/repo"
git -C "$work/repo" worktree add -q --orphan -b linked "$work/linked"
mkdir -- "$work/repo/sub"

reset
publish_from "$work/plain"
expect_public "relayed publish"
id=$(<"$FAKE/id") frame=$(<"$FAKE/frame")
[[ $(<"$FAKE/public") == $'REVIEW_PUBLIC_HOST=review.example.com\nREVIEW_PUBLIC_FRAME_HOST=review-frame.example.com' ]] || fail "public hosts: $(<"$FAKE/public")"
[[ $(<"$FAKE/body") == "{\"port\":29123,\"frame\":\"$frame\"}" ]] || fail "PUT body: $(<"$FAKE/body")"
[[ $(<"$FAKE/relay") == "-s -o /dev/null -w %{http_code} --noproxy * --max-time 10 -X PUT -H Authorization: Bearer claude-jail --json @- http://127.0.0.1:18701/v1/reviews/$id" ]] ||
  fail "PUT: $(<"$FAKE/relay")"

rm -- "$FAKE/body"
publish_from "$work/plain"
expect_public "second relayed publish"
[[ $(requests) == "relay PUT $id" ]] || fail "second relayed publish: $(requests)"
[[ $(<"$FAKE/body") == "{\"port\":29123,\"frame\":\"$frame\"}" ]] || fail "second PUT body: $(<"$FAKE/body")"

rm -- "$FAKE/argv"
echo '{"task":"t1","revision":2,"verdict":"feedback"}' >"$FAKE/result"
dr wait "$task" >/dev/null || fail "wait on a relayed page"
[[ -z $(requests) ]] || fail "request after a verdict: $(requests)"

# expect_replaced <what>: the last publish ended the relayed page $id before it copied to a new local container.
expect_replaced() {
  [[ $(grep -o -- '^exec .* finish\|^relay .*\|^rm .*\|^create\|^cp' "$FAKE/argv") == "exec $name design-review-server ctl finish
relay DELETE $id
rm -f $name
create
cp" ]] || fail "$1: $(<"$FAKE/argv")"
  [[ ! -s $FAKE/public && $(<"$FAKE/id") != "$id" ]] || fail "$1: relayed container kept"
}

REVIEW_LOCAL_ONLY=$work publish_from "$work/plain"
expect_local "page excluded since" "$is_excluded"
expect_replaced "page excluded since"

for answer in 204 503 000; do
  reset
  publish_from "$work/plain"
  id=$(<"$FAKE/id")
  CLAUDE_REVIEW=local FAKE_RELAY=$answer publish_from "$work/plain"
  expect_local "page forced local since, answer $answer" ''
  expect_replaced "page forced local since, answer $answer"
done

reset
publish_from "$work/plain"
id=$(<"$FAKE/id")
rm -- "$FAKE/argv"
FAKE_RELAY=000 dr finish "$task" 2>/dev/null || fail "finish with a tunnel that does not answer"
[[ $(grep -v -- '^info\|^container\|^ps' "$FAKE/argv") == "exec $name design-review-server ctl finish
relay DELETE $id
rm -f $name" ]] || fail "finish of a relayed page: $(<"$FAKE/argv")"
mkdir -p -- "$task"

for answer in 503 000; do
  reset
  FAKE_RELAY=$answer publish_from "$work/plain"
  expect_local "relay answer $answer" "$no_answer"
done

reset
CLAUDE_REVIEW=local publish_from "$work/plain"
expect_local "forced local" ''
expect_unregistered "forced local"
publish_from "$work/plain"
expect_local "running page without a public host" ''
expect_unregistered "running page without a public host"

for dir in plain repo/sub linked; do
  reset
  REVIEW_LOCAL_ONLY=$'/nowhere\n'$work/plain$'\n'$work/repo$'\n' publish_from "$work/$dir"
  expect_local "excluded $dir" "$is_excluded"
  expect_unregistered "excluded $dir"
done
reset
GIT_DIR=$work/linked/.git GIT_WORK_TREE=$work/linked REVIEW_LOCAL_ONLY=$work/plain publish_from "$work/plain"
expect_local "excluded with GIT_DIR set" "$is_excluded"
reset
git init -q "$work/other"
GIT_COMMON_DIR=$work/other/.git REVIEW_LOCAL_ONLY=$work/repo publish_from "$work/linked"
expect_local "excluded linked worktree with GIT_COMMON_DIR set" "$is_excluded"
reset
GIT_CEILING_DIRECTORIES=$work/repo REVIEW_LOCAL_ONLY=/nowhere publish_from "$work/repo/sub"
expect_public "repository below a ceiling directory"
mkdir -p -- "$work/broken/sub"
echo 'gitdir: /nowhere' >"$work/broken/.git"
mkdir -- "$work/dangling"
ln -s -- /nowhere "$work/dangling/.git"
for dir in broken broken/sub dangling; do
  reset
  REVIEW_LOCAL_ONLY=/nowhere publish_from "$work/$dir"
  expect_local "unreadable repository $dir" "$is_excluded"
  expect_unregistered "unreadable repository $dir"
done
git init -q --bare "$work/bare/.bare"
echo 'gitdir: ./.bare' >"$work/bare/.git"
reset
REVIEW_LOCAL_ONLY=/nowhere publish_from "$work/bare"
expect_public "bare repository with an unrelated entry"
reset
REVIEW_LOCAL_ONLY=$work/bare publish_from "$work/bare"
expect_local "excluded bare repository" "$is_excluded"
reset
publish_from "$work/broken"
expect_public "unreadable repository without localOnly"
reset
REVIEW_LOCAL_ONLY=/nowhere publish_from "$work/plain"
expect_public "directory outside of a repository"

reset
publish_from "$work/plain"
id=$(<"$FAKE/id")
rm -- "$FAKE/argv" "$FAKE/image"
CLAUDE_REVIEW=local DESIGN_REVIEW_IMAGE_STREAM=false dr publish "$task" <<<"$manifest" >/dev/null 2>&1 &&
  fail "publish without an image succeeded"
[[ $(requests) == "relay DELETE $id" ]] || fail "public page without an image: $(<"$FAKE/argv")"
grep -qx -- "rm -f $name" "$FAKE/argv" || fail "public page kept without an image: $(<"$FAKE/argv")"
touch -- "$FAKE/image"

reset
REVIEW_LOCAL_ONLY=$work/plain publish_from "$work/plain-notes"
expect_public "sibling of an excluded directory"

id=$(<"$FAKE/id")
echo exited >"$FAKE/state"
echo "$name" >"$FAKE/exited"
publish_from "$work/plain"
[[ $(requests) == "relay DELETE $id"$'\n'"relay PUT $(<"$FAKE/id")" ]] || fail "publish over an exited relayed page: $(requests)"

id=$(<"$FAKE/id")
rm -- "$FAKE/argv" "$FAKE/exited"
touch -- "$FAKE/wait_exits"
expect 1 dr wait "$task" 2>/dev/null
[[ $(requests) == "relay DELETE $id" ]] || fail "wait on a relayed page that exits: $(requests)"
rm -- "$FAKE/argv"
expect 1 dr wait "$task" 2>/dev/null
[[ $(requests) == "relay DELETE $id" ]] || fail "wait on an exited relayed page: $(requests)"

printf '%s\n' "design-review.test.sh: ok"
