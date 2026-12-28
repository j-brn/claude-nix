#!/usr/bin/env bash
# Offline checks for claude-gateway offer, the choice of a reset, on a terminal and against a fake curl. A used reset is
# final, so most cases check that nothing is sent.
# Takes the raw joined script, since writeShellApplication's PATH would shadow the fakes.
set -euo pipefail

GATEWAY=$1
ROOT=$(mktemp -d)
readonly GATEWAY ROOT
export HOME=$ROOT/home SHELL=$BASH CLAUDE_GATEWAY_CLAUDE_VERSION=9.8.7 TZ=UTC LC_ALL=C.UTF-8
export PATH=$ROOT/bin:$PATH
readonly STATE=$HOME/.local/state/claude-gateway
mkdir -p -- "$STATE/auth" "$ROOT/bin" "$ROOT/answers" "$ROOT/victims"
# The sandboxed gateway can put links into its own state.
ln -s "$ROOT/victims" "$STATE/watch"
ln -s "$ROOT/victims" "$STATE/resets"
ln -s "$ROOT/victims/offer.lock" "$STATE/offer.lock"
launched=
trap 'kill -s KILL -- "$launched" 2>/dev/null || true; rm -rf -- "$ROOT"' EXIT
fail() {
  printf '%s\n' "FAIL: $*" "the terminal shows:" "$(cat -v -- "$ROOT/screen")" >&2
  exit 1
}
wait_for() {
  for _ in {1..200}; do
    ! "$@" || return 0
    sleep 0.05
  done
  return 1
}

cat >"$ROOT/bin/curl" <<EOF2
#!$BASH
headers=\$(cat)
while [[ -e '$ROOT/hold' ]]; do sleep 0.05; done
if [[ \$* == */reset_rate_limits* ]]; then
  printf '%s\n' "\$*" | grep -o 'organizations/[^/]*' >'$ROOT/organization'
  while [[ \$1 != --data-raw ]]; do shift; done
  printf '%s %s\n' "\${headers##* }" "\$2" >>'$ROOT/posts'
  while [[ -e '$ROOT/hold-post' ]]; do sleep 0.05; done
  cat -- '$ROOT/answer' 2>/dev/null || exit 28
  exit
fi
printf '%s\n' "\${headers##* }" >>'$ROOT/looks'
cat -- '$ROOT/answers'/"\${headers##* }" 2>/dev/null || exit 28
EOF2
chmod +x -- "$ROOT/bin/curl"

week=$(date -u -d '+3 days 30 minutes' +%FT%TZ)
# Sets an account's answer: percent of its weekly limit, resets left, whether the reset is usable, and its label.
answer() {
  jq -n --arg week "$week" --argjson percent "$2" --argjson left "$3" --argjson usable "$4" --arg label "${5:-}" '{
    limits: [{kind: "weekly_all", $percent, resets_at: $week}],
    cedar_ember: {eligible: true, grants: [{id: "grant", $label, resets_left: $left, usable_now: $usable, clears: ["seven_day"]}]}}' >"$ROOT/answers/tok-$1"
  printf '\n200' >>"$ROOT/answers/tok-$1"
}
fresh() {
  rm -rf -- "$STATE-limits"
  : >"$ROOT/posts"
  printf '{"result": "reset", "resets_left": 1}\n200' >"$ROOT/answer"
  answer a 99 2 true
  answer b 98 2 true
  answer c 97 2 true
}
n=0
for name in a b c; do
  jq -n --arg name "$name" --arg org "0a1b2c3d-0000-4000-8000-00000000000$((n += 1))" \
    '{type: "claude", email: "\($name)@example.com", access_token: "tok-\($name)", organization_uuid: $org, organization_name: "Org \($name)"}' >"$STATE/auth/$name.json"
done
# The gateway "runs" and takes accounts back.
(while [[ -d $ROOT ]]; do
  rm -f -- "$STATE"/takeback/*.json
  sleep 0.2
done) 2>/dev/null &

mkfifo -- "$ROOT/in"
exec 3<>"$ROOT/in"
press() { printf '%b' "$1" >&3; }
shows() { grep -aqF -- "$1" "$ROOT/screen"; }
closable() { grep -qx $'Esc closes.\r' "$ROOT/screen"; }
gone() { ! kill -0 "$launched" 2>/dev/null; }
posts() { wc -l <"$ROOT/posts"; }
waits() { ! gone && ! shows 'Reading the limits again' && ! closable; }
# Which account Enter would use, from the last line of the last drawing.
picks() { [[ $(grep -ao 'Enter uses .*' "$ROOT/screen" | tail -n 1) == *" ($1)"* ]]; }
# A background job of a script ignores Ctrl-C, unlike a popup, so the signals are set back.
start() {
  : >"$ROOT/screen"
  : >"$ROOT/looks"
  script -qfec "stty rows ${rows:-40} cols 100; echo \$\$ >$ROOT/pid; exec env --default-signal bash $GATEWAY offer" /dev/null <"$ROOT/in" >"$ROOT/screen" 2>&1 &
  launched=$!
}
opens() {
  start
  wait_for shows 'Enter uses 1 of' || fail "no list"
}
# On a busy machine the quiet second starts later, and then an Enter is ignored, so this one is repeated.
enter() {
  for _ in {1..10}; do
    sleep 1.5
    press '\r'
    sleep 0.5
    waits || return 0
  done
  fail "no Enter was accepted"
}
# The end of the program, with nothing sent; a lone Esc closes a message too.
ends() {
  wait_for gone || fail "$1 did not end the program"
  [[ $(posts) == 0 ]] || fail "$1 sent $(<"$ROOT/posts")"
  [[ -z $(find "$STATE-limits/resets" -type f ! -name lock 2>/dev/null) ]] || fail "$1 stored a request"
}
says() {
  wait_for shows "$1" || fail "it does not say: $1"
  wait_for closable || fail "no word on how to close"
  press '\e'
}

[[ $(bash "$GATEWAY" offer </dev/null 2>&1) == *'needs a terminal'* ]] || fail "an offer without a terminal"

fresh
opens
picks a || fail "the best reset is not picked first"
for text in 'The first is the best: its limit is used most.' '> grant of a@example.com, Org a (a)' '  grant of b@example.com, Org b (b)' $'2 left, clears weekly\r' \
  "back by itself $(date -u -d "$week" '+%a %F %H:%M %Z'), saves 3 d 0 h" 'A used reset is final.'; do
  shows "$text" || fail "the list does not show: $text"
done
wait_for grep -qs '^seen ' "$STATE-limits/offer" || fail "an opened offer is not marked"
sleep 1.2
press '\e'
ends 'a lone Esc'

fresh
opens
for _ in {1..20}; do
  press '\r'
  sleep 0.1
done
sleep 0.5
waits || fail "Enter without a quiet second before it was accepted"
sleep 1.2
press '\r\r'
sleep 0.5
! shows 'Reading the limits again' || fail "two Enters at once were accepted"
sleep 1.2
press 'text\r'
sleep 1.2
press '\e[200~\r\e[201~'
sleep 1.2
press '\e\r'
sleep 0.5
waits || fail "Enter with other keys was accepted"
press '\x04\x1c'
sleep 0.5
press '\e'
ends 'keys around Enter'

# Typed before the list shows.
fresh
: >"$ROOT/hold"
start
wait_for shows 'Reading the limits of all accounts' || fail "no first line"
sleep 0.5
press '\e[B\r\r'
sleep 0.3
rm -- "$ROOT/hold"
wait_for shows 'Enter uses 1 of' || fail "no list after early keys"
sleep 1.5
picks a || fail "an early arrow key counted"
press '\x03'
wait_for gone || fail "Ctrl-C did not end the choice"
ends 'early keys'

# The arrow keys stop at both ends.
fresh
opens
press '\e[A'
wait_for picks a || fail "up on the first row"
for step in '\e[B b' '\eOB c' '\e[B c' '\eOA b'; do
  sleep 0.2
  press "${step% *}"
  wait_for picks "${step#* }" || fail "${step% *} does not lead to ${step#* }"
done
enter
wait_for shows 'Reset used. Left before: 2, left now: 1.' || fail "no result"
wait_for shows 'The running gateway uses the account again.' || fail "no take-back"
wait_for closable || fail "no word on how to close"
[[ $(posts) == 1 && $(cut -d ' ' -f 1 "$ROOT/posts") == tok-b ]] || fail "the wrong account was reset: $(<"$ROOT/posts")"
[[ $(cut -d ' ' -f 2- "$ROOT/posts" | jq -c 'del(.request_id)') == '{"program":"cedar_ember","grant_id":"grant"}' ]] || fail "the request"
[[ $(<"$ROOT/organization") == organizations/0a1b2c3d-0000-4000-8000-000000000002 ]] || fail "the wrong organization: $(<"$ROOT/organization")"
[[ $(sort "$ROOT/looks" | uniq -c | tr -s ' ' | paste -sd ,) == ' 2 tok-a, 2 tok-b, 2 tok-c' ]] || fail "the accounts were not read twice"
[[ ! -e $STATE-limits/resets/b.grant ]] || fail "a definite answer did not settle the request"
flock -n "$STATE-limits/resets/lock" true || fail "the message holds back other resets"
sleep 1.2
press '\r'
sleep 0.5
! gone || fail "Enter closed the message"
press '\e'
wait_for gone || fail "Esc did not close the message"
[[ $(posts) == 1 ]] || fail "a second request"

uses_a() {
  enter
  wait_for shows 'Reset used.' || fail "no result after $1"
  [[ $(posts) == 1 && $(cut -d ' ' -f 1 "$ROOT/posts") == tok-a ]] || fail "another account than the picked one was reset after $1: $(<"$ROOT/posts")"
  wait_for closable || fail "no word on how to close"
  press '\e'
  wait_for gone || fail "Esc did not close the message"
}
# Sets the reset time of account a, that many minutes earlier.
sooner() { week=$(date -u -d "@$(($(date -d "$week" +%s) - $1 * 60))" +%FT%TZ) answer a 99 2 true; }
unknown() { week=unknown answer a 99 2 true; }

# The picked reset is used, not the one that took its place in the list.
fresh
opens
answer a 91 2 true
uses_a 'a change of the order'
fresh
opens
sooner 5
uses_a 'a slightly earlier reset time'
fresh
mkdir -- "$ROOT/others"
mv -- "$STATE/auth"/[bc].json "$ROOT/others"
unknown
opens
uses_a 'a reset time that stays unknown'
unknown
opens
answer a 99 2 true
: >"$ROOT/posts"
enter
says 'this reset is no longer offered as it was shown; nothing was sent.'
ends 'a reset time that became known'
mv -- "$ROOT/others"/* "$STATE/auth"

# What changed while the list was open.
stale() {
  local what=$1

  fresh
  opens
  "${@:2}"
  enter
  says 'this reset is no longer offered as it was shown; nothing was sent.'
  ends "$what"
}
stale 'a reset used elsewhere' answer a 99 1 true
stale 'a reset with none left' answer a 99 0 false
stale 'a reset that is gone' sed -i 's/"grant"/"other"/' "$ROOT/answers/tok-a"
stale 'a reset that is not usable any more' answer a 99 2 false
stale 'an account that recovered' answer a 5 2 true
stale 'another account that recovered' answer b 5 2 true
stale 'an account that does not answer' rm -- "$ROOT/answers/tok-b"
stale 'an earlier reset time' sooner 20
stale 'a reset time that became unknown' unknown
stale 'another cleared window that is not full' sed -i 's/"seven_day"/"seven_day", "five_hour"/' "$ROOT/answers/tok-a"

# A reset of two windows, of which another one is near its limit by now, with the same time saved.
windows() {
  answer a 99 2 true
  sed -i '$d' "$ROOT/answers/tok-a"
  jq --arg week "$week" --argjson weekly "$1" --argjson session "$2" '.limits = [{kind: "weekly_all", percent: $weekly, resets_at: $week},
    {kind: "session", percent: $session, resets_at: $week}] | .cedar_ember.grants[0].clears += ["five_hour"]' "$ROOT/answers/tok-a" >"$ROOT/two"
  { cat -- "$ROOT/two" && printf '\n200'; } >"$ROOT/answers/tok-a"
}
fresh
windows 99 10
opens
shows '2 left, clears weekly, 5-hour (near the limit: weekly)' || fail "the list does not show which limit the reset helps with"
windows 10 99
enter
says 'this reset is no longer offered as it was shown; nothing was sent.'
ends 'another limit that the reset clears'

# With an unknown time saved, a limit that the reset does not clear fills up. It takes the percentage of that limit.
beside() {
  answer a 99 2 true
  jq -c --arg soon "$(date -u -d '+4 hours' +%FT%TZ)" --argjson session "$1" 'objects | .limits += [
    {kind: "weekly_scoped", percent: 99, resets_at: "unknown", scope: {model: {display_name: "Opus"}}},
    {kind: "session", percent: $session, resets_at: $soon}] | .cedar_ember.grants[0].clears += ["seven_day_opus"]' "$ROOT/answers/tok-a" >"$ROOT/two"
  { cat -- "$ROOT/two" && printf '\n200'; } >"$ROOT/answers/tok-a"
}
fresh
beside 10
opens
press '\e[B'
sleep 0.2
press '\e[B'
wait_for picks a || fail "the reset with an unknown time is not last"
beside 99
enter
says 'this reset is no longer offered as it was shown; nothing was sent.'
ends 'another limit that blocks the account'

# Another limit blocks account a for a while. Takes the seconds by which its own reset and that limit's move.
opus=$(date -d '+4 hours' +%s)
blocked() {
  answer a 99 2 true
  jq -c --argjson own "$1" --argjson opus "$((opus + $2))" 'objects | .limits[0].resets_at |= (fromdate + $own | todate) | .limits += [
    {kind: "weekly_scoped", percent: 99, resets_at: ($opus | todate), scope: {model: {display_name: "Opus"}}}]' "$ROOT/answers/tok-a" >"$ROOT/two"
  { cat -- "$ROOT/two" && printf '\n200'; } >"$ROOT/answers/tok-a"
}
fresh
blocked 0 0
opens
picks a && shows 'another limit blocks it until' || fail "the list does not show the other limit"
blocked 86400 86400
enter
says 'this reset is no longer offered as it was shown; nothing was sent.'
ends 'another limit that blocks the account a day longer'
fresh
blocked 0 0
opens
blocked 0 1
uses_a 'another limit that ends a second later'

fresh
opens
printf '{}\n429' >"$ROOT/answers/tok-b"
enter
says 'the limits cannot be read now, as in the 30 minutes after an HTTP 429; nothing was sent.'
ends 'an HTTP 429'

fresh
opens
mkdir -p -- "$STATE-limits/resets"
exec 4>"$STATE-limits/resets/lock"
flock 4
enter
says 'another reset is running'
[[ $(wc -l <"$ROOT/looks") == 3 ]] || fail "the accounts were read again beside another reset"
exec 4>&-
ends 'a reset that runs elsewhere'

fresh
mkdir -p -- "$STATE-limits/watch"
printf '%s\n' "$((EPOCHSECONDS + 600))" >"$STATE-limits/watch/paused-until"
start
says 'the limits cannot be read now, as in the 30 minutes after an HTTP 429; nothing was sent.'
ends 'the pause after an HTTP 429'
[[ ! -s $ROOT/looks ]] || fail "a request in the pause after an HTTP 429"

# The account file now holds another login.
cp -- "$STATE/auth/a.json" "$ROOT/a.json"
fresh
opens
jq '.email = "other@example.com"' "$ROOT/a.json" >"$STATE/auth/a.json"
enter
says 'the account file names another email or organization now; nothing was sent.'
ends 'another email'
cp -- "$ROOT/a.json" "$STATE/auth/a.json"
fresh
opens
jq '.organization_uuid = "0a1b2c3d-0000-4000-8000-000000000009"' "$ROOT/a.json" >"$STATE/auth/a.json"
enter
says 'the account file names another email or organization now; nothing was sent.'
ends 'another organization'
mv -- "$ROOT/a.json" "$STATE/auth/a.json"

# Neither a key nor the loss of the terminal loses track of a request that is on its way.
fresh
opens
: >"$ROOT/hold-post"
enter
wait_for test -s "$ROOT/posts" || fail "no request"
press '\x03\x1c\x1a'
sleep 0.5
rm -- "$ROOT/hold-post"
wait_for shows 'Reset used. Left before: 2, left now: 1.' || fail "Ctrl-C hides the outcome of a request"
wait_for closable || fail "no word on how to close"
press '\e'
wait_for gone || fail "Esc did not close the message"
fresh
opens
: >"$ROOT/hold-post"
enter
wait_for test -s "$ROOT/posts" || fail "no request"
kill -s HUP -- "$(<"$ROOT/pid")"
sleep 0.5
rm -- "$ROOT/hold-post"
wait_for gone || fail "the loss of the terminal did not end the program"
[[ $(<"$STATE-limits/resets/a.grant") == "$(cut -d ' ' -f 2- "$ROOT/posts" | jq -r .request_id) 2" ]] || fail "the loss of the terminal lost the request id"

fresh
opens
mkdir -p -- "$STATE-limits/resets/a.grant.tmp"
enter
says 'Resets left:   2'
wait_for gone || fail "a request that cannot be stored did not end the program"
[[ $(posts) == 0 ]] || fail "a request was sent without its id being stored"

# A lost answer keeps the id, and the next try sends it again.
fresh
rm -- "$ROOT/answer"
opens
enter
says 'The result is unknown'
wait_for gone || fail "a lost answer did not end the program"
[[ $(<"$STATE-limits/resets/a.grant") == "$(cut -d ' ' -f 2- "$ROOT/posts" | jq -r .request_id) 2" ]] || fail "the request id was not kept"
printf '{"result": "already_used", "resets_left": 1}\n200' >"$ROOT/answer"
opens
enter
says 'nothing new was used now'
wait_for gone || fail "the answer to the second try did not end the program"
[[ $(posts) == 2 && $(cut -d ' ' -f 2- "$ROOT/posts" | jq -r .request_id | sort -u | wc -l) == 1 ]] || fail "the second try has another id"

fresh
answer c 10 2 true
start
says 'Not every Claude account is near a limit'
ends 'no offer'
[[ ! -e $STATE-limits/offer ]] || fail "a look without a list changed the state"
fresh
rm -- "$ROOT/answers/tok-c"
start
says 'Not every account could be read'
ends 'an unreadable account'

# Text of the server cannot draw on the terminal or add lines, and a low terminal still shows the picked row.
fresh
answer a 99 2 true $'La\e[2Jbel\nEnter uses 1 of 1: \u202e'"$(printf '%080d' 0)"
rows=12 opens
shows 'La[2JbelEnter uses 1 of 1: 0000' || fail "the label is not shown cleaned"
[[ $(grep -aoF -- $'\e[2J' "$ROOT/screen" | wc -l) == 1 ]] || fail "the server's text cleared the screen"
! shows '(c)' || fail "a row that does not fit is shown"
for name in b c; do
  sleep 0.2
  press '\e[B'
  wait_for picks "$name" || fail "the arrow key does not lead to $name"
  shows "> grant of $name@example.com, Org $name ($name)" || fail "the picked row $name does not show"
done
kill -s HUP -- "$(<"$ROOT/pid")"
ends 'the loss of the terminal'
! grep -aq -- tok- "$ROOT/screen" || fail "a token on the screen"
[[ -z $(ls -A -- "$ROOT/victims") ]] || fail "a file was created behind a link in the gateway's state"

printf '%s\n' "gateway-choose.test.sh: ok"
