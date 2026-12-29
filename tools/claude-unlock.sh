# Runs the given program on the popup's terminal, says how it ended and stays until a lone Esc. Uses builtins only, since
# it has no PATH.

# writeShellApplication exports a PATH, which the program must not get.
unset PATH

# A handler and not '', which the program would inherit: Ctrl-C ends the program, and the result still shows.
trap : INT QUIT

if "$1"; then
  result='Unlocked.'
  # The stamp's modification time says when the last unlock was.
  [[ ! ${XDG_RUNTIME_DIR-} ]] || { : >"$XDG_RUNTIME_DIR/claude-prompt/unlocked"; } 2>/dev/null || true
else
  result='The vault is still locked.'
fi

trap '' INT QUIT TSTP
# The program may have left its open terminal non-blocking, which read takes for an error.
exec </dev/tty

# What was typed before the program ended, an Esc too, does not count.
read -rsN 65536 -t 0.1 _ || true
printf '\e[0m\r\n%s Esc closes.\r\n' "$result"

while [[ -t 0 ]]; do
  read -rsN 1 key || continue
  # The rest of an escape sequence or a paste comes together with its first byte.
  read -rsN 65536 -t 0.1 rest || true
  [[ $key$rest != $'\e' ]] || exit 0
done
