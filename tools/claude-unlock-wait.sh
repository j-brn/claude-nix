# claude-unlock-wait <epoch seconds> <check> [args…]: shows a notice on every terminal of the Claude sessions until the check
# succeeds. Exits 1 at the deadline and 3 when no tmux server answers. Each check is cut off after 2 s, or at the deadline when
# that is sooner, but always gets at least a second, and one that succeeds wins over the deadline.
#
# When CLAUDE_UNLOCK_PIPE is set, it names a FIFO and there is no notice and no exit 3: each round in which the check fails
# writes `l` to it, and the success writes `u`. A failed check exits 1 also when the path is not a FIFO, or is none any more.

if (($# < 2)) || [[ ! $1 =~ ^[0-9]+$ ]]; then
  echo 'usage: claude-unlock-wait <epoch seconds> <check> [args…]' >&2
  exit 2
fi

deadline=$((10#$1 * 1000000))
shift
now() { echo "${EPOCHREALTIME//[!0-9]/}"; }
pause() {
  local left

  left=$(((next < deadline ? next : deadline) - $(now)))
  ((left <= 0)) || sleep "${left}e-6"
}
pipe=${CLAUDE_UNLOCK_PIPE-}
locked() {
  echo 'claude-unlock-wait: the vault is locked: press F7, then type in the popup' >&2
  exit 1
}
# No SIGPIPE, since descriptor 3 reads too. dd makes it non-blocking, so a write to a full pipe fails.
tell() { printf %s "$1" | dd oflag=nonblock status=none >&3 2>/dev/null || true; }

fifo=
# Tested first, since <> creates a missing file.
if [[ -p $pipe ]] && exec 3<>"$pipe"; then fifo=$pipe; fi

# Longer than a round, unless a check ignores TERM, so that the notice has no gap. The server loops over its clients, since
# one that hangs would keep a pipe with their list open.
notice="#{L:#{?client_control_mode,,display-message -C -d 3000 -c #{q/a:client_name} 'Keys locked: press F7#, then type in the popup' ;}}"

seen=

while true; do
  next=$(($(now) + 2000000))
  left=$((deadline - $(now)))

  limit=$((left < 2000000 ? left : 2000000))

  if timeout -k 1 "$((limit > 1000000 ? limit : 1000000))e-6" "$@" 3>&-; then
    [[ ! -p $fifo ]] || tell u
    exit 0
  fi
  left=$((deadline - $(now)))
  ((left > 0)) || exit 1

  if [[ $pipe ]]; then
    [[ -p $fifo ]] || locked
    tell l
    pause
    continue
  fi

  limit=$((left < 1000000 ? left : 1000000))e-6
  servers=()

  for socket in "${XDG_RUNTIME_DIR-}"/claude-tmux/*.sock "${XDG_RUNTIME_DIR-}"/claude-task/*/tmux.sock; do
    # KILL, since a client whose connect blocks does not end on TERM.
    { TMUX='' TMUX_PANE='' timeout -s KILL "$limit" tmux -N -S "$socket" run-shell -C "$notice"; } &>/dev/null &
    servers+=("$!")
  done
  present=

  for server in "${servers[@]}"; do
    # A server that is only slow (137, killed by timeout) must not end a wait that has shown its notice.
    if wait "$server"; then
      seen=1 present=1
    elif (($? == 137)) && [[ $seen ]]; then
      present=1
    fi
  done
  [[ $present ]] || (($(now) >= deadline)) || exit 3

  pause
done
