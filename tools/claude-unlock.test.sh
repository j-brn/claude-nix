#!/usr/bin/env bash
# Checks that claude-unlock says how its program ended, closes only on a lone Esc typed after that, and ends with its terminal,
# and that only a success changes the stamp.
set -euo pipefail

UNLOCK=$(realpath -- "$1")
ROOT=$(mktemp -d)
STTY=$(type -P stty)
readonly UNLOCK ROOT STTY
trap 'kill -s KILL -- "${launched:-}" 2>/dev/null || true; rm -rf -- "$ROOT"' EXIT
fail() { echo "claude-unlock.test.sh: $*; the terminal shows: $(cat -v -- "$ROOT/log")" >&2; exit 1; }
wait_for() { for _ in {1..100}; do "$@" && return; sleep 0.1; done; return 1; }
press() { printf '%b' "$1" >&3; }
shows() { grep -aqF -- "$1" "$ROOT/log"; }
gone() { ! kill -0 "$1" 2>/dev/null; }

mkfifo -- "$ROOT/in"
exec 3<>"$ROOT/in"
# Sets a terminal mode, names its parent and itself, and ends with the status that the test writes.
cat >"$ROOT/program" <<EOF2
#!$BASH
"$STTY" \$(<"$ROOT/mode")
echo "\$PPID \$\$" >"$ROOT/pids"
until [[ -s "$ROOT/status" ]]; do read -rst 0.1 <>"$ROOT/never" || true; done
exit "\$(<"$ROOT/status")"
EOF2
chmod +x -- "$ROOT/program"
mkfifo -- "$ROOT/never"

# A background job of a script ignores Ctrl-C, unlike a popup, so the signals are set back.
runtime=
launch() {
  rm -f -- "$ROOT/pids" "$ROOT/status"
  echo "$1" >"$ROOT/mode"
  script -qfec "exec env -i --default-signal ${runtime:+XDG_RUNTIME_DIR=$runtime} $UNLOCK $ROOT/program" /dev/null \
    <"$ROOT/in" >"$ROOT/log" 2>&1 &
  launched=$!
  wait_for test -s "$ROOT/pids" || fail "the program did not start"
  read -r wrapper program <"$ROOT/pids"
}
stays() { sleep 0.5; ! gone "$wrapper" || fail "claude-unlock closed on $1"; }
closes() {
  press '\e'
  wait_for gone "$launched" || fail "claude-unlock is still there after Esc"
}

# Enter, Ctrl-C, Ctrl-D, Ctrl-Z, Ctrl-\, F7, F9, an arrow in both modes, Alt-x, a paste and text that ends in Esc.
keys=(x '\r' '\x03' '\x04' '\x1a' '\x1c' '\e[18~' '\e[20~' '\e[A' '\eOA' '\ex' '\e[200~pasted\r\e[201~' 'text\e')
for mode in sane '-icanon -echo' 'raw -echo'; do
  for status in 0 1; do
    launch "$mode"
    press 'tail\r\e'
    sleep 0.3
    echo "$status" >"$ROOT/status"
    said='Unlocked. Esc closes.'
    ((status == 0)) || said='The vault is still locked. Esc closes.'
    wait_for shows "$said" || fail "no word on status $status with the terminal at $mode"
    stays "what was typed before"
    for key in "${keys[@]}"; do
      press "$key"
      stays "$key"
    done
    closes
    # Each key costs half a second, so the full list runs once.
    keys=('\r' '\e[18~')
  done
done

# Ends the program with status $1 and takes what claude-unlock then says, without any error.
ends() {
  launch sane
  echo "$1" >"$ROOT/status"
  wait_for shows 'Esc closes.' || fail "no result on status $1 with XDG_RUNTIME_DIR=$runtime"
  ! shows 'line ' || fail "an error on status $1 with XDG_RUNTIME_DIR=$runtime"
  closes
}
runtime=
ends 0
runtime=$ROOT/run
ends 0
[[ ! -e $runtime ]] || fail "it made the missing directory"
stamp=$runtime/claude-prompt/unlocked
mkdir -p -- "${stamp%/*}"
: >"$stamp"
touch -d @1 -- "$stamp"
ends 1
[[ $(stat -c %Y -- "$stamp") == 1 ]] || fail "a failure changed the stamp"
ends 0
[[ $(stat -c %Y -- "$stamp") != 1 ]] || fail "a success left the stamp as it was"
runtime=

launch sane
press '\x03'
wait_for shows 'The vault is still locked. Esc closes.' || fail "Ctrl-C in the program shows no result"
gone "$program" || fail "Ctrl-C did not end the program"
closes

: >"$ROOT/log"
script -qfec "exec env -i --default-signal $UNLOCK $ROOT/missing" /dev/null <"$ROOT/in" >"$ROOT/log" 2>&1 &
launched=$!
wait_for shows 'The vault is still locked. Esc closes.' || fail "a program that cannot start shows no result"
closes

for lost in hangup terminal; do
  for during in program message; do
    launch sane
    if [[ $during == message ]]; then
      echo 0 >"$ROOT/status"
      wait_for shows 'Esc closes.' || fail "no result"
    fi
    if [[ $lost == hangup ]]; then kill -s HUP -- "$wrapper"; else kill -s KILL -- "$launched"; fi
    wait_for gone "$wrapper" || fail "claude-unlock outlived the loss of its $lost during the $during"
    wait_for gone "$program" || fail "the program outlived the loss of its $lost during the $during"
    wait_for gone "$launched" || fail "the terminal is still there after the loss of its $lost"
  done
done
