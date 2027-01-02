# SessionStart hook: record which meta task a session belongs to, so that claude-gateway-stats can sum the tokens of each task.

# Other locales count more letters into a-z.
LC_ALL=C
sessions=${CLAUDE_CONFIG_DIR:-$HOME/.claude}/task-sessions
task=${CLAUDE_TASK_DIR:-}
task=${task##*/}
session=$(jq -r '.session_id // empty' 2>/dev/null) || session=

# Another session could have put a link there to have a file created or touched elsewhere.
if [[ $task =~ ^[a-z0-9][a-z0-9-]{0,31}$ && $session =~ ^[0-9a-fA-F]{8}(-[0-9a-fA-F]{4}){3}-[0-9a-fA-F]{12}$ && ! -L $sessions && ! -L $sessions/$task && ! -L $sessions/$task/$session ]]; then
  { mkdir -p -- "$sessions/$task" && touch -- "$sessions/$task/$session"; } 2>/dev/null || true
fi

# A directory that has just become empty may be one that another session is about to use.
find "$sessions" -mindepth 1 -maxdepth 2 \( -type f -not -newermt '60 days ago' -o -type d -empty -mmin +1 \) -delete 2>/dev/null || true
