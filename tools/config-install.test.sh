#!/usr/bin/env bash
# Checks that claude-config-install writes through no planted symlink, fifo or directory, keeps the inode that
# running jails have mounted, and leaves no temp files.
# Run in a scratch working directory, which holds the test's HOME, with TMPDIR set.
set -euo pipefail

run=$1
export HOME="$PWD/home"

fail() {
  printf 'FAIL: %s\n' "$*" >&2
  exit 1
}
regular() { [[ -f $1 && ! -L $1 && $(stat -c %a -- "$1") == "$2" ]] || fail "$1 is not a regular $2 file"; }
inode() { stat -c %i -- "$1"; }
same() { [[ $(jq -cS . -- "$1") == "$2" ]] || fail "$1: $(<"$1") (expected: $2)"; }
in_place() {
  local before
  before=$(inode "$md")

  "$run" install "$1" "$md" "$2"
  regular "$md" "$2"
  cmp -- "$1" "$md" || fail "CLAUDE.md content differs"
  [[ $(inode "$md") == "$before" ]] || fail "install replaced CLAUDE.md"
}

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

echo '{"keep":1,"owned":{"old":1}}' >"$target"
before=$(inode "$target")
"$run" merge "$target" defaults.json layer.json
regular "$target" 644
same "$target" '{"keep":1,"l":2,"owned":{"new":1}}'
[[ $(inode "$target") == "$before" ]] || fail "merge replaced settings.json"

: >"$target"
"$run" merge "$target" defaults.json layer.json
regular "$target" 644
same "$target" '{"d":1,"l":2,"owned":{"new":1}}'
[[ $(inode "$target") == "$before" ]] || fail "merge replaced an empty settings.json"

seq 2000 >long.md
: >empty.md
in_place long.md 444
in_place source.md 444
in_place source.md 644
in_place empty.md 444
in_place long.md 644
chmod 000 -- "$md"
in_place source.md 444

before=$(stat -c '%i %s %a %y %z' -- "$target" "$md")
"$run" merge "$target" defaults.json layer.json
"$run" install source.md "$md" 444
[[ $(stat -c '%i %s %a %y %z' -- "$target" "$md") == "$before" ]] || fail "unchanged files were written"

ln -- "$md" linked.md
"$run" install long.md "$md" 444 2>stderr
regular "$md" 444
cmp -- long.md "$md" || fail "CLAUDE.md content differs"
cmp -- source.md linked.md || fail "install wrote through the second link"
grep -q 'running jails keep write access' stderr || fail "no warning about the second link"

# The padding to the old length exceeds the file size limit, so only the write into the target fails.
rc=0
(
  ulimit -c 0 -f 1
  exec "$run" install source.md "$md" 444
) 2>stderr || rc=$?
kept=$(find "$HOME" -maxdepth 1 -name 'tmp.*')
[[ $rc == 1 && -n $kept ]] || fail "interrupted write: exit $rc, kept '$kept'"
cmp -- source.md "$kept" || fail "the kept file is incomplete"
grep -qF -- "$kept" stderr || fail "the kept file is not named"
rm -- "$kept"
in_place source.md 444

echo '{"keep":' >"$target"

if "$run" merge "$target" defaults.json layer.json 2>stderr; then fail "merged invalid JSON"; fi
grep -qF -- "$HOME/tmp." stderr || fail "no hint at a leftover"
[[ $(<"$target") == '{"keep":' ]] || fail "invalid settings.json was changed"

for content in '{"keep":1}{"planted":1}' '[{"keep":1}]'; do
  printf '%s\n' "$content" >"$target"
  rc=0
  "$run" merge "$target" defaults.json layer.json 2>stderr || rc=$?
  [[ $rc == 1 ]] || fail "merge into $content: exit $rc"
  grep -qF -- "cannot merge into $target" stderr || fail "no message about $content"
  [[ $(<"$target") == "$content" ]] || fail "$content was changed"
done
echo '{"keep":1}' >"$target"

# Unprivileged CI containers deny user namespaces or mounts inside them.
mkdir -p -- "$TMPDIR/probe"

if unshare --user --map-root-user --mount mount -o bind,ro "$TMPDIR/probe" "$TMPDIR/probe"; then
  mkfifo ready go
  # The jail's root has every right to the files, so only the mounts can refuse its writes.
  # shellcheck disable=SC2016 # the inner shell expands them
  unshare --user --map-root-user --mount bash -euc '
    for file; do mount -o bind,ro -- "$file" "$file"; done
    echo >ready
    read -r _ <go
    for file; do
      cat -- "$file"
      if (echo jail >>"$file") 2>/dev/null; then echo "written: $file"; fi
    done
  ' jail "$target" "$md" >jail.out &
  jail=$!
  trap 'kill "$jail" 2>/dev/null || true' EXIT
  timeout 60 cat ready >/dev/null || fail "the jail did not start"
  "$run" merge "$target" defaults.json layer.json
  in_place long.md 444
  timeout 60 bash -c 'echo >go' || fail "the jail is gone"
  wait "$jail" || fail "the jail failed"
  trap - EXIT
  same "$target" '{"keep":1,"l":2,"owned":{"new":1}}'
  cat -- "$target" "$md" | cmp -- - jail.out || fail "the jail lost a read-only mount"
elif [[ ${CLAUDE_NIX_REQUIRE_USERNS-} == 1 ]]; then
  fail "user namespaces unavailable and CLAUDE_NIX_REQUIRE_USERNS=1"
else
  echo "config-install: user namespaces unavailable, skipping the mount test" >&2
fi

leftovers=$(find "$HOME" "$TMPDIR" -maxdepth 1 -name 'tmp.*')
[[ -z $leftovers ]] || fail "temp files left behind: $leftovers"
