# claude-gateway: run CLIProxyAPI on 127.0.0.1 for jailed sessions.
# +ax: an inherited xtrace or allexport would put account tokens in a trace or in other programs' environment.
set +ax -euo pipefail

umask 077
readonly STATE=$HOME/.local/state/claude-gateway
readonly API=https://api.anthropic.com
readonly USAGE_WITH_RESETS="/api/oauth/usage?cedar_ember=1&skip_spend=1"

# Rows are joined with U+001F, which clean removes from every value.
# shellcheck disable=SC2016 # $status is a jq variable
readonly JQ_LIB='
def clean: tostring | gsub("[\\p{Cc}\\p{Cf}\\p{Zl}\\p{Zp}]"; "");
def brief: clean | gsub("\\p{Zs}+"; " ") | .[0:60];
def row: map(. // "" | clean) | join("\u001f");
def window: {five_hour: "5-hour", seven_day: "weekly", seven_day_opus: "weekly Opus",
  seven_day_sonnet: "weekly Sonnet", seven_day_overage_included: "weekly Fable"}[tostring] // .;
def windows: [.[]? | window | clean] | join(", ");
def account:
  [if .disabled == true then "disabled" else .type end, .email, .organization_name,
    (.organization_uuid | strings | select(test("\\A[0-9a-fA-F]{8}(-[0-9a-fA-F]{4}){3}-[0-9a-fA-F]{12}\\z"))) // "",
    (.access_token | select(. != "")) // (.token.access_token | select(. != "")) // ""] | row;
def limits:
  [.limits[]? | objects | select(.kind | type == "string") | [
    if .kind == "session" then "5-hour"
    elif .kind == "weekly_all" then "weekly"
    elif .kind == "weekly_scoped" then "weekly " + ((.scope.model.display_name)? // "?" | tostring)
    else .kind end, .percent, .resets_at]] as $limits
  | if $limits != [] then $limits[]
    else to_entries[] | select(.value | type == "object" and .utilization != null) | [.key, .value.utilization, .value.resets_at] end
  | [.[0], (.[1] | if type == "number" then "\(round)%" else "--" end), .[2]] | row;
def grants:
  .cedar_ember | objects | . as $status | .grants[]? | objects
  | select((.id | type == "string" and test("\\A[a-z0-9_-]{1,40}\\z")) and (.resets_left | type == "number" and . == floor and . >= 0 and . < 1e9))
  | [.id, .label, (.resets_left | floor), .ends_at, (.clears | windows),
    if .paused == true then "not usable now: paused"
    elif .resets_left == 0 then "not usable now: none left"
    elif .usable_now == true and $status.eligible != false then "usable now"
    else "not usable now: " + (.unavailable_reason
      // (if $status.cooldown_until != null then "cooldown"
        elif $status.eligible == false then $status.ineligible_reason // "not eligible"
        elif .use_requires_limit != false then "needs limit"
        else "unavailable" end) | tostring | gsub("_"; " ")) end] | row;
'

err() {
  printf '%s\n' "$*" >&2
}

write_config() {
  local config=$1 key token='' url models file=${CLAUDE_GATEWAY_HETZNER_KEY_FILE:-}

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
  local config=$1

  shift
  cd -- "$STATE" || exit
  exec env -i \
    HOME="$STATE/home" \
    PATH="$PATH" \
    SSL_CERT_FILE="${SSL_CERT_FILE:-/etc/ssl/certs/ca-bundle.crt}" \
    NIX_SSL_CERT_FILE="${NIX_SSL_CERT_FILE:-/etc/ssl/certs/ca-bundle.crt}" \
    CLAUDE_GATEWAY_HETZNER_MODELS="${CLAUDE_GATEWAY_HETZNER_MODELS:-}" \
    CLAUDE_GATEWAY_HETZNER_VISION_MODELS="${CLAUDE_GATEWAY_HETZNER_VISION_MODELS:-}" \
    cli-proxy-api -config "$config" -local-model "$@"
}

# Prints a digest line for each account file of one provider.
# shortcut: a token refresh by the running gateway changes a file too, so match the saved path if that ever hides a failed login.
account_digests() {
  local f

  for f in "$STATE"/auth/*.json; do
    [[ $(jq -r '.type' "$f" 2>/dev/null) == "$1" ]] || continue
    sha256sum -- "$f"
  done | sort
}

login() {
  local provider=$1 flag=-$1-login before after

  case $provider in
    claude | antigravity | kimi | kimi-ai | xai) ;;
    codex) flag=-codex-device-login ;;
    *) usage ;;
  esac
  create_key
  # Its own file: the running gateway reloads config.yaml by itself, and here the Hetzner key file is not known.
  write_config "$STATE/login.yaml"
  before=$(account_digests "$provider")
  (run "$STATE/login.yaml" "$flag" -no-browser) || {
    err "claude-gateway: the $provider login failed."
    exit 1
  }
  after=$(account_digests "$provider")
  # cli-proxy-api also exits 0 after a failed login.
  [[ -n $(comm -13 <(printf '%s\n' "$before") <(printf '%s\n' "$after")) ]] || {
    err "claude-gateway: the $provider login added or renewed no account in $STATE/auth."
    exit 1
  }
  systemctl --user try-restart claude-gateway ||
    err "claude-gateway: the account is saved, but the running gateway was not restarted; run systemctl --user try-restart claude-gateway."
}

clean() {
  printf '%s' "$1" | jq -Rrs "$JQ_LIB clean"
}

# Cleans server text for the confirmation, where a long or padded value could wrap into a line that looks like ours.
brief() {
  printf '%s' "$1" | jq -Rrs "$JQ_LIB brief"
}

when() {
  if [[ ! $1 =~ ^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9:.]+(Z|[+-][0-9:]+)$ ]] || ! date -d "$1" '+%a %F %H:%M %Z' 2>/dev/null; then
    echo "at an unknown time"
  fi
}

# Sets stem, type, email, org_name, org and token of the caller from one auth file.
# shellcheck disable=SC2034 # callers use them
load_account() {
  local +x row

  stem=${1##*/} stem=${stem%.json}
  row=$(jq -er "$JQ_LIB account" "$1" 2>/dev/null) || return 1
  IFS=$'\x1f' read -r type email org_name org token <<<"$row"
  [[ -n $type ]]
}

# Sends one request with the caller's token and sets the caller's out and code.
api() {
  local path=$1

  shift
  # Header via stdin keeps the token out of the process list; -q keeps a curlrc from tracing it.
  # Claude's endpoints answer only to the client's own user agent.
  out=$(printf 'Authorization: Bearer %s\n' "$token" |
    curl -q -sS --retry 0 --max-time 30 -H @- -H 'anthropic-beta: oauth-2025-04-20' -H 'Content-Type: application/json' \
      -A "claude-cli/${CLAUDE_GATEWAY_CLAUDE_VERSION:?} (external, cli)" -w '\n%{http_code}' "$@" "$API$path") || return 1
  code=${out##*$'\n'} out=${out%$'\n'*}
}

# Asks for the limits with the reset grants, and without them when that fails.
fetch_usage() {
  if api "$USAGE_WITH_RESETS"; then
    [[ $code != 401 ]] || return 0
    [[ $code != 200 || -z $(jq -r "$JQ_LIB limits" <<<"$out" 2>/dev/null) ]] || return 0
  fi
  api /api/oauth/usage
}

show_grants() {
  local id label left ends clears state

  while IFS=$'\x1f' read -r id label left ends clears state; do
    [[ -n $id ]] || continue
    printf '  reset %s: %s%s left%s, clears %s, %s\n' "$id" "${label:+$label, }" "$left" \
      "${ends:+, expires $(when "$ends")}" "${clears:-nothing named}" "$state"
  done <<<"$1"
}

show_usage() {
  local f stem type email org_name org lines label pct reset found=
  local +x token out code

  for f in "$STATE"/auth/*.json; do
    [[ -e $f ]] || continue

    # CLIProxyAPI picks the provider by the file's type field, not its name.
    if ! load_account "$f"; then
      printf '%s\n  unreadable auth file\n' "$(clean "$stem")"
      found=1
      continue
    fi
    [[ $type != disabled ]] || continue
    found=1
    printf '%s (%s), account %s\n' "${email:-no email}" "$type${org_name:+, $org_name}" "$(clean "$stem")"

    if [[ $type != claude ]]; then
      echo "  signed in; limits not shown"
      continue
    fi
    fetch_usage || {
      echo "  request failed"
      continue
    }

    case $code in
      200) ;;
      401)
        echo "  token expired or revoked; run claude-gateway login again if it persists"
        continue
        ;;
      *)
        printf '  request failed: HTTP %s: %s\n' "$code" "$(clean "${out:0:200}")"
        continue
        ;;
    esac

    if ! lines=$(jq -r "$JQ_LIB limits" <<<"$out" 2>/dev/null) || [[ -z $lines ]]; then
      echo "  unexpected response"
      continue
    fi

    while IFS=$'\x1f' read -r label pct reset; do
      printf '  %-18s %4s%s\n' "$label" "$pct" "${reset:+  resets $(when "$reset")}"
    done <<<"$lines"
    show_grants "$(jq -r "$JQ_LIB grants" <<<"$out" 2>/dev/null)"
  done
  [[ -n $found ]] || {
    err "claude-gateway: no account in $STATE/auth; run claude-gateway login first."
    exit 1
  }
}

# Sets the caller's account variables for the one Claude account with this file stem or email.
select_account() {
  local f matches=()

  for f in "$STATE"/auth/*.json; do
    [[ -e $f ]] && load_account "$f" && [[ $type == claude ]] || continue

    if [[ $stem == "$1" ]]; then
      matches=("$f")
      break
    fi
    [[ $email != "$1" ]] || matches+=("$f")
  done

  if ((${#matches[@]} != 1)); then
    err "claude-gateway: ${#matches[@]} Claude accounts match; name one by its account name, as claude-gateway usage shows it."

    for f in "${matches[@]}"; do
      f=${f##*/}
      err "  $(clean "${f%.json}")"
    done
    exit 2
  fi
  load_account "${matches[0]}" || {
    err "claude-gateway: the account file changed; try again."
    exit 1
  }
}

# Replaces a file; a crash leaves the old or the new content, never a part.
store() {
  printf '%s\n' "$2" >"$1.tmp"
  sync -- "$1.tmp"
  mv -f -- "$1.tmp" "$1"
  sync -- "${1%/*}"
}

unknown_result() {
  err "claude-gateway: $1"
  err "The result is unknown: the reset may have been used. Check claude-gateway usage first; the same command sends the same request id again."
  exit 1
}

# Sets the caller's grant, label, left, ends, clears and state to the one reset that can be sent.
pick_grant() {
  local rows row id candidates=()

  rows=$(jq -r "$JQ_LIB grants" <<<"$out" 2>/dev/null) || rows=

  while IFS= read -r row; do
    IFS=$'\x1f' read -r id label left ends clears state <<<"$row"
    [[ -n $id ]] || continue
    # An unanswered request may be the very reason why its grant is no longer usable.
    [[ $state == "usable now" || -e $STATE/resets/$stem.$id ]] || continue
    [[ -n $grant && $id != "$grant" ]] || candidates+=("$row")
  done <<<"$rows"

  if ((${#candidates[@]} != 1)); then
    if [[ -n $grant ]]; then
      err "claude-gateway: $grant is not a usable reset. Resets of this account:"
    else
      err "claude-gateway: ${#candidates[@]} usable resets, so name one. Resets of this account:"
    fi
    show_grants "$rows" >&2
    [[ -n $rows ]] || err "  none"
    [[ -z $grant || ! -e $STATE/resets/$stem.$grant ]] ||
      err "An earlier request for $grant got no definite answer, and the grant is no longer listed: it was probably used."
    exit 2
  fi
  IFS=$'\x1f' read -r grant label left ends clears state <<<"${candidates[0]}"
}

# Sends the confirmed reset of the caller. The request id is stored first and kept until an answer is definite,
# so that a rerun repeats the same request.
send_reset() {
  local request answer result reason

  [[ -n $earlier ]] || store "$pending" "$request_id $left"
  request=$(jq -nc --arg grant "$grant" --arg id "$request_id" '{program: "cedar_ember", grant_id: $grant, request_id: $id}')
  api "/api/organizations/$org/reset_rate_limits" --data-raw "$request" || unknown_result "the request got no answer."

  if [[ $code == 401 ]]; then
    [[ -n $earlier ]] || rm -f -- "$pending"
    err "claude-gateway: the token expired or was revoked; this request used nothing. Run claude-gateway login again if it persists."
    exit 1
  fi
  [[ $code == 200 ]] || unknown_result "HTTP $code: $(clean "${out:0:200}")"
  answer=$(jq -r "$JQ_LIB"'[.result, .reason, (.resets_left | numbers | tostring) // "unknown"] | row' <<<"$out" 2>/dev/null) ||
    unknown_result "unreadable answer."
  IFS=$'\x1f' read -r result reason left <<<"$answer"

  case $result:$reason in
    *:reset_unconfirmed | *:stamp_indeterminate) unknown_result "$result: $reason." ;;
    reset:* | already_used:*) ;;
    not_limited:* | ineligible:*)
      [[ -z $earlier ]] || {
        err "claude-gateway: refused: $result${reason:+ ($reason)}; this request used nothing. The earlier one is still unresolved and may have used the reset, so its id is kept; check claude-gateway usage."
        exit 1
      }
      ;;
    cooldown:*) [[ -z $earlier ]] || unknown_result "another reset is still in progress." ;;
    *) unknown_result "${result:-no result}${reason:+: $reason}." ;;
  esac
  rm -f -- "$pending"

  if [[ $result == reset || ($result == already_used && -n $earlier) ]]; then
    if [[ $result == reset ]]; then
      echo "Reset used. Left before: $before, left now: $left."
    else
      echo "The earlier request had already used this reset; nothing new was used now. Left before: $before, left now: $left. Run the command again to use another."
    fi
    echo "A gateway that already hit the limit keeps refusing the account until systemctl --user restart claude-gateway."
    return
  fi
  err "claude-gateway: refused: $result${reason:+ ($reason)}; this request used nothing."
  exit 1
}

use_reset() {
  local grant=${2:-} stem type email org_name org label left ends clears state
  local pending request_id='' earlier='' before answer lock
  local +x token out code

  [[ -z $grant || $grant =~ ^[a-z0-9_-]{1,40}$ ]] || {
    err "claude-gateway: malformed grant id."
    exit 2
  }
  [[ -t 0 && -t 1 ]] || {
    err "claude-gateway: reset asks for a confirmation and needs a terminal."
    exit 1
  }
  select_account "$1"
  [[ -n $org ]] || {
    err "claude-gateway: the account file holds no valid organization id; run claude-gateway login again."
    exit 1
  }
  mkdir -p -- "$STATE/resets"
  exec {lock}>"$STATE/resets/lock"
  flock -n "$lock" || {
    err "claude-gateway: another reset is running."
    exit 1
  }
  api "$USAGE_WITH_RESETS" || {
    err "claude-gateway: the usage request failed; nothing was used."
    exit 1
  }
  [[ $code != 401 ]] || {
    err "claude-gateway: the token expired or was revoked; nothing was used. Run claude-gateway login again if it persists."
    exit 1
  }
  [[ $code == 200 ]] || {
    err "claude-gateway: the usage request failed with HTTP $code; nothing was used."
    exit 1
  }
  pick_grant

  pending=$STATE/resets/$stem.$grant before=$left

  if [[ -e $pending ]]; then
    earlier=1
    read -r request_id before <"$pending" || true
    [[ $request_id =~ ^[0-9a-f-]{36}$ && $before =~ ^[0-9]+$ ]] || {
      err "claude-gateway: $pending is damaged; check claude-gateway usage, then remove it."
      exit 1
    }
  else
    request_id=$(</proc/sys/kernel/random/uuid)
  fi
  printf '%s\n' \
    "Account:       $(brief "${email:-no email}") ($(clean "$stem"))" \
    "Organization:  $(brief "${org_name:-$org}")" \
    "Reset:         $grant${label:+ ($(brief "$label"))}, $(brief "$state")" \
    "Clears:        $(brief "${clears:-nothing named}")" \
    "Resets left:   $left"
  [[ -z $earlier ]] ||
    echo "An earlier request for this reset got no definite answer and is sent again with the same id. Left then: $before, left now: $left."

  # Input from before the prompt confirms nothing. -n also reads a line that has no newline yet.
  while read -rs -d '' -n 4096 -t 0.1; do :; done
  printf 'A used reset is final. Type the grant id %s to use it: ' "$grant"
  read -r answer || answer=
  [[ $answer == "$grant" ]] || {
    err "claude-gateway: not confirmed; nothing was sent."
    exit 1
  }
  send_reset
}

create_key() {
  mkdir -p -- "$STATE/auth" "$STATE/home"
  [[ $(cat -- "$STATE/api-key" 2>/dev/null) =~ ^[0-9a-f]{64}$ ]] || od -An -vtx1 -N32 /dev/urandom | tr -d ' \n' >"$STATE/api-key"
}

usage() {
  err "usage: claude-gateway key|start|usage|login [claude|codex|antigravity|kimi|kimi-ai|xai]|reset <account> [<grant>]"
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
      write_config "$STATE/config.yaml"
      run "$STATE/config.yaml"
      ;;
    usage)
      show_usage
      ;;
    reset)
      (($# == 2 || $# == 3)) || usage
      use_reset "${@:2}"
      ;;
    *)
      usage
      ;;
  esac
}

main "$@"
