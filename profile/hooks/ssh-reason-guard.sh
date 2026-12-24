# PreToolUse hook on Bash: deny git, nix, ssh, scp, sftp and rsync commands that may prompt for SSH on the host without CLAUDE_SSH_REASON.

input=$(cat)
unreadable='SSH reason guard: jq could not read this call, so it is denied. Run the command again, or ask the user to check the hook.'
agent=$(jq -r '.agent_id // empty' <<<"$input") || deny "$unreadable"

# Heredoc bodies, quoted lines and comments are text here: a commit message may well start a line with `ssh`.
cmd=$(jq -r '.tool_input.command // empty
  | gsub("(?<!<)<<-?[ \t]*[\u0027\"]?(?<tag>\\w+)[\u0027\"]?(?<rest>[^\n]*)\n(?:.*\n)*?[ \t]*\\k<tag>(?=[ \t]*(?:\n|$))"; "<<\(.tag)\(.rest)")
  | gsub("(?<k>\u0027[^\u0027]*\u0027|\"(?:\\\\.|[^\"\\\\])*\"|\\$\\{|\\\\[^\n])|(?<c>(?<![^ \t\n;&|(])#[^\n]*)|(?<join>\\\\\n)|[;&|({\n]";
      if .k then .k | gsub("\n"; " ") elif .c then "" elif .join then " " else "\n" end)' <<<"$input") || deny "$unreadable"

# A guardrail, not a boundary: `bash -c '…'`, scripts and full paths get through. The read relay
# serves reads without a prompt, but Nix commits, which signs, when a command names commit-lock-file.
verbs='pull|merge'
nix='|nix[[:space:]]+flake[[:space:]]+(update|lock)'

if [[ -z ${CLAUDE_SSH_FETCH_SOCK:-} ]]; then
  verbs+='|fetch|clone|ls-remote|remote[[:space:]]+update'
elif [[ $cmd != *commit-lock-file* ]]; then
  nix=
fi

# The Bash guard denies a subagent's commit and push with its own advice.
[[ -n $agent ]] || verbs+='|commit|push'
sq="'"
assign="[A-Za-z_][A-Za-z0-9_]*=(${sq}[^${sq}]*${sq}|\"[^\"]*\"|[^[:space:]${sq}\"])*"
lead="^[[:space:]]*((sudo|doas|env|command|time|if|elif|while|until|then|else|do|!)[[:space:]]+|${assign}[[:space:]]+)*"
action="(git([[:space:]]+(-[Cc][[:space:]]+[^[:space:]]+|-[^[:space:]]+))*[[:space:]]+(${verbs})${nix})([[:space:])<>]|\$)"
reason="CLAUDE_SSH_REASON=(${sq}[^${sq}\$]{10}|\"[^\"\$]{10}|[^[:space:]\$;&|()${sq}\"]{10,}([[:space:])]|\$))"
url="(.*[[:space:]])?[${sq}\"]?file://"
timeout="(timeout([[:space:]]+[-0-9][^[:space:]]*)+[[:space:]]+)?"
remote="[^[:space:]/:-][^[:space:]/:]*:([^/:]|/[^/]|\$)"
login="${timeout}((ssh|scp|sftp)[[:space:]]+[^[:space:]]|rsync[[:space:]](.*[[:space:]])?${remote})"
query="${timeout}ssh[[:space:]]+-[VQG]"

exported=''

while IFS= read -r line; do
  if [[ $line =~ ${lead}export[[:space:]]+$reason ]]; then
    exported=1
  fi

  if [[ -z $exported && ! $line =~ $lead$reason ]] &&
    [[ ($line =~ $lead$action && ! $line =~ $lead$action$url) || ($line =~ $lead$login && ! $line =~ $lead$query) ]]; then
    deny "SSH reason guard: this command may raise a login or signature prompt on the host. Put CLAUDE_SSH_REASON='<why, for which task or package>' directly in front of the git, nix, ssh, scp, sftp or rsync command itself, also inside a compound command, as in \`git add -A && CLAUDE_SSH_REASON='…' git commit\`. The reason needs at least 10 characters; state the purpose and do not repeat the command, which the prompt already shows."
  fi
done <<<"$cmd"
