#!/usr/bin/env bash
# Offline checks for gateway.sh against a fake cli-proxy-api, curl and systemctl.
# Takes the raw script, since writeShellApplication's PATH would shadow the fakes.
set -euo pipefail

GATEWAY=$1
ROOT=$(mktemp -d)
readonly GATEWAY ROOT
trap 'rm -rf -- "$ROOT"' EXIT
export HOME=$ROOT/home XDG_RUNTIME_DIR=$ROOT/run CLAUDE_GATEWAY_PORT=18317 LEAK=x
export SHELL=$BASH CLAUDE_GATEWAY_CLAUDE_VERSION=9.8.7
export PATH=$ROOT/bin:$PATH
readonly STATE=$HOME/.local/state/claude-gateway
mkdir -p -- "$HOME" "$XDG_RUNTIME_DIR" "$ROOT/bin"
cat >"$ROOT/bin/cli-proxy-api" <<EOF
#!$BASH
printf '%s\n' "\$@" >'$ROOT/argv'
env >'$ROOT/env'
[[ "\$*" == *-login* ]] || exit 0
pwd -P >'$ROOT/login-dir'
auth=\$(sed -n 's/^auth-dir: "\(.*\)"$/\1/p' "\$2")
printf '%s\n' "\$auth" >'$ROOT/login-auth'
[[ ! -e '$ROOT/account' ]] || cat -- '$ROOT/account' >"\$auth/new.json"
EOF
cat >"$ROOT/bin/systemctl" <<EOF
#!$BASH
printf '%s\n' "\$*" >>'$ROOT/systemctl-argv'
[[ ! -e '$ROOT/systemctl-fails' ]]
EOF
chmod +x -- "$ROOT/bin/cli-proxy-api" "$ROOT/bin/systemctl"

gw() { timeout 20 bash "$GATEWAY" "$@"; }
fail() {
  printf '%s\n' "FAIL: $*" >&2
  exit 1
}

login_dir_gone() { [[ -z $(ls -A -- "$XDG_RUNTIME_DIR") ]] || fail "$1 left its temporary directory"; }

! gw start 2>/dev/null || fail "start without a key succeeded"
[[ ! -e $STATE/api-key ]] || fail "start created a key"

printf '{"type": "claude", "access_token": "1"}' >"$ROOT/account"
gw login
login_dir_gone "a login"

for d in "$STATE" "$STATE/auth" "$STATE/home"; do
  [[ $(stat -c %a -- "$d") == 700 ]] || fail "mode of $d"
done

for f in api-key auth/new.json; do
  [[ $(stat -c %a -- "$STATE/$f") == 600 ]] || fail "mode of $f"
done
[[ $(<"$STATE/auth/new.json") == "$(<"$ROOT/account")" ]] || fail "content of the saved account"
login_dir=$(<"$ROOT/login-dir")
[[ $login_dir == "$XDG_RUNTIME_DIR"/* ]] || fail "login ran in $login_dir"
grep -qxF -- "HOME=$login_dir/home" "$ROOT/env" || fail "home directory of login"
[[ $(<"$ROOT/login-auth") == "$login_dir/auth" ]] || fail "account directory of login"
key=$(<"$STATE/api-key")
[[ $key =~ ^[0-9a-f]{64}$ ]] || fail "key format"
[[ $(<"$ROOT/argv") == "-config"$'\n'"$login_dir/config.yaml"$'\n'"-local-model"$'\n'"-claude-login"$'\n'"-no-browser" ]] || fail "login argv"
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
! gw login codex 2>"$ROOT/stderr" || fail "a login that saved another provider's account succeeded"
grep -qF -- 'added or renewed no account' "$ROOT/stderr" || fail "message of a login without an account"
login_dir_gone "a failed login"
rm -- "$ROOT/account"
! gw login xai 2>/dev/null || fail "a login that saved nothing succeeded"
! gw login gemini 2>/dev/null || fail "login accepted an unknown provider"
[[ ! -s $ROOT/systemctl-argv ]] || fail "a failed login restarted the gateway"
printf '{"type": "xai", "access_token": "renewed"}' >"$ROOT/account"
: >"$ROOT/systemctl-fails"
gw login xai 2>"$ROOT/stderr" || fail "a failed restart failed the login"
grep -qF -- 'not restarted' "$ROOT/stderr" || fail "message of a failed restart"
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

CLAUDE_GATEWAY_STATS=0 CLAUDE_GATEWAY_WATCH=0 gw start
[[ $(echo "$STATE"*) == "$STATE" ]] || fail "directories for statistics that are off"
! grep -q -- '^CLAUDE_GATEWAY_STATS=' "$ROOT/env" || fail "statistics that are off reach cli-proxy-api"

jq -n '{type: "claude", email: "a@example.com", organization_name: "Exa\u001b[31mmple Org", access_token: "tok-a"}' >"$STATE/auth/claude-a.json"
printf '{"type": "codex", "disabled": true, "email": "off@example.com", "access_token": "tok-off"}' >"$STATE/auth/codex-off.json"
printf '{"type": "cla' >"$STATE/auth/claude-broken.json"
: >"$STATE/auth/claude-empty.json"
expected='[{"stem":"claude-a","type":"claude","email":"a@example.com","organization":"Exa[31mmple Org"},'
expected+='{"stem":"claude-broken","type":"","email":"","organization":""},'
expected+='{"stem":"claude-empty","type":"","email":"","organization":""},'
expected+='{"stem":"codex-off","type":"codex","email":"off@example.com","organization":""}'
CLAUDE_GATEWAY_STATS=1 gw start
[[ $(<"$STATE-usage/accounts.json") == "$expected]" ]] || fail "accounts.json after a start: $(<"$STATE-usage/accounts.json")"
grep -qx -- 'CLAUDE_GATEWAY_STATS=1' "$ROOT/env" || fail "statistics that are on do not reach cli-proxy-api"
[[ $(stat -c %a -- "$STATE-usage" "$STATE-usage/accounts.json" | paste -sd ' ') == "700 600" ]] ||
  fail "modes of the statistics files"

rm -r -- "$STATE-usage"
CLAUDE_GATEWAY_WATCH=1 gw start
[[ $(<"$STATE-usage/accounts.json") == "$expected]" ]] || fail "accounts.json for the usage report alone"
! grep -q -- '^CLAUDE_GATEWAY_\(WATCH\|STATS\)=' "$ROOT/env" || fail "the usage report reaches cli-proxy-api"

printf '{"type": "kimi", "access_token": "tok-kimi"}' >"$ROOT/account"
gw login kimi
[[ $(<"$STATE-usage/accounts.json") == "$expected,"'{"stem":"new","type":"kimi","email":"","organization":""}]' ]] ||
  fail "accounts.json after a login: $(<"$STATE-usage/accounts.json")"

# The sandboxed gateway can put links, FIFOs and other files anywhere below its state directory.
mkdir -- "$ROOT/victims" "$ROOT/victims/empty"
printf 'mine\n' >"$ROOT/victims/plain"
printf '%s\n' "$key" >"$ROOT/victims/key"
printf '{"type": "claude", "email": "victim@example.com"}' >"$ROOT/victims/account.json"
cp -r -- "$ROOT/victims" "$ROOT/kept"
victims() { diff -r -- "$ROOT/kept" "$ROOT/victims" >&2 || fail "$1 changed a file outside the state directory"; }
own_key() { [[ ! -L $STATE/api-key && $(stat -c '%h %a' -- "$STATE/api-key") == "1 600" && $(<"$STATE/api-key") =~ ^[0-9a-f]{64}$ ]] || fail "$1 kept the planted key"; }
printf '{"type": "claude", "access_token": "3"}' >"$ROOT/account"

ln -sf -- "$ROOT/victims/key" "$STATE/api-key"
! gw start 2>/dev/null || fail "start read the key through a link"
for command in key login; do
  for target in plain key; do
    ln -sf -- "$ROOT/victims/$target" "$STATE/api-key"
    gw "$command" || fail "$command with a link at api-key failed"
    victims "$command with a link at api-key"
    own_key "$command with a link at api-key"
  done
done
rm -- "$STATE/api-key"
mkfifo -- "$STATE/api-key"
gw key || fail "key with a FIFO at api-key failed"
[[ -f $STATE/api-key ]] || fail "key kept a FIFO at api-key"
ln -f -- "$STATE/api-key" "$ROOT/second-link"
gw key
own_key "key with a second link to api-key"

ln -sf -- "$ROOT/victims/plain" "$STATE/login.yaml"
gw login
victims "login with a link at login.yaml"
ln -sf -- "$ROOT/victims/account.json" "$STATE/auth/new.json"
gw login
victims "login with a link at an account file"
[[ ! -L $STATE/auth/new.json && $(<"$STATE/auth/new.json") == "$(<"$ROOT/account")" ]] || fail "login did not replace a link at an account file"

ln -sf -- "$ROOT/victims/account.json" "$STATE/auth/new.json"
mkfifo -- "$STATE/auth/pipe.json"
CLAUDE_GATEWAY_STATS=1 gw start || fail "start with a link and a FIFO as account files failed"
[[ $(<"$STATE-usage/accounts.json") == "$expected,"'{"stem":"new","type":"","email":"","organization":""},{"stem":"pipe","type":"","email":"","organization":""}]' ]] ||
  fail "accounts.json with a link and a FIFO as account files: $(<"$STATE-usage/accounts.json")"
rm -- "$STATE/auth/new.json" "$STATE/auth/pipe.json"

mv -- "$STATE/auth" "$ROOT/auth"
ln -s -- "$ROOT/victims/empty" "$STATE/auth"
! gw login 2>"$ROOT/stderr" || fail "login with a link at auth succeeded"
victims "login with a link at auth"
grep -qxF -- "claude-gateway: $STATE/auth is a link; remove it." "$ROOT/stderr" || fail "message of login with a link at auth"
ln -sfn -- "$ROOT/victims" "$STATE/auth"
rm -- "$ROOT/argv"
CLAUDE_GATEWAY_STATS=1 gw start 2>/dev/null || fail "start with a link at auth failed"
[[ -e $ROOT/argv ]] || fail "gateway did not run with a link at auth"
! grep -qF -- victim@example.com "$STATE-usage/accounts.json" || fail "accounts.json names an account behind a link at auth"
rm -- "$STATE/auth"
mv -- "$ROOT/auth" "$STATE/auth"

mkdir -- "$STATE-usage/accounts.json.tmp"
rm -- "$ROOT/argv"
CLAUDE_GATEWAY_STATS=1 gw start 2>"$ROOT/stderr" || fail "a failed accounts.json stopped the start"
[[ -e $ROOT/argv ]] || fail "gateway did not run after a failed accounts.json"
grep -qF -- 'accounts.json was not written' "$ROOT/stderr" || fail "message of a failed accounts.json"

printf '%s\n' "gateway.test.sh: ok"
