#!/usr/bin/env bash
# Offline checks for the reset offer of gateway-offer.sh: which resets it lists and in which order, its state between looks,
# and its notice on real tmux servers, sent from a sandbox like the unit's. The choice has its own test.
# Takes the raw joined script, since writeShellApplication's PATH would shadow the fakes.
set -euo pipefail

GATEWAY=$1
ROOT=$(mktemp -d)
readonly GATEWAY ROOT
export HOME=$ROOT/home CLAUDE_GATEWAY_CLAUDE_VERSION=9.8.7 TZ=UTC LC_ALL=C.UTF-8 XDG_RUNTIME_DIR=$ROOT/run
real_path=$PATH
export PATH=$ROOT/bin:$PATH
unset TMUX TMUX_PANE
STATE=$HOME/.local/state/claude-gateway
readonly NOTICE='All Claude accounts are near a limit: press F6 to use a reset'
mkdir -p -- "$STATE/auth" "$ROOT/bin" "$ROOT/answers"
servers=()
trap 'kill -s KILL -- "${servers[@]}" 2>/dev/null || true; rm -rf -- "$ROOT"' EXIT
fail() {
  printf '%s\n' "FAIL: $*" >&2
  exit 1
}

cat >"$ROOT/bin/curl" <<EOF2
#!$BASH
headers=\$(cat)
cat -- '$ROOT/answers'/"\${headers##* }" 2>/dev/null || exit 28
EOF2
# A look must not wait here; the sandboxed one has the real sleep. The take-back of an account sleeps too, but not for 2 s.
printf '#!%s\nprintf "%%s\\n" "$*" >>%q\n' "$BASH" "$ROOT/sleeps" >"$ROOT/bin/sleep"
chmod +x -- "$ROOT/bin/curl" "$ROOT/bin/sleep"

# Everything but the last line, which runs main.
sed '$d' "$GATEWAY" >"$ROOT/functions"
[[ $(tail -n 1 "$GATEWAY") == 'main "$@"' ]] || fail "the script does not end in main"

now=$EPOCHSECONDS
# The time that many hours from now, or null for x.
at() {
  if [[ $1 == x ]]; then echo null; else date -u -d "@$((now + $1 * 3600))" '+"%FT%TZ"'; fi
}
account() {
  jq -n --arg name "$1" '{type: "claude", email: "\($name)@example.com", access_token: $name}' >"$STATE/auth/$1.json"
}
# Sets the answer of an account: each window as w:<kind>:<percent>:<hours to its reset>, each reset as
# g:<id>:<windows>:<state>[:<hours to its expiry>]. Kinds: s session, w weekly, o weekly Opus.
answer() {
  local name=$1 item windows=() grants=()

  shift
  account "$name"

  for item in "$@"; do
    IFS=: read -r type a b c d <<<"$item"

    if [[ $type == w ]]; then
      case $a in
        s) a='"kind": "session"' ;;
        w) a='"kind": "weekly_all"' ;;
        o) a='"kind": "weekly_scoped", "scope": {"model": {"display_name": "Opus"}}' ;;
      esac
      windows+=("{$a, \"percent\": $b, \"resets_at\": $(at "$c")}")
    else
      b=\"${b//,/\",\"}\"
      case $c in
        usable) c='"usable_now": true' ;;
        needs) c='"usable_now": false, "unavailable_reason": "needs_limit"' ;;
        paused) c='"usable_now": true, "paused": true' ;;
      esac
      grants+=("{\"id\": \"$a\", \"resets_left\": 1, \"clears\": [$b], $c, \"ends_at\": $(at "${d:-x}")}")
    fi
  done
  (
    IFS=,
    printf '{"limits": [%s], "cedar_ember": {"eligible": true, "grants": [%s]}}\n200' "${windows[*]}" "${grants[*]}"
  ) >"$ROOT/answers/$name"
}
# Compares a part of the offer that the answers lead to.
gives() {
  local what=$1 filter=$2 want=$3 got

  got=$(
    # shellcheck source=/dev/null
    source "$ROOT/functions"
    answers=$(mktemp -d -p "$ROOT")
    show_usage "$answers" >/dev/null
    ${spoil:-:} "$answers/b.json"
    compute_offer "$answers" | jq -r "$filter"
  )
  [[ $got == "$want" ]] || fail "$what: got $got, expected $want"
}
rows() { gives "$1" '[.rows[] | "\(.stem):\(.grant)"] | join(" ")' "$2"; }
clear_accounts() { rm -f -- "$STATE"/auth/* "$ROOT"/answers/*; }

# table <name> <expected rows> -- <answer of a> [-- <answer of b>] …
table() {
  local name=$1 want=$2 part=() accounts=(a b c)

  shift 3
  clear_accounts

  while (($# > 0)); do
    if [[ $1 == -- ]]; then
      answer "${accounts[0]}" "${part[@]}"
      accounts=("${accounts[@]:1}") part=()
    else
      part+=("$1")
    fi
    shift
  done
  answer "${accounts[0]}" "${part[@]}"
  rows "$name" "$want"
}

s=five_hour w=seven_day o=seven_day_opus
blocked=(w:w:95:50)

table 'one account' a:g -- w:w:90:50 "g:g:$w:usable"
table 'an account at 89 %' '' -- w:w:99:50 "g:g:$w:usable" -- w:w:89:50 w:s:10:1
table 'an account at 89.5 %' '' -- w:w:99:50 "g:g:$w:usable" -- w:w:89.5:50
bash "$GATEWAY" usage 2>/dev/null | grep -qE '^  weekly +90% ' || fail "the report does not round the percentage"
table 'an account at 90 %' a:g -- w:w:99:50 "g:g:$w:usable" -- w:w:90:50
table 'a window without a percentage' '' -- w:w:99:50 "g:g:$w:usable" -- w:w:95:50 w:s:null:1
table 'a window without a percentage beside the reset' '' -- w:w:99:50 w:o:null:50 "g:g:$w:usable"
mapfile -t many < <(printf 'w:s:10:1\n%.0s' {1..19})
table 'more windows than are read' '' -- w:w:99:50 "${many[@]}" "g:g:$w:usable"
table 'a reset that is not usable' '' -- w:w:99:50 "g:g:$w:needs" "g:h:$w:paused"
table 'a reset of a window that is not full' '' -- w:w:99:50 w:s:10:1 "g:g:$s:usable"
table 'a reset of nothing' '' -- w:w:99:50 g:g:unknown:usable
table 'another limit blocks for longer' '' -- w:s:99:4 w:w:99:50 "g:g:$s:usable"
table 'another limit ends less than 2 h earlier' '' -- w:w:99:50 w:o:99:49 "g:g:$w:usable"
table 'another limit ends 2 h earlier' a:g -- w:w:99:50 w:o:99:48 "g:g:$w:usable"
table 'the end of another limit is unknown' '' -- w:w:99:50 w:o:99:x "g:g:$w:usable"
table 'the end of the cleared limit is unknown beside another limit' '' -- w:w:99:x w:o:99:10 "g:g:$w:usable"
table 'both limits are cleared' a:g -- w:w:99:50 w:o:99:49 "g:g:$w,$o:usable"
printf -v long 'window-%s,' {0..9}
table 'more cleared windows than the report shows' a:g -- w:w:99:50 "g:g:$long$w:usable"
table '5 hours, nobody back within 2 h' a:g -- w:s:99:3 "g:g:$s:usable" -- w:w:95:50
table '5 hours, back itself within 2 h' '' -- w:s:99:2 "g:g:$s:usable" -- w:w:95:50
table '5 hours, another account back within 2 h' '' -- w:s:99:4 "g:g:$s:usable" -- w:s:95:1
table '5 hours, another account back at an unknown time' '' -- w:s:99:4 "g:g:$s:usable" -- w:s:95:x
table 'weekly, another account back within 2 h' a:g -- w:w:99:50 "g:g:$w:usable" -- w:s:95:1
table 'weekly before 5 hours' 'b:g a:g' -- w:s:99:4 "g:g:$s:usable" -- w:w:90:3 "g:g:$w:usable"
table 'the own reset furthest away' 'b:g a:g' -- w:w:100:50 "g:g:$w:usable" -- w:w:90:52 "g:g:$w:usable"
table 'an unknown reset time last' 'b:g a:g' -- w:w:100:x "g:g:$w:usable:1" -- w:w:90:3 "g:g:$w:usable"
table 'the most used' 'b:g a:g' -- w:w:95:50 "g:g:$w:usable:1" -- w:w:96:50 "g:g:$w:usable:9"
table 'the most used by less than 1 %' 'b:g a:g' -- w:w:95.3:50 "g:g:$w:usable" -- w:w:95.4:50 "g:g:$w:usable"
table 'the reset that expires first' 'b:g a:g c:g' -- w:w:95:50 "g:g:$w:usable:9" -- w:w:95:50 "g:g:$w:usable:8" -- w:w:95:50 "g:g:$w:usable"
table 'by account, then by grant' 'a:g a:h b:e' -- w:w:95:50 "g:h:$w:usable" "g:g:$w:usable" -- w:w:95:50 "g:e:$w:usable"
now=$((EPOCHSECONDS / 3600 * 3600 + 60))
answer b w:w:95:50 "g:g:$w:usable"
now=$((now + 1800))
answer a w:w:96:50 "g:g:$w:usable"
rows 'half an hour within the same hour' 'a:g b:g'
now=$EPOCHSECONDS

table 'the reason' 'b:g a:g' -- w:s:99:4 "g:g:$s:usable" -- w:w:90:3 "g:g:$w:usable"
gives 'the reason of a weekly reset' .reason 'it clears a weekly limit'
table 'the reason' 'b:g a:g' -- w:w:95:50 "g:g:$w:usable:9" -- w:w:95:50 "g:g:$w:usable:8"
gives 'the reason of an early expiry' .reason 'it expires first'
table 'the only one' a:g -- w:w:95:50 w:o:95:10 "g:g:$w:usable"
gives 'the reason of a single reset' .reason 'it is the only reset that helps now'
gives 'the time saved up to another limit' '.rows[0] | (.saved / 3600 | round), (.back - .after == .saved)' $'40\ntrue'
table 'an unknown time' a:g -- w:w:95:x "g:g:$w:usable"
gives 'the time saved without a reset time' '.rows[0] | "\(.back) \(.saved)"' 'null null'

# The format without a list of limits names its windows by the raw ids.
clear_accounts
account a
printf '{"seven_day": {"utilization": 95, "resets_at": %s}, "cedar_ember": {"grants": [{"id": "g", "resets_left": 1, "usable_now": true, "clears": ["seven_day"]}]}}\n200' \
  "$(at 50)" >"$ROOT/answers/a"
rows 'the older format of the limits' a:g

# A window of an unknown name can be a limit, but extra_usage is none.
printf '{"five_hour": {"utilization": 10}, "extra_usage": {"utilization": 95}}\n200' >"$ROOT/answers/b"
account b
rows 'extra usage beside a free limit' ''
bash "$GATEWAY" usage 2>/dev/null | grep -qE '^  extra_usage +95%$' || fail "the report does not show the extra usage"
printf '{"new_limit": {"utilization": 95}, "extra_usage": {"utilization": 10}}\n200' >"$ROOT/answers/b"
rows 'a full window of an unknown name' a:g

# An answer that was not kept as a whole cannot take its account out of the condition.
table 'an account below 90 %' '' -- w:w:95:50 "g:g:$w:usable" -- w:w:5:50
emptied() { : >"$1"; }
truncated() { truncate -s 20 -- "$1"; }
no_object() { echo '["limits"]' >"$1"; }
for spoil in emptied truncated no_object; do
  rows "an answer that is $spoil" ''
done
unset spoil
(
  # shellcheck source=/dev/null
  source "$ROOT/functions"
  mkdir -- "$ROOT/full"
  ln -s /dev/full "$ROOT/full/b.json"
  show_usage "$ROOT/full" >/dev/null 2>&1 || fail "a failed write ended the look"
  [[ -e $ROOT/full/a.json && ! -L $ROOT/full/b.json ]] || fail "an answer that could not be written was kept"
)

look() { bash "$GATEWAY" watch 2>"$ROOT/stderr" || fail "watch failed: $(<"$ROOT/stderr")"; }
# How often a look waited between two notices.
notices() { grep -cx 2 "$ROOT/sleeps" || true; }
state() {
  local got

  look
  got=$(cat -- "$STATE-limits/offer" 2>/dev/null) || got=
  [[ $got == "$2" ]] || fail "state after $1: got $got, expected $2"
}

for code in 401 403 500; do
  table 'an account that does not answer' a:g -- w:w:99:50 "g:g:$w:usable" -- "${blocked[@]}"
  printf '{}\n%s' "$code" >"$ROOT/answers/b"
  rows "an account with HTTP $code" ''
done
rm -- "$ROOT/answers/b"
rows 'an account without an answer' ''
printf '{"type": "cla' >"$STATE/auth/b.json"
rows 'an unreadable account file' ''
printf '{"type": "claude", "disabled": true, "access_token": "b"}' >"$STATE/auth/b.json"
rows 'a disabled account' a:g
printf '{"type": "codex", "access_token": "b"}' >"$STATE/auth/b.json"
rows 'an account of another provider' a:g

table 'state' '' -- w:w:95:50 "g:g:$w:needs" -- "${blocked[@]}"
state 'an offer without rows' ''
[[ $(grep -c '^No reset usable yet: g needs the limit to be reached$' "$STATE-report/limits.txt") == 1 ]] ||
  fail "the report does not name the reset that needs the limit: $(<"$STATE-report/limits.txt")"
answer a w:w:95:50 "g:g:$w:usable"
key='{"full":["a:weekly","b:weekly"],"resets":["a:g"]}'
: >"$ROOT/sleeps"
state 'the first offer' "pending $key"
[[ $(notices) == 4 ]] || fail "the notice is not shown 5 times at 2 s: $(<"$ROOT/sleeps")"
! grep -q 'No reset usable yet' "$STATE-report/limits.txt" || fail "the report denies a usable reset"
[[ $(stat -c %a -- "$STATE-limits/offer") == 600 ]] || fail "mode of the state"
state 'a second look' "pending $key"

# The sandboxed gateway can put links into its own state and into the usage directory.
mkdir -- "$ROOT/victims"
for name in tmp a.json; do echo mine >"$ROOT/victims/$name"; done
cp -r -- "$ROOT/victims" "$ROOT/kept"
victims() { diff -r -- "$ROOT/kept" "$ROOT/victims" >&2 || fail "$1 changed a file outside the state directories"; }
ln -s "$ROOT/victims" "$STATE/watch"
ln -s "$ROOT/victims" "$STATE/resets"
ln -s "$ROOT/victims/offer.lock" "$STATE/offer.lock"
ln -s "$ROOT/victims/tmp" "$STATE-usage/limits.json.tmp"
state 'a look with links in the state directory' "pending $key"
victims 'a look'
(
  # shellcheck source=/dev/null
  source "$ROOT/functions"
  lock_resets
  victims 'the lock of the resets'

  for target in victims victims/new; do
    ln -s "$ROOT/$target" "$STATE/takeback"
    ! take_back a 2>/dev/null || fail "a take-back through a link to $target succeeded"
    victims "a take-back through a link to $target"
    rm -- "$STATE/takeback"
  done
  mkdir -- "$STATE/takeback"
  ln -s "$ROOT/victims/tmp" "$STATE/takeback/a.json"
  ! take_back a || fail "a take-back without a gateway succeeded"
  victims 'a take-back'
  target=$USAGE_DIR/limits.json
  rm -f -- "$target"
  ln -s "$ROOT/victims" "$target"
  store "$target" new
  [[ -f $target && ! -L $target ]] || fail "store wrote into the directory behind a link"
  # As if the link came back after it was removed.
  # shellcheck disable=SC2329 # store calls it
  rm() { :; }
  ln -s "$ROOT/victims/tmp" "$target.tmp"
  ! store "$target" theirs 2>/dev/null || fail "store followed a link"
  victims 'store'
)
rm -- "$STATE-usage/limits.json.tmp"
(
  ln -s "$HOME" "$ROOT/link"
  HOME=$ROOT/link
  # shellcheck source=/dev/null
  source "$ROOT/functions"
  # Stands in for the gateway.
  # shellcheck disable=SC2329 # take_back calls it
  sleep() { rm -- "$STATE/takeback/--a b.json"; }
  take_back '--a b' || fail "no take-back below a home that is a link"
)
printf 'seen %s\n' "$key" >"$STATE-limits/offer"
: >"$ROOT/sleeps"
state 'an offer that was opened' "seen $key"
[[ $(notices) == 0 ]] || fail "a notice after the offer was opened"
mv -- "$ROOT/answers/b" "$ROOT/b"
state 'a failed request' "seen $key"
cp -- "$ROOT/b" "$ROOT/answers/b"
state 'the request after a failed one' "seen $key"
printf '{}\n429' >"$ROOT/answers/b"
state 'an HTTP 429' "seen $key"
rm -- "$STATE-limits/watch/paused-until"
printf 'pending %s\n' "$key" >"$STATE-limits/offer"
state 'an HTTP 429 after an offer that was not opened' "pending $key"
[[ $(notices) == 0 ]] || fail "a notice after an HTTP 429"
rm -- "$STATE-limits/watch/paused-until"
printf 'seen %s\n' "$key" >"$STATE-limits/offer"
answer b w:w:10:50 w:s:null:1
state 'an account below 90 % with a window without a percentage' "seen $key"
cp -- "$ROOT/b" "$ROOT/answers/b"
answer a w:w:95:50 "g:g:$w:needs"
state 'a reset that is not usable for a while' "seen $key"
[[ $(notices) == 0 ]] || fail "a notice without a new offer"
answer a w:w:95:50 "g:g:$w:usable" "g:h:$w:usable"
state 'another usable reset' 'pending {"full":["a:weekly","b:weekly"],"resets":["a:g","a:h"]}'
answer b w:w:95:50 w:s:90:50
state 'another full window' 'pending {"full":["a:weekly","b:5-hour","b:weekly"],"resets":["a:g","a:h"]}'
answer b w:w:89:50
state 'an account below 90 %' ''

# The notice on real servers, whose clients are panes of another server.
t() { tmux -S "$1" -f /dev/null "${@:2}"; }
outer() { t "$ROOT/outer" "$@"; }
wait_for() {
  for _ in {1..100}; do
    ! "$@" || return 0
    PATH=$real_path sleep 0.1
  done
  return 1
}
serve() {
  t "$1" new-session -d -s claude -- "$BASH" -c "stty raw -echo; exec cat >>'$1.keys'"
  servers+=("$(t "$1" display-message -p '#{pid}')")
  outer new-session -d -s "$2" -x 100 -y 30 -- env -u TMUX TERM=xterm-256color tmux -S "$1" attach-session
}
shows() { [[ $(outer capture-pane -p -t "=$1:") == *"$NOTICE"* ]]; }
clean() { ! shows "$1"; }
plain=$XDG_RUNTIME_DIR/claude-tmux/1.sock task=$XDG_RUNTIME_DIR/claude-task/demo/tmux.sock
mkdir -p -- "${plain%/*}" "${task%/*}" "$ROOT/sandbox"
serve "$plain" plain
serve "$task" task
servers+=("$(outer display-message -p '#{pid}')")
mkfifo -- "$ROOT/control"
exec 3<>"$ROOT/control"
t "$plain" -C attach-session <"$ROOT/control" >"$ROOT/control.log" 2>&1 &
servers+=("$!")
# shellcheck disable=SC2016 # eval expands it at each try
wait_for eval '[[ $(t "$plain" list-clients | wc -l) == 2 && $(t "$task" list-clients | wc -l) == 1 ]]' || fail "a client is missing"
answer b "${blocked[@]}"
# With the real sleep, a take-back left over from above would hold back the notice.
rm -r -- "$ROOT/bin/sleep" "$STATE-limits/watch"

# As in the unit: a read-only system, a home and a runtime directory with only the binds, no new privileges. The filters of
# system calls and address families are missing here.
sandbox=(bwrap --unshare-user --unshare-ipc --die-with-parent --ro-bind / / --dev /dev --tmpfs "$ROOT" --bind "$STATE" "$STATE"
  --bind "$STATE-usage" "$STATE-usage" --bind "$STATE-report" "$STATE-report"
  --bind "$STATE-limits" "$STATE-limits"
  --ro-bind "$ROOT/bin" "$ROOT/bin" --ro-bind "$ROOT/answers" "$ROOT/answers" --ro-bind "$GATEWAY" "$ROOT/gateway"
  --ro-bind "${plain%/*}" "${plain%/*}" --ro-bind "${task%/*/*}" "${task%/*/*}" --setenv TMPDIR "$ROOT")
[[ $("${sandbox[@]}" find "$ROOT" -name '*.sock' -o -name outer | sort) == "$task"$'\n'"$plain" ]] || fail "the sandbox shows other sockets"
"${sandbox[@]}" bash "$ROOT/gateway" watch 2>"$ROOT/stderr" &
watch=$!
wait_for shows plain || fail "no notice on a session's terminal: $(<"$ROOT/stderr")"
wait_for shows task || fail "no notice on a child session's terminal"
t "$plain" send-keys -t =claude: x
wait_for grep -qx x "$plain.keys" || fail "the notice holds back keys"
# Opening the offer ends the notice.
(
  flock 9
  sed -i 's/^pending/seen/' "$STATE-limits/offer"
) 9>"$STATE-limits/offer.lock"
opened=$EPOCHSECONDS
wait "$watch" || fail "the sandboxed look failed: $(<"$ROOT/stderr")"
((EPOCHSECONDS - opened <= 4)) || fail "the notice went on after the offer was opened"
wait_for clean plain || fail "the notice stays"
[[ $(<"$STATE-limits/offer") == "seen "* ]] || fail "the look overwrote the opened offer"
! grep -q 'near a limit' "$ROOT/control.log" || fail "a client in control mode got the notice"

printf '%s\n' "gateway-reset-offer.test.sh: ok"
