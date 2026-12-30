# MessageDisplay hook: show the local time in front of an answer in an interactive session.

printf -v now '%(%H:%M)T' -1

# CLAUDE_CODE_ENTRYPOINT is undocumented, so any value but `cli` leaves the text alone: scripts read the output of `claude -p`.
# A second line of only `-=:|` and blanks makes the first one a table header or a heading.
# A Markdown block gets a blank line above it, since a table or a list that starts at 2 cannot interrupt a paragraph.
jq --arg now "$now" '
  select($ENV.CLAUDE_CODE_ENTRYPOINT == "cli" and .index == 0)
  | .delta
  | select(test("\\S"))
  | sub("^(?<blank>(?:\\s*\\n)?)(?<start>[ \\t]*(?<block>(?:#{1,6}|[-*+]|[0-9]{1,9}[.)])(?:\\s|$)|[>|]|```|~~~|(?:[-*_][ \\t]*){3,}(?:\\n|$)|[^\\n]*\\n[:| \\t]*[-=][-=:| \\t]*(?:\\n|$))?)";
      .blank + $now + (if .block then "\n\n" else " " end) + .start)
  | {hookSpecificOutput: {hookEventName: "MessageDisplay", displayContent: .}}
' 2>/dev/null || exit 0
