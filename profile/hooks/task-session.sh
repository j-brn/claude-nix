# SessionStart hook: record which meta task a session belongs to, so that claude-gateway-stats can sum the tokens of each task.

# Other locales count more letters into a-z.
LC_ALL=C
config=${CLAUDE_CONFIG_DIR:-$HOME/.claude}
sessions=$config/task-sessions
task=${CLAUDE_TASK_DIR:-}
task=${task##*/}
session=$(jq -r '.session_id // empty' 2>/dev/null) || session=

# Enters directory $1 of the current one, creating it if needed. Another session can put a link there at any time,
# so the kernel must confirm the place afterwards; bash's own PWD is only built from the names.
enter() {
  local parent

  parent=$(readlink /proc/self/cwd) || return
  mkdir -- "$1" || true
  cd -P -- "./$1" && [[ $(readlink /proc/self/cwd) == "$parent/$1" ]]
}

# A rename replaces a link instead of following it. Bash follows one even with noclobber when it changes at the right time.
if [[ $task =~ ^[a-z0-9][a-z0-9-]{0,31}$ && $session =~ ^[0-9a-fA-F]{8}(-[0-9a-fA-F]{4}){3}-[0-9a-fA-F]{12}$ ]]; then
  (
    mkdir -p -- "$config" && cd -- "$config" && enter task-sessions && enter "$task" \
      && new=$(mktemp XXXXXXXXXX) && mv -fT -- "$new" "$session"
  ) &>/dev/null || true
fi

# A directory that has just become empty may be one that another session is about to use.
find "$sessions" -mindepth 1 -maxdepth 2 \( -type f -not -newermt '60 days ago' -o -type d -empty -mmin +1 \) -delete 2>/dev/null || true
