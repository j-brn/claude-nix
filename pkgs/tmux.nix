# The jail's tmux and its checked configurations.
{ pkgs }:
let
  inherit (pkgs) lib;

  # Without sixel the server parses less of what the jail prints.
  # A program's palette query is not passed on to the terminal: tmux types a late reply that arrives in
  # parts into the active pane, which can be the host shell.
  jail-tmux = (pkgs.tmux.override { withSixel = false; }).overrideAttrs (old: {
    postPatch = (old.postPatch or "") + ''
      substituteInPlace input.c --replace-fail 'input_add_request(ictx, INPUT_REQUEST_PALETTE, idx);' ""
    '';
  });

  # A server started with -f carries on past a line it rejects; source-file exits 1 on it.
  # show-hooks lists every hook name, so the names without commands are dropped.
  checkedTmuxConf = name: conf: expected: pkgs.runCommand name { nativeBuildInputs = [ jail-tmux pkgs.util-linux ]; } ''
    tmux -S "$TMPDIR/s" -f /dev/null start-server \; source-file ${conf}
    keys=$(tmux -S "$TMPDIR/t" -f ${conf} start-server \; list-keys \; show-hooks -g \; show-hooks -gw | sed '/^[a-z-]*$/d' | tr -s ' ')
    expected=${lib.escapeShellArg expected}
    [[ "$keys" == "$expected" ]] || { echo "key bindings and hooks: $keys (expected: $expected)" >&2; exit 1; }
    ${pkgs.bash}/bin/bash ${../tools/jail-tmux.test.sh} ${conf}
    cp -- ${conf} "$out"
  '';
  metaTmuxConf = let conf = pkgs.concatText "claude-jail-meta-tmux.conf" [ ../tools/jail-tmux.conf ../tools/jail-meta-tmux.conf ];
    in pkgs.runCommand "claude-jail-meta-tmux-tested.conf" { nativeBuildInputs = [ jail-tmux pkgs.util-linux ]; } ''
      ${pkgs.bash}/bin/bash ${../tools/jail-meta-tmux.test.sh} ${conf}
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
    bind-key -T root F8 detach-client
    bind-key -T root F9 if-shell -F "#{@claude-pane}" { if-shell -F "#{P:#{@host-shell}}" { run-shell -C "select-pane -Z -t '#{?@host-shell,#{@claude-pane},#{P:#{?@host-shell,#{pane_id},}}}'" } { run-shell -C "select-pane -t '#{@claude-pane}'" ; split-window -l "40%" /bin/sh -c "umask 022; unset PWD TMUX TMUX_PANE CLAUDE_JAIL_TMUX CLAUDE_JAIL_ARGS CLAUDE_PROMPT_DISPLAY CLAUDE_PROMPT_ORIGIN; exec \"\$SHELL\"" ; set-option -p @host-shell 1 ; set-option -w pane-border-status top } ; if-shell -F "#{!=:#{window_zoomed_flag},#{e|<:#{window_width},100}}" { resize-pane -Z } }
    bind-key -T root MouseDown1Pane if-shell -F "#{!:#{pane_input_off}}" { select-pane ; send-keys -M }
    bind-key -T root MouseDrag1Pane if-shell -F "#{||:#{mouse_any_flag},#{alternate_on}}" { send-keys -M } { copy-mode -M }
    bind-key -T root WheelUpPane if-shell -F "#{||:#{mouse_any_flag},#{alternate_on}}" { send-keys -M } { copy-mode -e ; send-keys -X -N 5 scroll-up }
    pane-exited[0] run-shell -C "#{S:#{?#{==:#{@claude-pane},#{hook_pane}},kill-session -t #{session_id} ;,#{W:#{?#{P:#{@host-shell}},,set-option -wu -t #{window_id} pane-border-status ;}}}}"'';
  jail-task-tmux-conf = checkedTmuxConf "claude-jail-task-tmux.conf"
    (pkgs.concatText "claude-jail-task-tmux.conf" [ ../tools/jail-tmux.conf ../tools/jail-task-tmux.conf ])
    ''
      bind-key -T copy-mode MouseUp1Pane send-keys -X cancel
      bind-key -T copy-mode MouseDrag1Pane send-keys -X begin-selection
      bind-key -T copy-mode MouseDragEnd1Pane send-keys -X copy-selection-and-cancel
      bind-key -T copy-mode WheelDownPane send-keys -X -N 5 scroll-down
      bind-key -T copy-mode WheelUpPane send-keys -X -N 5 scroll-up
      bind-key -T prefix d detach-client
      bind-key -T prefix n switch-client -n
      bind-key -T prefix p switch-client -p
      bind-key -T root F8 detach-client
      bind-key -T root F9 if-shell -F "#{@claude-pane}" { if-shell -F "#{P:#{@host-shell}}" { run-shell -C "select-pane -Z -t '#{?@host-shell,#{@claude-pane},#{P:#{?@host-shell,#{pane_id},}}}'" } { run-shell -C "select-pane -t '#{@claude-pane}'" ; split-window -l "40%" /bin/sh -c "umask 022; unset PWD TMUX TMUX_PANE CLAUDE_JAIL_TMUX CLAUDE_JAIL_ARGS CLAUDE_PROMPT_DISPLAY CLAUDE_PROMPT_ORIGIN; exec \"\$SHELL\"" ; set-option -p @host-shell 1 ; set-option -w pane-border-status top } ; if-shell -F "#{!=:#{window_zoomed_flag},#{e|<:#{window_width},100}}" { resize-pane -Z } }
      bind-key -T root MouseDown1Pane if-shell -F "#{!:#{pane_input_off}}" { select-pane ; send-keys -M }
      bind-key -T root MouseDrag1Pane if-shell -F "#{||:#{mouse_any_flag},#{alternate_on}}" { send-keys -M } { copy-mode -M }
      bind-key -T root WheelUpPane if-shell -F "#{||:#{mouse_any_flag},#{alternate_on}}" { send-keys -M } { copy-mode -e ; send-keys -X -N 5 scroll-up }
      pane-exited[0] run-shell -C "#{S:#{?#{==:#{@claude-pane},#{hook_pane}},kill-session -t #{session_id} ;,#{W:#{?#{P:#{@host-shell}},,set-option -wu -t #{window_id} pane-border-status ;}}}}"'';
  # list-keys prints every table and show-hooks every global hook, so any other binding, in root
  # or elsewhere, or any other hook fails the check.
  jail-meta-tmux-conf = checkedTmuxConf "claude-jail-meta-tmux.conf" metaTmuxConf
    ''
      bind-key -T copy-mode MouseUp1Pane send-keys -X cancel
      bind-key -T copy-mode MouseDrag1Pane send-keys -X begin-selection
      bind-key -T copy-mode MouseDragEnd1Pane send-keys -X copy-selection-and-cancel
      bind-key -T copy-mode WheelDownPane send-keys -X -N 5 scroll-down
      bind-key -T copy-mode WheelUpPane send-keys -X -N 5 scroll-up
      bind-key -T meta F8 detach-client
      bind-key -T meta F9 if-shell -F "#{==:#{window_index},0}" { if-shell -F "#{P:#{@host-shell}}" { run-shell -C "select-pane -Z -t '#{?@host-shell,#{@claude-pane},#{P:#{?@host-shell,#{pane_id},}}}'" } { run-shell -C "select-pane -t '#{@claude-pane}'" ; split-window -l "40%" /bin/sh -c "umask 022; unset PWD TMUX TMUX_PANE CLAUDE_JAIL_TMUX CLAUDE_JAIL_ARGS CLAUDE_PROMPT_DISPLAY CLAUDE_PROMPT_ORIGIN; exec \"\$SHELL\"" ; set-option -p @host-shell 1 ; set-option -w pane-border-status top } ; if-shell -F "#{!=:#{window_zoomed_flag},#{e|<:#{window_width},100}}" { resize-pane -Z } } { send-keys F9 }
      bind-key -T meta F10 if-shell -F "#{&&:#{==:#{window_index},0},#{!=:#{@task},}}" { if-shell -F "#{P:#{?#{==:#{pane_id},#{@panel}},1,}}" { if-shell -F "#{window_zoomed_flag}" { resize-pane -Z } { run-shell -C "kill-pane -t '#{@panel}' ; #{?#{&&:#{P:#{@host-shell}},#{e|<:#{window_width},100}},resize-pane -Z -t :0,}" ; set-option @panel hidden } } { run-shell -C "if -F -t :0 '##{!:##{P:##{?##{==:##{pane_id},##{@panel}},1,}}}' { split-window -h -f -d -l #{?#{e|<:#{window_width},120},36,#{?#{e|>:#{window_width},200},60,30%}} -t '#{@claude-pane}' -- '#{@claude-task}' panel --tmux '#{@tmux}' '#{@task}' ; select-pane -d -t ':0.{right}' ; set-option -F -t ':0.{right}' @panel '##{pane_id}' }" } }
      bind-key -T meta F11 if-shell -F "#{!=:#{window_index},0}" { kill-window -t :1 } \; wait-for -S claude-task-draw
      bind-key -T meta F12 if-shell -F "#{!=:#{@next},}" { if-shell -F "#{==:#{session_windows},1}" { run-shell -C "new-window -t :1 -- '#{@claude-task}' view --tmux '#{@tmux}' '#{@task}' '#{@next}' ; set-option -w -t :1 remain-on-exit on" } { run-shell -C "respawn-window -k -t :1 -- '#{@claude-task}' view --tmux '#{@tmux}' '#{@task}' '#{@next}'" } } { if-shell -F "#{!=:#{window_index},0}" { kill-window -t :1 } } \; wait-for -S claude-task-draw
      bind-key -T meta MouseDown1Pane if-shell -F "#{!:#{pane_input_off}}" { select-pane ; send-keys -M }
      bind-key -T meta MouseDrag1Pane if-shell -F "#{||:#{mouse_any_flag},#{alternate_on},#{!=:#{window_index},0}}" { send-keys -M } { copy-mode -M }
      bind-key -T meta WheelUpPane if-shell -F "#{||:#{mouse_any_flag},#{alternate_on},#{!=:#{window_index},0}}" { send-keys -M } { copy-mode -e ; send-keys -X -N 5 scroll-up }
      bind-key -T root F8 detach-client
      bind-key -T root F9 if-shell -F "#{@claude-pane}" { if-shell -F "#{P:#{@host-shell}}" { run-shell -C "select-pane -Z -t '#{?@host-shell,#{@claude-pane},#{P:#{?@host-shell,#{pane_id},}}}'" } { run-shell -C "select-pane -t '#{@claude-pane}'" ; split-window -l "40%" /bin/sh -c "umask 022; unset PWD TMUX TMUX_PANE CLAUDE_JAIL_TMUX CLAUDE_JAIL_ARGS CLAUDE_PROMPT_DISPLAY CLAUDE_PROMPT_ORIGIN; exec \"\$SHELL\"" ; set-option -p @host-shell 1 ; set-option -w pane-border-status top } ; if-shell -F "#{!=:#{window_zoomed_flag},#{e|<:#{window_width},100}}" { resize-pane -Z } }
      bind-key -T root MouseDown1Pane if-shell -F "#{!:#{pane_input_off}}" { select-pane ; send-keys -M }
      bind-key -T root MouseDrag1Pane if-shell -F "#{||:#{mouse_any_flag},#{alternate_on}}" { send-keys -M } { copy-mode -M }
      bind-key -T root WheelUpPane if-shell -F "#{||:#{mouse_any_flag},#{alternate_on}}" { send-keys -M } { copy-mode -e ; send-keys -X -N 5 scroll-up }
      client-detached[0] if-shell -F "#{==:#{L:x},}" { run-shell -C "#{S:#{?#{!=:#{session_windows},1},kill-window -t #{session_id}:1 ;,}}" ; wait-for -S claude-task-draw }
      pane-exited[0] run-shell -C "#{S:#{?#{==:#{@claude-pane},#{hook_pane}},kill-session -t #{session_id} ;,#{W:#{?#{P:#{@host-shell}},,set-option -wu -t #{window_id} pane-border-status ;}}}}"
      window-resized[0] if-shell -F "#{&&:#{==:#{window_index},0},#{!=:#{@task},}}" { if-shell -F "#{P:#{?#{==:#{pane_id},#{@panel}},1,}}" { if-shell -F "#{e|<:#{window_width},120}" { run-shell -C "kill-pane -t '#{@panel}' ; #{?#{&&:#{P:#{@host-shell}},#{e|<:#{window_width},100}},resize-pane -Z -t :0,}" } { run-shell -C "resize-pane -t '#{@panel}' -x #{?#{e|<:#{window_width},120},36,#{?#{e|>:#{window_width},200},60,30%}}" } } { if-shell -F "#{&&:#{e|>=:#{window_width},120},#{!=:#{@panel},hidden}}" { run-shell -C "if -F -t :0 '##{!:##{P:##{?##{==:##{pane_id},##{@panel}},1,}}}' { split-window -h -f -d -l #{?#{e|<:#{window_width},120},36,#{?#{e|>:#{window_width},200},60,30%}} -t '#{@claude-pane}' -- '#{@claude-task}' panel --tmux '#{@tmux}' '#{@task}' ; select-pane -d -t ':0.{right}' ; set-option -F -t ':0.{right}' @panel '##{pane_id}' }" } } }'';
}
