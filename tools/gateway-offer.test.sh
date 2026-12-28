#!/usr/bin/env bash
# Offline checks for gateway-offer.sh, the watch command, against a fake curl and a stand-in for the gateway's take-back.
# Takes the raw joined script, since writeShellApplication's PATH would shadow the fakes.
set -euo pipefail

GATEWAY=$1
ROOT=$(mktemp -d)
readonly GATEWAY ROOT
trap 'rm -rf -- "$ROOT"' EXIT
export HOME=$ROOT/home CLAUDE_GATEWAY_CLAUDE_VERSION=9.8.7 TZ=UTC LC_ALL=C.UTF-8
export PATH=$ROOT/bin:$PATH
readonly STATE=$HOME/.local/state/claude-gateway
mkdir -p -- "$STATE/auth" "$ROOT/bin" "$ROOT/answers"

# Answers with the file named like the token, and fails without one.
cat >"$ROOT/bin/curl" <<EOF
#!$BASH
headers=\$(cat)
printf '%s\n' "\${headers##* }" >>'$ROOT/calls'
cat -- '$ROOT/answers'/"\${headers##* }" 2>/dev/null || exit 28
EOF
# take_back polls with sleep; while the gateway "runs", its files are taken at the first poll.
cat >"$ROOT/bin/sleep" <<EOF
#!$BASH
[[ ! -e '$ROOT/running' ]] || for f in '$STATE'/takeback/*.json; do
  ! rm -- "\$f" 2>/dev/null || printf '%s\n' "\${f##*/}" >>'$ROOT/taken'
done
EOF
chmod +x -- "$ROOT/bin/curl" "$ROOT/bin/sleep"

gw() { bash "$GATEWAY" "$@"; }
fail() {
  printf '%s\n' "FAIL: $*" >&2
  exit 1
}
# Runs one look and sets how many requests it sent and which accounts the gateway took back.
look() {
  : >"$ROOT/calls"
  : >"$ROOT/taken"
  gw watch 2>"$ROOT/stderr" || fail "watch failed: $(<"$ROOT/stderr")"
  calls=$(wc -l <"$ROOT/calls") taken=$(sort "$ROOT/taken" | paste -sd ' ')
}
account() {
  jq -n --arg name "$1" '{type: "claude", email: "\($name)@example.com", access_token: "tok-\($name)"}' >"$STATE/auth/claude-$1.json"
}
# Sets the use of an account's 5-hour window and when the window resets.
session() {
  jq -n --argjson percent "$2" --arg reset "$(date -u -d "$3" +%FT%TZ)" \
    '{limits: [{kind: "session", percent: $percent, resets_at: $reset}]}' >"$ROOT/answers/tok-$1"
  printf '\n200' >>"$ROOT/answers/tok-$1"
}

look
[[ $(<"$STATE-report/limits.txt") == "No account is signed in to claude-gateway." ]] || fail "report without an account"

for name in ok old forbidden broken weird silent; do account "$name"; done
printf '{"type": "claude", "disabled": true, "access_token": "tok-off"}' >"$STATE/auth/claude-off.json"
printf '{"type": "codex", "email": "codex@example.com", "access_token": "tok-codex"}' >"$STATE/auth/codex-1.json"
cat >"$ROOT/answers/tok-ok" <<'EOF'
{"limits": [
  {"kind": "session", "percent": 37.6, "resets_at": "2026-11-06T20:00:00.512345+02:00"},
  {"kind": "weekly_all", "resets_at": "2026-11-11T09:00:00Z"},
  {"kind": "weekly_scoped", "percent": 0, "resets_at": "soon", "scope": {"model": {"display_name": "Fable"}}}]}
EOF
printf 200 >>"$ROOT/answers/tok-ok"
printf '{}\n401' >"$ROOT/answers/tok-old"
printf '{}\n403' >"$ROOT/answers/tok-forbidden"
printf '{}\n500' >"$ROOT/answers/tok-broken"
printf 'not json\n200' >"$ROOT/answers/tok-weird"
began=$EPOCHSECONDS
look
! grep -qx -e tok-off -e tok-codex "$ROOT/calls" || fail "a disabled or other account was asked"
[[ $(grep -cx tok-ok "$ROOT/calls") == 1 ]] || fail "an account was asked twice"
[[ $(<"$STATE-report/limits.txt") == "$(gw usage 2>/dev/null | sed 's/\(: HTTP [0-9]*\): .*/\1/')" ]] || fail "the report is not the text of usage without error texts: $(<"$STATE-report/limits.txt")"

for line in '  weekly               --  resets Wed 2026-11-11 09:00 UTC' '  token expired or revoked; run claude-gateway login again if it persists' \
  '  request failed: HTTP 403' '  request failed: HTTP 500' '  unexpected response' '  request failed'; do
  grep -qxF -- "$line" "$STATE-report/limits.txt" || fail "the report lacks: $line"
done
[[ $(jq -c --argjson from "$began" '.fetched_at |= (. >= $from and . <= now)' "$STATE-usage/limits.json") == \
  '{"fetched_at":true,"accounts":[{"stem":"claude-ok","limits":[{"name":"5-hour","percent":38,"resets_at":1793988000},{"name":"weekly Fable","percent":0,"resets_at":null}]}]}' ]] ||
  fail "limits.json: $(<"$STATE-usage/limits.json")"
[[ $(stat -c %a -- "$STATE-report" "$STATE-usage" "$STATE-limits/watch" "$STATE-report/limits.txt" "$STATE-usage/limits.json" | paste -sd ' ') == \
  "700 700 700 600 600" ]] || fail "modes of the written files"
! grep -rq -- tok- "$STATE-report" "$STATE-usage" "$STATE-limits/watch" "$ROOT/stderr" || fail "a token was written"

rm -- "$STATE"/auth/*
account a
account b
: >"$ROOT/running"
session a 95 '+2 hours'
session b 90 '+2 hours'
look
[[ -z $taken ]] || fail "take-back of a full account: $taken"
session a 89 '+5 hours'
look
[[ $taken == claude-a.json ]] || fail "no take-back after a window emptied early: $taken"
look
[[ $taken == claude-a.json ]] || fail "no second take-back at the next look: $taken"
look
[[ -z $taken ]] || fail "a third take-back: $taken"

rm -- "$ROOT/answers/tok-b"
look
session b 0 '+5 hours'
look
[[ $taken == claude-b.json ]] || fail "a failed request hid that a window emptied: $taken"
look

session a 100 '-1 minute'
session b 100 '-1 minute'
look
session a 1 '+5 hours'
session b 1 '+5 hours'
look
[[ -z $taken ]] || fail "take-back after an ordinary reset: $taken"

session a 100 '+2 hours'
session b 100 '+2 hours'
look
session a 2 '+5 hours'
session b 2 '+5 hours'
rm -- "$ROOT/running"
look
[[ $(grep -c 'did not take back' "$ROOT/stderr") == 2 ]] || fail "take-back without a running gateway: $(<"$ROOT/stderr")"
[[ $(jq -c '[.accounts[].limits[].percent]' "$STATE-usage/limits.json") == '[2,2]' ]] || fail "limits after a failed take-back"
: >"$ROOT/running"

cp -r -- "$STATE-report" "$STATE-usage" "$ROOT/"
printf '{}\n429' >"$ROOT/answers/tok-a"
look
[[ $taken == "claude-a.json claude-b.json" ]] || fail "no second take-back before a 429: $taken"
[[ $calls == 1 ]] || fail "$calls requests at a 429 instead of one"
grep -qF -- 'answered 429' "$ROOT/stderr" || fail "message of a 429"
session a 3 '+5 hours'
look
[[ $calls == 0 ]] || fail "a request during the pause after a 429"

for dir in report usage; do
  diff -r -- "$ROOT/claude-gateway-$dir" "$STATE-$dir" || fail "a 429 changed $dir"
done
left=$(($(<"$STATE-limits/watch/paused-until") - EPOCHSECONDS))
((left > 1700 && left <= 1800)) || fail "the pause after a 429 lasts $left s"
printf '%s\n' "$EPOCHSECONDS" >"$STATE-limits/watch/paused-until"
look
[[ $calls == 2 && $(jq -c '[.accounts[].limits[].percent]' "$STATE-usage/limits.json") == '[3,2]' ]] || fail "no request after the pause"

soon=$(date -u -d '+2 hours' +%FT%TZ) later=$(date -u -d '+5 hours' +%FT%TZ)
jq -n --arg soon "$soon" --arg later "$later" '{limits: [[100, $soon], [100, "2026-01-01T00:00:00Z"], [95, $later], [10, $later] | {kind: "weekly_scoped", percent: .[0], resets_at: .[1]}]}' \
  >"$ROOT/answers/tok-a"
printf '\n200' >>"$ROOT/answers/tok-a"
look
[[ $(jq '."claude-a"."weekly ?" | todate' "$STATE-limits/watch/full.json") == "\"$soon\"" ]] || fail "reset time of windows with one name: $(<"$STATE-limits/watch/full.json")"
[[ $(jq -c '[.accounts[0].limits[] | [.name, .percent, (.resets_at | todate)]]' "$STATE-usage/limits.json") == "[[\"weekly ?\",100,\"$soon\"]]" ]] ||
  fail "windows with one name in limits.json: $(<"$STATE-usage/limits.json")"
look
[[ -z $taken ]] || fail "take-back of an account with one of two windows of the same name full: $taken"

session a 95 '+2 hours'
session b 95 '+2 hours'
look
rm -r -- "$ROOT/claude-gateway-report" "$ROOT/claude-gateway-usage"
cp -r -- "$STATE-report" "$STATE-usage" "$ROOT/"
session a 1 '+5 hours'
printf '{}\n429' >"$ROOT/answers/tok-b"
look
[[ $calls == 2 && $taken == claude-a.json ]] || fail "take-back from the answers before a 429: $calls requests, $taken"
[[ $(jq -c 'map_values(has("5-hour"))' "$STATE-limits/watch/full.json") == '{"claude-a":false,"claude-b":true}' ]] ||
  fail "full windows after a 429: $(<"$STATE-limits/watch/full.json")"

for dir in report usage; do
  diff -r -- "$ROOT/claude-gateway-$dir" "$STATE-$dir" || fail "a 429 after an answer changed $dir"
done
look
[[ $calls == 0 && $taken == claude-a.json ]] || fail "no second take-back during the pause: $calls requests, $taken"

printf '%s\n' "$EPOCHSECONDS" >"$STATE-limits/watch/paused-until"
exec {lock}>"$STATE-limits/watch/lock"
flock "$lock"
look
[[ $calls == 0 && $(<"$ROOT/stderr") == 'claude-gateway: another watch is running.' ]] || fail "a second watch at the same time: $(<"$ROOT/stderr")"
exec {lock}>&-

printf '%s\n' "gateway-offer.test.sh: ok"
