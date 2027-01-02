# PreToolUse hook on Bash: keep delegated agents from committing, pushing, switching a system, deploying, writing to GitHub, running host commands or starting jobs.

cmd=$(jq -r '.tool_input.command // empty')
# grep reads line by line, and a long gh call often continues on the next one.
cmd=${cmd//$'\\\n'/ }

# A guardrail, not a boundary: `bash -c '…'`, full paths and calls behind `xargs` or `timeout` get through. The flags of
# `gh api` after a command substitution or after quoted text over several lines are not told apart, so some writes pass
# and some reads are denied.
action='(git([[:space:]]+(-[Cc][[:space:]]+[^[:space:]]+|-[^[:space:]]+))*[[:space:]]+(push|commit)([[:space:];&|)]|$)|nixos-rebuild|home-manager[[:space:]]+switch|nh[[:space:]]+(os|home)[[:space:]]+switch|deploy(-rs)?([[:space:]]|$)|(terraform|tofu)[[:space:]]+(apply|destroy|import)|host-run([[:space:]]|$)|claude-github([[:space:];&|)<>]|$)|jail-job[[:space:]]+start([[:space:]]|$))'

# gh takes flags before each of its words, and `gh api` turns a field into a POST.
flags='([[:space:]]+((-R|--repo)[[:space:]]+[^[:space:]]+|-[^[:space:]]+))*[[:space:]]+'
gh_writes=(
  "pr${flags}(close|comment|create|edit|lock|merge|new|ready|reopen|revert|review|unlock|update-branch)"
  "issue${flags}(close|comment|create|delete|develop|edit|lock|new|pin|reopen|transfer|unlock|unpin)"
  "issue${flags}artifact${flags}(create|delete|edit|new)"
  "discussion${flags}(comment|create|edit)"
  "run${flags}(cancel|delete|rerun)"
  "workflow${flags}(disable|enable|run)"
  "cache${flags}delete"
  "label${flags}(clone|create|delete|edit)"
  "release${flags}(create|delete|delete-asset|edit|new|upload)"
  "repo${flags}(archive|create|delete|edit|fork|new|rename|sync|unarchive)"
  "repo${flags}(autolink|deploy-key)${flags}(add|create|delete|new)"
  "(secret|variable)${flags}(delete|remove|set)"
  "gist${flags}(create|delete|edit|new|rename)"
  "(gpg-key|ssh-key)${flags}(add|delete)"
  "project${flags}(close|copy|create|delete|edit|field-create|field-delete|item-add|item-archive|item-create|item-delete|item-edit|link|mark-template|unlink)"
  "(codespace|cs)${flags}(create|delete|edit|rebuild|stop)"
  "(agent-tasks?|agents?)${flags}create"
  "skills?${flags}publish"
)
gh_write=$(
  IFS='|'
  printf '%s' "${gh_writes[*]}"
)
# Up to the end of the command, which a quoted `|` as in a jq filter is not.
gh_api="api([^;&|\"${sq}]|\"[^\"]*\"|${sq}[^${sq}]*${sq})*[[:space:]](-i*[XfF]|--(method|field|raw-field|input)([[:space:]=]|$))"
gh="gh${flags}((${gh_write})([[:space:];&|)]|$)|${gh_api})"

grep -Eq -- "${command_start}(${action}|${gh})" <<<"$cmd" || exit 0

deny "Bash guard: this agent does not commit, push, switch, deploy, write to GitHub, run host commands or start jobs. The main session reviews the diff, commits and writes to GitHub, and the user deploys, switches and approves host commands and jobs. Report what you changed and what the checks said instead, and leave the command to them. A read with \`gh api\` takes its parameters in the URL, without a method or field flag. A GraphQL query cannot do that, so leave it to the main session."
