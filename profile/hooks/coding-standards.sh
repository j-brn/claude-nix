# PreToolUse hook: give a subagent a language's coding rules on its first edit, as agents often skip the skill.
# With the argument `structure` it gives the rules for every language, apart so each stays under the output cap.
# Markers live in the cache because /run is read-only inside the jail.

input=$(cat)
agent=$(jq -r '.agent_id // empty' <<<"$input")
path=$(jq -r '.tool_input.file_path // empty' <<<"$input")

case "$agent" in
  "" | *[!A-Za-z0-9_-]*) exit 0 ;;
esac

case "$path" in
  *.rs) lang=rust ;;
  *.nix) lang=nix ;;
  *.java) lang=java ;;
  *.kt | *.kts) lang=kotlin ;;
  *.ts | *.tsx | *.js | *.jsx | *.mjs) lang=typescript ;;
  *.go) lang=go ;;
  *.php) lang=php ;;
  *.py | *.pyi) lang=python ;;
  *.sh | *.bash) lang=bash ;;
  *) exit 0 ;;
esac
title="Coding rules for ${lang}"
precedence="the repository's own standards win on conflict"

if [[ ${1:-} = structure ]]; then
  lang=structure title="Structure rules for every language"
  precedence="they bind repositories the user owns, and project instructions override them only where they state the exception"
fi
markers="${XDG_CACHE_HOME:-$HOME/.cache}/claude-coding-standards"
marker="$markers/${agent}-${lang}"

[[ -e $marker ]] && exit 0

file="${CLAUDE_CODING_STANDARDS_DIR}/${lang}.md"
rules=$(sed '/^## Detail/,$d' -- "$file")
context="${title}, from ${file} (its Detail section explains them); ${precedence}.

${rules}"
mkdir -p -- "$markers"
touch -- "$marker"
jq -n --arg context "$context" \
  '{hookSpecificOutput: {hookEventName: "PreToolUse", additionalContext: $context}}'
