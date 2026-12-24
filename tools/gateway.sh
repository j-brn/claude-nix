# claude-gateway: run CLIProxyAPI on 127.0.0.1 for jailed sessions.
set -euo pipefail

umask 077
readonly STATE=$HOME/.local/state/claude-gateway

err() {
  printf '%s\n' "$*" >&2
}

write_config() {
  local key token='' url models file=${CLAUDE_GATEWAY_HETZNER_KEY_FILE:-}

  key=$(<"$STATE/api-key")
  [[ $key =~ ^[0-9a-f]{64}$ ]] || {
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
    "auth-dir: \"$STATE/auth\"" \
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
    'streaming:' \
    '  bootstrap-retries: 0' >"$STATE/config.yaml"
  [[ -n $token ]] || return 0
  {
    printf '%s\n' 'claude-api-key:' "  - api-key: \"$token\"" "    base-url: \"$url\"" '    models:'
    # Without declared levels the gateway strips thinking and output_config.effort; these are all Claude Code sends.
    printf '      - name: "%s"\n        thinking:\n          levels: ["low", "medium", "high", "xhigh", "max"]\n' "${models[@]}"
    printf '%s\n' '    cloak:' '      mode: "never"'
  } >>"$STATE/config.yaml"
}

run() {
  cd -- "$STATE"
  exec env -i \
    HOME="$STATE/home" \
    PATH="$PATH" \
    SSL_CERT_FILE="${SSL_CERT_FILE:-/etc/ssl/certs/ca-bundle.crt}" \
    NIX_SSL_CERT_FILE="${NIX_SSL_CERT_FILE:-/etc/ssl/certs/ca-bundle.crt}" \
    cli-proxy-api -config "$STATE/config.yaml" -local-model "$@"
}

show_usage() {
  local f json type email token out code lines key pct reset found=

  for f in "$STATE"/auth/*.json; do
    [[ -e $f ]] || continue

    # CLIProxyAPI picks the provider by the file's type field, not its name.
    if ! json=$(<"$f") || ! type=$(jq -er 'if .disabled == true then "disabled" else .type // "" end' <<<"$json" 2>/dev/null); then
      printf '%s\n  unreadable auth file\n' "${f##*/}"
      found=1
      continue
    fi
    [[ $type == claude ]] || continue
    found=1
    email=$(jq -r --arg f "${f##*/}" '(.email | select(. != "")) // $f' <<<"$json")
    token=$(jq -r '(.access_token | select(. != "")) // (.token.access_token | select(. != "")) // ""' <<<"$json")
    printf '%s\n' "$email"
    # Header via stdin keeps the token out of the process list.
    out=$(printf 'Authorization: Bearer %s\n' "$token" |
      curl -sS --max-time 20 -H @- -H 'anthropic-beta: oauth-2025-04-20' -w '\n%{http_code}' https://api.anthropic.com/api/oauth/usage) ||
      {
        echo "  request failed"
        continue
      }
    code=${out##*$'\n'} out=${out%$'\n'*}

    case $code in
      200) ;;
      401)
        echo "  token expired or revoked; run claude-gateway login again if it persists"
        continue
        ;;
      *)
        printf '  request failed: HTTP %s: %s\n' "$code" "${out:0:200}"
        continue
        ;;
    esac

    if ! lines=$(jq -r 'to_entries[] | select(.value | type == "object" and .utilization != null) | [.key, (.value.utilization | round), .value.resets_at // ""] | @tsv' <<<"$out" 2>/dev/null) || [[ -z $lines ]]; then
      echo "  unexpected response"
      continue
    fi

    while IFS=$'\t' read -r key pct reset; do
      printf '  %-18s %3s%%%s\n' "$key" "$pct" "${reset:+  resets $(date -d "$reset" '+%a %F %H:%M %Z')}"
    done <<<"$lines"
  done
  [[ -n $found ]] || {
    err "claude-gateway: no claude.ai account in $STATE/auth; run claude-gateway login first."
    exit 1
  }
}

create_key() {
  mkdir -p -- "$STATE/auth" "$STATE/home"
  [[ $(cat -- "$STATE/api-key" 2>/dev/null) =~ ^[0-9a-f]{64}$ ]] || od -An -vtx1 -N32 /dev/urandom | tr -d ' \n' >"$STATE/api-key"
}

main() {
  case ${1:-} in
    key)
      create_key
      ;;
    login)
      create_key
      write_config
      run -claude-login -no-browser
      ;;
    start)
      [[ -f $STATE/api-key ]] || {
        err "claude-gateway: no $STATE/api-key; run claude-gateway key or login first."
        exit 1
      }
      write_config
      run
      ;;
    usage)
      show_usage
      ;;
    *)
      err "usage: claude-gateway key|login|start|usage"
      exit 2
      ;;
  esac
}

main "$@"
