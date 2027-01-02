#!/usr/bin/env bash
# Checks what claude-paste-image stores, under which name, and when it refuses. wl-paste, wl-copy and ssh are stand-ins,
# the tmux server is real.
set -euo pipefail

ROOT=$(realpath -- "$(mktemp -d)")
readonly ROOT SOCK=$ROOT/sock
HOME=$ROOT/home
readonly DIR=$HOME/.local/state/claude-paste
t() { tmux -S "$SOCK" -f /dev/null "$@"; }
trap 't kill-server 2>/dev/null || true; kill -- "${clients[@]}" 2>/dev/null || true; rm -rf -- "$ROOT"' EXIT
fail() { echo "claude-paste-image.test.sh: $*" >&2; exit 1; }
wait_for() { for _ in {1..100}; do "$@" && return; sleep 0.1; done; return 1; }
clients=()
unset WAYLAND_DISPLAY SSH_CONNECTION TMUX TMUX_PANE
export HOME TMPDIR=$ROOT/tmp XDG_RUNTIME_DIR=$ROOT
mkdir -p -- "$DIR" "$ROOT/bin" "$TMPDIR"

# The program puts its own tools first in PATH, so the stand-ins go before them in a copy.
sed "s|^export PATH=\"|&$ROOT/bin:|" "$(realpath -- "$1")" >"$ROOT/program"
grep -qF "$ROOT/bin:" "$ROOT/program" || fail "no PATH to put the stand-ins in"

# The clipboard is the files types and image; each call is logged with the display it would ask.
cat >"$ROOT/bin/wl-paste" <<EOF2
#!$BASH
printf '%s %s\n' "\${WAYLAND_DISPLAY-}" "\$*" >>"$ROOT/calls"
if [[ \$1 == -l ]]; then
  [[ ! -e $ROOT/hang-types ]] || exec sleep 30
  exec cat "$ROOT/types"
fi
[[ ! -e $ROOT/hang-image ]] || { head -c 20 "$ROOT/image"; exec sleep 30; }
exec cat "$ROOT/image"
EOF2
cat >"$ROOT/bin/wl-copy" <<EOF2
#!$BASH
[[ ! -e $ROOT/no-display ]] || { echo 'no display' >&2; exit 1; }
printf '<%s>' "\$@" >"$ROOT/copied"
# The real one leaves a process that serves the clipboard and keeps stderr.
sleep 8 </dev/null >/dev/null &
EOF2
# The host is this machine, unless the file answer says what it returns.
cat >"$ROOT/bin/ssh" <<EOF2
#!$BASH
printf '<%s>' "\$@" >"$ROOT/ssh.args"
[[ ! -e $ROOT/answer ]] || { cat >/dev/null; exec cat "$ROOT/answer"; }
exec "$BASH" "$ROOT/program" receive
EOF2
chmod +x -- "$ROOT/bin/"*

paste() { "$BASH" "$ROOT/program" "$@" 2>"$ROOT/stderr"; }
stored() { find "$DIR" -mindepth 1 | sort; }
empty() { rm -rf -- "${DIR:?}"; mkdir -- "$DIR"; }
# The arguments after the message must fail with exit 1 and leave nothing behind.
refused() {
  local message=$1 status=0 before

  shift
  before=$(stored)
  rm -f -- "$ROOT/copied"
  paste "$@" >"$ROOT/stdout" || status=$?
  ((status == 1)) || fail "exit status $status, expected 1, for: $message"
  grep -qF -- "$message" "$ROOT/stderr" || fail "expected '$message', got: $(<"$ROOT/stderr")"
  [[ ! -s $ROOT/stdout ]] || fail "printed $(<"$ROOT/stdout") for: $message"
  [[ $(stored) == "$before" ]] || fail "left $(stored) for: $message"
  [[ -z $(ls -A -- "$TMPDIR") ]] || fail "left a file in TMPDIR for: $message"
  [[ ! -e $ROOT/copied ]] || fail "changed the clipboard for: $message"
}
image() { printf '%b' "$1" >"$ROOT/image"; }
readonly PNG='\x89PNG\r\n\x1a\n\0rest\n\n'
readonly NAME='[0-9]{8}T[0-9]{6}Z-[0-9a-f]{8}'

for kind in "png $PNG" 'jpg \xff\xd8\xff\xe0more' 'gif GIF87a..' 'gif GIF89a..' 'webp RIFF\x01\x02\n\x04WEBPVP8 '; do
  ext=${kind%% *}
  empty
  image "${kind#* }"
  path=$(paste receive <"$ROOT/image") || fail "receive refused $ext: $(<"$ROOT/stderr")"
  [[ $path =~ ^"$DIR"/$NAME\.$ext$ ]] || fail "receive printed $path for $ext"
  [[ $(stored) == "$path" ]] || fail "receive of $ext left: $(stored)"
  cmp -- "$ROOT/image" "$path" || fail "receive changed the $ext"
  [[ $(stat -c %a -- "$path") == 600 ]] || fail "mode $(stat -c %a -- "$path")"
done

for bad in '' 'text' '<svg xmlns="x"/>' '\x89PNG' 'GIF88a' 'RIFF\x01\x02\x03\x04WAVEfmt ' ' GIF89a'; do
  image "$bad"
  refused 'no PNG, JPEG, GIF or WebP' receive <"$ROOT/image"
done

readonly LIMIT=$((16 * 1024 * 1024))
empty
image "$PNG"
truncate -s "$LIMIT" -- "$ROOT/image"
path=$(paste receive <"$ROOT/image") || fail "an image of 16 MiB was refused: $(<"$ROOT/stderr")"
[[ $(stat -c %s -- "$path") == "$LIMIT" ]] || fail "an image of 16 MiB was cut"
for size in "$((LIMIT + 1))" "$((LIMIT * 2))"; do
  truncate -s "$size" -- "$ROOT/image"
  refused 'over 16 MiB' receive <"$ROOT/image"
done

# Only old regular files in the directory itself go.
empty
mkdir -- "$DIR/sub" "$ROOT/other"
touch -d '25 hours ago' -- "$DIR/old.png" "$DIR/.tmp-old" "$DIR/sub/kept" "$ROOT/other/kept"
touch -d '23 hours ago' -- "$DIR/recent.png"
ln -s -- "$ROOT/other/kept" "$DIR/link"
ln -s -- "$ROOT/other" "$DIR/dirlink"
touch -h -d '25 hours ago' -- "$DIR/link" "$DIR/dirlink"
image "$PNG"
path=$(paste receive <"$ROOT/image") || fail "receive failed beside old files: $(<"$ROOT/stderr")"
[[ $(stored) == "$(printf '%s\n' "$DIR/recent.png" "$DIR/sub" "$DIR/sub/kept" "$DIR/link" "$DIR/dirlink" "$path" | sort)" ]] \
  || fail "after the clean-up: $(stored)"
[[ -e $ROOT/other/kept ]] || fail "the clean-up followed a symlink"

rm -r -- "$DIR"
refused_dir() {
  ! paste receive <"$ROOT/image" >/dev/null || fail "stored in $1"
  grep -qF 'is missing, passes through a symlink' "$ROOT/stderr" || fail "$1: $(<"$ROOT/stderr")"
  [[ $(ls -- "$ROOT/other") == kept ]] || fail "wrote through $1"
}
refused_dir 'a missing directory'
touch -- "$DIR"
refused_dir 'a file'
rm -- "$DIR"
ln -s -- "$ROOT/other" "$DIR"
refused_dir 'a symlinked directory'
rm -- "$DIR"
mkdir -- "$ROOT/other/claude-paste"
mv -- "$HOME/.local/state" "$HOME/.local/real"
ln -s -- "$HOME/.local/real" "$HOME/.local/state"
mkdir -- "$HOME/.local/real/claude-paste"
! paste receive <"$ROOT/image" >/dev/null || fail "stored below a symlinked parent"
rm -- "$HOME/.local/state"
mv -- "$HOME/.local/real" "$HOME/.local/state"
mkdir -p -- "$ROOT/a b/.local/state/claude-paste"
! HOME="$ROOT/a b" paste receive <"$ROOT/image" >/dev/null || fail "gave out a path with a space"
grep -qF 'characters that a pasted path must not have' "$ROOT/stderr" || fail "a path with a space: $(<"$ROOT/stderr")"
[[ -z $(ls -A -- "$ROOT/a b/.local/state/claude-paste") ]] || fail "left a file below a path with a space"

for args in '' other 'receive x' key 'key 1' 'key 1 %1 x' 'key 0 %1' 'key -1 %1' 'key 1x %1' 'key ../1 %1' 'key 1 1' 'key 1 %' 'key 1 %1;x' \
  send 'send a b' 'send -oProxyCommand=x' 'send .a' 'send u@h' 'send h:1' 'send h/x' 'send é'; do
  read -ra words <<<"$args"
  refused 'usage:' "${words[@]}" </dev/null
done
refused 'usage:' send ''
refused 'usage:' send $'a\nb'
[[ ! -e $ROOT/calls && ! -e $ROOT/ssh.args ]] || fail "bad arguments reached the clipboard or ssh"

# The pane takes bracketed pastes and records them.
t new-session -d -s claude -- "$BASH" -c "stty raw -echo; printf '\e[?2004h'; exec cat >>'$ROOT/pane.keys'"
wait_for test -e "$ROOT/pane.keys" || fail "the pane did not start"
pane=$(t display-message -p -t =claude: '#{pane_id}')
TMUX=$SOCK,$(t display-message -p '#{pid}'),0
export TMUX
SLEEP=$(type -P sleep)
sleeps() { [[ $(tr '\0' ' ' <"/proc/$client/cmdline") == "$SLEEP 1000 " ]]; }
# A stand-in for the tmux client that sent the key, with the given environment.
client() {
  env -i "$@" "$SLEEP" 1000 &
  client=$!
  clients+=("$client")
  # Until it runs, the process has the environment of this script.
  wait_for sleeps || fail "the client did not start"
}
pasted() { [[ $(cat -v -- "$ROOT/pane.keys") == "$1" ]]; }

empty
image "$PNG"
# What the script sees of its own environment must not count.
export WAYLAND_DISPLAY=$SOCK
printf '%s\n' text/plain image/png image/jpeg >"$ROOT/types"
client A=b
refused 'no Wayland socket' key "$client" "$pane"
client WAYLAND_DISPLAY=none
refused 'no Wayland socket' key "$client" "$pane"
client "WAYLAND_DISPLAY=$ROOT/types"
refused 'no Wayland socket' key "$client" "$pane"
client WAYLAND_DISPLAY=sock SSH_CONNECTION='192.0.2.1 1 192.0.2.2 22'
refused 'SSH connection' key "$client" "$pane"
client SSH_CONNECTION='192.0.2.1 1 192.0.2.2 22' "WAYLAND_DISPLAY=$SOCK"
refused 'SSH connection' key "$client" "$pane"
[[ ! -e $ROOT/calls ]] || fail "the clipboard was read without a local terminal"
export WAYLAND_DISPLAY=elsewhere

for display in sock "$SOCK"; do
  empty
  : >"$ROOT/pane.keys"
  rm -f -- "$ROOT/calls"
  client "WAYLAND_DISPLAY=$display" SSH_CONNECTION=
  paste key "$client" "$pane" >"$ROOT/stdout" || fail "key with $display failed: $(<"$ROOT/stderr")"
  path=$(stored)
  [[ $path =~ ^"$DIR"/$NAME\.png$ && ! -s $ROOT/stdout ]] || fail "key stored '$path' and printed '$(<"$ROOT/stdout")'"
  cmp -- "$ROOT/image" "$path" || fail "key changed the image"
  wait_for pasted "^[[200~$path^[[201~" || fail "the pane got $(cat -v -- "$ROOT/pane.keys")"
  [[ $(<"$ROOT/calls") == "$SOCK -l"$'\n'"$SOCK -t image/png" ]] || fail "wl-paste was called as: $(<"$ROOT/calls")"
  [[ -z $(t list-buffers) ]] || fail "a tmux buffer is left: $(t list-buffers)"
done

: >"$ROOT/pane.keys"
for types in text/plain 'text/html' 'image/svg+xml' 'image/bmp' 'ximage/png' 'image/pngx' ''; do
  rm -f -- "$ROOT/calls"
  printf '%s\n' "$types" >"$ROOT/types"
  refused 'holds no image' key "$client" "$pane"
  [[ $(<"$ROOT/calls") == "$SOCK -l" ]] || fail "an image was asked for with the type '$types'"
done

echo image/png >"$ROOT/types"
image text
refused 'no PNG, JPEG, GIF or WebP' key "$client" "$pane"
image "$PNG"
truncate -s "$((LIMIT * 2))" -- "$ROOT/image"
refused 'over 16 MiB' key "$client" "$pane"
image "$PNG"
touch -- "$ROOT/hang-types"
SECONDS=0
refused 'cannot be read' send host
rm -- "$ROOT/hang-types"
touch -- "$ROOT/hang-image"
refused 'could not be read' send host
((SECONDS < 15)) || fail "a clipboard that hangs held send for $SECONDS s"
rm -- "$ROOT/hang-image"
[[ ! -e $ROOT/ssh.args ]] || fail "send reached ssh without an image"
[[ ! -s $ROOT/pane.keys ]] || fail "a refused key pasted $(cat -v -- "$ROOT/pane.keys")"
refused 'could not be pasted' key "$client" %99
[[ -z $(t list-buffers) ]] || fail "a tmux buffer is left without the pane: $(t list-buffers)"

empty
SECONDS=0
output=$("$BASH" "$ROOT/program" send host-1.example 2>&1) || fail "send failed: $output"
((SECONDS < 6)) || fail "send held its output open for $SECONDS s"
path=$(stored)
[[ $(<"$ROOT/ssh.args") == '<-o><BatchMode=yes><-o><ConnectTimeout=5><--><host-1.example><claude-paste-image><receive>' ]] \
  || fail "ssh was called as $(<"$ROOT/ssh.args")"
[[ $path =~ ^"$DIR"/$NAME\.png$ && $(<"$ROOT/copied") == "<-t><text/plain><--><$path>" ]] \
  || fail "send stored '$path' and copied $(<"$ROOT/copied")"
cmp -- "$ROOT/image" "$path" || fail "send changed the image"
[[ -z $(ls -A -- "$TMPDIR") ]] || fail "send left a file in TMPDIR"

touch -- "$ROOT/no-display"
! paste send host || fail "send succeeded without the clipboard"
grep -qxF 'no display' "$ROOT/stderr" || fail "send hid the error of wl-copy: $(<"$ROOT/stderr")"
rm -- "$ROOT/no-display"

rm -- "$ROOT/ssh.args"
echo text/plain >"$ROOT/types"
refused 'holds no image' send host
[[ ! -e $ROOT/ssh.args ]] || fail "send reached ssh without an image"
echo image/png >"$ROOT/types"

good=/home/u/.local/state/claude-paste/20270102T030405Z-0123abcd.png
for answer in '' /etc/passwd "$good x" "$good"$'\n/x' $'motd\n'"$good" "${good#/}" "${good/abcd/ABCD}" "${good%.png}.svg" "${good/home/h\$(x)}" \
  "${good/home/h\'x}" "${good/home/$'h\e[x'}" "${good/home/hé}" "$good"$'\r'; do
  printf '%s\n' "$answer" >"$ROOT/answer"
  refused 'returned no path' send host
done
