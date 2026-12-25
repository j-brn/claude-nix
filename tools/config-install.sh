# shellcheck shell=bash
# claude-config-install: write into the jail-writable ~/.claude from the host without following anything planted there.
set -euo pipefail

work="" tmp="" kept=""

finish() {
  rm -rf -- "$work" "$tmp" || true

  if [[ -n $kept ]]; then
    printf '%s\n' "claude-config-install: failed while writing in place, the complete content is in ${kept}" >&2
    exit 1
  fi
}
trap finish EXIT

# dd opens with O_NOFOLLOW and O_NONBLOCK, so a planted symlink or fifo neither redirects nor blocks it.
holds() {
  dd if="$1" iflag=nofollow,nonblock status=none | cmp -s -- - "$2"
}

# A rename over a file that a running jail binds read-only drops that mount, so the target keeps its inode.
# The temp file sits in $HOME, out of the jail's sight.
place() {
  local owner_links="" old new

  tmp=$(mktemp -p "$HOME")
  cp -- "$1" "$tmp"
  chmod -- "$3" "$tmp"

  if [[ -f $2 && ! -L $2 ]]; then
    owner_links=$(stat -c '%u %h' -- "$2")
  fi

  # mv -T replaces a symlink without following it. The rename is atomic only within one filesystem;
  # across two, mv unlinks the target first and still follows nothing.
  if [[ $owner_links != "$UID 1" ]]; then
    if [[ -n $owner_links && ${owner_links#* } != 1 ]]; then
      printf '%s\n' "claude-config-install: ${2} has a second link and is replaced; running jails keep write access to it until they are restarted" >&2
    fi
    mv -T -- "$tmp" "$2"

    return
  fi

  if [[ $(stat -c %a -- "$2") == "$3" ]] && holds "$2" "$tmp" 2>/dev/null; then
    return
  fi

  # The user's own keys in settings.json exist nowhere else once the write starts.
  sync -- "$tmp"
  kept=$tmp tmp=""
  old=$(stat -c %s -- "$2")
  new=$(stat -c %s -- "$kept")
  chmod -h -- u+rw "$2"

  # The padding hides the old tail, so a reader sees valid JSON before the file shrinks.
  {
    cat -- "$kept"

    if ((old > new)); then
      head -c "$((old - new))" /dev/zero | tr '\0' '\n'
    fi
  } | dd of="$2" bs=4M iflag=fullblock oflag=nofollow,nonblock conv=nocreat,notrunc,fsync status=none

  if ((old > new)); then
    dd if=/dev/null of="$2" bs=1 seek="$new" count=0 oflag=nofollow,nonblock conv=nocreat status=none
  fi
  holds "$2" "$kept"
  chmod -h -- "$3" "$2"
  rm -- "$kept"
  kept=""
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

      # The launcher creates an empty file to bind when there is none.
      if [[ ! -s $current ]]; then
        current=$3
      fi
    fi

    if ! jq -s --slurpfile layer "$4" 'if map(type) != ["object"] then error("not exactly one JSON object") end
      | ($layer[0] | keys) as $owned | (.[0] | delpaths($owned | map([.]))) * $layer[0]' \
      "$current" >"$work/merged"; then
      printf '%s\n' "claude-config-install: cannot merge into ${target}; if it is not valid JSON, an interrupted run may have left the complete file as ${HOME}/tmp.*" >&2
      exit 1
    fi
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
