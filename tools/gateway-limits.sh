# claude-gateway: the shared start, the limits, grants and resets, and the account list; joined in front of gateway.sh.
# +ax: an inherited xtrace or allexport would put account tokens in a trace or in other programs' environment.
set +ax -euo pipefail

umask 077
readonly STATE=$HOME/.local/state/claude-gateway
readonly USAGE_DIR=$STATE-usage REPORT_DIR=$STATE-report LIMITS_DIR=$STATE-limits

err() {
  printf '%s\n' "$*" >&2
}

readonly API=https://api.anthropic.com
readonly RATE_LIMITED=75
readonly USAGE_WITH_RESETS="/api/oauth/usage?cedar_ember=1&skip_spend=1"

# Rows are joined with U+001F, which clean removes from every value.
# shellcheck disable=SC2016 # $status is a jq variable
readonly JQ_LIB='
def clean: tostring | gsub("[\\p{Cc}\\p{Cf}\\p{Zl}\\p{Zp}]"; "");
def brief: clean | gsub("\\p{Zs}+"; " ") | .[0:60];
def row: map(. // "" | clean) | join("\u001f");
def window: {five_hour: "5-hour", seven_day: "weekly", seven_day_opus: "weekly Opus",
  seven_day_sonnet: "weekly Sonnet", seven_day_overage_included: "weekly Fable"}[tostring] // .;
def account:
  [if .disabled == true then "disabled" else .type end, .email, .organization_name,
    (.organization_uuid | strings | select(test("\\A[0-9a-fA-F]{8}(-[0-9a-fA-F]{4}){3}-[0-9a-fA-F]{12}\\z"))) // "",
    (.access_token | select(. != "")) // (.token.access_token | select(. != "")) // ""] | row;
def epoch:
  (capture("\\A(?<time>[0-9-]{10}T[0-9:]{8})([.][0-9]+)?(?<sign>[Z+-])((?<hours>[0-9]{2}):(?<minutes>[0-9]{2}))?\\z")
    | (.time + "Z" | fromdateiso8601)
      - (if .sign == "Z" then 0 else (.hours | tonumber) * 3600 + (.minutes | tonumber) * 60 end) * (if .sign == "-" then -1 else 1 end))?
  // null;
# The windows, at most 20, as [name, rounded percent or null, reset time, percent or null].
def limit_list:
  [.limits[]? | objects | select(.kind | type == "string") | [
    if .kind == "session" then "5-hour"
    elif .kind == "weekly_all" then "weekly"
    elif .kind == "weekly_scoped" then "weekly " + ((.scope.model.display_name)? // "?" | tostring)
    else .kind end, .percent, .resets_at]] as $limits
  | limit(20; if $limits != [] then $limits[]
    else to_entries[] | select(.value | type == "object" and .utilization != null) | [(.key | window), .value.utilization, .value.resets_at] end)
  | (.[1] | numbers // null) as $percent
  | [(.[0] | clean), ($percent | if . == null then . else round end), .[2], $percent];
def limits: limit_list | [(.[0] | brief), (.[1] | if . == null then "--" else "\(.)%" end), .[2]] | row;
def answer_stem: input_filename | sub(".*/"; "") | sub("[.]json$"; "");
# The content of limits.json, from one answer per file, named for its account. The fullest of the windows that share a name
# stands for them, so an early reset of only one of them can go unseen.
def snapshot($now):
  {fetched_at: $now, accounts: [inputs | {
    stem: answer_stem,
    limits: [limit_list | select(.[1] != null) | {name: .[0], percent: .[1], resets_at: (.[2] | epoch)}]
      | group_by(.name) | map(max_by([.percent, .resets_at]))
  }]};
# The resets, at most 20, as [id, label, resets left, expiry, names of the windows it clears, state].
def grant_list:
  .cedar_ember | objects | . as $status | limit(20; .grants[]? | objects
  | select((.id | type == "string" and test("\\A[a-z0-9_-]{1,40}\\z")) and (.resets_left | type == "number" and . == floor and . >= 0 and . < 1e9)))
  | [.id, (.label // "" | brief), (.resets_left | floor), .ends_at, [.clears[]? | window | clean],
    if .paused == true then "not usable now: paused"
    elif .resets_left == 0 then "not usable now: none left"
    elif .usable_now == true and $status.eligible != false then "usable now"
    else "not usable now: " + (.unavailable_reason
      // (if $status.cooldown_until != null then "cooldown"
        elif $status.eligible == false then $status.ineligible_reason // "not eligible"
        elif .use_requires_limit != false then "needs limit"
        else "unavailable" end) | tostring | gsub("_"; " ") | brief) end];
def grants: grant_list | .[4] |= (join(", ") | brief) | row;
'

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
    [[ $code != 401 && $code != 429 ]] || return 0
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

# Prints the limits of all accounts. Given a directory, it keeps each readable answer there as <stem>.json,
# stops with RATE_LIMITED at a 429 and leaves out the text of other errors, since jailed sessions read the report.
show_usage() {
  local answers=${1:-} f stem type email org_name org lines label pct reset found=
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
    printf '%s (%s), account %s\n' "$(brief "${email:-no email}")" "$type${org_name:+, $(brief "$org_name")}" "$(clean "$stem")"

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
        [[ $code != 429 || -z $answers ]] || return "$RATE_LIMITED"
        [[ -n $answers ]] || code+=": $(clean "${out:0:200}")"
        printf '  request failed: HTTP %s\n' "$code"
        continue
        ;;
    esac

    if ! lines=$(jq -r "$JQ_LIB limits" <<<"$out" 2>/dev/null) || [[ -z $lines ]]; then
      echo "  unexpected response"
      continue
    fi
    [[ -z $answers ]] || printf '%s\n' "$out" >"$answers/$stem.json" || rm -f -- "$answers/$stem.json"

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

# Replaces a file; a crash leaves the old or the new content, never a part. The sandboxed gateway can write to $USAGE_DIR
# too: it may put a link in place of the temporary file or the target. conv=excl refuses every link at the former,
# noclobber not one to a device or FIFO; -T refuses a link to a directory at the latter.
store() {
  rm -f -- "$1.tmp" &&
    printf '%s\n' "$2" | dd conv=excl status=none of="$1.tmp" &&
    sync -- "$1.tmp" &&
    mv -fT -- "$1.tmp" "$1" &&
    sync -- "${1%/*}"
}

# Prints a file that the sandboxed gateway can replace, without following a link or waiting for a FIFO.
read_state() {
  dd iflag=nofollow,nonblock status=none if="$1"
}

# Changes to a directory below $STATE and creates it if needed; fails when it is a link. For use in a subshell.
enter_state() {
  local real

  real=$(cd -P -- "$STATE" && pwd -P) || return
  { mkdir -p -- "$STATE/$1" && cd -P -- "$STATE/$1"; } || return
  # The gateway can swap in a link at any time. bash's own pwd only repeats what cd resolved before it went there.
  [[ $(env pwd -P) == "$real/$1" ]] || {
    err "claude-gateway: $STATE/$1 is a link; remove it."
    return 1
  }
}

# Writes the names of all accounts, also disabled ones, for the usage statistics. An unreadable file gives its stem alone.
write_accounts() (
  accounts=''
  enter_state auth || exit

  for f in ./*.json; do
    [[ -e $f ]] || continue
    name=${f##*/} name=${name%.json}
    row=$(read_state "$f" 2>/dev/null | jq -e --arg stem "$name" "$JQ_LIB"'{$stem} + ({type, email, organization: .organization_name} | map_values(. // "" | clean))' 2>/dev/null) ||
      row=$(jq -n --arg stem "$name" '{$stem, type: "", email: "", organization: ""}') || exit
    accounts+=$row
  done
  accounts=$(jq -cs . <<<"$accounts") || exit
  store "$USAGE_DIR/accounts.json" "$accounts"
)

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
    [[ $state == "usable now" || -e $LIMITS_DIR/resets/$stem.$id ]] || continue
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
    [[ -z $grant || ! -e $LIMITS_DIR/resets/$stem.$grant ]] ||
      err "An earlier request for $grant got no definite answer, and the grant is no longer listed: it was probably used."
    exit 2
  fi
  IFS=$'\x1f' read -r grant label left ends clears state <<<"${candidates[0]}"
}

# Makes the running gateway use the account with this file stem again; fails when it does not react within 10 s.
# A subshell, so that the trap removes the trigger also when a signal ends the wait.
take_back() (
  trigger=./$1.json

  enter_state takeback || exit
  { rm -f -- "$trigger" && dd conv=excl status=none of="$trigger" </dev/null; } || exit
  trap 'rm -f -- "$trigger"' EXIT

  for ((i = 0; i < 20; i++)); do
    sleep 0.5
    [[ -e $trigger ]] || exit 0
  done

  # A trigger that is gone by now was taken at the last moment.
  ! rm -- "$trigger" 2>/dev/null
)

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

    if take_back "$stem"; then
      echo "The running gateway uses the account again."
    else
      echo "A gateway that already hit the limit keeps refusing the account until systemctl --user restart claude-gateway."
    fi
    return
  fi
  err "claude-gateway: refused: $result${reason:+ ($reason)}; this request used nothing."
  exit 1
}

require_org() {
  [[ -n $org ]] || {
    err "claude-gateway: the account file holds no valid organization id; run claude-gateway login again."
    exit 1
  }
}

# Lets one reset run at a time, until the program ends or closes the global lock.
lock_resets() {
  mkdir -p -- "$LIMITS_DIR/resets"
  exec {lock}>>"$LIMITS_DIR/resets/lock"
  flock -n "$lock" || {
    err "claude-gateway: another reset is running."
    exit 1
  }
}

# Sets the caller's pending, before, earlier and request_id for the reset in its stem, grant and left.
# shellcheck disable=SC2034 # send_reset uses them
load_request() {
  pending=$LIMITS_DIR/resets/$stem.$grant before=$left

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
}

# Shows the reset that the caller is about to send.
show_request() {
  printf '%s\n' \
    "Account:       $(brief "${email:-no email}") ($(clean "$stem"))" \
    "Organization:  $(brief "${org_name:-$org}")" \
    "Reset:         $grant${label:+ ($(brief "$label"))}, $(brief "$state")" \
    "Clears:        $(brief "${clears:-nothing named}")" \
    "Resets left:   $left"
  [[ -z $earlier ]] ||
    echo "An earlier request for this reset got no definite answer and is sent again with the same id. Left then: $before, left now: $left."
}

# -n also reads a line that has no newline yet.
drain_input() {
  while read -rs -d '' -n 4096 -t 0.1; do :; done
}

use_reset() {
  local grant=${2:-} stem type email org_name org label left ends clears state
  local pending request_id='' earlier='' before answer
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
  require_org
  lock_resets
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

  load_request
  show_request

  # Input from before the prompt confirms nothing.
  drain_input
  printf 'A used reset is final. Type the grant id %s to use it: ' "$grant"
  read -r answer || answer=
  [[ $answer == "$grant" ]] || {
    err "claude-gateway: not confirmed; nothing was sent."
    exit 1
  }
  send_reset
}
