# claude-gateway: the regular look at the limits, for jailed sessions and for the take-back of accounts.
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

  old=$(jq -ce objects "$STATE/watch/full.json" 2>/dev/null) || old={}
  result=$(jq -c --argjson old "$old" "$JQ_FULL" <<<"$1")
  mapfile -t stems < <(jq -r '.fell[]' <<<"$result")
  ((${#stems[@]} == 0)) || store "$STATE/watch/again" "$(printf '%s\n' "${stems[@]}")"
  store "$STATE/watch/full.json" "$(jq -c .full <<<"$result")"
  take_back_all "${stems[@]}"
}

# One look at the limits: writes the report for the jails and the limits for the statistics.
watch_usage() {
  local text rc=0 paused snapshot files again lock

  mkdir -p -- "$STATE/usage" "$STATE/report" "$STATE/watch"
  exec {lock}>"$STATE/watch/lock"
  flock -n "$lock" || {
    err "claude-gateway: another watch is running."
    return 0
  }

  if [[ -e $STATE/watch/again ]]; then
    mapfile -t again <"$STATE/watch/again"
    rm -- "$STATE/watch/again"
    take_back_all "${again[@]}"
  fi

  paused=$(cat -- "$STATE/watch/paused-until" 2>/dev/null) || paused=0
  [[ $paused =~ ^[0-9]+$ ]] || paused=0
  ((EPOCHSECONDS >= paused)) || return 0

  # Not local, since the trap runs after the function.
  answers=$(mktemp -d)
  trap 'rm -rf -- "$answers"' EXIT
  text=$(show_usage "$answers") || rc=$?

  files=("$answers"/*.json)
  [[ -e ${files[0]} ]] || files=(/dev/null)
  snapshot=$(jq -nc --argjson now "$EPOCHSECONDS" "$JQ_LIB snapshot(\$now)" "${files[@]}")

  if ((rc == RATE_LIMITED)); then
    store "$STATE/watch/paused-until" "$((EPOCHSECONDS + 1800))"
    err "claude-gateway: the usage endpoint answered 429; the next request follows in 30 minutes, and the report stays as it is."
  else
    store "$STATE/report/limits.txt" "${text:-No account is signed in to claude-gateway.}"
    store "$STATE/usage/limits.json" "$snapshot"
  fi
  take_back_emptied "$snapshot"
}
