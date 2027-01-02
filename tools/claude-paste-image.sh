# Stores an image where the jails can read it and hands out its path. Exits 1 when there is no path to give.
#   key <client pid> <pane>  pastes the path of the clipboard's image into a tmux pane, for a key binding
#   receive                  stores the image on stdin and prints its path
#   send <host>              has <host> receive the clipboard's image and puts the path into the clipboard

# The ranges in the patterns below depend on the locale.
LC_ALL=C

readonly LIMIT=$((16 * 1024 * 1024))
readonly STORED='^(/[A-Za-z0-9._-]+)*/\.local/state/claude-paste/[0-9]{8}T[0-9]{6}Z-[0-9a-f]{8}\.(png|jpg|gif|webp)$'

tmp=
path=
trap 'status=$?; rm -f -- "$tmp"; exit "$((status != 0))"' EXIT

fail() {
  printf 'claude-paste-image: %s\n' "$1" >&2
  exit 1
}

usage() {
  fail 'usage: claude-paste-image key <client pid> <pane> | receive | send <host>'
}

# Runs a command for at most the given seconds. The key's binding limits and kills the whole process group of the script,
# which timeout would leave.
limit() {
  if [[ $mode == key ]]; then
    "${@:2}"
  else
    timeout "$@"
  fi
}

clipboard() {
  local types type

  types=$(limit 1 wl-paste -l) || fail 'the clipboard cannot be read'
  type=$(grep -m 1 -xE 'image/(png|jpeg|gif|webp)' <<<"$types") || fail 'the clipboard holds no image'
  limit 2 wl-paste -t "$type"
}

# Writes what the command after the directory prints to the file $tmp in that directory.
save() {
  local dir=$1 size status=0

  shift
  tmp=$(mktemp -- "$dir/.tmp-XXXXXXXX")
  "$@" | head -c "$((LIMIT + 1))" >"$tmp" || status=$?
  size=$(stat -c %s -- "$tmp")
  ((size <= LIMIT)) || fail 'the image is over 16 MiB'
  ((status == 0)) || fail 'the image could not be read'
}

# Stores the image that the given command prints at $path.
store() {
  local dir=$HOME/.local/state/claude-paste
  local magic ext

  [[ -d $dir && -O $dir && $(realpath -- "$dir") == "$dir" ]] \
    || fail "$dir is missing, passes through a symlink or is not yours"
  find "$dir" -maxdepth 1 -ignore_readdir_race -type f -mmin +1440 -delete
  save "$dir" "$@"
  magic=$(head -c 12 -- "$tmp" | od -An -v -tx1 | tr -d ' \n')

  case $magic in
    89504e470d0a1a0a*) ext=png ;;
    ffd8ff*) ext=jpg ;;
    474946383[79]61*) ext=gif ;;
    52494646????????57454250) ext=webp ;;
    *) fail 'this is no PNG, JPEG, GIF or WebP image' ;;
  esac
  path=$dir/$(date -u +%Y%m%dT%H%M%SZ)-$(printf '%08x' "$SRANDOM").$ext
  [[ $path =~ $STORED ]] || fail "$dir has characters that a pasted path must not have"
  mv -T -- "$tmp" "$path"
}

key() {
  [[ $# == 2 && $1 =~ ^[1-9][0-9]*$ && $2 =~ ^%[0-9]+$ ]] || usage
  local entry display=

  # The terminal that sent the key decides whose clipboard counts, not the one that started the server.
  while IFS= read -r -d '' entry; do
    case $entry in
      SSH_CONNECTION=?*) fail 'the terminal is at the other end of an SSH connection' ;;
      WAYLAND_DISPLAY=*) display=${entry#*=} ;;
    esac
  done <"/proc/$1/environ"
  [[ $display == /* ]] || display=${XDG_RUNTIME_DIR-}/$display
  [[ -S $display ]] || fail 'the terminal has no Wayland socket'
  export WAYLAND_DISPLAY=$display

  store clipboard

  if ! tmux set-buffer -b claude-paste-image -- "$path" ';' paste-buffer -p -d -b claude-paste-image -t "$2"; then
    rm -- "$path"
    tmux delete-buffer -b claude-paste-image || true
    fail 'the path could not be pasted'
  fi
}

receive() {
  (($# == 0)) || usage
  store cat
  printf '%s\n' "$path"
}

send() {
  [[ $# == 1 && $1 =~ ^[A-Za-z0-9][A-Za-z0-9._-]*$ ]] || usage
  # Not in the directory of the jails, which have no use for it on this side.
  save "${TMPDIR:-/tmp}" clipboard
  path=$(ssh -o BatchMode=yes -o ConnectTimeout=5 -- "$1" claude-paste-image receive <"$tmp")
  [[ $path =~ $STORED ]] || fail "$1 returned no path of a stored image"

  # The process that wl-copy leaves behind keeps stderr open, which would hold up a caller that reads it.
  if ! wl-copy -t text/plain -- "$path" 2>"$tmp"; then
    cat -- "$tmp" >&2
    fail 'the path could not be copied'
  fi
}

mode=${1-}

case $mode in
  key | receive | send) "$@" ;;
  *) usage ;;
esac
