# claude-gateway: the regular look at the limits, for jailed sessions and for the take-back of accounts, and the offer to
# use a reset once every Claude account is near a limit.
# gateway-limits.sh is joined in front of it and gateway.sh behind it.

# Input: limits.json. $old holds the windows seen at 90 % or more, as {<stem>: {<window>: <reset time>}}.
# An account or window that this look did not see keeps its entry until the reset time.
# shellcheck disable=SC2016 # $old is a jq variable
readonly JQ_FULL='
.fetched_at as $now
| (reduce .accounts[] as $account ({}; .[$account.stem] = ($account.limits | map({key: .name, value: .percent}) | from_entries))) as $seen
| [$old | to_entries[] | .key as $stem | .value | to_entries[]
    | {$stem, window: .key, reset: .value, percent: $seen[$stem][.key]}] as $before
| {
    fell: [$before[] | select(.percent != null and .percent < 90 and (.reset == null or .reset > $now)) | .stem] | unique,
    full: (
      [$before[] | select(.percent == null and .reset != null and .reset > $now)]
        + [.accounts[] | .stem as $stem | .limits[] | select(.percent >= 90) | {$stem, window: .name, reset: .resets_at}]
      | reduce .[] as $entry ({}; .[$entry.stem][$entry.window] = $entry.reset)
    )
  }'

# The offer, from one answer per file and the lines of $stems, which name the accounts that must have one. A window counts as
# full at 90 %; extra_usage is money, not a limit. .back is when all full windows of the account have reset by themselves,
# .after when they have if the reset is used. Null is a time that the provider did not name; it never makes a row appear,
# since a used reset is final. Neither does an account with 20 windows or more, of which some may be cut.
# shellcheck disable=SC2016 # these are jq variables
readonly JQ_OFFER='
[inputs | objects | {
  stem: answer_stem,
  complete: ([limit_list] | length < 20),
  windows: [limit_list | select(.[0] != "extra_usage") | {name: (.[0] | window), percent: .[3], reset: (.[2] | epoch)}],
  grants: [grant_list]
} | .full = [.windows[] | select(.percent >= 90)]] as $accounts
| ($accounts != [] and ($stems / "\n" | sort) == ([$accounts[].stem, ""] | sort)
    and all($accounts[]; .complete and .windows != [] and all(.windows[]; .percent != null))) as $readable
| ($readable and all($accounts[]; .full != [])) as $met
| all($accounts[]; ([.full[].reset] | max) > $now + 7200) as $nobody_soon
| [$accounts[] | select($met) | . as {$stem, $full} | .grants[] | select(.[5] == "usable now")
    | . as [$grant, $label, $left, $ends, $clears]
    | [$full[] | select(.name | IN($clears[]))] as $cleared
    | ([$cleared[].name] | unique) as $names
    | ($full - $cleared) as $rest
    | ([$full[].reset] | max) as $known_back
    | ([$rest[].reset, $now] | max) as $after
    | select($cleared != [] and ($rest == [] or (all($rest[]; .reset != null) and $after + 7200 <= $known_back)))
    | select($nobody_soon or any($cleared[]; .name != "5-hour"))
    | (if any($full[]; .reset == null) then null else $known_back end) as $back
    | (if any($cleared[]; .reset == null) then null else [$cleared[].reset] | max / 3600 | floor end) as $hour
    | ($ends | epoch) as $expiry
    | {$stem, $grant, $label, $left, $ends, clears: ($clears | join(", ")), $names,
        near: (if $names == ($clears | unique) then null else $names | join(", ") end), $back,
        after: (if $rest == [] then null else $after end),
        saved: (if $back == null then null else [$back - $after, 0] | max end),
        rank: [any($cleared[]; .name | startswith("weekly")) | not, $hour == null, -($hour // 0), -([$cleared[].percent] | max),
          $expiry == null, $expiry, $stem, $grant]}]
| sort_by(.rank) as $rows
| {
    $readable, $met, $rows,
    key: ({
      full: [$accounts[] | .stem as $stem | .full[] | "\($stem):\(.name)"] | unique,
      resets: [$rows[] | "\(.stem):\(.grant)"] | sort
    } | tojson),
    need_limit: (if $met and $rows == [] then [$accounts[].grants[] | select(.[5] == "not usable now: needs limit")
      | "No reset usable yet: \(.[0]) needs the limit to be reached"] | unique else [] end),
    reason: (if ($rows | length) < 2 then "it is the only reset that helps now"
      else [$rows[0, 1].rank] | transpose | map(.[0] != .[1]) | index(true) as $first
        | ["it clears a weekly limit", "the time its limit resets by itself is known", "its limit would reset by itself last",
          "its limit is used most", "it expires", "it expires first"][$first] // "it comes first by name" end)
  }'

# Takes accounts back at the same time, so that a gateway that does not react costs 10 s once.
take_back_all() {
  local stem

  for stem in "$@"; do
    { take_back "$stem" || err "claude-gateway: the running gateway did not take back $(clean "$stem")."; } &
  done
  wait
}

# Takes back each account of which a full window emptied before its reset time, now and once more at the next look,
# since a request from before the reset can still put the account into its cooldown again.
take_back_emptied() {
  local old result stems

  old=$(jq -ce objects "$LIMITS_DIR/watch/full.json" 2>/dev/null) || old={}
  result=$(jq -c --argjson old "$old" "$JQ_FULL" <<<"$1")
  mapfile -t stems < <(jq -r '.fell[]' <<<"$result")
  ((${#stems[@]} == 0)) || store "$LIMITS_DIR/watch/again" "$(printf '%s\n' "${stems[@]}")"
  store "$LIMITS_DIR/watch/full.json" "$(jq -c .full <<<"$result")"
  take_back_all "${stems[@]}"
}

# Prints the offer for the answers in a directory, or nothing unless every enabled Claude account has one.
compute_offer() {
  local f stem enabled='' files=("$1"/*.json)
  # shellcheck disable=SC2034 # load_account sets them
  local +x type email org_name org token

  for f in "$STATE"/auth/*.json; do
    [[ -e $f ]] || continue
    load_account "$f" || return 0
    [[ $type != claude ]] || enabled+=$stem$'\n'
  done
  [[ -e ${files[0]} ]] || return 0
  jq -nc --argjson now "$EPOCHSECONDS" --arg stems "$enabled" "$JQ_LIB $JQ_OFFER" "${files[@]}" ||
    err "claude-gateway: the answers of the usage endpoint gave no offer."
}

# Whether an HTTP 429 of the last 30 minutes forbids a request.
usage_paused() {
  local paused

  paused=$(cat -- "$LIMITS_DIR/watch/paused-until" 2>/dev/null) || paused=0
  [[ $paused =~ ^[0-9]+$ ]] || paused=0
  ((EPOCHSECONDS < paused))
}

# Keeps the answers of all accounts in a directory and sets the caller's text to the report. Fails with RATE_LIMITED at a
# 429, with the answers from before it kept.
read_limits() {
  local rc=0

  # shellcheck disable=SC2034 # the callers use it
  text=$(show_usage "$1") || rc=$?
  ((rc == RATE_LIMITED)) || return 0
  { mkdir -p -- "$LIMITS_DIR/watch" && store "$LIMITS_DIR/watch/paused-until" "$((EPOCHSECONDS + 1800))"; } || return 1
  err "claude-gateway: the usage endpoint answered 429; the next request follows in 30 minutes, and the report stays as it is."
  return "$RATE_LIMITED"
}

# Shows a notice on every terminal of the Claude sessions. It is a fixed text, since tmux expands formats in it.
notify_terminals() {
  local socket notice="#{L:#{?client_control_mode,,display-message -C -d 3000 -c #{q/a:client_name} 'All Claude accounts are near a limit: press F6 to use a reset' ;}}"

  for socket in "${XDG_RUNTIME_DIR-}"/claude-tmux/*.sock "${XDG_RUNTIME_DIR-}"/claude-task/*/tmux.sock; do
    # KILL, since a client whose connect blocks does not end on TERM.
    { TMUX='' TMUX_PANE='' timeout -s KILL 1 tmux -N -S "$socket" run-shell -C "$notice"; } &>/dev/null &
  done
  wait
}

# Keeps the state of the offer in step with a fresh look, and shows the notice until the offer was opened.
update_offer() {
  local offer=$1 key i

  [[ -n $offer ]] || return 0
  key=$(jq -r .key <<<"$offer")

  if jq -e '.readable and (.met | not)' <<<"$offer" >/dev/null; then
    (
      flock 9
      rm -f -- "$LIMITS_DIR/offer"
    ) 9>>"$LIMITS_DIR/offer.lock"
  fi
  jq -e '.rows != []' <<<"$offer" >/dev/null || return 0
  (
    flock 9
    [[ $(cat -- "$LIMITS_DIR/offer" 2>/dev/null) == @(pending|seen)" $key" ]] || store "$LIMITS_DIR/offer" "pending $key"
  ) 9>>"$LIMITS_DIR/offer.lock"

  for ((i = 0; i < 5; i++)); do
    [[ $(cat -- "$LIMITS_DIR/offer" 2>/dev/null) == "pending "* ]] || return 0
    ((i == 0)) || sleep 2
    notify_terminals
  done
}

# One look at the limits: writes the report for the jails and the limits for the statistics.
watch_usage() {
  local text rc=0 snapshot files again lock offer line

  mkdir -p -- "$USAGE_DIR" "$REPORT_DIR" "$LIMITS_DIR/watch"
  exec {lock}>>"$LIMITS_DIR/watch/lock"
  flock -n "$lock" || {
    err "claude-gateway: another watch is running."
    return 0
  }

  if [[ -e $LIMITS_DIR/watch/again ]]; then
    mapfile -t again <"$LIMITS_DIR/watch/again"
    rm -- "$LIMITS_DIR/watch/again"
    take_back_all "${again[@]}"
  fi

  ! usage_paused || return 0

  # Not local, since the trap runs after the function.
  answers=$(mktemp -d)
  trap 'rm -rf -- "$answers"' EXIT
  read_limits "$answers" || rc=$?
  ((rc == 0 || rc == RATE_LIMITED)) || return "$rc"

  files=("$answers"/*.json)
  [[ -e ${files[0]} ]] || files=(/dev/null)
  snapshot=$(jq -nc --argjson now "$EPOCHSECONDS" "$JQ_LIB snapshot(\$now)" "${files[@]}")

  if ((rc == RATE_LIMITED)); then
    take_back_emptied "$snapshot"
    return
  fi
  offer=$(compute_offer "$answers")

  line=$(jq -r '.need_limit[]' <<<"$offer")
  text+=${line:+$'\n'$line}
  store "$REPORT_DIR/limits.txt" "${text:-No account is signed in to claude-gateway.}"
  store "$USAGE_DIR/limits.json" "$snapshot"
  take_back_emptied "$snapshot"
  update_offer "$offer"
}

# Reads one key into the caller's key, an escape sequence as a whole. Takes options for the wait for its first byte and
# fails as read does.
read_key() {
  local char

  read -rsN 1 "$@" key || return
  [[ $key == $'\e' ]] || return 0

  while ((${#key} < 32)) && read -rsN 1 -t 0.1 char; do
    key+=$char
    [[ $key != $'\e['*[@-~] && $key != $'\eO'? && $key != $'\e'[!O[] ]] || break
  done

  return 0
}

# Ends the program that shows the offer: what it said stays until a lone Esc, unless hold is empty.
end_offer() {
  local key

  rm -rf -- "$answers"
  [[ -z ${lock:-} ]] || exec {lock}>&-
  stty "$terminal" 2>/dev/null || true

  if [[ -n $hold ]]; then
    drain_input
    printf '\nEsc closes.\n'

    while read_key; do
      [[ $key != $'\e' ]] || break
    done
  fi
}

# Sets the caller's offer from a new look at all accounts.
read_offer() {
  local text

  rm -rf -- "$answers"
  mkdir -- "$answers"
  { ! usage_paused && read_limits "$answers"; } || {
    err "claude-gateway: the limits cannot be read now, as in the 30 minutes after an HTTP 429; nothing was sent."
    exit 1
  }
  offer=$(compute_offer "$answers")
}

# Prints a number of seconds as days and hours, or hours and minutes.
span() {
  if (($1 >= 86400)); then
    printf '%d d %d h' $(($1 / 86400)) $(($1 % 86400 / 3600))
  else
    printf '%d h %d min' $(($1 / 3600)) $(($1 % 3600 / 60))
  fi
}

# Sets the caller's titles, details and owners, one of each per row of its offer.
describe_offer() {
  local row line near back after saved stem grant label left ends clears
  # shellcheck disable=SC2034 # load_account sets them
  local +x type email org_name org token

  while IFS= read -r row; do
    IFS=$'\x1f' read -r stem grant label left ends clears near back after saved <<<"$row"
    email='' org_name='' org=''
    load_account "$STATE/auth/$stem.json" || true
    titles+=("$grant of $(brief "${email:-no email}"), $(brief "${org_name:-${org:-no organization}}") ($(clean "$stem"))")
    owners+=("$email"$'\x1f'"$org")
    line="${label:+$label, }$left left${ends:+, expires $(when "$ends")}, clears $(brief "$clears")${near:+ (near the limit: $(brief "$near"))}"

    if [[ -z $back ]]; then
      line+=$'\n    reset time unknown'
    else
      printf -v line '%s\n    back by itself %(%a %F %H:%M %Z)T, saves %s' "$line" "$back" "$(span "$saved")"
    fi
    [[ -z $after ]] || printf -v line '%s\n    another limit blocks it until %(%a %F %H:%M %Z)T' "$line" "$after"
    details+=("$line")
  done < <(jq -r "$JQ_LIB"'.rows[] | [.stem, .grant, .label, .left, .ends, .clears, .near, .back, .after, .saved] | row' <<<"$offer")
}

# Shows as many rows as fit, the picked one among them. The last line, where the cursor stays, names what Enter uses, so it
# shows also where long lines wrap.
draw_offer() {
  local i mark lines fit first

  read -r lines _ < <(stty size)
  ((lines > 0)) || lines=24
  fit=$(((lines - 7) / 4))
  ((fit > 0)) || fit=1
  first=$((picked < fit ? 0 : picked - fit + 1))
  printf '\e[H\e[2JEvery Claude account is near a limit; a reset lets one work again.\nThe first is the best: %s.\n\n' "$reason"

  for ((i = first; i < first + fit && i < ${#titles[@]}; i++)); do
    mark=' '
    ((i != picked)) || mark='>'
    printf '%s %s\n    %s\n' "$mark" "${titles[i]}" "${details[i]}"
  done
  printf '\nUp and Down choose, Esc closes. A used reset is final.\nEnter uses %d of %d: %s' \
    "$((picked + 1))" "${#titles[@]}" "${titles[picked]}"
}

# Lets the user pick a row, and ends the program at a lone Esc. Enter counts only after a second without any key and when
# nothing comes with it, so neither held keys nor pasted text can use a reset.
choose_reset() {
  local wait=(-t 1) key rc

  while true; do
    rc=0
    read_key "${wait[@]}" || rc=$?

    if ((rc > 128)); then
      wait=()
      continue
    fi

    if ((rc != 0)); then
      hold=
      exit 1
    fi

    case $key in
      $'\e')
        hold=
        exit 0
        ;;
      $'\e[A' | $'\eOA') picked=$((picked > 0 ? picked - 1 : 0)) ;;
      $'\e[B' | $'\eOB') picked=$((picked + 1 < ${#titles[@]} ? picked + 1 : picked)) ;;
      $'\n' | $'\r')
        if ((${#wait[@]} == 0)); then
          read_key -t 0.1 || rc=$?
          ((rc <= 128)) || return 0
        fi
        ;;
    esac
    wait=(-t 1)
    draw_offer
  done
}

# Sends the reset of one row of the offer that was shown, given with the owner shown for it, if a new look at all accounts
# still offers the same: it clears the same windows, saves at most 10 minutes less, and another limit blocks the account for
# at most 10 minutes longer. A time saved up to now shrinks while the list is open, so a list older than that is refused.
send_offered() {
  local shown=$1 row grant label left ends clears state='usable now'
  local stem type email org_name org pending request_id='' earlier='' before
  local +x token out code

  lock_resets
  echo "Reading the limits again."
  read_offer
  row=$(jq -er --argjson shown "$shown" "$JQ_LIB"'[.rows[]? | select(.stem == $shown.stem and .grant == $shown.grant and .left == $shown.left
      and .names == $shown.names and .clears == $shown.clears
      and (.saved == null) == ($shown.saved == null) and .saved + 600 >= $shown.saved
      and (.after == null) == ($shown.after == null) and .after <= $shown.after + 600)]
    | select(length == 1)[0] | [.stem, .grant, .label, .left, .ends, .clears] | row' <<<"$offer") || {
    err "claude-gateway: this reset is no longer offered as it was shown; nothing was sent."
    exit 1
  }
  IFS=$'\x1f' read -r stem grant label left ends clears <<<"$row"
  load_account "$STATE/auth/$stem.json" && [[ $type == claude ]] || {
    err "claude-gateway: the account file changed; nothing was sent."
    exit 1
  }
  require_org
  [[ $email$'\x1f'$org == "$2" ]] || {
    err "claude-gateway: the account file names another email or organization now; nothing was sent."
    exit 1
  }
  load_request
  show_request
  send_reset
}

# Shows the resets that help now and uses the one that the user picks.
offer_reset() {
  local offer reason titles=() details=() owners=() picked=0

  [[ -t 0 && -t 1 ]] || {
    err "claude-gateway: offer asks for a choice and needs a terminal."
    exit 1
  }
  # Not local, since the trap runs after the function.
  terminal=$(stty -g) hold=1 lock=
  answers=$(mktemp -d)
  trap end_offer EXIT
  trap 'hold=; exit 1' INT TERM HUP
  stty -icanon -echo
  echo "Reading the limits of all accounts."
  read_offer
  describe_offer

  if ((${#titles[@]} == 0)); then
    jq -rn 'first(inputs) // {} | if .readable != true then "Not every account could be read, so there is no offer; claude-gateway usage shows more."
      elif .met | not then "Not every Claude account is near a limit, so there is no offer."
      else "No reset helps now.", .need_limit[] end' <<<"$offer"
    return
  fi
  reason=$(jq -r .reason <<<"$offer")
  drain_input
  draw_offer
  mkdir -p -- "$LIMITS_DIR"
  (
    flock 9
    store "$LIMITS_DIR/offer" "seen $(jq -r .key <<<"$offer")"
  ) 9>>"$LIMITS_DIR/offer.lock"
  choose_reset

  # From here on the outcome of the request must reach the user.
  trap '' INT QUIT TSTP
  printf '\n\n'
  send_offered "$(jq -c --argjson picked "$picked" '.rows[$picked]' <<<"$offer")" "${owners[picked]}"
}
