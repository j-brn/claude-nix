# PreToolUse hook on Bash: keep a child session and its agents from stashing and from cleaning up git data that other worktrees share.

[[ ${CLAUDE_TASK_ROLE:-} == child ]] || exit 0

# Heredoc bodies, quoted text and comments are dropped: a commit message may well name one of the commands.
# A double-quoted string with `$(` stays, since it runs what is inside.
cmd=$(jq -r '.tool_input.command // empty
  | gsub("(?<!<)<<-?[ \t]*[\u0027\"]?(?<tag>\\w+)[\u0027\"]?(?<rest>[^\n]*)\n(?:.*\n)*?[ \t]*\\k<tag>(?=[ \t]*(?:\n|$))"; "<<\(.tag)\(.rest)")
  | gsub("(?<quoted>\\$\u0027(?:\\\\[\\s\\S]|[^\u0027\\\\])*\u0027|\u0027[^\u0027]*\u0027|\"(?:\\\\[\\s\\S]|[^\"\\\\])*\")|(?<escaped>\\\\[^\n])|(?<comment>(?<![^ \t\n;&|(])#[^\n]*)|\\\\\n";
      if .quoted then .quoted | if startswith("\"") and contains("$(") then . else "\"\"" end
      elif .escaped then "_" elif .comment then "" else " " end)')

# A guardrail, not a boundary: `bash -c '…'`, full paths, backticks, wrappers such as `timeout`, quotes nested
# inside `"$(…)"`, a `case` arm and a substitution in a heredoc body get through.
value='("[^"]*"|[^[:space:]"])'
value_options='-[Cc]|--(git-dir|work-tree|namespace)'
action="git([[:space:]]+((${value_options})[[:space:]]+${value}+|-[^Cc[:space:]]${value}*))*[[:space:]]+(stash|gc|prune|worktree[[:space:]]+prune)([[:space:];&|)<>]|\$)"

grep -Eq -- "${command_start}${action}" <<<"$cmd" || exit 0

deny "Child git guard: git stash, git gc, git prune and git worktree prune are forbidden in a child session. All worktrees of a repository share the stash and the object data, and children of other tasks work in the same repository. To set work aside, make a WIP commit on your own branch; an agent that does not commit reports it to the main session. Leave the cleanup to the user."
