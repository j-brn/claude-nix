# The jail's tmux and its checked configurations.
{ pkgs }:
let
  inherit (pkgs) lib;

  # Without sixel the server parses less of what the jail prints.
  jail-tmux = pkgs.tmux.override { withSixel = false; };

  # A server started with -f carries on past a line it rejects; source-file exits 1 on it.
  # show-hooks lists every hook name, so the names without commands are dropped.
  checkedTmuxConf = name: conf: expected: pkgs.runCommand name { nativeBuildInputs = [ jail-tmux ]; } ''
    tmux -S "$TMPDIR/s" -f /dev/null start-server \; source-file ${conf}
    keys=$(tmux -S "$TMPDIR/t" -f ${conf} start-server \; list-keys \; show-hooks -g \; show-hooks -gw | sed '/^[a-z-]*$/d' | tr -s ' ')
    expected=${lib.escapeShellArg expected}
    [[ "$keys" == "$expected" ]] || { echo "key bindings and hooks: $keys (expected: $expected)" >&2; exit 1; }
    cp -- ${conf} "$out"
  '';
in {
  inherit jail-tmux;

  jail-tmux-conf = checkedTmuxConf "claude-jail-tmux.conf" ../tools/jail-tmux.conf ''
    bind-key -T copy-mode MouseUp1Pane send-keys -X cancel
    bind-key -T copy-mode MouseDrag1Pane send-keys -X begin-selection
    bind-key -T copy-mode MouseDragEnd1Pane send-keys -X copy-selection-and-cancel
    bind-key -T copy-mode WheelDownPane send-keys -X -N 5 scroll-down
    bind-key -T copy-mode WheelUpPane send-keys -X -N 5 scroll-up
    bind-key -T root MouseDrag1Pane if-shell -F "#{||:#{mouse_any_flag},#{alternate_on}}" { send-keys -M } { copy-mode -M }
    bind-key -T root WheelUpPane if-shell -F "#{||:#{mouse_any_flag},#{alternate_on}}" { send-keys -M } { copy-mode -e ; send-keys -X -N 5 scroll-up }'';
}
