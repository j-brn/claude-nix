#!/usr/bin/env bash
# Offline checks for gateway.sh against a fake cli-proxy-api, curl and systemctl.
# Takes the raw script, since writeShellApplication's PATH would shadow the fakes.
set -euo pipefail

GATEWAY=$1
ROOT=$(mktemp -d)
readonly GATEWAY ROOT
trap 'rm -rf -- "$ROOT"' EXIT
export HOME=$ROOT/home CLAUDE_GATEWAY_PORT=18317 LEAK=x
export SHELL=$BASH CLAUDE_GATEWAY_CLAUDE_VERSION=9.8.7
export PATH=$ROOT/bin:$PATH
readonly STATE=$HOME/.local/state/claude-gateway
mkdir -p -- "$HOME" "$ROOT/bin"
cat >"$ROOT/bin/cli-proxy-api" <<EOF
#!$BASH
printf '%s\n' "\$@" >'$ROOT/argv'
env >'$ROOT/env'
[[ "\$*" != *-login* || ! -e '$ROOT/account' ]] || cat -- '$ROOT/account' >'$STATE/auth/new.json'
EOF
cat >"$ROOT/bin/systemctl" <<EOF
#!$BASH
printf '%s\n' "\$*" >>'$ROOT/systemctl-argv'
[[ ! -e '$ROOT/systemctl-fails' ]]
EOF
chmod +x -- "$ROOT/bin/cli-proxy-api" "$ROOT/bin/systemctl"

gw() { bash "$GATEWAY" "$@"; }
fail() {
  printf '%s\n' "FAIL: $*" >&2
  exit 1
}

! gw start 2>/dev/null || fail "start without a key succeeded"
[[ ! -e $STATE/api-key ]] || fail "start created a key"

printf '{"type": "claude", "access_token": "1"}' >"$ROOT/account"
gw login

for d in "$STATE" "$STATE/auth" "$STATE/home"; do
  [[ $(stat -c %a -- "$d") == 700 ]] || fail "mode of $d"
done

for f in api-key login.yaml; do
  [[ $(stat -c %a -- "$STATE/$f") == 600 ]] || fail "mode of $f"
done
key=$(<"$STATE/api-key")
[[ $key =~ ^[0-9a-f]{64}$ ]] || fail "key format"
[[ $(<"$ROOT/argv") == "-config"$'\n'"$STATE/login.yaml"$'\n'"-local-model"$'\n'"-claude-login"$'\n'"-no-browser" ]] || fail "login argv"
[[ $(<"$ROOT/systemctl-argv") == "--user try-restart claude-gateway" ]] || fail "login did not restart the gateway once"

printf 'running config\n' >"$STATE/config.yaml"
n=1

for pair in claude:-claude-login codex:-codex-device-login antigravity:-antigravity-login \
  kimi:-kimi-login kimi-ai:-kimi-ai-login xai:-xai-login; do
  provider=${pair%%:*}
  rm -f -- "$STATE/auth/new.json"
  printf '{"type": "%s", "access_token": "%s"}' "$provider" "$((++n))" >"$ROOT/account"
  gw login "$provider" || fail "$provider login failed"
  [[ $(tail -n 2 -- "$ROOT/argv") == "${pair#*:}"$'\n'"-no-browser" ]] || fail "$provider login argv"
done
[[ $(<"$STATE/api-key") == "$key" ]] || fail "a later login changed the key"

: >"$ROOT/systemctl-argv"
! gw login xai 2>"$ROOT/stderr" || fail "a login that saved the same account again succeeded"
grep -qF -- 'added or renewed no account' "$ROOT/stderr" || fail "message of a login without an account"
! gw login codex 2>/dev/null || fail "a login that saved another provider's account succeeded"
mtime=$(stat -c %y -- "$STATE/auth/new.json")
rm -- "$ROOT/account"
! gw login xai 2>/dev/null || fail "a login that saved nothing succeeded"
! gw login gemini 2>/dev/null || fail "login accepted an unknown provider"
[[ ! -s $ROOT/systemctl-argv ]] || fail "a failed login restarted the gateway"
printf '{"type": "xai", "access_token": "renewed"}' >"$ROOT/account"
sed -i -- "\$a touch -d '$mtime' -- '$STATE/auth/new.json'" "$ROOT/bin/cli-proxy-api"
: >"$ROOT/systemctl-fails"
gw login xai 2>"$ROOT/stderr" || fail "a renewed account with the same mtime, or a failed restart, failed the login"
grep -qF -- 'not restarted' "$ROOT/stderr" || fail "message of a failed restart"
sed -i -- '$d' "$ROOT/bin/cli-proxy-api"
rm -- "$ROOT/systemctl-fails" "$STATE/auth/new.json"
[[ $(<"$STATE/config.yaml") == "running config" ]] || fail "login changed the running gateway's config"

gw start
grep -qx -- 'host: "127.0.0.1"' "$STATE/config.yaml" || fail "config not regenerated"
grep -qxF -- "  - \"$key\"" "$STATE/config.yaml" || fail "key missing from config"
grep -qx -- 'ws-auth: true' "$STATE/config.yaml" || fail "ws-auth not set"
[[ $(<"$ROOT/argv") == "-config"$'\n'"$STATE/config.yaml"$'\n'"-local-model" ]] || fail "start argv"
! grep -q -- '^LEAK=' "$ROOT/env" || fail "environment leaked"

exclusions='oauth-excluded-models:
  codex: ["claude-*"]
  antigravity: ["claude-*"]
  kimi: ["claude-*"]
  kimi-ai: ["claude-*"]
  xai: ["claude-*"]'
[[ $(<"$STATE/config.yaml") == *$'\n'"$exclusions"$'\n'* ]] || fail "Claude names are not kept from the other providers"
cp -- "$STATE/config.yaml" "$ROOT/plain.yaml"
export CLAUDE_GATEWAY_HETZNER_URL=https://inference.hetzner.com
export CLAUDE_GATEWAY_HETZNER_MODELS="zai-org/GLM-5.3 zai-org/GLM-5.3-Flash Aleph-Alpha/Bienenelfe-1 Qwen/Qwen4-35B-A3B"
export CLAUDE_GATEWAY_HETZNER_VISION_MODELS="zai-org/GLM-5.3-Flash Qwen/Qwen4-35B-A3B"
gw start 2>"$ROOT/stderr"
cmp -s -- "$ROOT/plain.yaml" "$STATE/config.yaml" || fail "config changed without a key file"
[[ ! -s $ROOT/stderr ]] || fail "stderr without a key file"
rm -f -- "$ROOT/argv"
CLAUDE_GATEWAY_HETZNER_KEY_FILE=$ROOT/absent gw start 2>"$ROOT/stderr" || fail "start with an absent key file failed"
[[ -e $ROOT/argv ]] || fail "gateway did not run with an absent key file"
cmp -s -- "$ROOT/plain.yaml" "$STATE/config.yaml" || fail "config changed with an absent key file"
grep -qxF -- "claude-gateway: $ROOT/absent is not readable; starting without the Hetzner upstream." "$ROOT/stderr" ||
  fail "absent key file message"
[[ $(grep -- '^CLAUDE_GATEWAY_' "$ROOT/env" | sort) == "CLAUDE_GATEWAY_HETZNER_MODELS=$CLAUDE_GATEWAY_HETZNER_MODELS
CLAUDE_GATEWAY_HETZNER_VISION_MODELS=$CLAUDE_GATEWAY_HETZNER_VISION_MODELS" ]] || fail "gateway variables of cli-proxy-api"

printf 'test-token-not-a-secret\n' >"$ROOT/hetzner-token"
rm -f -- "$STATE/config.yaml"
CLAUDE_GATEWAY_HETZNER_KEY_FILE=$ROOT/hetzner-token gw start
block='payload:
  default:
    - models:
        - name: "zai-org/GLM-5.3-Flash"
          match:
            - "stop_sequences.0": "</block>"
      params:
        "thinking.type": "disabled"
claude-api-key:
  - api-key: "test-token-not-a-secret"
    base-url: "https://inference.hetzner.com"
    models:
      - name: "zai-org/GLM-5.3"
        thinking:
          levels: ["low", "medium", "high", "xhigh", "max"]
      - name: "zai-org/GLM-5.3-Flash"
        thinking:
          levels: ["low", "medium", "high", "xhigh", "max"]
      - name: "Aleph-Alpha/Bienenelfe-1"
        thinking:
          levels: ["low", "medium", "high", "xhigh", "max"]
      - name: "Qwen/Qwen4-35B-A3B"
        thinking:
          levels: ["low", "medium", "high", "xhigh", "max"]
    cloak:
      mode: "never"'
[[ $(<"$STATE/config.yaml") == "$(<"$ROOT/plain.yaml")"$'\n'"$block" ]] || fail "Hetzner upstream block"
[[ $(stat -c %a -- "$STATE/config.yaml") == 600 ]] || fail "mode of config.yaml with a Hetzner token"

for token in 'zq9"zq9' $'zq9\nzq9' 'zq9 zq9' 'zq9\zq9' $'zq9\n' ''; do
  printf '%s' "$token" >"$ROOT/hetzner-token"
  [[ -n $token ]] && printf '\n' >>"$ROOT/hetzner-token"
  rm -f -- "$ROOT/argv"
  CLAUDE_GATEWAY_HETZNER_KEY_FILE=$ROOT/hetzner-token gw start 2>"$ROOT/stderr" || fail "start with malformed token ${token@Q} failed"
  [[ -e $ROOT/argv ]] || fail "gateway did not run with malformed token ${token@Q}"
  cmp -s -- "$ROOT/plain.yaml" "$STATE/config.yaml" || fail "malformed token ${token@Q} changed the config"
  grep -qxF -- "claude-gateway: $ROOT/hetzner-token does not hold a well-formed bearer token; starting without the Hetzner upstream." "$ROOT/stderr" ||
    fail "malformed token message"
  ! grep -q -- zq9 "$ROOT/stderr" || fail "malformed token in stderr"
done

printf 'nothex\n' >"$STATE/api-key"
! gw start 2>/dev/null || fail "start with a malformed key succeeded"
printf '{"type": "claude", "access_token": "2"}' >"$ROOT/account"
gw login
rm -- "$STATE/auth/new.json"
[[ $(<"$STATE/api-key") =~ ^[0-9a-f]{64}$ ]] || fail "login kept a malformed key"
! gw bogus 2>/dev/null || fail "unknown subcommand succeeded"

fresh=$ROOT/fresh/.local/state/claude-gateway
rm -f -- "$ROOT/argv"
HOME=$ROOT/fresh gw key
[[ $(stat -c %a -- "$fresh/api-key") == 600 ]] || fail "mode of the key from key"
fresh_key=$(<"$fresh/api-key")
[[ $fresh_key =~ ^[0-9a-f]{64}$ ]] || fail "key format from key"
HOME=$ROOT/fresh gw key
[[ $(<"$fresh/api-key") == "$fresh_key" ]] || fail "second key changed the key"
[[ ! -e $ROOT/argv ]] || fail "key ran cli-proxy-api"

! gw usage 2>/dev/null || fail "usage without accounts succeeded"

cat >"$ROOT/bin/curl" <<EOF
#!$BASH
[[ \$1 == -q ]] || exit 99
printf '%s\n' "\$@" >>'$ROOT/curl-argv'
env >>'$ROOT/curl-env'
headers=\$(cat)
while [[ -e '$ROOT/hold' ]]; do sleep 0.05; done
case "\$*" in
  */reset_rate_limits)
    while [[ \$1 != --data-raw ]]; do shift; done
    printf '%s\n' "\$2" >>'$ROOT/posts'
    [[ -e '$ROOT/answer' ]] || exit 28
    cat -- '$ROOT/answer'
    exit
    ;;
  *cedar_ember=1*)
    case \$headers in
      *tok-ok*) printf 'no such parameter\n400'; exit ;;
      *tok-empty*) printf '[]\n200'; exit ;;
      *tok-weird*) exit 28 ;;
    esac
    ;;
esac
case \$headers in
  *tok-ok*) cat -- '$ROOT/usage.json'; printf '\n200' ;;
  *tok-grants*) cat -- '$ROOT/grants.json'; printf '\n200' ;;
  *tok-nested*) printf '{"error": "bo\033[2Jom"}\n500' ;;
  *tok-weird*) printf 'not json\n200' ;;
  *tok-empty*) printf '{}\n200' ;;
  *) printf '{}\n401' ;;
esac
EOF
chmod +x -- "$ROOT/bin/curl"
cat >"$ROOT/usage.json" <<'EOF'
{"five_hour": {"utilization": 37.4, "resets_at": "2026-11-06T18:00:00.512345+00:00"},
 "seven_day": {"utilization": 8, "resets_at": "2026-11-11T09:00:00+00:00"},
 "seven_day_opus": null,
 "extra_usage": {"is_enabled": false, "utilization": null}}
EOF
printf '{"type": "claude", "email": "ok@example.com", "access_token": "tok-ok"}' >"$STATE/auth/claude-ok@example.com.json"
printf '{"type": "claude", "email": "old@example.com", "access_token": "tok-old"}' >"$STATE/auth/claude-0f00ba11-old@example.com.json"
printf '{"type": "claude", "email": "nested@example.com", "access_token": "", "token": {"access_token": "tok-nested"}}' >"$STATE/auth/claude-nested@example.com.json"
printf '{"type": "claude", "email": "", "access_token": "tok-weird"}' >"$STATE/auth/claude-weird.json"
printf '{"type": "claude", "email": "empty@example.com", "access_token": "tok-empty"}' >"$STATE/auth/claude-empty@example.com.json"
printf '{"type": "claude", "disabled": true, "email": "off@example.com", "access_token": "tok-off"}' >"$STATE/auth/claude-off@example.com.json"
printf '{"type": "codex", "email": "codex@example.com", "access_token": "tok-codex"}' >"$STATE/auth/codex-codex@example.com.json"
printf '{"type": "cla' >"$STATE/auth/claude-broken.json"
printf '{"access_token": "tok-typeless"}' >"$STATE/auth/claude-typeless.json"
printf '{"type": "kimi", "access_token": "tok-kimi"}' >"$STATE/auth/kimi-1.json"
org=0a1b2c3d-0000-4000-8000-00000000abcd
jq -n --arg org "$org" '{type: "claude", email: "grants@example.com", access_token: "tok-grants", organization_uuid: $org,
  organization_name: "Exa\u001b[31mmple\u202e Org"}' >"$STATE/auth/claude-grants.json"
cat >"$ROOT/grants.json" <<'EOF'
{"five_hour": {"utilization": 1, "resets_at": null},
 "limits": [
  {"kind": "session", "group": "session", "percent": 37.4, "resets_at": "2026-11-06T18:00:00.512345+00:00", "is_active": false},
  {"kind": "weekly_all", "group": "weekly", "resets_at": "$(touch /tmp/x)\u001b[2J"},
  {"kind": "weekly_scoped", "group": "weekly", "percent": 100, "resets_at": null, "scope": {"model": {"display_name": "Fa\u0007ble"}}},
  {"kind": "weekly_scoped", "group": "weekly", "percent": 5, "resets_at": null, "scope": "x"}],
 "cedar_ember": {"eligible": true, "at_limit": true, "exhausted": ["five_hour"], "grants": [
  {"id": "grant-a", "label": "Hol\u001b]0;x\u0007iday", "resets_total": 2, "resets_left": 2, "ends_at": "2026-11-11T09:00:00Z",
   "clears": ["five_hour", "seven_day"], "usable_now": true},
  {"id": "grant-b", "label": "", "resets_left": 1, "ends_at": null, "clears": ["seven_day_overage_included"], "usable_now": false,
   "unavailable_reason": "needs_limit"},
  {"id": "grant-c", "label": "Old", "resets_left": 0, "clears": [], "usable_now": false},
  {"id": "../evil", "label": "Bad", "resets_left": 1, "usable_now": true}]}}
EOF
expected="old@example.com (claude), account claude-0f00ba11-old@example.com
  token expired or revoked; run claude-gateway login again if it persists
claude-broken
  unreadable auth file
empty@example.com (claude), account claude-empty@example.com
  unexpected response
grants@example.com (claude, Exa[31mmple Org), account claude-grants
  5-hour              37%  resets Fri 2026-11-06 18:00 UTC
  weekly               --  resets at an unknown time
  weekly Fable       100%
  weekly ?             5%
  reset grant-a: Hol]0;xiday, 2 left, expires Wed 2026-11-11 09:00 UTC, clears 5-hour, weekly, usable now
  reset grant-b: 1 left, clears weekly Fable, not usable now: needs limit
  reset grant-c: Old, 0 left, clears nothing named, not usable now: none left
nested@example.com (claude), account claude-nested@example.com
  request failed: HTTP 500: {\"error\": \"bo[2Jom\"}
ok@example.com (claude), account claude-ok@example.com
  five_hour           37%  resets Fri 2026-11-06 18:00 UTC
  seven_day            8%  resets Wed 2026-11-11 09:00 UTC
claude-typeless
  unreadable auth file
no email (claude), account claude-weird
  unexpected response
codex@example.com (codex), account codex-codex@example.com
  signed in; limits not shown
no email (kimi), account kimi-1
  signed in; limits not shown"
# Exported variables of these names must not carry the secrets into other programs, nor an inherited xtrace into a trace.
out=$(env TZ=UTC LC_ALL=C.UTF-8 token=x row=x out=x SHELLOPTS=xtrace bash "$GATEWAY" usage 2>"$ROOT/stderr") || fail "usage exit status"
[[ $out == "$expected" ]] || fail "usage output: $out"
! grep -q -- tok- "$ROOT/stderr" || fail "a token in a trace"
grep -qx -- 'https://api.anthropic.com/api/oauth/usage' "$ROOT/curl-argv" || fail "usage URL"
grep -qx -- 'https://api.anthropic.com/api/oauth/usage?cedar_ember=1&skip_spend=1' "$ROOT/curl-argv" || fail "usage URL with resets"
grep -qx -- 'anthropic-beta: oauth-2025-04-20' "$ROOT/curl-argv" || fail "beta header"
grep -qx -- 'claude-cli/9.8.7 (external, cli)' "$ROOT/curl-argv" || fail "user agent"

# Waits until the screen shows a text; fails when reset ended without it.
shown() {
  local i

  for ((i = 0; i < 1200; i++)); do
    ! grep -qF -- "$1" "$ROOT/screen" || return 0
    [[ ! -e $ROOT/ended ]] || return 1
    sleep 0.05
  done
  return 1
}
# Types $queued before the usage request is answered, and one line at the prompt.
type_line() {
  if [[ -n ${queued:-} ]]; then
    printf '%s' "$queued"
    shown "${queued%$'\n'}" || true
    rm -- "$ROOT/hold"
  fi
  ! shown 'to use it: ' || printf '%s\n' "$1"
}
# Runs reset on a terminal of its own with one line typed at the prompt.
reset_tty() {
  local typed=$1 command

  shift
  rm -f -- "$ROOT/ended"
  : >"$ROOT/screen"
  [[ -z ${queued:-} ]] || : >"$ROOT/hold"
  printf -v command '%q ' bash "$GATEWAY" reset "$@"
  type_line "$typed" | {
    local rc=0

    TZ=UTC LC_ALL=C.UTF-8 script -qec "$command" /dev/null >>"$ROOT/screen" || rc=$?
    : >"$ROOT/ended"
    exit "$rc"
  }
}
# Stands in for the gateway's poller: logs what is in the take-back directory and empties it while the gateway "runs".
real_sleep=$(type -P sleep)
cat >"$ROOT/bin/sleep" <<EOF
#!$BASH
[[ \$1 == 0.5 ]] || exec '$real_sleep' "\$@"
stat -c '%a %n' -- '$STATE/takeback' '$STATE'/takeback/* >>'$ROOT/triggers'
[[ ! -e '$ROOT/running' ]] || rm -- '$STATE'/takeback/*
EOF
chmod +x -- "$ROOT/bin/sleep"
: >"$ROOT/running"
restart_hint='keeps refusing the account until systemctl --user restart claude-gateway.'
posts() { wc -l <"$ROOT/posts"; }
ids() { jq -r .request_id "$ROOT/posts" | sort -u | wc -l; }
: >"$ROOT/posts"
pending=$STATE/resets/claude-grants.grant-a
status() {
  local want=$1 got=0

  shift
  "$@" || got=$?
  [[ $got == "$want" ]] || fail "exit status $got instead of $want: $* $(cat -- "$ROOT/screen" "$ROOT/stderr")"
}

status 2 gw reset 2>/dev/null
status 1 gw reset claude-grants grant-a </dev/null 2>"$ROOT/stderr"
grep -qF -- 'needs a terminal' "$ROOT/stderr" || fail "message without a terminal"
status 2 reset_tty grant-a claude-grants '../evil'
status 2 reset_tty grant-a claude-grants grant-b
grep -qF -- 'grant-b is not a usable reset' "$ROOT/screen" || fail "message for an unusable grant"
status 2 reset_tty grant-a nobody@example.com
status 2 reset_tty grant-a codex@example.com
status 2 reset_tty grant-a ../auth/claude-grants
cp -- "$STATE/auth/claude-grants.json" "$STATE/auth/claude-twin.json"
status 2 reset_tty grant-a grants@example.com
grep -qF -- '  claude-twin' "$ROOT/screen" || fail "the accounts of an ambiguous email are not listed"
rm -- "$STATE/auth/claude-twin.json"
jq '.organization_uuid = "../../x"' "$STATE/auth/claude-grants.json" >"$STATE/auth/claude-badorg.json"
status 1 reset_tty grant-a claude-badorg grant-a
rm -- "$STATE/auth/claude-badorg.json"
jq '.access_token = "tok-old"' "$STATE/auth/claude-grants.json" >"$STATE/auth/claude-expired.json"
status 1 reset_tty grant-a claude-expired
grep -qF -- 'the token expired or was revoked' "$ROOT/screen" || fail "message of an expired token"
rm -- "$STATE/auth/claude-expired.json"
status 1 reset_tty yes claude-grants
status 1 reset_tty '' claude-grants
grep -qF -- 'nothing was sent' "$ROOT/screen" || fail "message of a missing confirmation"
[[ $(posts) == 0 && ! -e $pending ]] || fail "a refused reset sent or stored something"

for queued in $'grant-a\n' grant-a; do
  status 1 reset_tty '' claude-grants
  grep -qF -- 'nothing was sent' "$ROOT/screen" || fail "message after input from before the prompt"
  [[ $(posts) == 0 && ! -e $pending ]] || fail "input from before the prompt confirmed a reset"
done
unset queued

cp -- "$ROOT/grants.json" "$ROOT/grants.bak"
jq '.cedar_ember.grants[1].usable_now = true' "$ROOT/grants.bak" >"$ROOT/grants.json"
status 2 reset_tty grant-a claude-grants
grep -qF -- '2 usable resets, so name one' "$ROOT/screen" || fail "message for two usable grants"
[[ $(posts) == 0 ]] || fail "a request was sent although two grants are usable"

printf -v pad '%70s' ''
printf -v dots '%070d' 0
jq --arg pad "$pad" --arg dots "$dots" '.cedar_ember.grants[0] |= (.label = "La\($pad)bel\($dots)" | .clears = ["Cl\($pad)ear\($dots)"])' \
  "$ROOT/grants.bak" >"$ROOT/grants.json"
jq --arg pad "$pad" --arg dots "$dots" '.email = "Em\($pad)ail\($dots)" | .organization_name = "Or\($pad)g\($dots)"' \
  "$STATE/auth/claude-grants.json" >"$STATE/auth/claude-long.json"
status 1 reset_tty '' claude-long
zeros=${dots:0:54}

for line in "Account:       Em ail$zeros (claude-long)" "Organization:  Or g${zeros}00" "Reset:         grant-a (La bel$zeros), usable now" \
  "Clears:        Cl ear$zeros"; do
  grep -qxF -- "$line"$'\r' "$ROOT/screen" || fail "the confirmation does not show: $line"
done
jq --arg pad "$pad" --arg dots "$dots" '.cedar_ember.grants[0] |= (.usable_now = false | .unavailable_reason = "St\($pad)ate\($dots)")' \
  "$ROOT/grants.bak" >"$ROOT/grants.json"
mkdir -p -- "$STATE/resets"
printf '%s 2\n' 00000000-0000-4000-8000-000000000000 >"$pending"
status 1 reset_tty '' claude-grants
state="not usable now: St ate$dots"
grep -qF -- "), ${state:0:60}"$'\r' "$ROOT/screen" || fail "the confirmation does not cut the state"

for content in '' 'nonsense 2' '00000000-0000-4000-8000-000000000000'; do
  printf '%s\n' "$content" >"$pending"
  status 1 reset_tty grant-a claude-grants
  grep -qF -- "$pending is damaged" "$ROOT/screen" || fail "message for a damaged stored request"
done
rm -- "$pending" "$STATE/auth/claude-long.json"

# A grant id that looks like a request id must not stand in for a stored one that cannot be read.
uuid=0a1b2c3d-0000-4000-8000-000000000001
jq --arg id "$uuid" '.cedar_ember.grants |= [.[0] | .id = $id]' "$ROOT/grants.bak" >"$ROOT/grants.json"
: >"$STATE/resets/claude-grants.$uuid"
chmod 000 -- "$STATE/resets/claude-grants.$uuid"
status 1 reset_tty "$uuid" claude-grants
grep -qF -- 'is damaged' "$ROOT/screen" || fail "message for an unreadable stored request"
rm -f -- "$STATE/resets/claude-grants.$uuid"
mv -- "$ROOT/grants.bak" "$ROOT/grants.json"

: >"$STATE/resets/claude-grants.grant-z"
status 2 reset_tty grant-z claude-grants grant-z
grep -qF -- 'the grant is no longer listed' "$ROOT/screen" || fail "message for a stored request whose grant is gone"
rm -- "$STATE/resets/claude-grants.grant-z"
[[ $(posts) == 0 ]] || fail "a damaged or outdated stored request was sent"
mkdir -- "$pending.tmp"
status 1 reset_tty grant-a claude-grants
rmdir -- "$pending.tmp"
[[ $(posts) == 0 ]] || fail "a request was sent without its id being stored"

status 1 reset_tty grant-a claude-grants
[[ $(posts) == 1 ]] || fail "a timeout sent $(posts) requests"
[[ $(stat -c %a -- "$STATE/resets") == 700 && $(stat -c %a -- "$pending") == 600 ]] || fail "mode of the stored request"
[[ $(<"$pending") == "$(jq -r .request_id "$ROOT/posts") 2" ]] || fail "stored request"
[[ $(jq -c 'del(.request_id)' "$ROOT/posts") == '{"program":"cedar_ember","grant_id":"grant-a"}' ]] || fail "request body"
grep -qx -- "https://api.anthropic.com/api/organizations/$org/reset_rate_limits" "$ROOT/curl-argv" || fail "reset URL"
grep -qF -- 'The result is unknown' "$ROOT/screen" || fail "message of a timeout"

for word in grants@example.com claude-grants 'Exa[31mmple Org' '5-hour, weekly' 'Resets left:   2' 'is final'; do
  grep -qF -- "$word" "$ROOT/screen" || fail "the confirmation does not show $word"
done

# The request went through although its answer was lost: the grant now has one left and is not usable.
sed -i -- 's/"resets_left": 2/"resets_left": 1/; s/"usable_now": true}/"usable_now": false}/' "$ROOT/grants.json"
n=1

for answer in 'gateway error\n502' '{}\n200' 'not json\n200' '{"result": "unavailable"}\n200' '{"result": "cooldown"}\n200' \
  '{"result": "reset", "reason": "reset_unconfirmed"}\n200' '{}\n429' '{}\n401' '{}\n403' \
  '{"result": "not_limited"}\n200' '{"result": "ineligible"}\n200'; do
  printf '%b' "$answer" >"$ROOT/answer"
  status 1 reset_tty grant-a claude-grants
  [[ $(posts) == $((++n)) && $(ids) == 1 && -e $pending ]] || fail "a rerun after $answer did not keep the request id"
  grep -qF -- 'Left then: 2, left now: 1.' "$ROOT/screen" || fail "a rerun does not show both numbers"
  [[ $answer != *not_limited* && $answer != *ineligible* ]] || grep -qF -- 'still unresolved' "$ROOT/screen" ||
    fail "message after $answer to a rerun"
done
printf '{"result": "already_used", "resets_left": 1}\n200' >"$ROOT/answer"
status 0 reset_tty grant-a claude-grants grant-a
grep -qF -- 'nothing new was used now. Left before: 2, left now: 1.' "$ROOT/screen" || fail "result of an earlier request that went through"
! grep -qF -- 'Reset used' "$ROOT/screen" || fail "an earlier reset is reported as a new one"
[[ $(ids) == 1 && ! -e $pending ]] || fail "a definite answer did not settle the request"
[[ $(<"$ROOT/triggers") == "700 $STATE/takeback"$'\n'"600 $STATE/takeback/claude-grants.json" ]] || fail "take-back after an earlier reset"
grep -qF -- 'The running gateway uses the account again.' "$ROOT/screen" || fail "message of a take-back"
! grep -qF -- "$restart_hint" "$ROOT/screen" || fail "restart hint after a take-back"
rm -- "$ROOT/triggers" "$ROOT/running"

sed -i -- 's/"usable_now": false}/"usable_now": true}/' "$ROOT/grants.json"
n=1

for answer in '{}\n401' '{"result": "ineligible", "reason": "not_next_grant\\u001b[2J"}\n200' '{"result": "cooldown"}\n200' '{"result": "not_limited"}\n200'; do
  printf '%b' "$answer" >"$ROOT/answer"
  status 1 reset_tty grant-a grants@example.com
  [[ $(ids) == $((++n)) && ! -e $pending ]] || fail "$answer did not settle the request"
  grep -qF -- 'this request used nothing' "$ROOT/screen" || fail "message after $answer"
  ! grep -q -- $'\033' "$ROOT/screen" || fail "control characters on the screen after $answer"
done
printf '{}\n403' >"$ROOT/answer"
status 1 reset_tty grant-a grants@example.com
grep -qF -- 'The result is unknown' "$ROOT/screen" || fail "message of HTTP 403"
[[ -e $pending ]] || fail "HTTP 403 dropped the request id"
rm -- "$pending"
[[ ! -e $ROOT/triggers ]] || fail "take-back although nothing was reset"
printf '{"result": "reset", "resets_left": 0, "cleared": ["five_hour"]}\n200' >"$ROOT/answer"
status 0 reset_tty grant-a grants@example.com
grep -qF -- 'Reset used. Left before: 1, left now: 0.' "$ROOT/screen" || fail "result of a reset"
[[ $(wc -l <"$ROOT/triggers") == 40 && -z $(ls -- "$STATE/takeback") ]] || fail "take-back without a running gateway"
grep -qF -- "$restart_hint" "$ROOT/screen" || fail "message without a running gateway"
! grep -qF -- 'uses the account again' "$ROOT/screen" || fail "a take-back is reported without a running gateway"
! grep -q -- $'\033' "$ROOT/screen" || fail "control characters on the screen"
! grep -q -- tok- "$ROOT/curl-argv" "$ROOT/curl-env" "$ROOT/stderr" "$ROOT/screen" "$ROOT/posts" || fail "a token left the header"

printf '%s\n' "gateway.test.sh: ok"
