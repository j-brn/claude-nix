# claude-gateway: run CLIProxyAPI on 127.0.0.1 for jailed sessions.
# Holds the config, login and commands; gateway-limits.sh and gateway-offer.sh are joined in front of it.

write_config() {
  local config=$1 auth=$2 key token='' url models file=${CLAUDE_GATEWAY_HETZNER_KEY_FILE:-}

  { key=$(read_state "$STATE/api-key") && [[ $key =~ ^[0-9a-f]{64}$ ]]; } || {
    err "claude-gateway: $STATE/api-key is malformed."
    exit 1
  }
  if [[ -z $file ]]; then
    :
  elif [[ ! -f $file || ! -r $file ]]; then
    err "claude-gateway: $file is not readable; starting without the Hetzner upstream."
  # RFC 6750 b64token, safe in a YAML double-quoted scalar; the size test allows one trailing newline.
  elif token=$(<"$file") && [[ $token =~ ^[A-Za-z0-9._~+/-]+=*$ && $(stat -c %s -- "$file") -le $((${#token} + 1)) ]]; then
    url=${CLAUDE_GATEWAY_HETZNER_URL:?}
    read -ra models <<<"${CLAUDE_GATEWAY_HETZNER_MODELS:?}"
  else
    token=''
    err "claude-gateway: $file does not hold a well-formed bearer token; starting without the Hetzner upstream."
  fi
  printf '%s\n' \
    'host: "127.0.0.1"' \
    "port: ${CLAUDE_GATEWAY_PORT:?}" \
    'remote-management:' \
    '  allow-remote: false' \
    '  secret-key: ""' \
    '  disable-control-panel: true' \
    '  disable-auto-update-panel: true' \
    'ws-auth: true' \
    "auth-dir: \"$auth\"" \
    'api-keys:' \
    "  - \"$key\"" \
    'debug: false' \
    'request-log: false' \
    'logging-to-file: false' \
    'usage-statistics-enabled: false' \
    'discovery:' \
    '  enabled: false' \
    'force-model-prefix: false' \
    'request-retry: 0' \
    'max-retry-credentials: 1' \
    'max-retry-interval: 0' \
    'claude-code:' \
    '  disable-cloaking-model-list: true' \
    'oauth-excluded-models:' \
    '  codex: ["claude-*"]' \
    '  antigravity: ["claude-*"]' \
    '  kimi: ["claude-*"]' \
    '  kimi-ai: ["claude-*"]' \
    '  xai: ["claude-*"]' \
    'streaming:' \
    '  bootstrap-retries: 0' >"$config"
  [[ -n $token ]] || return 0
  {
    # The first stage of the auto mode check stops at </block> and needs only a verdict, so the rule asks for no thinking there.
    # The second stage sends no stop sequence and is meant to think.
    printf '%s\n' 'payload:' '  default:' '    - models:' '        - name: "zai-org/GLM-5.3-Flash"' \
      '          match:' '            - "stop_sequences.0": "</block>"' '      params:' '        "thinking.type": "disabled"'
    printf '%s\n' 'claude-api-key:' "  - api-key: \"$token\"" "    base-url: \"$url\"" '    models:'
    # Without declared levels the gateway strips thinking and output_config.effort; these are all Claude Code sends.
    printf '      - name: "%s"\n        thinking:\n          levels: ["low", "medium", "high", "xhigh", "max"]\n' "${models[@]}"
    printf '%s\n' '    cloak:' '      mode: "never"'
  } >>"$config"
}

run() {
  local dir=$1 stats=()

  shift
  [[ ${CLAUDE_GATEWAY_STATS:-} != 1 ]] || stats=(CLAUDE_GATEWAY_STATS=1)
  cd -- "$dir" || exit
  exec env -i \
    HOME="$dir/home" \
    PATH="$PATH" \
    SSL_CERT_FILE="${SSL_CERT_FILE:-/etc/ssl/certs/ca-bundle.crt}" \
    NIX_SSL_CERT_FILE="${NIX_SSL_CERT_FILE:-/etc/ssl/certs/ca-bundle.crt}" \
    CLAUDE_GATEWAY_HETZNER_MODELS="${CLAUDE_GATEWAY_HETZNER_MODELS:-}" \
    CLAUDE_GATEWAY_HETZNER_VISION_MODELS="${CLAUDE_GATEWAY_HETZNER_VISION_MODELS:-}" \
    "${stats[@]}" \
    cli-proxy-api -config "$dir/config.yaml" -local-model "$@"
}

# Copies the accounts of one provider from a directory to the gateway's; fails when there is none.
install_accounts() (
  found=
  enter_state auth || exit

  for f in "$1"/*.json; do
    [[ $(jq -r '.type' "$f" 2>/dev/null) == "$2" ]] || continue
    store "./${f##*/}" "$(<"$f")" || exit
    found=1
  done
  # cli-proxy-api also exits 0 after a failed login.
  [[ -n $found ]] || {
    err "claude-gateway: the $2 login added or renewed no account in $STATE/auth."
    exit 1
  }
)

login() {
  local provider=$1 flag=-$1-login

  case $provider in
    claude | antigravity | kimi | kimi-ai | xai) ;;
    codex) flag=-codex-device-login ;;
    *) usage ;;
  esac
  create_key
  # Out of the sandboxed gateway's reach, since cli-proxy-api takes settings from its working directory and writes through links.
  # Global, since the trap runs after this function has ended.
  login_dir=$(mktemp -d -p "${XDG_RUNTIME_DIR:-/tmp}")
  trap 'rm -rf -- "$login_dir"' EXIT
  mkdir -- "$login_dir/auth" "$login_dir/home"
  write_config "$login_dir/config.yaml" "$login_dir/auth"
  (run "$login_dir" "$flag" -no-browser) || {
    err "claude-gateway: the $provider login failed."
    exit 1
  }
  install_accounts "$login_dir/auth" "$provider" || exit
  [[ ! -d $USAGE_DIR ]] || write_accounts || err "claude-gateway: the account is saved, but $USAGE_DIR/accounts.json was not written."
  systemctl --user try-restart claude-gateway ||
    err "claude-gateway: the account is saved, but the running gateway was not restarted; run systemctl --user try-restart claude-gateway."
}

# Also replaces a key that the launcher refuses: a link, a file with a second link or anything else but a file.
create_key() {
  local file=$STATE/api-key

  mkdir -p -- "$STATE/auth" "$STATE/home"
  [[ ! -L $file && -f $file && $(stat -c %h -- "$file") == 1 && $(read_state "$file") =~ ^[0-9a-f]{64}$ ]] ||
    store "$file" "$(od -An -vtx1 -N32 /dev/urandom | tr -d ' \n')"
}

usage() {
  err "usage: claude-gateway key|start|usage|watch|offer|login [claude|codex|antigravity|kimi|kimi-ai|xai]|reset <account> [<grant>]|stats [today|7d|30d|all] [--by account|model|project]"
  exit 2
}

main() {
  case ${1:-} in
    key)
      create_key
      ;;
    login)
      (($# <= 2)) || usage
      login "${2:-claude}"
      ;;
    start)
      [[ -f $STATE/api-key ]] || {
        err "claude-gateway: no $STATE/api-key; run claude-gateway key or login first."
        exit 1
      }
      write_config "$STATE/config.yaml" "$STATE/auth"
      if [[ ${CLAUDE_GATEWAY_STATS:-} == 1 || ${CLAUDE_GATEWAY_WATCH:-} == 1 ]]; then
        { mkdir -p -- "$USAGE_DIR" && write_accounts; } ||
          err "claude-gateway: $USAGE_DIR/accounts.json was not written; the statistics may name accounts by their files."
      fi
      run "$STATE"
      ;;
    usage)
      show_usage
      ;;
    watch)
      watch_usage
      ;;
    offer)
      (($# == 1)) || usage
      offer_reset
      ;;
    reset)
      (($# == 2 || $# == 3)) || usage
      use_reset "${@:2}"
      ;;
    stats)
      exec claude-gateway-stats stats --usage "$USAGE_DIR" --state "$STATE-stats" "${@:2}"
      ;;
    *)
      usage
      ;;
  esac
}

main "$@"
