#!/usr/bin/env bash
# Offline checks for the subagent state file.
# shellcheck source=harness.sh
source "$(dirname -- "${BASH_SOURCE[0]}")/harness.sh" || exit 1

agents_state=$1/claude-agents-state

unset CLAUDE_TASK_OUT CLAUDE_TASK_DIR
aout=$tmproot/agents-out
atask=$tmproot/agents-task

# The PATH holds no util-linux, so the packaged script has to find flock by itself.
agents_raw() {
  local out

  out=$(PATH=/nonexistent "$agents_state" <<<"$1") || fail "agents-state failed on: $1"
  [[ -z "$out" ]] || fail "agents-state printed: $out"
}
agents() {
  local input

  input=$(jq -nc --arg session "$session" --arg event "$1" --arg a "${3:-}" --arg b "${4:-}" --arg c "${5:-}" \
    "{session_id: \$session, hook_event_name: \$event} + $2") || fail "bad test input: $2"
  agents_raw "$input"
}
pre() { agents PreToolUse '{tool_name: "Agent", tool_use_id: $a, tool_input: {subagent_type: $b, description: $c}}' "$@"; }
post() { agents PostToolUse '{tool_name: "Agent", tool_use_id: $a, tool_response: {status: $b, agentId: $c}}' "$@"; }
substop() { agents SubagentStop '{agent_id: $a}' "$1"; }
launch() {
  pre "$1" "$2" "$3"
  post "$1" async_launched "$4"
}
listed() {
  local got

  got=$(cat -- "$aout/agents") || fail "no agents file, expected: $1"
  [[ "$got" == "$1" ]] || fail "agents holds '$got', expected '$1'"
  [[ -n "$1" || ! -s "$aout/agents" ]] || fail "agents is not empty"
  [[ -z "$(ls -A -- "$atask")" ]] || fail "a child session wrote into the task directory"
}
state_sum() { cat -- "$aout/agents" "$aout/.agents.state" | cksum; }
# Runs the event $1 as another session, which must leave the content and the age of both files alone.
foreign() {
  local sum changed

  touch -d '2 hours ago' -- "$aout/agents" "$aout/.agents.state"
  sum=$(state_sum)
  changed=$(stat -c %Y -- "$aout/agents" "$aout/.agents.state")
  agents '' "$1 + {session_id: \"other\"}"
  [[ "$(state_sum)" == "$sum" ]] || fail "another session's event changed the list: $1"
  [[ "$(stat -c %Y -- "$aout/agents" "$aout/.agents.state")" == "$changed" ]] || fail "another session's event touched the files: $1"
}
agents_reset() {
  rm -rf -- "$aout" "$atask"
  mkdir -p -- "$aout" "$atask"
}

agents_reset
pre t1 scout one
[[ -z "$(find "$tmproot" "$home" \( -name agents -o -name '.agents*' \) -print)" ]] || fail "agents-state wrote outside a task"

export CLAUDE_TASK_DIR=$atask CLAUDE_TASK_OUT=$aout
agents UserPromptSubmit '{}'
agents Stop '{}'
agents Stop '{background_tasks: []}'
substop a1
[[ ! -e "$aout/agents" && ! -e "$aout/.agents.state" ]] || fail "agents written before the first Agent call"
[[ -z "$(ls -A -- "$atask")" ]] || fail "a child session wrote into the task directory"

pre t1 scout one
listed 'scout | one'
substop a1
listed 'scout | one'
post t1 completed
listed ''

pre t2 scout two
post t2 async_launched a2
listed 'scout | two'
agents UserPromptSubmit '{}'
listed 'scout | two'
substop a2
listed ''

launch t3 scout three a3
launch t4 plan four a4
listed $'scout | three\nplan | four'
substop a3
listed 'plan | four'

pre t5 scout five
agents PostToolUseFailure '{tool_name: "Agent", tool_use_id: $a}' t5
listed 'plan | four'

pre t6 scout six
listed $'plan | four\nscout | six'
agents UserPromptSubmit '{}'
listed 'plan | four'

pre t7 scout seven
agents PostToolUse '{tool_name: "Agent", tool_use_id: $a, tool_response: "done"}' t7
listed 'plan | four'

pre t8 scout eight
substop a8
post t8 async_launched a8
listed $'plan | four\nscout | eight'

agents Stop '{background_tasks: [
  {id: "a4", type: "subagent", status: "running", description: "four", agent_type: "plan"},
  {id: "a9", type: "subagent", status: "completed", description: "nine", agent_type: "scout"},
  {id: "b1", type: "shell", status: "running", description: "nix build", command: "nix build .#x"},
  {id: "b2", type: "shell", status: "completed", description: "done"},
  {id: "m1", type: "monitor", status: "running", description: "answer"}]}'
listed $'plan | four\nshell | nix build'
agents Stop '{background_tasks: [{id: "m1", type: "monitor", status: "running", description: "answer"}]}'
listed ''
agents Stop '{background_tasks: [{id: "a4", type: "subagent", status: "running", description: "four", agent_type: "plan"}]}'
listed 'plan | four'
pre t10 scout ten
agents Stop '{}'
listed 'plan | four'
agents Stop '{background_tasks: []}'
listed ''

for input in \
  '{hook_event_name: "StopFailure"}' \
  '{hook_event_name: "StopFailure", agent_id: "a11"}' \
  '{hook_event_name: "Notification", notification_type: "permission_prompt"}' \
  '{hook_event_name: "Notification", notification_type: "permission_prompt", agent_id: "a11"}'; do
  agents Stop '{background_tasks: [{id: "b3", type: "shell", status: "running", description: "build"}]}'
  pre t11 scout pending
  foreign "$input"
  listed $'shell | build\nscout | pending'
  agents '' "$input"
  listed ''
done

launch t11 scout eleven a11
sum=$(state_sum)
agents PreToolUse '{agent_id: "a11", tool_name: "Agent", tool_use_id: "n1", tool_input: {subagent_type: "scout", description: "nested"}}'
agents Stop '{agent_id: "a11", background_tasks: []}'
[[ "$(state_sum)" == "$sum" ]] || fail "an event from inside a subagent changed the list"

pre t12 scout twelve
for input in \
  '{hook_event_name: "Stop"}' \
  '{hook_event_name: "Stop", background_tasks: []}' \
  '{hook_event_name: "Stop", agent_id: "a11", background_tasks: [{id: "b4", type: "shell", status: "running"}]}' \
  '{hook_event_name: "UserPromptSubmit"}' \
  '{hook_event_name: "SessionEnd"}' \
  '{hook_event_name: "SubagentStop", agent_id: "a11"}' \
  '{hook_event_name: "PreToolUse", agent_id: "a11", tool_name: "Agent", tool_use_id: "n2"}' \
  '{hook_event_name: "PostToolUse", tool_name: "Agent", tool_use_id: "t12", tool_response: {status: "async_launched", agentId: "a12"}}' \
  '{hook_event_name: "PostToolUse", tool_name: "Agent", tool_use_id: "t12", tool_response: {status: "completed"}}' \
  '{hook_event_name: "PostToolUseFailure", tool_name: "Agent", tool_use_id: "t12"}'; do
  foreign "$input"
done
sum=$(state_sum)
agents_raw 'not json'
[[ "$(state_sum)" == "$sum" ]] || fail "input that is not JSON changed the files"
listed $'scout | eleven\nscout | twelve'

agents Stop '{session_id: "other", background_tasks: [{id: "o1", type: "subagent", status: "running", description: "theirs", agent_type: "scout"}]}'
listed 'scout | theirs'
agents Stop '{background_tasks: []}'
listed 'scout | theirs'
pre t13 scout mine
listed 'scout | mine'

touch -- "$aout/.agents.tmp" "$aout/.agents.state.tmp"
agents SessionEnd '{}'
for name in agents .agents.tmp .agents.state .agents.state.tmp; do
  [[ ! -e "$aout/$name" ]] || fail "SessionEnd left $name"
done
[[ -e "$aout/.agents.lock" ]] || fail "SessionEnd removed the lock file"
substop a13
post t13 completed
[[ ! -e "$aout/agents" ]] || fail "an event after SessionEnd wrote agents"

agents_reset
inputs=()
for i in {1..8}; do
  inputs+=("$(jq -nc --arg session "$session" --arg i "$i" \
    '{session_id: $session, hook_event_name: "PreToolUse", tool_name: "Agent", tool_use_id: "p\($i)", tool_input: {subagent_type: "scout", description: "job \($i)"}}')")
done
pids=()
# On a busy machine the eight calls can wait longer than the hook's default lock wait.
for input in "${inputs[@]}"; do
  CLAUDE_AGENTS_LOCK_WAIT=600 agents_raw "$input" &
  pids+=("$!")
done
for pid in "${pids[@]}"; do
  wait "$pid" || fail "a parallel agents-state call failed"
done
[[ "$(sort -- "$aout/agents" 2>/dev/null)" == "$(printf 'scout | job %s\n' {1..8})" ]] ||
  fail "parallel calls lost lines: $(cat -- "$aout/agents" 2>/dev/null)"

agents_reset
long_type=$(printf 't%.0s' {1..32})
long_description=$(printf 'd%.0s' {1..100})
pre s1 $'a|b\n' x
pre s2 $'scout\n' $'two\nlines | here'
pre s3 'my agent' x
agents PreToolUse '{tool_name: "Agent", tool_use_id: "s4", tool_input: {description: "no type"}}'
agents PreToolUse '{tool_name: "Agent", tool_use_id: "s5", tool_input: {subagent_type: "scout", description: "café\tx"}}'
pre s6 "$long_type" "$long_description"
pre s7 "${long_type}t" x
listed "agent | x
scout | two lines | here
agent | x
agent | no type
scout | caf??x
$long_type | ${long_description:0:90}
agent | x"
for i in {1..70}; do
  pre "c$i" scout "c$i"
done
(($(wc -l <"$aout/agents") == 64)) || fail "the list is not capped at 64 lines"
[[ "$(head -n 1 -- "$aout/agents")" == 'scout | c7' && "$(tail -n 1 -- "$aout/agents")" == 'scout | c70' ]] ||
  fail "the cap did not keep the newest entries"

agents_reset
printf 'not json' >"$aout/.agents.state"
pre t1 scout one
listed 'scout | one'

agents_reset
unset CLAUDE_TASK_OUT
pre m1 scout meta
[[ "$(cat -- "$atask/agents")" == 'scout | meta' ]] || fail "the meta session's line is not in the task directory"

agents_reset
export CLAUDE_TASK_OUT=$tmproot/agents-missing
pre r1 scout one
[[ ! -e "$CLAUDE_TASK_OUT" && -z "$(ls -A -- "$atask")" ]] || fail "agents-state wrote for a missing directory"
export CLAUDE_TASK_OUT=$aout
chmod 555 "$aout"
pre r2 scout one
[[ -z "$(ls -A -- "$aout")" ]] || fail "agents-state wrote into a read-only directory"
chmod 755 "$aout"
