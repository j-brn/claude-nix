#!/usr/bin/env bash
# Checks how long the sessions of a tmux configuration live: past their last client, and exactly as long as Claude's pane.
# F8 must detach the client from Claude's session and from a prompt, also in copy mode.
# F9 must open one shell in the launch directory, outside of what Claude's pane prints or asks for.
# F7 must open the unlock program over any of them, with a cleared environment and with the keys to itself, and F6 the offer.
# F5 must open the copy program for Claude's process from any pane beside it, and a link reach a terminal that supports it.
# Ctrl+V must paste an image into Claude's pane alone, and reach the program in every other case.
set -euo pipefail

CONF=$(realpath -- "$1")
UNLOCK=$(realpath -- "$2")
ROOT=$(realpath -- "$(mktemp -d)")
SOCK=$ROOT/sock
readonly CONF UNLOCK ROOT SOCK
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

# The launch directory's name holds what tmux and a shell would expand.
dir="$ROOT/a 'b\"; #{pid} #[x #(touch ran) \$(touch ran)"$'\n\\;'
mkdir -p -- "$dir"
ln -s -- "$dir" "$ROOT/link"
mkfifo -- "$ROOT/print"
# Claude's stand-in works in another directory, records its input and prints what the fifo gets.
cat >"$ROOT/claude" <<EOF
cd /
stty raw -echo
exec 4<&0
cat <&4 >>"$ROOT/claude.keys" &
exec cat <>"$ROOT/print"
EOF
press() { printf '%b' "$1" >&3; }
prints() { printf '%b' "$1" >"$ROOT/print"; }
# Per pane: whose it is, whether it is active, whether the window is zoomed, whether it is in copy mode.
panes() { t list-panes -t =claude:0 -F '#{?@host-shell,shell,claude} #{pane_active}#{window_zoomed_flag}#{pane_in_mode}' | paste -sd ' '; }
has_panes() { [[ $(panes) == "$1" ]]; }
expect() { wait_for has_panes "$1" || fail "panes after $2: $(panes), expected $1"; }
f9() { press '\e[20~'; expect "$1" "F9 $2"; }
size() { [[ $(t display-message -p -t =claude: '#{client_width} #{client_height}') == "$1 $2" ]]; }
resize() {
  stty cols "$1" rows "$2" <"$(<"$ROOT/tty")"
  wait_for size "$1" "$2" || fail "the client is not $1 by $2"
}
border() { t show-options -wv -t =claude: pane-border-status; }
label() { t display-message -p -t "=claude:0.$1" "$(t show-options -gwv pane-border-format)"; }
marks() { grep -aoF 'host shell, not jailed' "$ROOT/client.log" | wc -l; }
marked_since() { (($(marks) > $1)); }
got() { [[ $(cat -v -- "$ROOT/$1.keys") == "$2" ]]; }
buffer() { [[ $(t show-buffer 2>/dev/null) == "$1"* ]]; }
# The mouse at a column of a pane's first row: button and M for a press or drag, m for a release.
mouse() { press "\e[<$2;$3;$(($(t list-panes -t =claude:0 -F "#{?@host-shell,shell,claude} #{pane_top}" | sed -n "s/^$1 //p") + 1))$4"; }
click() { mouse "$1" 0 3 M; mouse "$1" 0 3 m; }
drag() { mouse "$1" 0 1 M; mouse "$1" 32 3 M; mouse "$1" 32 6 M; mouse "$1" 0 6 m; }

# Launched through a symlink of the user. The name's last character is escaped as the launchers do.
(
  launch_dir="CLAUDE_JAIL_DIR=${dir%;}\;"
  cd -- "$ROOT/link"
  SHELL=$BASH TERM=xterm-256color exec script -qfec "tty >$ROOT/tty; stty cols 120 rows 40; umask 077; HOME=$ROOT exec tmux -u -S $SOCK -f $CONF \
    new-session -s claude -e ${launch_dir@Q} -e CLAUDE_JAIL_TMUX=1 -e CLAUDE_JAIL_ARGS=x -e CLAUDE_PROMPT_DISPLAY=x -e CLAUDE_PROMPT_ORIGIN=x -e CLAUDE_JAIL_PASS_LD_LIBRARY_PATH=/none -- \
    $BASH $ROOT/claude ';' set-option -F @claude-pane '#{pane_id}' ';' set-option mouse on" /dev/null \
    <"$ROOT/in" >"$ROOT/client.log" 2>&1
) &
launched=$!
wait_for on claude || fail "no client attached: $(cat -- "$ROOT/client.log")"
expect 'claude 100' 'the start'
[[ -z $(border) && $(marks) == 0 ]] || fail "a line above Claude without a shell"

# Too small to split: Claude's pane must not be marked as the shell.
resize 120 2
press '\e[20~'
sleep 1
expect 'claude 100' 'F9 without room'
[[ -z $(border) ]] || fail "a line above Claude after F9 without room"
resize 120 40

# The second press comes before the shell runs and goes back to Claude.
press '\e[20~\e[20~'
expect 'claude 100 shell 000' 'two presses of F9'
f9 'claude 000 shell 100' 'in Claude'
[[ $(border) == top ]] || fail "no line above the shell"
wait_for marked_since 0 || fail "the shell is not marked"
[[ $(label 0) == ' Claude, jailed ' && $(label 1) == '#['*']'' host shell, not jailed ' ]] || fail "labels in the shell: $(label 0)$(label 1)"
grep -aqF 'Claude, jailed' "$ROOT/client.log" || fail "Claude's pane is not labelled"
press "pwd >$ROOT/pwd; { umask; echo \$-; env; } >$ROOT/env; touch $ROOT/ready\r"
wait_for test -e "$ROOT/ready" || fail "the shell runs no command"
{ read -r mask; read -r flags; } <"$ROOT/env"
[[ $(<"$ROOT/pwd") == "$dir" ]] || fail "the shell started in $(<"$ROOT/pwd")"
[[ $(t capture-pane -p -t =claude:0.1) != *'launch directory'* ]] || fail "the launch directory counts as replaced"
[[ $mask == 0022 && $flags == *i* ]] || fail "umask $mask and flags $flags in the shell"
! grep -E '^(OLDPWD|TMUX|TMUX_PANE|CLAUDE_JAIL_DIR|CLAUDE_JAIL_TMUX|CLAUDE_JAIL_ARGS|CLAUDE_PROMPT_DISPLAY|CLAUDE_PROMPT_ORIGIN|CLAUDE_JAIL_PASS_LD_LIBRARY_PATH)=' "$ROOT/env" || fail "the session's variables are in the shell"
[[ -z $(find "$ROOT" -name ran) ]] || fail "the directory's name ran as a command"

# What Claude's pane asks for is answered there or not at all, and nothing is asked of the terminal, whose late
# answer would be typed into the active pane.
press "printf '\\\\033[H\\\\033[2Jshell text\\\\n'; stty raw -echo; exec cat >$ROOT/shell.keys\r"
wait_for test -e "$ROOT/shell.keys" || fail "the shell runs no program"
: >"$ROOT/client.log"
prints '\e[H\e[2Jclaude text\r\n\e[?1004h\e]4;1;?\e\\\e]52;c;?\e\\\e]10;?\e\\\e]11;?\e\\\e[>c\e[c'
wait_for grep -qF $'\e[?1;2c' "$ROOT/claude.keys" || fail "no answer to a query: $(cat -v -- "$ROOT/claude.keys")"
f9 'claude 100 shell 000' 'in the shell'
[[ $(label 0) == '#['*']'' Claude, jailed ' && $(label 1) == ' host shell, not jailed ' ]] || fail "labels in Claude: $(label 0)$(label 1)"
f9 'claude 000 shell 100' 'in Claude'
press x
wait_for got shell x || fail "the shell got $(cat -v -- "$ROOT/shell.keys"), expected x"
! grep -aqE $'\e\\](4;|1[01];|52;)' "$ROOT/client.log" || fail "a query went on to the terminal"

# A click selects the pane and reaches a program that wants the mouse; wheel and drag work in both panes.
prints '\e[?1000h\e[?1006h'
wait_for eval '[[ $(t display-message -p -t =claude:0.0 "#{mouse_any_flag}") == 1 ]]' || fail "Claude's pane takes no mouse"
: >"$ROOT/claude.keys"
click claude
expect 'claude 100 shell 000' 'a click on Claude'
wait_for got claude '^[[<0;3;1M^[[<0;3;1m' || fail "a click reached Claude as $(cat -v -- "$ROOT/claude.keys")"
prints '\e[?1000l'
wait_for eval '[[ $(t display-message -p -t =claude:0.0 "#{mouse_any_flag}") == 0 ]]' || fail "Claude's pane still takes the mouse"
mouse shell 64 3 M
expect 'claude 100 shell 001' 'the wheel over the shell'
mouse shell 65 3 M
expect 'claude 100 shell 000' 'the wheel back over the shell'
drag shell
wait_for buffer shell || fail "a drag in the shell copied: $(t show-buffer)"
expect 'claude 000 shell 100' 'a drag in the shell'
mouse claude 64 3 M
expect 'claude 001 shell 100' 'the wheel over Claude'
mouse claude 65 3 M
expect 'claude 000 shell 100' 'the wheel back over Claude'
drag claude
wait_for buffer claud || fail "a drag in Claude copied: $(t show-buffer)"
expect 'claude 100 shell 000' 'a drag in Claude'

t copy-mode -t =claude:0.0
f9 'claude 001 shell 100' 'in copy mode'
f9 'claude 101 shell 000' 'back to copy mode'
t send-keys -X -t =claude:0.0 cancel
click shell
expect 'claude 000 shell 100' 'a click on the shell'
t select-pane -d -t =claude:0.0
click claude
sleep 1
expect 'claude 000 shell 100' 'a click on a pane with input off'
f9 'claude 100 shell 000' 'to a pane with input off'
t select-pane -e -t =claude:0.0
f9 'claude 000 shell 100' 'from a pane with input off'

# A prompt has no shell and gives the same pane back.
t new-session -d -s prompt -- sleep 1000
t switch-client -c "$(t list-clients -F '#{client_name}')" -t =prompt:
wait_for on prompt || fail "the client did not move to the prompt"
press '\e[20~'
sleep 1
[[ $(t list-panes -s -t =prompt: | wc -l) == 1 && $(panes) == 'claude 000 shell 100' ]] || fail "F9 acted in a prompt"
t switch-client -c "$(t list-clients -F '#{client_name}')" -t =claude:
t kill-session -t =prompt
press y
wait_for got shell xy || fail "after the prompt the shell got $(cat -v -- "$ROOT/shell.keys"), expected xy"

# A window under 100 columns shows one pane at a time, also one that was resized.
resize 80 40
f9 'claude 110 shell 010' 'in a window that shrank'
seen=$(marks)
f9 'claude 010 shell 110' 'in a narrow window'
wait_for marked_since "$seen" || fail "the shell is not marked in a narrow window"
resize 120 40
f9 'claude 100 shell 000' 'in a window that grew'

kill -- "$(t display-message -p -t =claude:0.1 '#{pane_pid}')"
expect 'claude 100' "the shell's exit"
wait_for eval '[[ -z $(border) ]]' || fail "the line stayed after the shell's exit"
resize 80 40
f9 'claude 010 shell 110' 'that opens a shell in a narrow window'
press 'exit\r'
expect 'claude 100' "the shell's exit in a narrow window"
f9 'claude 010 shell 110' 'after an exit'
exits claude
ends "Claude's exit with a shell open"
wait_for gone || fail "the shell kept the session after Claude's exit"

# The shell starts in the launch directory only while that is the directory of the launch.
export HOME=$ROOT SHELL=$BASH
mkdir -- "$ROOT/repo" "$ROOT/other"
cd -- "$ROOT/repo"
launch new-session -s claude -e "CLAUDE_JAIL_DIR=$ROOT/repo" -- sleep 1000 "${MARK[@]}"
cd /
wait_for on claude || fail "no client attached: $(cat -- "$ROOT/client.log")"
for place in root deleted swapped homeless; do
  want=$ROOT said=1
  case $place in
    root) want=$ROOT/repo said=0 ;;
    deleted) rm -r -- "$ROOT/repo" ;;
    swapped) ln -s -- "$ROOT/other" "$ROOT/repo" ;;
    homeless) t set-environment -t =claude: HOME "$ROOT/none"; want=/ ;;
  esac
  rm -f -- "$ROOT/pwd" "$ROOT/ready"
  f9 'claude 000 shell 100' "with the launch directory $place"
  press "pwd >$ROOT/pwd; touch $ROOT/ready\r"
  wait_for test -e "$ROOT/ready" || fail "the shell runs no command with the launch directory $place"
  [[ $(<"$ROOT/pwd") == "$want" ]] || fail "with the launch directory $place the shell started in $(<"$ROOT/pwd")"
  first=$(t capture-pane -pJ -t =claude:0.1 | sed -n 1p)
  [[ $first == "The launch directory is gone or was replaced; this shell starts in $want." ]] && shown=1 || shown=0
  [[ $shown == "$said" ]] || fail "with the launch directory $place the shell shows: $first"
  press 'exit\r'
  expect 'claude 100' "the shell's exit"
done
exits claude
ends "Claude's exit"
wait_for gone || fail "the shell kept the session after Claude's exit"

# Claude's end in the middle of a paste gives none of it to the shell, which records its input.
printf 'touch %q; exec cat >>%q\n' "$ROOT/ready" "$ROOT/pasted" >"$ROOT/.bashrc"
for run in {1..4}; do
  rm -f -- "$ROOT/ready"
  launch new-session -s claude -- "$BASH" -c 'stty raw -echo; read -rN 1' "${MARK[@]}"
  wait_for on claude || fail "no client attached: $(cat -- "$ROOT/client.log")"
  f9 'claude 000 shell 100' 'that opens a shell'
  wait_for test -e "$ROOT/ready" || fail "the shell did not start"
  f9 'claude 100 shell 000' 'in the shell'
  ((run % 2)) || press '\e[200~'
  for line in {1..400}; do press "echo pasted line $line\r"; done
  ends "Claude's exit during a paste"
  wait_for gone || fail "the shell kept the session after Claude's exit during a paste"
  timeout 0.1 cat <&3 >/dev/null || true
  [[ ! -s $ROOT/pasted ]] || fail "in run $run the shell got $(wc -c <"$ROOT/pasted") pasted bytes"
done

# F7 with a stand-in for the unlock program, under a server whose environment would run other code or commands.
cat >"$ROOT/program" <<EOF2
#!$BASH
"$(type -P env)" >"$ROOT/unlock.env"
echo "\$PPID \$\$" >"$ROOT/unlock.pids"
while IFS= read -r line; do
  printf '%s\n' "\$line" >>"$ROOT/unlock.keys"
  [[ \$line != done ]] || exit 0
done
EOF2
printf '#!%s\nexec %q %q\n' "$BASH" "$UNLOCK" "$ROOT/program" >"$ROOT/unlock"
mkdir -- "$ROOT/bin"
printf ': >%q\n' "$ROOT/ran" >"$ROOT/hostile"
for name in env bash program; do printf '#!%s\n: >%q\n' "$BASH" "$ROOT/ran" >"$ROOT/bin/$name"; done
chmod +x -- "$ROOT/program" "$ROOT/unlock" "$ROOT/bin/"*
odd="$ROOT/a \"b\\\" 'c' \$HOME \${HOME} ; kill-server ; #{pid} #(touch $ROOT/ran) },%"
hostile=(env -u GNUPGHOME -u XDG_DATA_HOME HOME="$odd" USER='u;v' LANG=C.UTF-8 XDG_RUNTIME_DIR="$ROOT/run time" XDG_CONFIG_HOME="$odd/config"
  XDG_CACHE_HOME= PATH="$ROOT/bin:$PATH" BASH_ENV="$ROOT/hostile" ENV="$ROOT/hostile" ZDOTDIR="$ROOT" SHELL="$BASH")
printf '%s\n' "HOME=$odd" 'LANG=C.UTF-8' 'TERM=tmux-256color' 'USER=u;v' "XDG_CONFIG_HOME=$odd/config" "XDG_RUNTIME_DIR=$ROOT/run time" | sort >"$ROOT/want.env"

opens() {
  rm -f -- "$ROOT/unlock.pids" "$ROOT/unlock.keys"
  : >"$ROOT/client.log"
  press "$1"
  wait_for test -s "$ROOT/unlock.pids" || fail "F7 $2 did not start the unlock program"
  read -r wrapper program <"$ROOT/unlock.pids"
}
f7() { opens '\e[18~' "$1"; }
takes() {
  press "$1\r"
  wait_for grep -qsxF -- "$1" "$ROOT/unlock.keys" || fail "the popup did not take $1"
}
dead() { ! kill -0 "$1" 2>/dev/null; }
result() { grep -aqF 'Unlocked. Esc closes.' "$ROOT/client.log"; }
drained() { ! read -rt 0 <&3; }
finishes() {
  takes 'done'
  wait_for result || fail "the popup shows no result"
}
closes() {
  press '\e'
  wait_for dead "$wrapper" || fail "Esc did not close the popup"
  # The popup is gone a moment after its program.
  sleep 0.3
}
quiet() { [[ ! -s $ROOT/$1.keys ]] || fail "$1 got $(cat -v -- "$ROOT/$1.keys") from under the popup"; }
receives() {
  press "$2"
  wait_for got "$1" "${3:-$2}" || fail "$1 got $(cat -v -- "$ROOT/$1.keys"), expected $2"
  : >"$ROOT/$1.keys"
}
switch() {
  t switch-client -c "$(t list-clients -F '#{client_name}')" -t "=$1:"
  wait_for on "$1" || fail "the client did not move to $1"
}

: >"$ROOT/claude.keys"
rm -f -- "$ROOT/.bashrc"
TERM=xterm-256color script -qfec "tty >$ROOT/tty; stty cols 120 rows 40; echo \$\$ >$ROOT/client; exec ${hostile[*]@Q} tmux -u -S $SOCK -f $CONF \
  new-session -s claude -- $BASH $ROOT/claude ';' set-option -F @claude-pane '#{pane_id}'" /dev/null <"$ROOT/in" >"$ROOT/client.log" 2>&1 &
launched=$!
wait_for on claude || fail "no client attached: $(cat -- "$ROOT/client.log")"
raw() { [[ $(stty -a <"$(t display-message -p -t =claude: '#{pane_tty}')") == *-icanon* ]]; }
wait_for raw || fail "Claude's stand-in did not start"

press '\e[18~'
wait_for got claude '^[[18~' || fail "without a program F7 reached Claude as $(cat -v -- "$ROOT/claude.keys")"
: >"$ROOT/claude.keys"
receives claude '\e[17~' '^[[17~'
t set-option -g @claude-offer "$ROOT/unlock"
opens '\e[17~' 'with F6 in Claude'
grep -vE '^(PWD|SHLVL|_)=' "$ROOT/unlock.env" | sort | diff -- "$ROOT/want.env" - >&2 || fail "the offer has another environment"
grep -aqF 'Usage resets, on the host, not the jail' "$ROOT/client.log" || fail "the popup of F6 has no title"
finishes
closes
quiet claude
t set-option -g @claude-unlock "$ROOT/unlock"

rm -f -- "$ROOT/ran"
f7 'in Claude'
# Bash itself adds these three.
grep -vE '^(PWD|SHLVL|_)=' "$ROOT/unlock.env" | sort | diff -- "$ROOT/want.env" - >&2 || fail "the unlock program has another environment"
[[ ! -e $ROOT/ran ]] || fail "the server's environment ran code on the way to the unlock program"
grep -aqF 'Unlock on the host, not the jail' "$ROOT/client.log" || fail "the popup has no title"
takes one
finishes
press '\e[19~\e[20~\e[18~'
sleep 1
on claude || fail "F8 in the popup detached the client"
has_panes 'claude 100' || fail "F9 in the popup opened a shell: $(panes)"
! dead "$wrapper" || fail "a function key closed the popup"
closes
quiet claude
receives claude x

t copy-mode -t =claude:
f7 'in copy mode'
finishes
closes
[[ $(t display-message -p -t =claude: '#{pane_in_mode}') == 1 ]] || fail "F7 left copy mode"
t send-keys -X -t =claude: cancel

resize 60 24
f7 'on 60 columns'
finishes
closes
resize 120 40

# A host prompt that is switched in below the popup gets no key.
t new-session -d -s prompt -- "$BASH" -c "stty raw -echo; exec cat >>$ROOT/prompt.keys"
wait_for test -e "$ROOT/prompt.keys" || fail "the prompt did not start"
f7 'before a prompt'
switch prompt
takes two
finishes
closes
quiet prompt
quiet claude
receives prompt x
f7 'in a prompt'
finishes
closes
quiet prompt

# Keys that arrive in one write with F7 wait behind the popup, and go to the pane that shows when it closes.
opens '\e[18~early\r' 'with text behind it in a prompt'
finishes
quiet prompt
[[ $(<"$ROOT/unlock.keys") == 'done' ]] || fail "the popup got the text behind F7: $(<"$ROOT/unlock.keys")"
switch claude
quiet claude
press '\e'
wait_for got claude 'early^M' || fail "the text behind F7 reached Claude as $(cat -v -- "$ROOT/claude.keys")"
quiet prompt
: >"$ROOT/claude.keys"
t kill-session -t =prompt

# The popup ends with its client, while the program runs and after it.
for during in program result; do
  for lost in detach client terminal; do
    f7 "before the loss of the $lost"
    if [[ $during == program ]]; then
      takes typed
    else
      finishes
      press 'typed\r'
      # What the lost terminal has not read yet would go to the next one.
      wait_for drained || fail "the terminal does not read"
    fi

    case $lost in
      detach) t detach-client -s =claude ;;
      client) kill -s HUP -- "$(<"$ROOT/client")" ;;
      terminal) kill -s KILL -- "$launched" ;;
    esac
    ends "the loss of the $lost"
    wait_for dead "$wrapper" || fail "the popup outlived the loss of the $lost during the $during"
    wait_for dead "$program" || fail "the unlock program outlived the loss of the $lost during the $during"
    sleep 0.5
    quiet claude
    launch attach-session -t =claude:
    wait_for on claude || fail "no client attached after the loss of the $lost"
  done
done

# Ctrl+V with the configured program, whose clipboard is a stand-in that logs its environment. The program puts its own
# tools first in PATH, so the stand-in goes before them in a copy. The terminal's socket is that of this server.
PASTE=$(t show-options -gv @claude-paste-image)
[[ -x $PASTE ]] || fail "no program for Ctrl+V: $PASTE"
mkdir -p -- "$ROOT/tools" "$ROOT/home/.local/state/claude-paste"
sed "s|^export PATH=\"|&$ROOT/tools:|" "$PASTE" >"$ROOT/paste"
cat >"$ROOT/tools/wl-paste" <<EOF2
#!$BASH
if [[ -e $ROOT/stuck ]]; then
  trap '' TERM
  echo "\$\$" >"$ROOT/stuck.pid"
  "$(type -P setsid)" "$(type -P sleep)" 3 <&0 &
  "$(type -P sleep)" 30
fi
[[ \$1 != -l ]] || { "$(type -P env)" >"$ROOT/paste.env"; [[ ! -e $ROOT/slow ]] || "$(type -P sleep)" 0.3; exec "$(type -P cat)" "$ROOT/types"; }
printf '\x89PNG\r\n\x1a\nrest'
EOF2
chmod +x -- "$ROOT/paste" "$ROOT/tools/wl-paste"
# The last two arguments of the log line are the client and the pane.
printf '#!%s\nprintf "%%s\\n" "$*" >>%q\nexport HOME=%q\nexec %q "$@"\n' "$BASH" "$ROOT/paste.log" "$ROOT/home" "$ROOT/paste" >"$ROOT/paste-key"
chmod +x -- "$ROOT/paste-key"
client_with() {
  t detach-client -s =claude
  ends "a detach before Ctrl+V"
  TERM=xterm-256color script -qfec "tty >$ROOT/tty; stty cols 120 rows 40; exec env ${*@Q} tmux -u -S $SOCK attach-session -t =claude:" /dev/null \
    <"$ROOT/in" >"$ROOT/client.log" 2>&1 &
  launched=$!
  wait_for on claude || fail "no client attached for Ctrl+V"
  rm -f -- "$ROOT/paste.log" "$ROOT/paste.env"
}
asked() { [[ -e $ROOT/paste.log ]]; }
# Typed around a Ctrl+V, which must arrive as it is and in order.
plain() {
  receives "$1" 'a\x16b\r' 'a^Vb^M'
  [[ ${3-} == asked ]] || ! asked || fail "Ctrl+V $2 ran the program"
}

printf '%s\n' text/plain >"$ROOT/types"
t set-option -g @claude-paste-image "$ROOT/none"
plain claude 'without a program'
t set-option -g @claude-paste-image "$ROOT/paste-key"
client_with "WAYLAND_DISPLAY=$SOCK" SSH_CONNECTION=
rm -f -- "$ROOT/ran"
touch -- "$ROOT/slow"

# On a loaded machine the limit may come before the clipboard was asked, here and below.
for try in {1..8}; do
  rm -f -- "$ROOT/paste.log"
  plain claude 'with text' asked
  [[ ! -s $ROOT/paste.env ]] || break
done
asked || fail "Ctrl+V did not run the program"
rm -- "$ROOT/slow"
pid=$(t display-message -p -c "$(t list-clients -F '#{client_name}')" '#{client_pid}')
[[ $(<"$ROOT/paste.log") == "key $pid $(t display-message -p -t =claude:0.0 '#{pane_id}')" ]] || fail "the program got: $(<"$ROOT/paste.log")"
[[ ! -e $ROOT/ran ]] || fail "the server's environment ran code on the way to the paste program"
{ grep -vE '^(PWD|SHLVL|_|PATH|TMUX|WAYLAND_DISPLAY)=' "$ROOT/paste.env" | sort | diff -- <(sed "s|^HOME=.*|HOME=$ROOT/home|; /^TERM=/d" "$ROOT/want.env" | sort) - >&2; } \
  || fail "the paste program has another environment"
echo "Ctrl+V with text asked the clipboard in try $try"
! grep -qF "$ROOT/bin" "$ROOT/paste.env" || fail "the server's PATH reached the paste program"
rm -f -- "$ROOT/paste.log"
receives claude '\e[200~x\x16y\e[201~' 'x^Vy'
! asked || fail "a pasted Ctrl+V ran the program"

# A clipboard that never answers and a process that outlives it. Load can only add to the time, so the best of some tries
# counts.
touch -- "$ROOT/stuck"

for try in {1..8}; do
  rm -f -- "$ROOT/stuck.pid"
  : >"$ROOT/claude.keys"
  pressed=${EPOCHREALTIME//[!0-9]/}
  press '\x16\r'

  for _ in {1..1000}; do ! got claude '^V^M' || break; sleep 0.01; done
  held=$(((${EPOCHREALTIME//[!0-9]/} - pressed) / 1000))
  got claude '^V^M' || fail "behind a stuck clipboard Claude got $(cat -v -- "$ROOT/claude.keys")"
  # Without the file the limit came before the clipboard was asked.
  [[ ! -s $ROOT/stuck.pid ]] || ((held >= 1000)) || break
done
echo "a stuck clipboard held the keys for $held ms in try $try"
[[ -s $ROOT/stuck.pid ]] && ((held < 1000)) || fail "a stuck clipboard held the keys for $held ms"
wait_for dead "$(<"$ROOT/stuck.pid")" || fail "the stuck clipboard program is still there"
rm -- "$ROOT/stuck"
: >"$ROOT/claude.keys"
left=("$ROOT/home/.local/state/claude-paste/.tmp-"*)
[[ -f ${left[0]} ]] || fail "no unfinished file to delete later"
touch -d '25 hours ago' -- "${left[@]}"

echo image/png >"$ROOT/types"
touch -- "$ROOT/slow"
pasted() { [[ $(cat -v -- "$ROOT/claude.keys") =~ ^a("$ROOT/home/.local/state/claude-paste/"[0-9TZ]+-[0-9a-f]{8}\.png)b\^M$ ]]; }
arrived() { [[ $(cat -v -- "$ROOT/claude.keys") == *'b^M' ]]; }

for try in {1..8}; do
  : >"$ROOT/claude.keys"
  press 'a\x16b\r'
  wait_for arrived || fail "no keys behind Ctrl+V with an image"
  ! pasted || break
done
pasted || fail "Ctrl+V with an image reached Claude as $(cat -v -- "$ROOT/claude.keys")"
echo "Ctrl+V with an image pasted its path in try $try"
[[ $(<"${BASH_REMATCH[1]}") == *rest ]] || fail "the pasted path holds no image"
[[ ! -e ${left[0]} ]] || fail "the unfinished file outlived its 24 hours"
rm -- "$ROOT/slow"
: >"$ROOT/claude.keys"

rm -f -- "$ROOT/paste.log"
t copy-mode -t =claude:0.0
press '\x16'
sleep 1
! asked || fail "Ctrl+V in copy mode ran the program"
quiet claude
t send-keys -X -t =claude:0.0 cancel
t new-session -d -s prompt -- "$BASH" -c "stty raw -echo; exec cat >$ROOT/prompt2.keys"
wait_for test -e "$ROOT/prompt2.keys" || fail "the prompt did not start"
switch prompt
plain prompt2 'in a prompt'
switch claude
t kill-session -t =prompt
f9 'claude 000 shell 100' 'in Claude'
press "stty raw -echo; exec cat >$ROOT/host2.keys\r"
wait_for test -e "$ROOT/host2.keys" || fail "the shell runs no program"
plain host2 'in the host shell'
quiet claude
kill -- "$(t display-message -p -t =claude:0.1 '#{pane_pid}')"
expect 'claude 100' "the shell's exit"
client_with "WAYLAND_DISPLAY=$SOCK" SSH_CONNECTION='192.0.2.1 1 192.0.2.2 22'
plain claude 'over SSH' asked
asked && [[ ! -e $ROOT/paste.env ]] || fail "Ctrl+V over SSH read the clipboard"

f9 'claude 000 shell 100' 'in Claude'
press "stty raw -echo; exec cat >$ROOT/host.keys\r"
wait_for test -e "$ROOT/host.keys" || fail "the shell runs no program"
f7 'in the host shell'
takes three
finishes
closes
quiet host
quiet claude
receives host x

# F5 with a stand-in for the copy program, from the host shell, in copy mode and in a prompt.
printf '#!%s\nprintf "%%s\\n" "$*" >%q\nexec %q\n' "$BASH" "$ROOT/copy.args" "$ROOT/program" >"$ROOT/copy"
chmod +x -- "$ROOT/copy"
[[ -x $(t show-options -gv @claude-copy) ]] || fail "no program for F5: $(t show-options -gv @claude-copy)"
t set-option -g @claude-copy "$ROOT/copy"
claude=$(t display-message -p -t =claude:0.0 '#{pane_pid}')
{ cat -- "$ROOT/want.env"; grep -z '^TMUX=' "/proc/$claude/environ" | tr '\0' '\n'; } | sort >"$ROOT/want-copy.env"
f5() {
  opens '\e[15~' "as F5 $1"
  [[ $(<"$ROOT/copy.args") == "$(t list-clients -F '#{client_pid}') $claude" ]] || fail "F5 $1 passed $(<"$ROOT/copy.args")"
  grep -vE '^(PWD|SHLVL|_)=' "$ROOT/unlock.env" | sort | diff -- "$ROOT/want-copy.env" - >&2 || fail "the copy program has another environment"
  grep -aqF 'on the host, not the jail' "$ROOT/client.log" || fail "the popup of F5 has no title"
  takes 'done'
  wait_for dead "$program" || fail "the copy program did not end"
  sleep 0.3
}
rm -f -- "$ROOT/ran"
f5 'in the host shell'
quiet host
quiet claude
f9 'claude 100 shell 000' 'in the shell'
t copy-mode -t =claude:0.0
f5 'in copy mode'
t send-keys -X -t =claude:0.0 cancel
quiet claude
[[ ! -e $ROOT/ran ]] || fail "the server's environment ran code on the way to the copy program"
rm -- "$ROOT/copy.args"
t new-session -d -s prompt -- "$BASH" -c "stty raw -echo; exec cat >$ROOT/prompt3.keys"
wait_for test -e "$ROOT/prompt3.keys" || fail "the prompt did not start"
switch prompt
receives prompt3 '\e[15~' '^[[15~'
[[ ! -e $ROOT/copy.args ]] || fail "F5 in a prompt ran the program"
switch claude
t kill-session -t =prompt

for term in alacritty xterm-256color; do
  client_with TERM=$term
  prints "\e[H\e]8;;https://example.org/$term\alink of $term\e]8;;\a"
  wait_for grep -aqF "link of $term" "$ROOT/client.log" || fail "$term does not show the link's text"
  [[ $(grep -acE $'\e\\]8;[^;]*;https://example.org/' "$ROOT/client.log") == "$([[ $term == alacritty ]] && echo 1 || echo 0)" ]] || fail "wrong links for $term"
done
exits claude
ends "Claude's exit"
wait_for gone || fail "the server outlived Claude"
