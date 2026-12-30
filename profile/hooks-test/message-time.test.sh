#!/usr/bin/env bash
# Offline checks for the time in front of an answer.
# shellcheck source=harness.sh
source "$(dirname -- "${BASH_SOURCE[0]}")/harness.sh" || exit 1

message_time=$1/claude-message-time
export CLAUDE_CODE_ENTRYPOINT=cli

display_input() {
  jq -nc --argjson index "$1" --arg delta "$2" '{hook_event_name: "MessageDisplay", index: $index, final: false, delta: $delta}'
}

# Compares inside jq, since $(…) would drop trailing newlines.
expect() {
  local out

  out=$(display_input 0 "$1" | "$message_time")
  jq -e --arg want "$2" '.hookSpecificOutput | .hookEventName == "MessageDisplay" and (.displayContent | sub("[0-9]{2}:[0-9]{2}"; "TIME")) == $want' \
    <<<"$out" >/dev/null || fail "message time showed '$1' as: $out"
}

for text in 'hello' $'Two lines\nof text\n\n' $'Grüße "a" \'b\' \\n \\\\ 🎉 $x `y`\n' '**bold** text' '*emphasis*' '#hashtag' '-5 degrees' '3.5 percent' \
  '1986 was good' 'a | b' $'`code` first' $'first\n\n- item\n' '  indented' $'Text:\n- a\n' $'Text:\n\n---\n' \
  $'Text\n--flag\n' $'Text\n|\n' '--' '***bold***'; do
  expect "$text" "TIME $text"
done
for text in $'## Fruits\n\n' '#' $'- Apple\n- Banana' '* Apple' '+ Apple' $'  - Apple\n' '1. Apple' '2. Apple' $'7) Apple\n' $'> quote\n' '>quote' \
  $'| a | b |\n| - | - |\n' $'```sh\nls\n```\n' $'  ~~~\nls\n' $'a | b\n--|--\n1 | 2\n' $'a | b\n:-- | :-:' \
  $'Title\n=====\n' $'Title\n---' $'---\n' '***' '___' $' - - -\ntext' '_ _ _ '; do
  expect "$text" $'TIME\n\n'"$text"
done
expect $'\n \n  hello\n' $'\n \nTIME   hello\n'
expect $'\n\n## Fruits\n' $'\n\nTIME\n\n## Fruits\n'

silent() {
  local out

  out=$("$message_time" <<<"$1" 2>&1) || fail "message time failed for '$1'"
  [[ -z "$out" ]] || fail "message time replaced '$1': $out"
}

silent "$(display_input 1 'hello')"
silent "$(display_input 2 $'## Fruits\n')"
silent "$(display_input 0 '')"
silent "$(display_input 0 $' \n\n')"
silent 'no JSON'
silent ''
silent '[]'
silent '{"index":0}'
CLAUDE_CODE_ENTRYPOINT=sdk-cli silent "$(display_input 0 'hello')"
(
  unset CLAUDE_CODE_ENTRYPOINT
  silent "$(display_input 0 'hello')"
)

# The minute can change between the two clocks.
for zone in UTC0 AAA-5:30 BBB+9; do
  before=$(TZ=$zone date +%H:%M)
  shown=$(display_input 0 'hello' | TZ=$zone "$message_time" | jq -r '.hookSpecificOutput.displayContent')
  after=$(TZ=$zone date +%H:%M)
  [[ $shown == "$before hello" || $shown == "$after hello" ]] || fail "message time ignored TZ=$zone: $shown, not $before"
done
