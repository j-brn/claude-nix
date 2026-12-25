#!/usr/bin/env bash
# Checks how long the sessions of a tmux configuration live: past their last client, and exactly as long as Claude's pane.
# F8 must detach the client from Claude's session and from a prompt, also in copy mode.
set -euo pipefail

CONF=$(realpath -- "$1")
ROOT=$(mktemp -d)
SOCK=$ROOT/sock
readonly CONF ROOT SOCK
t() { tmux -u -S "$SOCK" "$@"; }
trap 't kill-server 2>/dev/null || true; rm -rf -- "$ROOT"' EXIT
fail() { echo "jail-tmux.test.sh: $*" >&2; exit 1; }
wait_for() { for _ in {1..100}; do "$@" && return; sleep 0.1; done; return 1; }

mkfifo -- "$ROOT/in"
exec 3<>"$ROOT/in"
MARK=(';' set-option -F @claude-pane '#{pane_id}')
# Attaches a client as a launcher does, with the tmux client in place of the launcher.
launch() {
  TERM=xterm-256color script -qfec "stty cols 120 rows 40; echo \$\$ >$ROOT/client; exec tmux -u -S $SOCK -f $CONF ${*@Q}" /dev/null \
    <"$ROOT/in" >"$ROOT/client.log" 2>&1 &
  launched=$!
}
ends() { wait_for eval '! kill -0 "$launched" 2>/dev/null' || fail "the client is still there after $1"; }
on() { [[ $(t list-clients -F '#{session_name}' 2>/dev/null) == "$1" ]]; }
sessions() { [[ $(t list-sessions -F '#{session_name}' 2>/dev/null | paste -sd ' ') == "$1" ]]; }
gone() { ! t list-sessions >/dev/null 2>&1; }
exits() { kill -- "$(t display-message -p -t "=$1:0.0" '#{pane_pid}')"; }
start() {
  launch new-session -s claude -- sleep 1000 "${MARK[@]}"
  wait_for on claude || fail "no client attached: $(cat -- "$ROOT/client.log")"
  [[ $(t show-options -v -t =claude: @claude-pane) == "$(t display-message -p -t =claude:0.0 '#{pane_id}')" ]] \
    || fail "@claude-pane does not name Claude's pane"
}

launch new-session -s claude -- true "${MARK[@]}"
ends "a Claude that exits at once"
wait_for gone || fail "the server outlived a Claude that exits at once"

start
t split-window -d -t =claude: -- sleep 1000
t new-window -d -t =claude: -- sleep 1000
kill -- "$(t split-window -d -P -F '#{pane_pid}' -t =claude: -- sleep 1000)"
wait_for eval '[[ $(t list-panes -t =claude:0 | wc -l) == 2 ]]' || fail "the other pane did not close"
sessions claude || fail "the exit of another pane ended the session"
exits claude
ends "Claude's exit with another pane and window open"
wait_for gone || fail "another pane or window kept the session after Claude's exit"

start
t new-session -d -s prompt -- sleep 1000
t split-window -d -t =claude: -- sleep 1000
t switch-client -c "$(t list-clients -F '#{client_name}')" -t =prompt:
wait_for on prompt || fail "the client did not move to the prompt"
exits claude
wait_for sessions prompt || fail "sessions after Claude's exit behind a prompt: $(t list-sessions)"
on prompt || fail "Claude's exit took the client from the prompt"
exits prompt
ends "the end of the prompt"
wait_for gone || fail "the server outlived its last session"

for session in one two; do
  tmux -u -S "$SOCK" -f "$CONF" new-session -d -s "$session" -- sleep 1000 \
    ';' set-option -F -t "=$session:" @claude-pane '#{pane_id}'
  t split-window -d -t "=$session:" -- sleep 1000
done
exits one
wait_for sessions two || fail "sessions after the exit of one of two: $(t list-sessions)"
sleep 1
sessions two || fail "the exit of one session's Claude ended the other"
exits two
wait_for gone || fail "the server outlived its last session"

start
for left in claude copy-mode prompt; do
  case $left in
    copy-mode) t copy-mode -t =claude: ;;
    prompt)
      t new-session -d -s prompt -- sleep 1000
      t switch-client -c "$(t list-clients -F '#{client_name}')" -t =prompt:
      wait_for on prompt || fail "the client did not move to the prompt"
      ;;
  esac
  printf '\e[19~' >&3
  ends "F8 in $left"
  [[ $left != copy-mode || $(t display-message -p -t =claude: '#{pane_in_mode}') == 1 ]] || fail "F8 left copy mode"
  if [[ $left == prompt ]]; then sessions 'claude prompt'; else sessions claude; fi || fail "sessions after F8 in $left: $(t list-sessions)"
  launch attach-session -t =claude:
  wait_for on claude || fail "no client attached after F8 in $left"
done
t kill-session -t =prompt
exits claude
ends "Claude's exit"
wait_for gone || fail "the server outlived Claude"

# A hangup of the client alone, and a terminal that goes away with its client on it.
for lost in client terminal; do
  start
  pid=$(t display-message -p -t =claude: '#{pane_pid}')
  if [[ $lost == client ]]; then kill -s HUP -- "$(<"$ROOT/client")"; else kill -s KILL -- "$launched"; fi
  ends "the loss of its $lost"
  wait_for eval '! kill -0 "$(<"$ROOT/client")" 2>/dev/null' || fail "the tmux client outlived its $lost"
  sleep 1
  sessions claude || fail "the session ended with its $lost"
  kill -0 "$pid" || fail "Claude ended with its $lost"
  launch attach-session -t =claude:
  wait_for on claude || fail "no client attached after the loss of the $lost"
  exits claude
  ends "Claude's exit"
  wait_for gone || fail "the server outlived Claude"
done
