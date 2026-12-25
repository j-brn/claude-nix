# PreToolUse hook on Bash: keep delegated agents from committing, pushing, switching a system, deploying, running host commands or starting jobs.

cmd=$(jq -r '.tool_input.command // empty')

# Anchored at the start of a command, so a mere mention still runs. A guardrail,
# not a boundary: `bash -c '…'` and full paths get through.
sq="'"
prefix="(^|[;&|({])[[:space:]]*((sudo|doas|env|command|time|then|do|!)[[:space:]]+|[A-Za-z_][A-Za-z0-9_]*=(${sq}[^${sq}]*${sq}|\"[^\"]*\"|[^[:space:]])*[[:space:]]+)*"
action='(git([[:space:]]+(-[Cc][[:space:]]+[^[:space:]]+|-[^[:space:]]+))*[[:space:]]+(push|commit)([[:space:];&|)]|$)|nixos-rebuild|home-manager[[:space:]]+switch|nh[[:space:]]+(os|home)[[:space:]]+switch|deploy(-rs)?([[:space:]]|$)|(terraform|tofu)[[:space:]]+(apply|destroy|import)|host-run([[:space:]]|$)|jail-job[[:space:]]+start([[:space:]]|$))'

grep -Eq -- "${prefix}${action}" <<<"$cmd" || exit 0

deny "Bash guard: this agent does not commit, push, switch, deploy, run host commands or start jobs. The main session reviews the diff and commits, and the user deploys, switches and approves host commands and jobs. Report what you changed and what the checks said instead, and leave the command to them."
