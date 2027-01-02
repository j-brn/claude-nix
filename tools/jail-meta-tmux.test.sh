#!/usr/bin/env bash
# Checks what the task launcher relies on from tmux under the meta configuration, with a client attached.
set -euo pipefail

CONF=$(realpath -- "$1")
UNLOCK=$(realpath -- "$2")
ROOT=$(mktemp -d)
SOCK=$ROOT/sock
FALSE=$(type -P false)
readonly CONF UNLOCK ROOT SOCK FALSE
t() { tmux -u -S "$SOCK" "$@"; }
# The server of the child session the view attaches to.
c() { tmux -u -S "$ROOT/child" "$@"; }
trap 't kill-server 2>/dev/null || true; c kill-server 2>/dev/null || true; rm -rf -- "$ROOT"' EXIT
unset SSH_CONNECTION
fail() { echo "jail-meta-tmux.test.sh: $*" >&2; exit 1; }
wait_for() { for _ in {1..300}; do "$@" && return; sleep 0.1; done; return 1; }

# Each program shows text to select, after a clipboard write that tmux must not pass on.
cat >"$ROOT/rec" <<EOF
#!$BASH
printf '<%s>' "\$@" >"$ROOT/\$1.args"
# Or the terminal line would keep a Ctrl+V.
stty lnext undef
printf '\e]52;c;bGVhaw==\atext of %s\n' "\$1"
exec cat >"$ROOT/\$1.keys"
EOF
chmod +x -- "$ROOT/rec"

mkfifo -- "$ROOT/in"
exec 3<>"$ROOT/in"
# With false as default-shell, a pane command run through a shell would not start the program.
TERM=xterm-256color script -qfec "stty cols 120 rows 40; exec tmux -u -S $SOCK -f $CONF \
  set-option -g default-shell $FALSE ';' new-session -d -s app+api -e 'CLAUDE_JAIL_DIR=$(pwd -P)' -- $ROOT/rec main ';' \
  set-option -F -t =app+api: @claude-pane '#{pane_id}' ';' \
  set-option -t =app+api: mouse on ';' set-option -t =app+api: key-table meta ';' attach-session -t =app+api:" /dev/null \
  <"$ROOT/in" >"$ROOT/client.log" 2>&1 &
attached() { [[ $(t list-clients -F '#{session_name}' 2>/dev/null) == app+api ]]; }
wait_for attached || fail "no client attached: $(cat -- "$ROOT/client.log")"
t new-session -d -s app -- "$ROOT/rec" other

t has-session -t =app+api || fail "has-session found no =app+api"
! t has-session -t =app+ap 2>/dev/null || fail "=app+ap matched a session"
[[ $(t display-message -p -t =app: '#{session_name}') == app ]] || fail "=app: did not match app"
[[ $(t display-message -p -t =app+api: '#{session_name}') == app+api ]] || fail "=app+api: did not match app+api"
[[ $(t show-options -v -t =app+api: key-table) == meta ]] || fail "key-table is not meta"
[[ $(t show-options -gv default-shell) == "$FALSE" ]] || fail "default-shell is not $FALSE"
main=$(t display-message -p -t =app+api: '#{pane_id}')

# As the start does, from inside Claude's pane.
TMUX=$SOCK,0,0 TMUX_PANE=$main tmux split-window -h -f -d -l 36 -t "$main" -- "$ROOT/rec" side 'arg one' 'arg;two' \
  ';' select-pane -d -t ':0.{right}' ';' set-option -F -t ':0.{right}' @panel '#{pane_id}'
side=$(t show-options -v -t =app+api: @panel)
wait_for test -e "$ROOT/side.args" || fail "split-window did not run the program"
[[ $(<"$ROOT/side.args") == '<side><arg one><arg;two>' ]] || fail "split-window arguments: $(<"$ROOT/side.args")"
[[ $(t display-message -p -t "$side" '#{pane_input_off} #{pane_width}') == '1 36' ]] || fail "side pane: $(t display-message -p -t "$side" '#{pane_input_off} #{pane_width}')"

t select-pane -t "$side"
[[ $(t display-message -p -t =app+api: '#{pane_id} #{pane_input_off}') == "$side 1" ]] || fail "side pane is not active with input off"
printf 'dropped\r' >&3
# The key travels through the client; the select-pane below must not overtake it.
sleep 1
t select-pane -t "$main"
printf 'typed\r' >&3
wait_for grep -qx typed "$ROOT/main.keys" || fail "typed key missed the first pane; side pane got: $(cat -- "$ROOT/side.keys")"
[[ ! -s $ROOT/side.keys ]] || fail "side pane got keys: $(<"$ROOT/side.keys")"
! grep -q dropped "$ROOT/main.keys" || fail "main pane got the keys typed into the side pane"
[[ $(t display-message -p -t =app+api: '#{pane_id}') == "$main" ]] || fail "the first pane is no longer active"

t new-window -t =app+api:1 -- "$ROOT/rec" win a b
wait_for test -e "$ROOT/win.args" || fail "new-window did not run the program"
[[ $(<"$ROOT/win.args") == '<win><a><b>' ]] || fail "new-window arguments: $(<"$ROOT/win.args")"
[[ $(t list-windows -t =app+api: -F '#{window_index}' | grep -cx 1) == 1 ]] || fail "window 1 missing in app+api"
[[ $(t list-windows -t =app: | wc -l) == 1 ]] || fail "app does not have exactly one window"

cat >"$ROOT/view" <<EOF2
#!$BASH
printf '<%s>' "\$@" >"$ROOT/\$1.args"
[[ \$5 != child ]] || exec env -u TMUX CLAUDE_COPY_TMUX="\$TMUX" tmux -S "$ROOT/child" attach-session -t =child:
exec sleep 1000
EOF2
chmod +x -- "$ROOT/view"
t kill-window -t =app+api:1
for o in @claude-task="$ROOT/view" @tmux=/tmux @task=task-1 @next=app+api; do t set-option -t =app+api: "${o%%=*}" "${o#*=}"; done
client=$(t list-clients -F '#{client_name}')
press() {
  t set-option -t =app+api: @next "$1"
  t send-keys -K -c "$client" F12 || fail "F12 with @next=$1 failed"
}
# The binding ends with the signal, so the wait returns once its commands have run.
f12() {
  rm -f -- "$ROOT/view.args"
  press "$1"
  timeout 10 tmux -u -S "$SOCK" wait-for claude-task-draw || fail "F12 with @next=$1 did not signal claude-task-draw"
  t has-session -t =app+api || fail "F12 with @next=$1 ended the session or the server"
}
dead() { [[ $(t display-message -p -t =app+api:1 '#{pane_dead}') == "$1" ]]; }
viewed() {
  wait_for test -s "$ROOT/view.args" || fail "F12 did not start the view of $1"
  [[ $(<"$ROOT/view.args") == "<view><--tmux></tmux><task-1><$1>" ]] || fail "view arguments: $(<"$ROOT/view.args")"
  dead 0 || fail "the view of $1 is not running in window 1"
}
windows() {
  local have
  have=$(t list-windows -t =app+api: -F '#{window_index}' | paste -sd ' ')
  [[ $have == "$1" ]] || fail "windows: $have, expected $1"
}

f12 app+api; viewed app+api; windows '0 1'
[[ $(t show-options -wv -t =app+api:1 remain-on-exit) == on ]] || fail "the view window does not remain on exit"
f12 web; viewed web; windows '0 1'
kill -- "$(t display-message -p -t =app+api:1 '#{pane_pid}')"
wait_for dead 1 || fail "the view pane did not stay dead"
f12 app; viewed app; windows '0 1'

# Window 0's panes as "<is main> <active> <input off> <width>" each.
panes() { t list-panes -t =app+api:0 -F "#{==:#{pane_id},$main} #{pane_active} #{pane_input_off} #{pane_width}" | paste -sd ' '; }
shown='1 1 0 83 0 0 1 36'
hidden='1 1 0 120'
has_panes() { [[ $(panes) == "$1" ]]; }
f10() {
  t send-keys -K -c "$client" F10 || fail "F10 failed"
  wait_for has_panes "$1" || fail "panes after F10: $(panes), expected $1"
}
[[ $(panes) == "$shown" ]] || fail "panes before F10: $(panes)"
t send-keys -K -c "$client" F10 || fail "F10 in the view failed"
sleep 1
[[ $(panes) == "$shown" ]] || fail "F10 in the view changed window 0: $(panes)"
[[ $(t list-panes -t =app+api:1 | wc -l) == 1 ]] || fail "F10 in the view split the view"
windows '0 1'

# SGR mouse reports as the client's terminal sends them; 32 is motion with the button held.
drag() { printf '\e[<0;%d;%dM\e[<32;%d;%dM' "$1" "$2" "$3" "$2" >&3; }
release() { printf '\e[<0;%d;%dm' "$1" "$2" >&3; }
click() { printf '\e[<0;%d;%dM\e[<0;%d;%dm' "$1" "$2" "$1" "$2" >&3; }
in_mode() { [[ $(t display-message -p -t "$1" '#{pane_in_mode}') == "$2" ]]; }
copied() { [[ $(grep -ao $'\e]52;[^;]*;[A-Za-z0-9+/=]*' "$ROOT/client.log" | tail -1 | sed 's/.*;//' | base64 -d) == "$1" ]]; }
drag 1 1 10 1
sleep 1
in_mode '=app+api:1' 0 || fail "a drag in the view entered copy-mode"
release 10 1

f11() {
  t send-keys -K -c "$client" F11 || fail "F11 failed"
  timeout 10 tmux -u -S "$SOCK" wait-for claude-task-draw || fail "F11 did not signal claude-task-draw"
  t has-session -t =app+api || fail "F11 ended the session or the server"
}
f11; windows 0
[[ $(panes) == "$shown" ]] || fail "F11 in the view changed window 0: $(panes)"
f11; windows 0
[[ $(panes) == "$shown" ]] || fail "F11 in window 0 changed window 0: $(panes)"
f12 app; viewed app; windows '0 1'

f12 ''; windows 0
f12 ''; windows 0
f10 "$hidden"
f10 "$shown"
wait_for test -s "$ROOT/panel.args" || fail "F10 did not start the panel"
[[ $(<"$ROOT/panel.args") == '<panel><--tmux></tmux><task-1>' ]] || fail "panel arguments: $(<"$ROOT/panel.args")"
printf 'again\r' >&3
wait_for grep -qx again "$ROOT/main.keys" || fail "a key typed after F10 missed the Claude pane"
f10 "$hidden"
f10 "$shown"
t has-session -t =app+api || fail "F10 ended the session or the server"

! grep -q $'\e]52' "$ROOT/client.log" || fail "a clipboard write from a pane reached the client"
drag 1 1 30 1
wait_for in_mode "$main" 1 || fail "a drag in the Claude pane did not enter copy-mode"
release 30 1
wait_for copied 'text of main' || fail "the release did not copy the selection to the client"
wait_for in_mode "$main" 0 || fail "the release did not leave copy-mode"

drag 90 1 100 1
wait_for in_mode =app+api:0.1 1 || fail "a drag in the panel did not enter copy-mode"
[[ $(t display-message -p -t =app+api: '#{pane_id}') == "$main" ]] || fail "a drag in the panel changed the active pane"
printf 'panel\r' >&3
wait_for grep -qx panel "$ROOT/main.keys" || fail "a key typed during a drag in the panel missed the Claude pane"
release 100 1
wait_for in_mode =app+api:0.1 0 || fail "the release in the panel did not leave copy-mode"

drag 1 2 10 2
wait_for in_mode "$main" 1 || fail "a drag in the Claude pane did not enter copy-mode"
release 100 2
sleep 1
in_mode "$main" 1 || fail "a release over the panel left copy-mode"
click 5 2
wait_for in_mode "$main" 0 || fail "a click did not leave copy-mode"
printf 'clicked\r' >&3
wait_for grep -qx clicked "$ROOT/main.keys" || fail "a key typed after the click missed the Claude pane"

# The client's terminal is resized as a user would, since resize-window would switch
# window-size to manual. A second hook, run after the one under test, counts the runs.
pty=$(t list-clients -F '#{client_tty}')
t set-option -g @fired 0
t set-hook -ga window-resized "set-option -gF @fired '#{e|+:#{@fired},1}'"
fired() { t show-options -gv @fired; }
ran() { (( $(fired) > $1 )); }
cols() {
  local before
  before=$(fired)
  stty -F "$pty" cols "$1"
  wait_for ran "$before" || fail "window-resized did not run after a resize to $1 columns"
}
at() { wait_for has_panes "$2" || fail "panes at $1 columns: $(panes), expected $2"; }
# A change the hook would make has had time to land.
still() { sleep 1; [[ $(panes) == "$1" ]] || fail "$2: $(panes), expected $1"; }
once() {
  local before
  before=$(fired)
  cols "$1"
  at "$1" "$2"
  sleep 1
  [[ $(fired) == $((before + 1)) ]] || fail "the hook's own change at $1 columns ran it again"
}

[[ $(t show-hooks -g window-resized | grep -c '^window-resized\[') == 2 ]] || fail "hooks: $(t show-hooks -g window-resized)"
once 119 '1 1 0 119'
rm -f -- "$ROOT/panel.args"
once 150 '1 1 0 104 0 0 1 45'
wait_for test -s "$ROOT/panel.args" || fail "the hook did not start the panel"
[[ $(<"$ROOT/panel.args") == '<panel><--tmux></tmux><task-1>' ]] || fail "panel arguments from the hook: $(<"$ROOT/panel.args")"
printf 'hooked\r' >&3
wait_for grep -qx hooked "$ROOT/main.keys" || fail "a key typed after the hook opened the panel missed the Claude pane"
once 170 '1 1 0 118 0 0 1 51'
# tmux rounds 30% down, as the start does.
cols 121; at 121 '1 1 0 84 0 0 1 36'
cols 199; at 199 '1 1 0 139 0 0 1 59'
cols 210; at 210 '1 1 0 149 0 0 1 60'

f10 '1 1 0 210'
cols 230; still '1 1 0 230' "a resize after F10 hid the panel"
f10 '1 1 0 169 0 0 1 60'
cols 100; at 100 '1 1 0 100'
f10 '1 1 0 63 0 0 1 36'
still '1 1 0 63 0 0 1 36' "F10 in a narrow window"
cols 110; at 110 '1 1 0 110'

# Only the panel's id counts, not which pane takes no input.
t select-pane -d -t =app+api:0
cols 130; at 130 '1 1 1 90 0 0 1 39'
f10 '1 1 1 130'
t select-pane -e -t =app+api:0
f10 '1 1 0 90 0 0 1 39'

t set-option -u -t =app+api: @task
cols 115; sleep 1
[[ $(panes) == '1 1 0 '*' 0 0 1 '* ]] || fail "the hook acted without @task: $(panes)"
t send-keys -K -c "$client" F10 || fail "F10 failed"
sleep 1
[[ $(panes) == '1 1 0 '*' 0 0 1 '* ]] || fail "F10 acted without @task: $(panes)"
t set-option -t =app+api: @task task-1
cols 141; at 141 '1 1 0 98 0 0 1 42'

# With window-size latest only the current window follows the client, so window 0 catches up
# when F12 makes it current again.
view1() { [[ $(t list-panes -t =app+api:1 | wc -l) == 1 ]] || fail "the hook split the view"; }
f12 app; viewed app; windows '0 1'
cols 110; still '1 1 0 98 0 0 1 42' "a resize while the view is current changed window 0"; view1
f12 ''; windows 0; at 110 '1 1 0 110'
f12 app; viewed app
rm -f -- "$ROOT/panel.args"
cols 180; still '1 1 0 110' "a resize while the view is current changed window 0"; view1
f12 ''; windows 0; at 180 '1 1 0 125 0 0 1 54'
wait_for test -s "$ROOT/panel.args" || fail "the hook did not start the panel on the return to window 0"

# The host shell of window 0 and the one of a child in the view. Each records its input.
for shell in shell child-shell; do
  printf '#!%s\nexec cat >%q\n' "$BASH" "$ROOT/$shell.keys" >"$ROOT/$shell"
  chmod +x -- "$ROOT/$shell"
done
t set-option -g default-shell "$ROOT/shell"
c -f "$CONF" set-option -g default-shell "$ROOT/child-shell" ';' new-session -d -s child -e "CLAUDE_JAIL_DIR=$(pwd -P)" -- "$ROOT/rec" child \
  ';' set-option -F @claude-pane '#{pane_id}' ';' set-option mouse on
# Per pane of window 0: whose it is, whether it is active, whether the window is zoomed.
whose="#{?@host-shell,shell,#{?#{==:#{pane_id},$main},claude,panel}} #{pane_active}#{window_zoomed_flag}"
shells() { t list-panes -t =app+api:0 -F "$whose" | paste -sd ' '; }
places() { t list-panes -t =app+api:0 -F "$whose #{pane_left} #{pane_width}x#{pane_height}" | paste -sd ' '; }
has_shells() { [[ $(shells) == "$1" ]]; }
shells_are() { wait_for has_shells "$1" || fail "panes after $2: $(shells), expected $1"; }
f() { printf '\e[%d~' $((11 + $1)) >&3; shells_are "$2" "F$1 $3"; }
typed() { printf '%s\r' "$1" >&3; wait_for grep -qxF -- "$1" "$ROOT/$2.keys" || fail "typed key missed $2: $1"; }
ends() { kill -- "$(t list-panes -t =app+api:0 -F "$whose #{pane_pid}" | sed -n "s/^$1 .* //p")"; }
one_view() { [[ $(t list-panes -t =app+api:1 | wc -l) == 1 ]] || fail "$1 split the view"; }
childs() { c list-panes -t =child: -F '#{?@host-shell,shell,claude} #{pane_active}' | paste -sd ' '; }
has_childs() { [[ $(childs) == "$1" ]]; }
childs_are() { wait_for has_childs "$1" || fail "the child's panes after $2: $(childs), expected $1"; }
prompt_over() {
  t new-session -d -s prompt -- sleep 1000
  t switch-client -c "$client" -t =prompt:
  printf '\e[20~' >&3
  sleep 1
  [[ $(t list-panes -s -t =prompt: | wc -l) == 1 ]] || fail "F9 acted in a prompt"
  t switch-client -c "$client" -t =app+api:
  t kill-session -t =prompt
}

# The shell is below Claude and the panel beside both, whichever came first.
f 9 'claude 00 shell 10 panel 00' 'beside the panel'
beside=$(places)
[[ $beside =~ ^'claude 00 0 125x'[0-9]+' shell 10 0 125x'[0-9]+' panel 00 126 54x39'$ ]] || fail "places: $beside"
typed one shell
# Without @claude-unlock F7 goes to the pane.
typed $'\e[18~' shell
[[ $(t capture-pane -p -t '=app+api:0.{bottom-left}') != *'launch directory'* ]] || fail "the launch directory counts as replaced"
f 10 'claude 00 shell 10' 'with the shell open'
f 10 'claude 00 shell 10 panel 00' 'with the shell open'
[[ $(places) == "$beside" ]] || fail "places after F10: $(places), expected $beside"
f 9 'claude 10 shell 00 panel 00' 'in the shell'
typed two main
f 9 'claude 00 shell 10 panel 00' 'in Claude'
f 9 'claude 10 shell 00 panel 00' 'in the shell'
t copy-mode -t "$main"
f 9 'claude 00 shell 10 panel 00' 'in copy mode'
in_mode "$main" 1 || fail "F9 left copy mode"
t send-keys -X -t "$main" cancel

click 150 5
sleep 1
shells_are 'claude 00 shell 10 panel 00' 'a click on the panel'
click 5 5
shells_are 'claude 10 shell 00 panel 00' 'a click on Claude'
click 5 35
shells_are 'claude 00 shell 10 panel 00' 'a click on the shell'
printf '\e[<64;5;5M' >&3
wait_for in_mode "$main" 1 || fail "the wheel over Claude did not scroll it"
shells_are 'claude 00 shell 10 panel 00' 'the wheel over Claude'
drag 1 5 9 5
shells_are 'claude 10 shell 00 panel 00' 'a drag in Claude'
release 9 5
wait_for in_mode "$main" 0 || fail "the release in Claude did not leave copy-mode"
f 9 'claude 00 shell 10 panel 00' 'in Claude'

prompt_over
shells_are 'claude 00 shell 10 panel 00' 'a prompt'
typed three shell

# F10 in a narrow window shows the panel beside both panes, F9 fills the window again.
cols 210; shells_are 'claude 00 shell 10 panel 00' 'a resize to 210'
[[ $(places) == *' panel 00 150 60x39' ]] || fail "places at 210 columns: $(places)"
cols 110; shells_are 'claude 00 shell 10' 'a resize to 110'
cols 90; shells_are 'claude 00 shell 10' 'a resize to 90'
f 9 'claude 11 shell 01' 'in a narrow window'
f 9 'claude 01 shell 11' 'in a narrow window'
f 10 'claude 00 shell 10 panel 00' 'in a zoomed window'
f 9 'claude 11 shell 01 panel 01' 'beside a panel in a narrow window'
f 10 'claude 10 shell 00 panel 00' 'with the panel behind a zoomed pane'
f 10 'claude 11 shell 01' 'in a narrow window with the panel shown'
f 9 'claude 01 shell 11' 'after F10 closed the panel'
cols 130; sleep 1; shells_are 'claude 01 shell 11' 'a resize to 130 with the panel hidden'
f 10 'claude 00 shell 10 panel 00' 'in a wide zoomed window'
cols 95; shells_are 'claude 01 shell 11' 'a resize to 95'
cols 130; shells_are 'claude 00 shell 10 panel 00' 'a resize back to 130'
cols 90; shells_are 'claude 01 shell 11' 'a resize to 90'
f 10 'claude 00 shell 10 panel 00' 'in a zoomed window'
f 9 'claude 11 shell 01 panel 01' 'in Claude'
cols 95; shells_are 'claude 11 shell 01' 'a resize to 95 with the panel behind a zoomed pane'
f 10 'claude 10 shell 00 panel 00' 'in a zoomed window'
f 9 'claude 01 shell 11 panel 01' 'in the shell'
cols 150; shells_are 'claude 00 shell 10 panel 00' 'a resize to 150 with the panel behind a zoomed pane'
[[ $(places) == *' panel 00 105 45x39' ]] || fail "places at 150 columns: $(places)"

ends panel; shells_are 'claude 00 shell 10' "the panel's exit"
f 10 'claude 00 shell 10 panel 00' 'after the exit of the panel'
ends panel; shells_are 'claude 00 shell 10' "the panel's exit"
cols 180; shells_are 'claude 00 shell 10 panel 00' "a resize after the panel's exit"
ends panel; shells_are 'claude 00 shell 10' "the panel's exit"
# In one call both look for a panel before either has opened one.
t resize-window -t =app+api:0 -x 170 ';' send-keys -K -c "$client" F10
sleep 1
shells_are 'claude 00 shell 10 panel 00' 'F10 and a resize at once'
t set-option -wu -t =app+api:0 window-size

# In the view the keys and the mouse belong to the child. F12 with a second pane there once crashed the server.
f12 child; viewed child
view_attached() { [[ $(c list-clients | wc -l) == 1 ]]; }
wait_for view_attached || fail "the view did not attach to the child"
printf '\e[20~' >&3
childs_are 'claude 0 shell 1' 'F9 in the view'
one_view F9
typed four child-shell
[[ $(c capture-pane -p -t =child:) != *'launch directory'* ]] || fail "the child's launch directory counts as replaced"
prompt_over
typed five child-shell
[[ $(t display-message -p -t =app+api: '#{window_index}') == 1 ]] || fail "the prompt closed the view"
click 5 5
childs_are 'claude 1 shell 0' 'a click in the view'
printf '\e[20~' >&3
childs_are 'claude 0 shell 1' 'F9 in the view'

# A prompt that ends by itself leaves its key table with the client.
t new-session -d -s prompt -- sleep 1000
t switch-client -c "$client" -t =prompt:
kill -- "$(t display-message -p -t =prompt: '#{pane_pid}')"
wait_for attached || fail "the client did not return from the prompt"
[[ $(t display-message -p -c "$client" '#{client_key_table} #{window_index}') == 'root 1' ]] \
  || fail "after the prompt: $(t display-message -p -c "$client" '#{client_key_table} #{window_index}')"
printf '\e[20~' >&3
childs_are 'claude 1 shell 0' 'F9 in the view after a prompt ended'
one_view 'F9 after a prompt ended'
f12 child; viewed child; windows '0 1'; one_view F12
wait_for view_attached || fail "the view did not attach to the child again"
shells_are 'claude 00 shell 10 panel 00' 'F9 in the view'

# A terminal that attaches starts the open view again for its child, in the terminal's environment.
ssh='192.0.2.1 1 192.0.2.2 22'
mkfifo -- "$ROOT/in2"
view_pid() { c list-clients -F '#{client_pid}'; }
over_ssh() { grep -qzxF -- "SSH_CONNECTION=$ssh" "/proc/$(view_pid)/environ" 2>/dev/null; }
terminals() { [[ $(t list-clients | wc -l) == "$1" ]]; }
second() {
  env TERM=xterm-256color "$@" script -qfec "stty $(stty -F "$pty" size | sed 's/\(.*\) /rows \1 cols /'); exec tmux -u -S $SOCK attach-session -t =app+api:" \
    /dev/null <>"$ROOT/in2" >"$ROOT/second.log" 2>&1 &
  wait_for terminals 2 || fail "no second terminal attached: $(cat -- "$ROOT/second.log")"
}
leave() {
  t detach-client -t "$(t list-clients -F '#{client_name}' | grep -vxF -- "$client")"
  wait_for terminals 1 || fail "the second terminal did not leave"
  sleep 1
}
! over_ssh || fail "the view has an SSH connection from the start"
t set-option -t =app+api: @next app
before=$(view_pid)
rm -f -- "$ROOT/view.args"
second SSH_CONNECTION="$ssh"
wait_for over_ssh || fail "the view did not take the environment of the second terminal"
wait_for view_attached || fail "two views are attached to the child"
after=$(view_pid)
[[ $after != "$before" ]] || fail "the view did not start again"
viewed child; windows '0 1'; one_view 'a second terminal'
leave
[[ $(view_pid) == "$after" ]] || fail "the view started again for a terminal that left"
second
wait_for eval '[[ -n $(view_pid) && $(view_pid) != "$after" ]]' || fail "the view did not start again for a local terminal"
! over_ssh || fail "the view kept the SSH connection of a terminal that left"
leave
# A view that has ended stays as it is, and without one none opens.
kill -- "$(t display-message -p -t =app+api:1 '#{pane_pid}')"
wait_for dead 1 || fail "the view pane did not stay dead"
rm -f -- "$ROOT/view.args"
second
sleep 1
dead 1 || fail "a second terminal started a view that had ended"
leave
f11; windows 0
second
sleep 1
windows 0
[[ ! -e $ROOT/view.args ]] || fail "a second terminal opened a view"
leave
f12 child; viewed child
wait_for view_attached || fail "the view did not attach to the child again"

# F7 opens the unlock program over window 0 and over the view, under both key tables.
cat >"$ROOT/program" <<EOF2
#!$BASH
echo "\$PPID" >"$ROOT/unlock.pid"
IFS= read -r line
printf '%s' "\$line" >"$ROOT/unlock.keys"
EOF2
printf '#!%s\nexec %q %q\n' "$BASH" "$UNLOCK" "$ROOT/program" >"$ROOT/unlock"
chmod +x -- "$ROOT/program" "$ROOT/unlock"
closed() { ! kill -0 "$(<"$ROOT/unlock.pid")" 2>/dev/null; }
result() { grep -aqF 'Unlocked. Esc closes.' "$ROOT/client.log"; }
f7() {
  rm -f -- "$ROOT/unlock.pid" "$ROOT/unlock.keys"
  : >"$ROOT/client.log"
  printf '%b' "${key:-\e[18~}" >&3
  wait_for test -s "$ROOT/unlock.pid" || fail "F7 $1 did not start the unlock program"
  printf 'secret\r' >&3
  wait_for result || fail "F7 $1 shows no result"
  [[ $(<"$ROOT/unlock.keys") == secret ]] || fail "F7 $1 gave the program $(<"$ROOT/unlock.keys")"
  printf '\e[19~\e[21~\e[23~\e[24~' >&3
  sleep 1
  ! closed || fail "a function key closed the popup"
  attached || fail "F8 in the popup detached the client"
  printf '\e' >&3
  wait_for closed || fail "Esc did not close the popup"
  sleep 0.3
  ! grep -qs secret "$ROOT/"{main,child,child-shell,shell}.keys || fail "a pane got the keys typed into the popup"
}
[[ $(t display-message -p -c "$client" '#{client_key_table}') == meta ]] || fail "the client is not in the meta table"
typed $'\e[18~' child
typed $'\e[17~' child
# In the view Ctrl+V runs the program of the child's server, for the view's client and the child's pane.
for server in t c; do
  printf '#!%s\nprintf "%%s\\n" "$*" >>%q\nexit 1\n' "$BASH" "$ROOT/paste-$server.log" >"$ROOT/paste-$server"
  chmod +x -- "$ROOT/paste-$server"
  "$server" set-option -g @claude-paste-image "$ROOT/paste-$server"
done
typed $'\x16' child
[[ $(<"$ROOT/paste-c.log") == "key $(c list-clients -F '#{client_pid}') $(c show-options -v -t =child: @claude-pane)" && ! -e $ROOT/paste-t.log ]] \
  || fail "Ctrl+V in the view ran: $(cat -- "$ROOT"/paste-?.log)"
# F5 in the view runs the program of the child's server too, which reaches the terminal through the outer one.
for server in t c; do
  cat >"$ROOT/copy-$server" <<EOF2
#!$BASH
printf '%s\n' "\$*" >>"$ROOT/copy-$server.log"
while IFS= read -r -d '' entry; do [[ \$entry != CLAUDE_COPY_TMUX=* ]] || outer=\${entry#*=}; done <"/proc/\$1/environ"
outer=\${outer-\$TMUX}
printf 'copied in $server' | "$(type -P tmux)" -S "\${outer%%,*}" load-buffer -w -t "$client" -
EOF2
  chmod +x -- "$ROOT/copy-$server"
  "$server" set-option -g @claude-copy "$ROOT/copy-$server"
done
printf '\e[15~' >&3
wait_for copied 'copied in c' || fail "F5 in the view did not reach the terminal"
[[ $(<"$ROOT/copy-c.log") == "$(c list-clients -F '#{client_pid}') $(c display-message -p -t =child:0.0 '#{pane_pid}')" && ! -e $ROOT/copy-t.log ]] \
  || fail "F5 in the view ran: $(cat -- "$ROOT"/copy-?.log)"
sleep 0.3
t set-option -g @claude-offer "$ROOT/unlock"
key='\e[17~' f7 'as F6 in the view'
t set-option -g @claude-unlock "$ROOT/unlock"
f7 'in the view'
windows '0 1'
typed six child
t new-session -d -s prompt -- sleep 1000
t switch-client -c "$client" -t =prompt:
kill -- "$(t display-message -p -t =prompt: '#{pane_pid}')"
wait_for attached || fail "the client did not return from the prompt"
f7 'in the view after a prompt ended'
f11
windows 0
f7 'in window 0'
shells_are 'claude 00 shell 10 panel 00' 'F7 in window 0'
typed seven shell
f 9 'claude 10 shell 00 panel 00' 'in the shell'
typed $'\x16' main
pasted="key $(t display-message -p -c "$client" '#{client_pid}') $main"
[[ $(<"$ROOT/paste-t.log") == "$pasted" ]] || fail "Ctrl+V in window 0 ran: $(<"$ROOT/paste-t.log")"
printf '\e[15~' >&3
wait_for copied 'copied in t' || fail "F5 in window 0 did not reach the terminal"
[[ $(<"$ROOT/copy-t.log") == "$(t display-message -p -c "$client" '#{client_pid}') $(t display-message -p -t "$main" '#{pane_pid}')" ]] \
  || fail "F5 in window 0 ran: $(<"$ROOT/copy-t.log")"
sleep 0.3
t select-pane -t '=app+api:0.{right}'
shells_are 'claude 00 shell 00 panel 10' 'the selection of the panel'
printf '\x16' >&3
sleep 1
[[ $(<"$ROOT/paste-t.log") == "$pasted" ]] || fail "Ctrl+V in the panel ran the program"
f 9 'claude 00 shell 10 panel 00' 'in the panel'
f12 child; viewed child
wait_for view_attached || fail "the view did not attach to the child again"

# Both end while the view is the current window.
ends panel; shells_are 'claude 00 shell 10' "the panel's exit behind the view"
[[ $(t show-options -wv -t =app+api:0 pane-border-status) == top ]] || fail "the line above the shell went with the panel"
ends shell; shells_are 'claude 10' "the shell's exit behind the view"
no_line() { [[ -z $(t show-options -wv -t =app+api:0 pane-border-status) ]]; }
wait_for no_line || fail "the line stayed after the shell's exit behind the view"
f11; windows 0
f 10 'claude 10 panel 00' 'after both exits'

# Whether a key binding can run between the hook's commands is not known, so F10 is pressed
# around resizes and the result at rest must be one Claude pane and at most one panel.
for n in 150 125 170 119 160; do
  before=$(fired)
  t send-keys -K -c "$client" F10 || fail "F10 failed"
  stty -F "$pty" cols "$n"
  t send-keys -K -c "$client" F10 || fail "F10 failed"
  wait_for ran "$before" || fail "window-resized did not run after a resize to $n columns"
  sleep 1
  [[ $(panes) =~ ^'1 1 0 '[0-9]+(' 0 0 1 '[0-9]+)?$ ]] || fail "panes after F10 around a resize to $n: $(panes)"
done

printf '\e[20~' >&3
opened() { [[ $(shells) == *' shell 10'* ]]; }
wait_for opened || fail "F9 did not open a shell: $(shells)"
f12 app; viewed app
kill -- "$(t display-message -p -t "$main" '#{pane_pid}')"
gone() { ! t has-session -t =app+api 2>/dev/null; }
wait_for gone || fail "Claude's exit with the shell and the view open did not end the session"
t has-session -t =app || fail "the server is gone after Claude's exit ended the meta session"

# The client has moved to app but kept the meta table, which drops the next key; a switch
# resets the table.
[[ $(t list-clients -F '#{session_name} #{client_key_table}') == 'app meta' ]] || fail "the client did not move to app: $(t list-clients)"
printf '\e[20~' >&3
sleep 1
[[ $(t list-panes -s -t =app: | wc -l) == 1 ]] || fail "F9 opened a shell in a session without Claude"
t new-session -d -s root -- "$ROOT/rec" root
t set-option -t =root: mouse on
t switch-client -c "$client" -t =root:
[[ $(t list-clients -F '#{client_key_table}') == root ]] || fail "the client's key table after the switch: $(t list-clients -F '#{client_key_table}')"
shows() { t capture-pane -p -t =root: | grep -qx 'text of root'; }
wait_for shows || fail "the root session shows no text"
drag 1 1 30 1
wait_for in_mode =root: 1 || fail "a drag with the root table did not enter copy-mode"
release 30 1
wait_for copied 'text of root' || fail "the release with the root table did not copy the selection to the client"
wait_for in_mode =root: 0 || fail "the release with the root table did not leave copy-mode"

# app has the mouse off.
drag 1 1 30 1
wait_for in_mode =root: 1 || fail "a drag with the root table did not enter copy-mode"
t switch-client -c "$client" -t =app:
printf 'switched\r' >&3
wait_for grep -qx switched "$ROOT/other.keys" || fail "a key typed after a switch in the middle of a drag missed app"

drag 1 1 30 1
sleep 1
in_mode '=app:' 0 || fail "a drag with the mouse off entered copy-mode"
release 30 1
printf '\e[<64;5;5M' >&3
sleep 1
in_mode '=app:' 0 || fail "a release or the wheel with the mouse off entered copy-mode"
printf 'off\r' >&3
wait_for grep -qx off "$ROOT/other.keys" || fail "a key typed with the mouse off missed the pane: $(cat -v -- "$ROOT/other.keys")"

# The view closes with the last client of the server, which here leaves from another session.
t new-session -d -s meta -- sleep 1000
t new-window -d -t =meta:1 -- env -u TMUX tmux -S "$ROOT/child" attach-session -t =child:
t set-option -w -t =meta:1 remain-on-exit on
TERM=xterm-256color script -qfec "stty cols 120 rows 40; exec tmux -u -S $SOCK attach-session -t =root:" /dev/null \
  <"$ROOT/in" >"$ROOT/second.log" 2>&1 &
clients() { [[ $("$1" list-clients | wc -l) == "$2" ]]; }
wait_for clients t 2 || fail "no second client attached: $(cat -- "$ROOT/second.log")"
wait_for clients c 1 || fail "the view did not attach to the child"
t detach-client -t "$client"
wait_for clients t 1 || fail "the first client did not detach"
sleep 1
clients c 1 || fail "the view closed with a client left"
kill -s KILL -- "$!"
wait_for clients t 0 || fail "the second client outlived its terminal"
wait_for clients c 0 || fail "the view outlived the last client"
timeout 10 tmux -u -S "$SOCK" wait-for claude-task-draw || fail "the closed view did not signal claude-task-draw"
[[ $(t list-windows -a -F '#{session_name}:#{window_index}' | paste -sd ' ') == 'app:0 meta:0 root:0' ]] \
  || fail "windows after the last client left: $(t list-windows -a)"

# F8 leaves the meta session, from Claude's pane, from copy mode, from the view and from a prompt session.
t set-option -t =meta: key-table meta
for left in claude copy-mode view prompt; do
  SSH_CONNECTION=$ssh TERM=xterm-256color script -qfec "stty cols 120 rows 40; exec tmux -u -S $SOCK attach-session -t =meta:" /dev/null \
    <"$ROOT/in" >"$ROOT/f8.log" 2>&1 &
  wait_for clients t 1 || fail "no client attached to the meta session: $(cat -- "$ROOT/f8.log")"
  case $left in
    copy-mode) t copy-mode -t =meta:0 ;;
    view)
      t new-window -t =meta:1 -- env -u TMUX tmux -S "$ROOT/child" attach-session -t =child:
      wait_for clients c 1 || fail "the view did not attach to the child"
      # How the program of Ctrl+V knows that the terminal is not at this machine.
      grep -qzxF -- "SSH_CONNECTION=$ssh" "/proc/$(c list-clients -F '#{client_pid}')/environ" || fail "the view does not know of the SSH connection"
      c copy-mode -t =child:
      ;;
    prompt)
      t new-session -d -s prompt -- sleep 1000
      t switch-client -c "$(t list-clients -F '#{client_name}')" -t =prompt:
      ;;
  esac
  printf '\e[19~' >&3
  wait_for clients t 0 || fail "F8 in $left did not leave the meta session"
  wait_for clients c 0 || fail "the view outlived F8"
  t has-session -t =meta || fail "F8 in $left ended the meta session"
  c has-session -t =child || fail "F8 in $left ended the child"
done
