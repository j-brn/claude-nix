# PreToolUse hook on Write: designer and ux-reviewer scratch files go under /tmp or ~/.cache/claude-design.

readonly REASON="Write guard: this agent writes only under /tmp (throwaway scripts) or under $HOME/.cache/claude-design/<task>/ (mockups and screenshots the user opens), outside any git checkout, and always to an absolute path. Name the paths you wrote in your report. Project files are changed by the editor or engineer agent from your spec."

# Malformed input, a missing path or a relative one is denied, so none lets a write through.
input=$(cat)
path=$(jq -er '.tool_input.file_path' <<<"$input" 2>/dev/null) || deny "$REASON"
[[ $path = /* ]] || deny "$REASON"
path=$(realpath -m -- "$path") || deny "$REASON"

case "$path" in
  /tmp/*) root=/tmp ;;
  "$HOME/.cache/claude-design"/*) root=$HOME/.cache/claude-design ;;
  *) deny "$REASON" ;;
esac

# The walk stops at the root, so a checkout below it is denied and a stray .git above it is not.
dir=$(dirname -- "$path")

while [[ $dir != "$root" ]]; do
  [[ -e $dir/.git ]] && deny "$REASON"
  dir=$(dirname -- "$dir")
done
