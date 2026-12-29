#!/usr/bin/env bash
# Checks that claude-unlock-wait shows its notice on every terminal of the Claude sessions until its check succeeds, that keys
# and output still pass, and when it gives up. The terminals are panes of another tmux server, which shows what they display.
# With CLAUDE_UNLOCK_PIPE, checks what it writes to the FIFO instead.
set -euo pipefail

WAIT=$(realpath -- "$1")
ROOT=$(realpath -- "$(mktemp -d)")
readonly WAIT ROOT NOTICE='Keys locked: press F7, then type in the popup'
readonly PLAIN=$ROOT/claude-tmux/1.sock TASK=$ROOT/claude-task/task/tmux.sock
readonly DEAD=$ROOT/claude-tmux/0.sock HANGING=$ROOT/claude-tmux/2.sock
unset TMUX TMUX_PANE CLAUDE_UNLOCK_PIPE
mkdir -p -- "${PLAIN%/*}" "${TASK%/*}"
servers=()
trap 'kill -s KILL -- "${servers[@]}" "${waiter:-}" 2>/dev/null || true; rm -rf -- "$ROOT"' EXIT
t() { tmux -S "$1" -f /dev/null "${@:2}"; }
outer() { t "$ROOT/outer" "$@"; }
fail() {
  echo "claude-unlock-wait.test.sh: $*" >&2
  for name in plain task late; do echo "== $name" >&2; screen "$name" >&2 || true; done
  exit 1
}
wait_for() { for _ in {1..100}; do "$@" && return; sleep 0.1; done; return 1; }

serve() {
  t "$1" new-session -d -s claude -- "$BASH" -c "stty raw -echo; exec cat >>'$1.keys'"
  servers+=("$(t "$1" display-message -p '#{pid}')")
}
attach() { outer new-session -d -s "$1" -x 100 -y 30 -- env -u TMUX TERM=xterm-256color tmux -S "$2" attach-session; }
screen() { outer capture-pane -p -t "=$1:" 2>/dev/null; }
# Both from one look at the screen, so the second text shows together with the notice.
shows() { local now; now=$(screen "$1") && [[ $now == *"$NOTICE"* && $now == *"${2-}"* ]]; }
clean() { [[ $(screen "$1") != *"$NOTICE"* ]]; }
gone() { ! kill -0 "$1" 2>/dev/null; }

# Starts the program with a deadline in $1 seconds and the check that follows. Another server's TMUX must not matter.
launch() {
  deadline=$((EPOCHSECONDS + $1))
  local check=("${@:2}")

  ((${#check[@]})) || check=(test -e "$ROOT/open")
  XDG_RUNTIME_DIR=$ROOT TMUX="$ROOT/outer,1,0" TMUX_PANE=%0 "$WAIT" "$deadline" "${check[@]}" >"$ROOT/stdout" 2>"$ROOT/stderr" &
  waiter=$!
}
exits() {
  wait_for gone "$waiter" || fail "claude-unlock-wait is still there $2"
  ended=${EPOCHREALTIME//[!0-9]/}
  local status=0
  wait "$waiter" || status=$?
  ((status == $1)) || fail "exit status $status $2, expected $1: $(<"$ROOT/stderr")"
  [[ ! -s $ROOT/stdout && ! -s $ROOT/stderr ]] || fail "it printed $(cat -- "$ROOT/stdout" "$ROOT/stderr")"
}

launch 60
exits 3 'without a server'
CLAUDE_UNLOCK_PIPE='' launch 60
exits 3 'with an empty CLAUDE_UNLOCK_PIPE'

readonly PIPE=$ROOT/pipe
refused() {
  wait_for gone "$waiter" || fail "claude-unlock-wait is still there $1"
  local status=0
  wait "$waiter" || status=$?
  ((status == 1)) || fail "exit status $status $1, expected 1"
  [[ $(<"$ROOT/stderr") == *'vault is locked'*'press F7'* ]] || fail "no word on F7 $1: $(<"$ROOT/stderr")"
}
# What is in the FIFO, which descriptor 4 holds open.
written() {
  local bytes=
  read -r -t 0.5 -n 100 -u 4 bytes || true
  [[ $bytes == "$1" ]] || fail "'$bytes' in the FIFO $2, expected '$1'"
}

CLAUDE_UNLOCK_PIPE=$PIPE launch 60
refused 'without a FIFO'
[[ ! -e $PIPE ]] || fail "it created the missing path"
echo kept >"$PIPE"
CLAUDE_UNLOCK_PIPE=$PIPE launch 60
refused 'with a regular file'
[[ $(<"$PIPE") == kept ]] || fail "it wrote to the regular file"
CLAUDE_UNLOCK_PIPE=$PIPE launch 60 true
exits 0 'with a regular file and an open vault'
[[ $(<"$PIPE") == kept ]] || fail "it wrote to the regular file of an open vault"
rm -- "$PIPE"
CLAUDE_UNLOCK_PIPE=$PIPE launch 60 true
exits 0 'without a FIFO and an open vault'
[[ ! -e $PIPE ]] || fail "it created the missing path of an open vault"

# Succeeds in the third round.
# shellcheck disable=SC2016 # expands in the inner Bash
third=("$BASH" -c 'echo >>"$0"; mapfile -t rounds <"$0"; ((${#rounds[@]} >= 3))' "$ROOT/rounds")
mkfifo -- "$PIPE"
exec 4<>"$PIPE"
CLAUDE_UNLOCK_PIPE=$PIPE launch 60 "${third[@]}"
exits 0 'with a FIFO'
written llu 'after three rounds'

# A daemon that the check starts must not keep the FIFO open.
CLAUDE_UNLOCK_PIPE=$PIPE launch 60 test ! -e /proc/self/fd/3
exits 0 'with a check that must not get descriptor 3'
written u 'after a check without descriptor 3'

# A full pipe that nobody reads must not block a write.
dd if=/dev/zero of="$PIPE" bs=4096 oflag=nonblock status=none 2>/dev/null || true
rm -- "$ROOT/rounds"
CLAUDE_UNLOCK_PIPE=$PIPE launch 60 "${third[@]}"
exits 0 'with a full FIFO'
exec 4>&-
rm -- "$PIPE"

mkfifo -- "$PIPE"
exec 4<>"$PIPE"
CLAUDE_UNLOCK_PIPE=$PIPE launch 60
read -r -t 10 -n 1 -u 4 byte && [[ $byte == l ]] || fail "no l in the FIFO"
rm -- "$PIPE"
refused 'after the FIFO was removed'
[[ ! -e $PIPE ]] || fail "a file is at the removed FIFO's path"
exec 4>&-

mkfifo -- "$PIPE"
exec 4<>"$PIPE"
CLAUDE_UNLOCK_PIPE=$PIPE launch 60 rm -- "$PIPE"
exits 0 'when the FIFO went before the success'
[[ ! -e $PIPE ]] || fail "a file is at the removed FIFO's path"
written '' 'after the FIFO was removed'
exec 4>&-

serve "$DEAD"
kill -s KILL -- "${servers[0]}"
wait_for gone "${servers[0]}" || fail "the server is still there"
servers=()
[[ -S $DEAD ]] || fail "the dead server left no socket"
serve "$HANGING"
kill -s STOP -- "${servers[0]}"
launch 60
exits 3 'with a dead and a hanging server'

serve "$PLAIN"
serve "$TASK"
attach plain "$PLAIN"
servers+=("$(outer display-message -p '#{pid}')")
attach task "$TASK"
mkfifo -- "$ROOT/control"
exec 3<>"$ROOT/control"
t "$PLAIN" -C attach-session <"$ROOT/control" >"$ROOT/control.log" 2>&1 &
servers+=("$!")
wait_for eval '[[ $(t "$PLAIN" list-clients | wc -l) == 2 && $(t "$TASK" list-clients | wc -l) == 1 ]]' || fail "a client is missing"

launch -1
exits 1 'with a deadline in the past'
for name in plain task; do clean "$name" || fail "a notice on $name after the deadline"; done

launch 120
for name in plain task; do wait_for shows "$name" || fail "no notice on $name"; done
for _ in {1..50}; do
  shows plain || fail "the notice has a gap"
  sleep 0.1
done
attach late "$PLAIN"
wait_for shows late || fail "no notice on a client that attached later"

# A frozen screen is redrawn only with the next notice, 2 s later, so all lines together would take more than 20 s. One slow
# line on a loaded machine does not matter.
draws() {
  local limit=$((SECONDS + 18))

  for i in {1..12}; do
    echo "$1 $i" >"$2"

    until shows task "$1 $i"; do
      ((SECONDS < limit)) || fail "the $1 does not draw under the notice"
      sleep 0.05
    done
  done
}
draws pane "$(t "$TASK" display-message -p '#{pane_tty}')"
t "$TASK" display-popup -c "$(t "$TASK" list-clients -F '#{client_name}')" -d / -- "$BASH" -c "tty >'$ROOT/popup'; exec sleep 1000" 2>/dev/null &
wait_for test -s "$ROOT/popup" || fail "the popup did not open"
draws popup "$(<"$ROOT/popup")"

wait_for shows plain || fail "the notice is gone"
outer send-keys -t =plain: x
wait_for grep -qsx x "$PLAIN.keys" || fail "the pane did not get the key"
wait_for shows plain || fail "the notice did not come back after a key"

: >"$ROOT/open"
exits 0 'after the check succeeded'
for name in plain task late; do wait_for clean "$name" || fail "the notice stays on $name"; done
! grep -F -- "$NOTICE" "$ROOT/control.log" || fail "the control client got the notice"
rm -- "$ROOT/open"

at_deadline() {
  exits 1 "at the deadline with $1"
  ((ended >= deadline * 1000000 && ended < deadline * 1000000 + 3000000)) || fail "it ended at $ended with $1, the deadline was $deadline"
}
launch 3
at_deadline 'a failing check'

# The notice of the wait before must be gone, so that the next one is from this wait.
for name in plain task; do wait_for clean "$name" || fail "the notice stays on $name"; done
launch 10 sleep 100
for name in plain task; do wait_for shows "$name" || fail "no notice on $name while the check hangs"; done
missed=0
for _ in {1..50}; do
  shows plain || ((++missed < 2)) || fail "the notice has a gap while the check hangs"
  sleep 0.1
done
at_deadline 'a hanging check'

for name in plain task; do wait_for clean "$name" || fail "the notice stays on $name"; done
launch 60
for name in plain task; do wait_for shows "$name" || fail "no notice on $name before the servers stop"; done
kill -s STOP -- "${servers[@]:1:2}"
sleep 4
! gone "$waiter" || fail "servers that stopped for a moment ended the wait"
kill -s CONT -- "${servers[@]:1:2}"
# Longer than a notice that was on the screen or on its way when the servers stopped.
sleep 4
for name in plain task; do wait_for shows "$name" || fail "the notice did not come back on $name"; done
kill -s KILL -- "${servers[@]}"
servers=()
exits 3 'after every server was killed'
