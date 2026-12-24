# shellcheck shell=bash
# claude-config-install: write into the jail-writable ~/.claude from the host without following anything planted there.
set -euo pipefail

work="" tmp=""
trap 'rm -rf -- "$work" "$tmp"' EXIT

# The temp file sits in $HOME, out of the jail's sight, and mv -T replaces a symlink without following it.
# The rename is atomic only within one filesystem; across two, mv unlinks the target first and still follows nothing.
place() {
  tmp=$(mktemp -p "$HOME")
  cp -- "$1" "$tmp"
  chmod -- "$3" "$tmp"
  mv -T -- "$tmp" "$2"
}

case "${1-}:$#" in
  merge:4)
    target=$2
    current=$3
    work=$(mktemp -d)

    if [[ -e $target || -L $target ]]; then
      # A planted directory is not copied, so the test below refuses it without
      # copying a large tree; that test, not this one, is the guard.
      if [[ ! -d $target || -L $target ]]; then
        # -P copies a symlink as a symlink and -R copies a fifo without opening it,
        # so the test below sees a file no one else can swap.
        cp -RP -- "$target" "$work/current"
      fi
      current=$work/current

      if [[ -L $current || ! -f $current ]]; then
        printf '%s\n' "claude-config-install: ${target} is not a regular file" >&2
        exit 1
      fi
    fi
    jq -s '(.[1] | keys) as $owned | (.[0] | delpaths($owned | map([.]))) * .[1]' \
      "$current" "$4" >"$work/merged"
    place "$work/merged" "$target" 644
    ;;
  install:4)
    place "$2" "$3" "$4"
    ;;
  *)
    echo "usage: claude-config-install merge TARGET DEFAULTS LAYER" >&2
    echo "       claude-config-install install SOURCE TARGET MODE" >&2
    exit 2
    ;;
esac
