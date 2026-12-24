#!/usr/bin/env bash
# Checks that claude-config-install writes through no planted symlink, fifo or directory and leaves no temp files.
# Run in a scratch working directory, which holds the test's HOME, with TMPDIR set.
set -euo pipefail

run=$1
export HOME="$PWD/home"

fail() {
  printf 'FAIL: %s\n' "$*" >&2
  exit 1
}
regular() { [[ -f $1 && ! -L $1 && $(stat -c %a -- "$1") == "$2" ]] || fail "$1 is not a regular $2 file"; }
same() { [[ $(jq -cS . -- "$1") == "$2" ]] || fail "$1: $(<"$1") (expected: $2)"; }

mkdir -p -- "$HOME/.claude"
target=$HOME/.claude/settings.json
echo '{"d":1,"owned":{"x":0}}' >defaults.json
echo '{"l":2,"owned":{"new":1}}' >layer.json
echo '{"victim":1}' >victim.json

"$run" merge "$target" defaults.json layer.json
regular "$target" 644
same "$target" '{"d":1,"l":2,"owned":{"new":1}}'

echo '{"keep":1,"owned":{"old":1}}' >"$target"
chmod 600 -- "$target"
ln -s -- "$PWD/victim.json" "$target.new"
"$run" merge "$target" defaults.json layer.json
regular "$target" 644
same "$target" '{"keep":1,"l":2,"owned":{"new":1}}'
[[ $(readlink -- "$target.new") == "$PWD/victim.json" ]] || fail "settings.json.new was touched"
same victim.json '{"victim":1}'

ln -sf -- "$PWD/victim.json" "$target"

if "$run" merge "$target" defaults.json layer.json; then fail "merged through a symlink"; fi
[[ -L $target ]] || fail "symlinked settings.json was replaced"
same victim.json '{"victim":1}'

rm -- "$target"
mkfifo -- "$target"

if timeout 10 "$run" merge "$target" defaults.json layer.json; then fail "merged a fifo"; fi

rm -- "$target"
mkdir -- "$target"
echo '{"victim":1}' >"$target/inner.json"

if "$run" merge "$target" defaults.json layer.json; then fail "merged a directory"; fi
[[ -d $target && ! -L $target ]] || fail "directory settings.json was replaced"
same "$target/inner.json" '{"victim":1}'
rm -r -- "$target"

md=$HOME/.claude/CLAUDE.md
echo instructions >source.md
echo victim >victim.md
ln -s -- "$PWD/victim.md" "$md"
"$run" install source.md "$md" 444
regular "$md" 444
"$run" install source.md "$md" 444
regular "$md" 444
cmp -- source.md "$md" || fail "CLAUDE.md content differs"
[[ $(<victim.md) == victim ]] || fail "install wrote through the symlink"

leftovers=$(find "$HOME" "$TMPDIR" -maxdepth 1 -name 'tmp.*')
[[ -z $leftovers ]] || fail "temp files left behind: $leftovers"
