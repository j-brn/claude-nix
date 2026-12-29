# shellcheck shell=bash
# Shared by the hooks; pkgs/default.nix prepends it to each of them.

# shellcheck disable=SC2329 # pkgs/default.nix prepends this to hooks that do not all call it
handoffs_dir() {
  printf '%s\n' "${CLAUDE_HANDOFF_DIR:-${CLAUDE_CONFIG_DIR:-$HOME/.claude}/handoffs}"
}

# The directory that names a session's handoff, for hook input $1. `.cwd` follows a `cd` of the Bash tool, so it is only the fallback.
# shellcheck disable=SC2329 # pkgs/default.nix prepends this to hooks that do not all call it
handoff_directory() {
  if [[ -n ${CLAUDE_PROJECT_DIR:-} ]]; then
    printf '%s\n' "$CLAUDE_PROJECT_DIR"
  else
    jq -r '.cwd // empty' <<<"$1"
  fi
}

# The handoff file name of session $2 in directory $1, as handoff_directory gives it.
# shellcheck disable=SC2329 # pkgs/default.nix prepends this to hooks that do not all call it
handoff_name() {
  local slug

  slug=$(printf '%s' "$1" | tr -c 'A-Za-z0-9\n' '-') || return
  printf '%s--%s.md\n' "$slug" "$2"
}

# Refuses the PreToolUse call for reason $1 and ends the hook. Without jq the reply is exit 2, which blocks too.
# shellcheck disable=SC2329 # pkgs/default.nix prepends this to hooks that do not all call it
deny() {
  jq -n --arg reason "$1" \
    '{hookSpecificOutput: {hookEventName: "PreToolUse", permissionDecision: "deny", permissionDecisionReason: $reason}}' || {
    printf '%s\n' "$1" >&2
    exit 2
  }
  exit 0
}
