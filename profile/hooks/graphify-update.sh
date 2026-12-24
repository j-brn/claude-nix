# SessionStart hook: rebuild the code graph in the background, so `graphify query` has fresh data without delaying the start.

input=$(cat)

if [[ -n "$(jq -r '.agent_id // empty' <<<"$input")" ]]; then
  exit 0
fi

cwd=$(jq -r '.cwd // empty' <<<"$input")

if [[ -z $cwd ]]; then
  exit 0
fi

# A repository nobody has read yet must not get git to run its fsmonitor command.
export GIT_CONFIG_PARAMETERS="'core.fsmonitor='"
export GIT_NO_LAZY_FETCH=1

top=$(git -C "$cwd" rev-parse --show-toplevel 2>/dev/null) || exit 0

# A committed graph belongs to the repository and is not ours to overwrite.
git -C "$top" ls-files --error-unmatch graphify-out >/dev/null 2>&1 && exit 0

# An untracked symlink, the directory or one inside it, would send the graph wherever it points.
[[ -n $(find "$top/graphify-out" -type l -print -quit 2>/dev/null) ]] && exit 0

GRAPHIFY_NO_AUTO_REFRESH=1 setsid nice -n 19 ionice -c3 graphify update "$top" >/dev/null 2>&1 </dev/null &

exit 0
