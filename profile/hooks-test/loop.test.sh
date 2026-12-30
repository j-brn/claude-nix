#!/usr/bin/env bash
# Offline checks for the launcher loop.
# shellcheck source=harness.sh
source "$(dirname -- "${BASH_SOURCE[0]}")/harness.sh" || exit 1

loop=$1/claude-handoff-loop

fake=$home/fake-claude
printf '#!%s\n' "$BASH" >"$fake"
cat >>"$fake" <<'EOF'
printf '%s\n' "run ${CLAUDE_HANDOFF_FILE:-none} $*" >> "$HOME/fake.log"
echo >> "$HOME/fake.runs"
case $(wc -l < "$HOME/fake.runs") in
  1) handoff='# claimed\n\nGoal: every hook test passes\n' ;;
  2) handoff='# claimed\n\nSession name: Port the hooks\nGoal: ship it\n' model='claude-fable-5-2[1m]' ;;
  3) handoff='notes\n\n## claimed work\n' model='opus; rm' ;;
  4) handoff='no heading here\n' ;;
  *) exit 3 ;;
esac
mkdir -p "$HOME/.claude/handoffs/state" "$HOME/.claude/handoffs/consumed"
printf '%b' "$handoff" > "$HOME/.claude/handoffs/consumed/claimed.md"
printf '%s\nacceptEdits\n' "$HOME/.claude/handoffs/consumed/claimed.md" > "$HOME/.claude/handoffs/state/restart-$CLAUDE_HANDOFF_LOOP_PID"
[[ -z ${model:-} ]] || printf '%s\n' "$model" >> "$HOME/.claude/handoffs/state/restart-$CLAUDE_HANDOFF_LOOP_PID"
kill -TERM "$CLAUDE_HANDOFF_LOOP_PID"
exec sleep 5
EOF
chmod +x "$fake"
export CLAUDE_HANDOFF_CLAUDE=$fake
prompt=$(sed -n "s/^CLAUDE_ORCHESTRATOR_PROMPT=//p" "$loop")
[[ -r $prompt ]] || fail "loop does not carry a readable orchestrator prompt: $prompt"
flag="--append-system-prompt-file $prompt"
status=0
out=$(script -qec "$loop --model opus foo" /dev/null) || status=$?
((status == 3)) || fail "loop did not exit with the last session's status: $status ($out)"
[[ "$(sed -n 1p "$home/fake.log")" = "run none $flag --model opus foo" ]] || fail "first run got wrong arguments: $(cat "$home/fake.log")"
restarted="run $home/.claude/handoffs/consumed/claimed.md $flag --permission-mode acceptEdits --name"
[[ "$(sed -n 2p "$home/fake.log")" = "$restarted every hook test passes /goal every hook test passes" ]] ||
  fail "restart named after the goal got wrong arguments: $(cat "$home/fake.log")"
[[ "$(sed -n 3p "$home/fake.log")" = "${restarted% --name} --model claude-fable-5-2[1m] --name Port the hooks /goal ship it" ]] ||
  fail "restart with a model, named after the Session name line, got wrong arguments: $(cat "$home/fake.log")"
[[ "$(sed -n 4p "$home/fake.log")" = "$restarted claimed work Read the handoff at $home/.claude/handoffs/consumed/claimed.md and continue the work it describes." ]] ||
  fail "restart named after the heading got wrong arguments: $(cat "$home/fake.log")"
[[ "$(sed -n 5p "$home/fake.log")" = "$restarted Work in $(basename -- "$PWD") Read the handoff at $home/.claude/handoffs/consumed/claimed.md and continue the work it describes." ]] ||
  fail "restart named after the directory got wrong arguments: $(cat "$home/fake.log")"
(($(wc -l <"$home/fake.log") == 5)) || fail "loop ran claude $(wc -l <"$home/fake.log") times"
printf '%s\n' "$out" | grep -q "restarting claude in" || fail "restart line missing: $out"
! compgen -G "$handoffs/state/restart-*" >/dev/null || fail "restart marker left behind"

rm -f "$home/fake.log"
status=0
script -qec "$loop -p hello" /dev/null >/dev/null || status=$?
((status == 3)) || fail "print mode did not pass the exit status through: $status"
[[ "$(sed -n 1p "$home/fake.log")" = "run none $flag -p hello" ]] || fail "print mode got wrong arguments: $(cat "$home/fake.log")"
status=0
"$loop" piped </dev/null >/dev/null || status=$?
((status == 3)) || fail "non-terminal run did not pass the exit status through: $status"
[[ "$(sed -n 2p "$home/fake.log")" = "run none $flag piped" ]] || fail "non-terminal run got wrong arguments: $(cat "$home/fake.log")"
(($(wc -l <"$home/fake.log") == 2)) || fail "bypass runs restarted claude"

fake2=$home/fake-claude-unit
printf '#!%s\n' "$BASH" >"$fake2"
cat >>"$fake2" <<'EOF'
echo >> "$HOME/fake2.runs"
(( $(wc -l < "$HOME/fake2.runs") == 1 )) || exit 0
printf '%s\nacceptEdits\n' "$HOME/.claude/handoffs/consumed/claimed.md" > "$HOME/.claude/handoffs/state/restart-$INVOCATION_ID"
kill -TERM "$CLAUDE_HANDOFF_LOOP_PID"
exec sleep 5
EOF
chmod +x "$fake2"
status=0
CLAUDE_HANDOFF_CLAUDE=$fake2 INVOCATION_ID=unit-b script -qec "$loop foo" /dev/null >/dev/null || status=$?
((status == 0)) || fail "loop under INVOCATION_ID exited $status"
(($(wc -l <"$home/fake2.runs") == 2)) || fail "loop did not restart on the INVOCATION_ID marker"

fake3=$home/fake-claude-hup
printf '#!%s\n' "$BASH" >"$fake3"
cat >>"$fake3" <<'EOF'
echo >> "$HOME/fake3.runs"
sleep 5 &
nap=$!
trap 'kill "$nap"; echo hup >> "$HOME/fake3.runs"; exit 7' HUP
printf '%s\nacceptEdits\n' "$HOME/.claude/handoffs/consumed/claimed.md" > "$HOME/.claude/handoffs/state/restart-$CLAUDE_HANDOFF_LOOP_PID"
kill -HUP "$CLAUDE_HANDOFF_LOOP_PID"
wait
EOF
chmod +x "$fake3"
status=0
CLAUDE_HANDOFF_CLAUDE=$fake3 script -qec "$loop foo" /dev/null >/dev/null || status=$?
((status == 7)) || fail "loop after a hangup exited $status"
[[ "$(cat "$home/fake3.runs")" = "$(printf '\nhup')" ]] || fail "hangup not passed on, or claude restarted: $(cat "$home/fake3.runs")"
! compgen -G "$handoffs/state/restart-*" >/dev/null || fail "restart marker left behind after a hangup"

fake4=$home/fake-claude-hup-exit
printf '#!%s\n' "$BASH" >"$fake4"
cat >>"$fake4" <<'EOF'
echo >> "$HOME/fake4.runs"
printf '%s\nacceptEdits\n' "$HOME/.claude/handoffs/consumed/claimed.md" > "$HOME/.claude/handoffs/state/restart-$CLAUDE_HANDOFF_LOOP_PID"
kill -HUP "$CLAUDE_HANDOFF_LOOP_PID"
EOF
chmod +x "$fake4"
status=0
CLAUDE_HANDOFF_CLAUDE=$fake4 script -qec "$loop foo" /dev/null >/dev/null || status=$?
case $status in 0 | 129) ;; *) fail "loop after a hangup at claude's exit exited $status" ;; esac
(($(wc -l <"$home/fake4.runs") == 1)) || fail "loop restarted claude after a hangup at its exit"
! compgen -G "$handoffs/state/restart-*" >/dev/null || fail "restart marker left behind after a hangup at claude's exit"

fake5=$home/fake-claude-task
printf '#!%s\n' "$BASH" >"$fake5"
cat >>"$fake5" <<'EOF'
printf '<%s>' "${CLAUDE_HANDOFF_FILE:-none}" "$@" >> "$HOME/fake5.log"
echo >> "$HOME/fake5.log"
[[ ! -e $HOME/fake5.restarted ]] || exit 0
: > "$HOME/fake5.restarted"
mkdir -p "$CLAUDE_HANDOFF_DIR/state" "$CLAUDE_HANDOFF_DIR/consumed"
echo '# task' > "$CLAUDE_HANDOFF_DIR/consumed/claimed.md"
printf '%s\nauto\n' "$CLAUDE_HANDOFF_DIR/consumed/claimed.md" > "$CLAUDE_HANDOFF_DIR/state/restart-$CLAUDE_HANDOFF_LOOP_PID"
kill -TERM "$CLAUDE_HANDOFF_LOOP_PID"
exec sleep 5
EOF
chmod +x "$fake5"
meta_prompt=$(sed -n "s/^CLAUDE_META_PROMPT=//p" "$loop")
child_prompt=$(sed -n "s/^CLAUDE_CHILD_PROMPT=//p" "$loop")
for file in "$meta_prompt" "$child_prompt"; do
  [[ -r $file && $(<"$file") == "$(<"$prompt")"?* ]] || fail "role prompt does not extend the orchestrator prompt: $file"
done
deny_args='<--settings><{"permissions":{"denyInsteadOfPrompting":true}}>'
add_dirs="<--add-dir=$home/task><--add-dir=$home/task out>"
projects_arg="<--allowedTools=Read(/$home/Code/**)>"
status=0
CLAUDE_HANDOFF_CLAUDE=$fake5 CLAUDE_TASK_ROLE=child CLAUDE_HANDOFF_DIR=$task_handoffs CLAUDE_TASK_ADD_DIRS="$home/task::$home/task out" CLAUDE_TASK_PROJECTS=$home/Code \
  script -qec "$loop foo" /dev/null >/dev/null || status=$?
((status == 0)) || fail "child loop exited $status"
[[ "$(sed -n 1p "$home/fake5.log")" = "<none><--append-system-prompt-file><$child_prompt>$add_dirs$projects_arg$deny_args<foo>" ]] ||
  fail "child first start got wrong arguments: $(cat "$home/fake5.log")"
[[ "$(sed -n 2p "$home/fake5.log")" = "<$task_handoffs/consumed/claimed.md><--append-system-prompt-file><$child_prompt>$add_dirs$projects_arg$deny_args<--permission-mode><auto><--name><task><Read the handoff at $task_handoffs/consumed/claimed.md and continue the work it describes.>" ]] ||
  fail "child restart got wrong arguments: $(cat "$home/fake5.log")"
! compgen -G "$task_handoffs/state/restart-*" >/dev/null || fail "restart marker left behind under CLAUDE_HANDOFF_DIR"
status=0
CLAUDE_HANDOFF_CLAUDE=$fake5 CLAUDE_TASK_ROLE=meta CLAUDE_TASK_ADD_DIRS=$home/task CLAUDE_TASK_PROJECTS= "$loop" piped </dev/null >/dev/null || status=$?
((status == 0)) || fail "meta loop exited $status"
[[ "$(sed -n 3p "$home/fake5.log")" = "<none><--append-system-prompt-file><$meta_prompt><--add-dir=$home/task><piped>" ]] ||
  fail "meta run got wrong arguments: $(cat "$home/fake5.log")"
status=0
CLAUDE_HANDOFF_CLAUDE=$fake5 CLAUDE_TASK_ROLE=meta CLAUDE_TASK_ADD_DIRS=$home/task script -qec "$loop -p hello" /dev/null >/dev/null || status=$?
((status == 0)) || fail "meta print-mode loop exited $status"
[[ "$(sed -n 4p "$home/fake5.log")" = "<none><--append-system-prompt-file><$meta_prompt><--add-dir=$home/task><-p><hello>" ]] ||
  fail "meta print-mode run got wrong arguments: $(cat "$home/fake5.log")"
for bad in "/x)" "/x,y" "/x/*" "/x/../y" "/." "/x/./y" "x/y" / /x/ //x "/x y" $'/x\n' "/x?"; do
  status=0
  CLAUDE_HANDOFF_CLAUDE=$fake5 CLAUDE_TASK_PROJECTS=$bad "$loop" piped </dev/null >/dev/null 2>"$home/bad.err" || status=$?
  { ((status == 2)) && grep -q CLAUDE_TASK_PROJECTS "$home/bad.err"; } || fail "CLAUDE_TASK_PROJECTS=$bad was not refused with 2"
done
(($(wc -l <"$home/fake5.log") == 4)) || fail "a claude was started for a refused CLAUDE_TASK_PROJECTS"

fake6=$home/fake-claude-forged
printf '#!%s\n' "$BASH" >"$fake6"
cat >>"$fake6" <<'EOF'
printf '<%s>' "${CLAUDE_HANDOFF_FILE:-none}" "$@" >> "$HOME/fake6.log"
echo >> "$HOME/fake6.log"
[[ ! -e $HOME/fake6.restarted ]] || exit 0
: > "$HOME/fake6.restarted"
printf 'Goal: forged\n' > "$HOME/forged.md"
mkdir -p "$HOME/.claude/handoffs/state"
printf '%s\nauto\n' "$HOME/forged.md" > "$HOME/.claude/handoffs/state/restart-$CLAUDE_HANDOFF_LOOP_PID"
kill -TERM "$CLAUDE_HANDOFF_LOOP_PID"
exec sleep 5
EOF
chmod +x "$fake6"
status=0
CLAUDE_HANDOFF_CLAUDE=$fake6 script -qec "$loop foo" /dev/null >/dev/null || status=$?
((status == 0)) || fail "loop with a forged marker exited $status"
[[ "$(sed -n 2p "$home/fake6.log")" = "<none><--append-system-prompt-file><$prompt><--permission-mode><auto><--name><Work in $(basename -- "$PWD")><Continue the work described in the handoff.>" ]] ||
  fail "restart followed a marker outside consumed/: $(cat "$home/fake6.log")"
status=0
out=$(CLAUDE_HANDOFF_CLAUDE=$fake5 CLAUDE_TASK_ROLE=bogus "$loop" piped </dev/null 2>&1) || status=$?
((status != 0)) || fail "loop accepted an unknown role"
[[ $out == *"unknown CLAUDE_TASK_ROLE bogus"* ]] || fail "unknown role not reported: $out"
(($(wc -l <"$home/fake5.log") == 4)) || fail "loop ran claude $(wc -l <"$home/fake5.log") times in the role checks"

status=0
CLAUDE_HANDOFF_CLAUDE=$fake5 CLAUDE_TASK_ROLE=child "$loop" piped </dev/null >/dev/null || status=$?
((status == 0)) || fail "piped child loop exited $status"
CLAUDE_HANDOFF_CLAUDE=$fake5 CLAUDE_TASK_ROLE=child script -qec "$loop -p hello" /dev/null >/dev/null || status=$?
((status == 0)) || fail "child print-mode loop exited $status"
[[ "$(tail -n 2 "$home/fake5.log")" = "<none><--append-system-prompt-file><$child_prompt>$deny_args<piped>
<none><--append-system-prompt-file><$child_prompt>$deny_args<-p><hello>" ]] ||
  fail "non-interactive child runs got wrong arguments: $(cat "$home/fake5.log")"

fake_env=$home/fake-claude-env
printf '#!%s\n' "$BASH" >"$fake_env"
cat >>"$fake_env" <<'EOF'
printf '%s' "${CLAUDE_AWAY:-}${CLAUDE_HANDOFF_LOOP_PID:-}"
EOF
chmod +x "$fake_env"
out=$(CLAUDE_HANDOFF_CLAUDE=$fake_env CLAUDE_AWAY=1 CLAUDE_HANDOFF_LOOP_PID=1 "$loop" piped </dev/null)
[[ -z $out ]] || fail "nested run kept the outer session's loop or away state: $out"

# Run n ends as line n of the steps says: `retry`, or a handoff with that text. A run without a line exits.
fake7=$home/fake-claude-away
printf '#!%s\n' "$BASH" >"$fake7"
cat >>"$fake7" <<'EOF'
handoffs=${CLAUDE_HANDOFF_DIR:-$HOME/.claude/handoffs}
marker=$handoffs/state/restart-$CLAUDE_HANDOFF_LOOP_PID
current=$handoffs/state/session-$CLAUDE_HANDOFF_LOOP_PID
resumed=$handoffs/state/resumed-$(basename -- "${CLAUDE_HANDOFF_FILE:-none}")
printf '<%s>' "${CLAUDE_AWAY:-attended}" "${CLAUDE_HANDOFF_FILE:-none}" "$@" >> "$HOME/fake7.log"
[[ ! -e $resumed ]] || printf 'handoff already announced' >> "$HOME/fake7.log"
[[ ! -e $current ]] || printf 'earlier session still recorded' >> "$HOME/fake7.log"
echo >> "$HOME/fake7.log"
mkdir -p "$handoffs/state" "$handoffs/consumed"
echo id > "$current"
run=$(wc -l < "$HOME/fake7.log")
step=$(sed -n "${run}p" "$HOME/steps")
[[ -n $step ]] || exit 0
: > "$resumed"

if [[ $step == retry ]]; then
  echo retry > "$marker"
else
  printf '%b\n' "$step" > "$handoffs/consumed/$run.md"
  printf '%s\nauto\n' "$handoffs/consumed/$run.md" > "$marker"
fi
kill -TERM "$CLAUDE_HANDOFF_LOOP_PID"
exec sleep 5
EOF
chmod +x "$fake7"

# The log line of a restart: away state $1, handoff $2, prompt file $3, settings arguments $4.
restarted_line() {
  printf '<%s><%s><--append-system-prompt-file><%s>%s<--permission-mode><auto><--name><Work in %s><Read the handoff at %s and continue the work it describes.>\n' \
    "$1" "$2" "$3" "$4" "$(basename -- "$PWD")" "$2"
}

# Runs the loop over the steps on stdin and compares its starts with $1.
expect_starts() {
  local status=0

  cat >"$home/steps"
  rm -f -- "$home/fake7.log" "$handoffs/state/resumed-"*
  CLAUDE_HANDOFF_CLAUDE=$fake7 script -qec "$loop foo" /dev/null </dev/null >"$home/out" || status=$?
  ((status == 0)) || fail "loop over $(tr '\n' '|' <"$home/steps") exited $status"
  [[ "$(cat "$home/fake7.log")" == "$1" ]] ||
    fail "wrong starts, expected:"$'\n'"$1"$'\n'"got:"$'\n'"$(cat "$home/fake7.log")"
}

for role in '' meta; do
  role_prompt=$prompt
  [[ -z $role ]] || role_prompt=$meta_prompt
  CLAUDE_AWAY=1 CLAUDE_TASK_ROLE=$role expect_starts "<attended><none><--append-system-prompt-file><$role_prompt><foo>
$(restarted_line attended "$handoffs/consumed/1.md" "$role_prompt" '')
$(restarted_line 1 "$handoffs/consumed/2.md" "$role_prompt" "$deny_args")
$(restarted_line 1 "$handoffs/consumed/2.md" "$role_prompt" "$deny_args")
$(restarted_line 1 "$handoffs/consumed/4.md" "$role_prompt" "$deny_args")
$(restarted_line attended "$handoffs/consumed/5.md" "$role_prompt" '')" <<'EOF'
notes
Away: until 2026-12-31T08:00:00+01:00
retry
notes
Away: off
EOF
done

# The settings arguments of a start with away state $1.
settings_for() {
  [[ $1 == attended ]] || printf '%s' "$deny_args"
}

# Expects a session with away state $1 to have state $2 after a handoff with the text $3.
expect_away() {
  local start=notes suffix= line

  [[ $1 == attended ]] || start='Away: until 2026-12-31'
  [[ $2 == attended ]] || suffix=', away'
  expect_starts "<attended><none><--append-system-prompt-file><$prompt><foo>
$(restarted_line "$1" "$handoffs/consumed/1.md" "$prompt" "$(settings_for "$1")")
$(restarted_line "$2" "$handoffs/consumed/2.md" "$prompt" "$(settings_for "$2")")" <<<"$start"$'\n'"${3//$'\n'/\\n}"
  line=$(grep 'handoff written' "$home/out" | tail -n 1 | tr -d '\r')
  [[ $line == "handoff written, restarting claude in $PWD$suffix" ]] || fail "wrong restart message after '$3': $line"
}

for line in 'Away: until 2026-12-31' 'away:UNTIL 2026-12-31T08:00' 'AWAY:   Until   2026-12-31T08:00:00+01:00'; do
  expect_away attended 1 "$line"
done

for line in 'Away: off' 'Away:off' 'away:    OFF.  '; do
  expect_away 1 attended "$line"
done

for line in 'Away: maybe' 'Away: until <ISO time>' 'Away: until the user is back' 'Away: off is written by /back' 'Away: off-site'; do
  expect_away attended attended "$line"
  expect_away 1 1 "$line"
done

expect_away 1 attended $'Away: maybe\nAway: off'
expect_away attended 1 $'Away: until 2026-12-31\nAway: off'
! compgen -G "$handoffs/state/session-*" >/dev/null || fail "session record left behind"

brief=$home/brief-1.md
echo 'Goal: the brief' >"$brief"
first="<attended><$brief><--append-system-prompt-file><$child_prompt>$deny_args<foo>"
CLAUDE_TASK_ROLE=child CLAUDE_HANDOFF_DIR=$task_handoffs CLAUDE_HANDOFF_FILE=$brief expect_starts "$first
$first
$(restarted_line attended "$task_handoffs/consumed/2.md" "$child_prompt" "$deny_args")" <<'EOF'
retry
Away: off
EOF
! compgen -G "$task_handoffs/state/restart-*" >/dev/null || fail "restart marker left behind after a retry"
