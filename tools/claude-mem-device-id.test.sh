#!/usr/bin/env bash
# Checks that claude-mem-device-id writes an id only when one is needed, and through nothing planted in the data directory.
# Run in a scratch working directory, which holds the test's HOME, with TMPDIR set.
set -euo pipefail

run=$1
export HOME="$PWD/home"
data=$HOME/.claude-mem
settings=$data/settings.json
key=CLAUDE_MEM_CLOUD_SYNC_DEVICE_ID

fail() {
  printf 'FAIL: %s\n' "$*" >&2
  exit 1
}
reset() {
  rm -rf -- "$data"
  mkdir -p -- "$data"
  touch -- "$data/claude-mem.db"
}
minted() {
  timeout 10 "$run" "$data" || fail "$1: the program failed"
  [[ $(jq -r ".$key" "$settings") =~ ^[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}$ ]] || fail "$1: no new id"
  [[ $(jq -cS "del(.$key)" "$settings") == "$2" ]] || fail "$1: other keys changed"
  [[ $(stat -c '%F %a' -- "$settings") == "regular file 600" ]] || fail "$1: wrong file type or mode"
}
kept() {
  cp -- "$settings" before.json
  timeout 10 "$run" "$data" || fail "$1: the program failed"
  cmp -- before.json "$settings" || fail "$1: the file changed"
}
refused() {
  local status=0 before

  before=$(stat -c "%i %F %s %Y" -- "$settings")
  timeout 10 "$run" "$data" 2>/dev/null || status=$?
  [[ $status == 1 ]] || fail "$1: exit status $status"
  [[ $(stat -c "%i %F %s %Y" -- "$settings") == "$before" ]] || fail "$1: the file was replaced"
}

mkdir -- "$HOME"
minted "no directory" '{}'

reset
minted "no file" '{}'

reset
echo '{"a":1}' >"$settings"
minted "missing key" '{"a":1}'
kept "second run"

for value in '""' null 5; do
  reset
  echo "{\"a\":1,\"$key\":$value}" >"$settings"
  minted "key $value" '{"a":1}'
done

# claude-mem reads only .env of a file that has one, so an id beside it does not count.
reset
echo "{\"env\":{\"a\":1},\"b\":2,\"$key\":\"unread\"}" >"$settings"
timeout 10 "$run" "$data" || fail "env object: the program failed"
[[ $(jq -r ".env.$key" "$settings") =~ ^[0-9a-f-]{36}$ ]] || fail "env object: no new id in it"
[[ $(jq -cS "del(.env.$key)" "$settings") == "{\"$key\":\"unread\",\"b\":2,\"env\":{\"a\":1}}" ]] || fail "env object: other keys changed"
kept "id in the env object"

reset
echo '{"env":["a"]}' >"$settings"
minted "env that is no object" '{"env":["a"]}'

reset
printf '{ "a":1,\n"%s":  "mine"}' "$key" >"$settings"
kept "id and database"

rm -- "$data/claude-mem.db"
minted "id without a database" '{"a":1}'

# Following the link would tell the jail whether a path on the host exists.
for target in "$PWD/none" /etc/passwd; do
  reset
  ln -sf -- "$target" "$data/claude-mem.db"
  echo "{\"$key\":\"mine\"}" >"$settings"
  kept "database symlink to $target"
done

reset
echo '{"victim":1}' >victim.json
cp -- victim.json victim.orig
ln -s -- "$PWD/victim.json" "$settings"
refused "symlink"
cmp -- victim.json victim.orig || fail "wrote through the symlink"

reset
mkfifo -- "$settings"
refused "fifo"
yes >"$settings" 2>/dev/null &
writer=$!
refused "fifo with a writer"
kill "$writer" 2>/dev/null || true

reset
mkdir -- "$settings"
refused "directory"

for content in '{"a":' '{} {}' '[]' null ''; do
  reset
  printf "%s" "$content" >"$settings"
  refused "content $content"
  [[ $(<"$settings") == "$content" ]] || fail "content $content was changed"
done

reset
{
  printf '{"%s":"mine"}' "$key"
  head -c 16777216 /dev/zero | tr '\0' ' '
} >"$settings"
refused "more than 16 MiB"

[[ $(ls -A -- "$HOME") == .claude-mem && $(find "$data" -mindepth 1 -printf '%f\n' | sort) == $'claude-mem.db\nsettings.json' ]] ||
  fail "temporary files are left"
