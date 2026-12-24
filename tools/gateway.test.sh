#!/usr/bin/env bash
# Offline checks for gateway.sh against a fake cli-proxy-api and curl.
# Takes the raw script, since writeShellApplication's PATH would shadow the fakes.
set -euo pipefail

GATEWAY=$1
ROOT=$(mktemp -d)
readonly GATEWAY ROOT
trap 'rm -rf -- "$ROOT"' EXIT
export HOME=$ROOT/home CLAUDE_GATEWAY_PORT=18317 LEAK=x
export PATH=$ROOT/bin:$PATH
readonly STATE=$HOME/.local/state/claude-gateway
mkdir -p -- "$HOME" "$ROOT/bin"
printf '%s\n' "#!$BASH" "printf '%s\n' \"\$@\" > '$ROOT/argv'" "env > '$ROOT/env'" >"$ROOT/bin/cli-proxy-api"
chmod +x -- "$ROOT/bin/cli-proxy-api"

gw() { bash "$GATEWAY" "$@"; }
fail() {
  printf '%s\n' "FAIL: $*" >&2
  exit 1
}

! gw start 2>/dev/null || fail "start without a key succeeded"
[[ ! -e $STATE/api-key ]] || fail "start created a key"

gw login

for d in "$STATE" "$STATE/auth" "$STATE/home"; do
  [[ $(stat -c %a -- "$d") == 700 ]] || fail "mode of $d"
done

for f in api-key config.yaml; do
  [[ $(stat -c %a -- "$STATE/$f") == 600 ]] || fail "mode of $f"
done
key=$(<"$STATE/api-key")
[[ $key =~ ^[0-9a-f]{64}$ ]] || fail "key format"
[[ $(<"$ROOT/argv") == "-config"$'\n'"$STATE/config.yaml"$'\n'"-local-model"$'\n'"-claude-login"$'\n'"-no-browser" ]] || fail "login argv"

gw login
[[ $(<"$STATE/api-key") == "$key" ]] || fail "second login changed the key"

sed -i -- 's/^host: .*/host: "0.0.0.0"/' "$STATE/config.yaml"
gw start
grep -qx -- 'host: "127.0.0.1"' "$STATE/config.yaml" || fail "config not regenerated"
grep -qxF -- "  - \"$key\"" "$STATE/config.yaml" || fail "key missing from config"
grep -qx -- 'ws-auth: true' "$STATE/config.yaml" || fail "ws-auth not set"
[[ $(<"$ROOT/argv") == "-config"$'\n'"$STATE/config.yaml"$'\n'"-local-model" ]] || fail "start argv"
! grep -q -- '^LEAK=' "$ROOT/env" || fail "environment leaked"

cp -- "$STATE/config.yaml" "$ROOT/plain.yaml"
export CLAUDE_GATEWAY_HETZNER_URL=https://inference.hetzner.com
export CLAUDE_GATEWAY_HETZNER_MODELS="zai-org/GLM-5.3 zai-org/GLM-5.3-Flash Aleph-Alpha/Bienenelfe-1 Qwen/Qwen4-35B-A3B"
gw start 2>"$ROOT/stderr"
cmp -s -- "$ROOT/plain.yaml" "$STATE/config.yaml" || fail "config changed without a key file"
[[ ! -s $ROOT/stderr ]] || fail "stderr without a key file"
rm -f -- "$ROOT/argv"
CLAUDE_GATEWAY_HETZNER_KEY_FILE=$ROOT/absent gw start 2>"$ROOT/stderr" || fail "start with an absent key file failed"
[[ -e $ROOT/argv ]] || fail "gateway did not run with an absent key file"
cmp -s -- "$ROOT/plain.yaml" "$STATE/config.yaml" || fail "config changed with an absent key file"
grep -qxF -- "claude-gateway: $ROOT/absent is not readable; starting without the Hetzner upstream." "$ROOT/stderr" ||
  fail "absent key file message"
! grep -q -- '^CLAUDE_GATEWAY_' "$ROOT/env" || fail "gateway variables reached cli-proxy-api"

printf 'test-token-not-a-secret\n' >"$ROOT/hetzner-token"
rm -f -- "$STATE/config.yaml"
CLAUDE_GATEWAY_HETZNER_KEY_FILE=$ROOT/hetzner-token gw start
block='claude-api-key:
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
gw login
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
printf '%s\n' "\$@" >> '$ROOT/curl-argv'
case \$(cat) in
  *tok-ok*) cat -- '$ROOT/usage.json'; printf '\n200' ;;
  *tok-nested*) printf '{"error": "boom"}\n500' ;;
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
expected="old@example.com
  token expired or revoked; run claude-gateway login again if it persists
claude-broken.json
  unreadable auth file
empty@example.com
  unexpected response
nested@example.com
  request failed: HTTP 500: {\"error\": \"boom\"}
ok@example.com
  five_hour           37%  resets Fri 2026-11-06 18:00 UTC
  seven_day            8%  resets Wed 2026-11-11 09:00 UTC
claude-weird.json
  unexpected response"
out=$(TZ=UTC LC_ALL=C gw usage) || fail "usage exit status"
[[ $out == "$expected" ]] || fail "usage output: $out"
! grep -q -- tok- "$ROOT/curl-argv" || fail "token in curl argv"
grep -qx -- 'https://api.anthropic.com/api/oauth/usage' "$ROOT/curl-argv" || fail "usage URL"
grep -qx -- 'anthropic-beta: oauth-2025-04-20' "$ROOT/curl-argv" || fail "beta header"

printf '%s\n' "gateway.test.sh: ok"
